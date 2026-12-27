//! OpenID Connect sign-in, provider linking, unlink protection, and code exchange.

use std::net::IpAddr;

use async_trait::async_trait;
use error_stack::{IntoReport, Report, ResultExt};
use tracing::instrument;

use crate::{
    application::ExecutionContext,
    domain::{
        EmailAdresse, MAX_DISPLAY_NAME_CHARS, NeuerBenutzer, NonEmptyString,
        konto::{
            ExternalIdentityId, NewExternalIdentity, NewOidcAuthState, NewOidcExchangeCode,
            OidcExchangePurpose, OidcFlowMode, OidcProviderId, RefreshToken, SecretToken,
            pkce_s256_challenge,
        },
        validate_display_name,
    },
    ports::{OidcClientError, RepositoryError, ThrottleAction, ThrottleKey},
    service::{SessionAusgestellt, UseCase},
};

use super::{claims_for_session, is_user_verified, new_session};

#[derive(Debug, thiserror::Error)]
enum CallbackAbort {
    #[error("oidc callback aborted")]
    Reason(OidcCallbackErrorReason),
    #[error("oidc callback failed")]
    Error(OidcUseCaseError),
}

const MAX_RETURN_TO_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum OidcUseCaseError {
    #[error("the request is invalid")]
    InvalidRequest,
    #[error("authentication is required for this action")]
    Unauthorized,
    #[error("this identity provider is not configured")]
    ProviderNotConfigured,
    #[error("too many attempts; please try again later")]
    Throttled,
    #[error("OIDC exchange code is invalid or expired")]
    InvalidCode,
    #[error("OIDC identity was not found")]
    IdentityNotFound,
    #[error("cannot remove the last remaining login method")]
    LastLoginMethod,
    #[error("the login methods changed concurrently; please retry")]
    Conflict,
    #[error("failed to start OIDC flow")]
    StartFailed,
    #[error("database operation failed")]
    Persistence,
    #[error("failed to create session")]
    SessionFailed,
}

/// Started OIDC flow: the authorization redirect URL plus the browser-binding cookie token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcStarted {
    pub authorization_url: String,
    pub binding_token: String,
}

/// Typed callback failure reasons translated to query parameters by the HTTP edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OidcCallbackErrorReason {
    InvalidState,
    ProviderMismatch,
    Cancelled,
    MissingCode,
    EmailNotVerified,
    ExchangeFailed,
    EmailConflict { provider_id: OidcProviderId },
    AlreadyLinked,
    ReauthMismatch,
}

/// Typed outcome returned by [`OidcCompleteCallback`] so core never builds frontend URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OidcCallbackOutcome {
    LoginCode {
        code: String,
        return_to: Option<String>,
    },
    Linked {
        provider_id: OidcProviderId,
    },
    DeleteReauthCode {
        code: String,
    },
    Failed {
        mode: OidcFlowMode,
        reason: OidcCallbackErrorReason,
    },
}

/// Start an OIDC authorization flow (public login, authenticated link, or delete re-auth).
#[derive(Debug, Clone)]
pub struct OidcStartAuth {
    pub provider_id: OidcProviderId,
    pub mode: OidcFlowMode,
    pub return_to: Option<String>,
    pub client_ip: IpAddr,
}

#[async_trait]
impl UseCase<OidcStarted> for OidcStartAuth {
    type Error = Report<OidcUseCaseError>;

    #[instrument(skip_all, fields(provider = %self.provider_id, mode = ?self.mode, client_ip = %self.client_ip), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<OidcStarted, Self::Error> {
        let now = ctx.clock().now();

        let throttle_key = match self.mode {
            OidcFlowMode::Login => ThrottleKey::ip(self.client_ip),
            OidcFlowMode::Link { benutzer_id } | OidcFlowMode::DeleteReauth { benutzer_id } => {
                let caller = ctx
                    .auth()
                    .require_benutzer_id()
                    .change_context(OidcUseCaseError::Unauthorized)?;
                if caller != benutzer_id {
                    return Err(Report::new(OidcUseCaseError::Unauthorized));
                }
                ThrottleKey::user(benutzer_id)
            }
        };

        let return_to = match self.return_to {
            Some(raw) => Some(validated_relative_path(&raw)?),
            None => None,
        };

        ctx.throttle()
            .check_and_increment(&throttle_key, ThrottleAction::OidcStart, now)
            .await
            .change_context(OidcUseCaseError::Throttled)?;

        let configured = ctx
            .oidc_client()
            .configured_providers()
            .into_iter()
            .any(|p| p.id == self.provider_id);
        if !configured {
            return Err(Report::new(OidcUseCaseError::ProviderNotConfigured));
        }

        let state_token = SecretToken::random().change_context(OidcUseCaseError::StartFailed)?;
        let binding_token = SecretToken::random().change_context(OidcUseCaseError::StartFailed)?;
        let nonce_token = SecretToken::random().change_context(OidcUseCaseError::StartFailed)?;
        let verifier_token = SecretToken::random().change_context(OidcUseCaseError::StartFailed)?;

        let state_raw = state_token.base64url();
        let binding_raw = binding_token.base64url();
        let nonce_raw = nonce_token.base64url();
        let verifier_raw = verifier_token.base64url();
        let code_challenge = pkce_s256_challenge(&verifier_raw);

        // Fetch/build provider URL before opening the SQLite write transaction so external
        // HTTP discovery never holds a database write lock.
        let authorization_url = ctx
            .oidc_client()
            .build_authorization_url(&self.provider_id, &state_raw, &nonce_raw, &code_challenge)
            .await
            .map_err(|err| match err.current_context() {
                OidcClientError::ProviderNotConfigured => {
                    err.change_context(OidcUseCaseError::ProviderNotConfigured)
                }
                _ => err.change_context(OidcUseCaseError::StartFailed),
            })?;

        let uow = ctx
            .enter()
            .await
            .change_context(OidcUseCaseError::Persistence)?;

        let save = async {
            uow.oidc_auth_states()
                .create(NewOidcAuthState::new(
                    self.provider_id,
                    state_token.hash(),
                    binding_token.hash(),
                    nonce_raw.as_str(),
                    verifier_raw.as_str(),
                    self.mode,
                    return_to,
                    now,
                ))
                .await
                .map_err(IntoReport::into_report)
                .change_context(OidcUseCaseError::Persistence)?;
            Ok::<_, Report<OidcUseCaseError>>(())
        }
        .await;

        uow.finish(save, OidcUseCaseError::Persistence).await?;
        Ok(OidcStarted {
            authorization_url,
            binding_token: binding_raw.to_string(),
        })
    }
}

/// Complete an OIDC callback (`GET` or Apple `form_post`) and issue a 120s browser exchange code.
#[derive(Debug, Clone)]
pub struct OidcCompleteCallback {
    pub provider_id: OidcProviderId,
    pub code: Option<String>,
    pub state: Option<String>,
    pub binding_token: Option<String>,
    pub provider_error: Option<String>,
    pub display_name_hint: Option<String>,
    pub client_ip: IpAddr,
}

#[async_trait]
impl UseCase<OidcCallbackOutcome> for OidcCompleteCallback {
    type Error = Report<OidcUseCaseError>;

    #[instrument(skip_all, fields(provider = %self.provider_id, client_ip = %self.client_ip), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<OidcCallbackOutcome, Self::Error> {
        let now = ctx.clock().now();

        ctx.throttle()
            .check_and_increment(
                &ThrottleKey::ip(self.client_ip),
                ThrottleAction::OidcCallback,
                now,
            )
            .await
            .change_context(OidcUseCaseError::Throttled)?;

        let Some(state_raw) = self
            .state
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(OidcCallbackOutcome::Failed {
                mode: OidcFlowMode::Login,
                reason: OidcCallbackErrorReason::InvalidState,
            });
        };

        let Ok(state_token) = SecretToken::try_from(state_raw) else {
            return Ok(OidcCallbackOutcome::Failed {
                mode: OidcFlowMode::Login,
                reason: OidcCallbackErrorReason::InvalidState,
            });
        };

        let binding_hash = self
            .binding_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw| SecretToken::try_from(raw).ok())
            .map(|token| token.hash());

        // UoW 1: verify expiry and browser binding BEFORE deleting state so an attacker
        // missing the victim's cookie cannot burn the victim's in-flight login state.
        let uow = ctx
            .enter()
            .await
            .change_context(OidcUseCaseError::Persistence)?;
        let consumed = async {
            let state_row = match uow
                .oidc_auth_states()
                .find_by_state_hash(&state_token.hash())
                .await
            {
                Ok(found) => found,
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                    return Ok::<_, Report<OidcUseCaseError>>(None);
                }
                Err(err) => return Err(err).change_context(OidcUseCaseError::Persistence),
            };
            if state_row.is_expired(now) {
                return Ok(None);
            }
            let Some(ref candidate_binding) = binding_hash else {
                return Ok(None);
            };
            if !state_row.matches_binding_hash(candidate_binding) {
                return Ok(None);
            }
            let data = (*state_row).clone();
            match uow.oidc_auth_states().delete(state_row).await {
                Ok(()) => Ok(Some(data)),
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::NotFound | RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    Ok(None)
                }
                Err(err) => Err(err).change_context(OidcUseCaseError::Persistence),
            }
        }
        .await;

        let Some(auth_state) = uow.finish(consumed, OidcUseCaseError::Persistence).await? else {
            return Ok(OidcCallbackOutcome::Failed {
                mode: OidcFlowMode::Login,
                reason: OidcCallbackErrorReason::InvalidState,
            });
        };

        if auth_state.provider_id() != &self.provider_id {
            return Ok(OidcCallbackOutcome::Failed {
                mode: auth_state.mode(),
                reason: OidcCallbackErrorReason::ProviderMismatch,
            });
        }

        if self
            .provider_error
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return Ok(OidcCallbackOutcome::Failed {
                mode: auth_state.mode(),
                reason: OidcCallbackErrorReason::Cancelled,
            });
        }

        let Some(auth_code) = self
            .code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(OidcCallbackOutcome::Failed {
                mode: auth_state.mode(),
                reason: OidcCallbackErrorReason::MissingCode,
            });
        };

        let verified = match ctx
            .oidc_client()
            .exchange_and_verify(
                &self.provider_id,
                auth_code,
                auth_state.pkce_verifier(),
                auth_state.nonce(),
                now,
            )
            .await
        {
            Ok(identity) => identity,
            Err(err) => {
                tracing::warn!(
                    provider = %self.provider_id,
                    error = ?err,
                    "oidc exchange_and_verify failed"
                );
                return Ok(OidcCallbackOutcome::Failed {
                    mode: auth_state.mode(),
                    reason: OidcCallbackErrorReason::ExchangeFailed,
                });
            }
        };

        let uow = ctx
            .enter()
            .await
            .change_context(OidcUseCaseError::Persistence)?;
        let finish_flow = async {
            match auth_state.mode() {
                OidcFlowMode::Login => {
                    complete_login(
                        &uow,
                        &verified,
                        self.display_name_hint.as_deref(),
                        auth_state.return_to(),
                        now,
                    )
                    .await
                }
                OidcFlowMode::Link { benutzer_id } => {
                    complete_link(&uow, benutzer_id, &verified, now).await
                }
                OidcFlowMode::DeleteReauth { benutzer_id } => {
                    complete_delete_reauth(&uow, benutzer_id, &verified, now).await
                }
            }
        }
        .await;

        match uow
            .finish(
                finish_flow,
                CallbackAbort::Error(OidcUseCaseError::Persistence),
            )
            .await
        {
            Ok(outcome) => Ok(outcome),
            Err(report) => match report.current_context() {
                CallbackAbort::Reason(reason) => Ok(OidcCallbackOutcome::Failed {
                    mode: auth_state.mode(),
                    reason: reason.clone(),
                }),
                CallbackAbort::Error(err) => {
                    let mapped = *err;
                    Err(report.change_context(mapped))
                }
            },
        }
    }
}

async fn complete_login(
    uow: &crate::application::uow::UnitOfWork<'_>,
    verified: &crate::domain::konto::VerifiedOidcIdentity,
    display_name_hint: Option<&str>,
    return_to: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<OidcCallbackOutcome, Report<CallbackAbort>> {
    let existing = uow
        .external_identities()
        .find_by_provider_subject(&verified.provider_id, &verified.subject)
        .await;
    let (benutzer_id, created_new) = match existing {
        Ok(identity) => (identity.benutzer_id(), false),
        Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
            let Some(email) = verified.email.clone().filter(|_| verified.email_verified) else {
                return Err(Report::new(CallbackAbort::Reason(
                    OidcCallbackErrorReason::EmailNotVerified,
                )));
            };

            // Never silently link an OIDC login to an existing account by email.
            match uow.benutzer().find_by_email(&email).await {
                Ok(_) => {
                    return Err(Report::new(CallbackAbort::Reason(
                        OidcCallbackErrorReason::EmailConflict {
                            provider_id: verified.provider_id.clone(),
                        },
                    )));
                }
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {}
                Err(err) => {
                    return Err(err)
                        .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence));
                }
            }

            let display_name =
                choose_display_name(verified.display_name.as_deref(), display_name_hint, &email);
            let mut benutzer = match uow
                .benutzer()
                .create(NeuerBenutzer::neu(email.clone(), display_name, now))
                .await
            {
                Ok(created) => created,
                Err(err) if matches!(err.current_context(), RepositoryError::Conflict) => {
                    return Err(Report::new(CallbackAbort::Reason(
                        OidcCallbackErrorReason::EmailConflict {
                            provider_id: verified.provider_id.clone(),
                        },
                    )));
                }
                Err(err) => {
                    return Err(err)
                        .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence));
                }
            };
            let new_identity = NewExternalIdentity::new(
                benutzer.id(),
                verified.provider_id.clone(),
                verified.subject.clone(),
                Some(email),
                now,
            )
            .change_context(CallbackAbort::Error(OidcUseCaseError::StartFailed))?;
            // Return Err on conflict so uow.finish rolls back the newly created Benutzer.
            let identity = match uow.external_identities().create(new_identity).await {
                Ok(created) => created,
                Err(err) if matches!(err.current_context(), RepositoryError::Conflict) => {
                    return Err(Report::new(CallbackAbort::Reason(
                        OidcCallbackErrorReason::ExchangeFailed,
                    )));
                }
                Err(err) => {
                    return Err(err)
                        .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence));
                }
            };
            benutzer.attach_external_identity(&verified.provider_id, identity.id());
            if benutzer.google_oidc_id().is_some() || benutzer.apple_oidc_id().is_some() {
                uow.benutzer()
                    .update(&mut benutzer)
                    .await
                    .map_err(IntoReport::into_report)
                    .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence))?;
            }
            (benutzer.id(), true)
        }
        Err(err) => {
            return Err(err).change_context(CallbackAbort::Error(OidcUseCaseError::Persistence));
        }
    };

    let exchange_token = SecretToken::random()
        .change_context(CallbackAbort::Error(OidcUseCaseError::StartFailed))?;
    let exchange_raw = exchange_token.base64url();
    uow.oidc_exchange_codes()
        .create(NewOidcExchangeCode::new(
            exchange_token.hash(),
            benutzer_id,
            OidcExchangePurpose::Session,
            now,
        ))
        .await
        .map_err(IntoReport::into_report)
        .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence))?;

    if created_new {
        tracing::info!(
            provider = %verified.provider_id,
            benutzer_id = ?benutzer_id,
            "oidc user registered"
        );
    } else {
        tracing::info!(
            provider = %verified.provider_id,
            benutzer_id = ?benutzer_id,
            "oidc user login code issued"
        );
    }

    Ok(OidcCallbackOutcome::LoginCode {
        code: exchange_raw.to_string(),
        return_to: return_to.map(str::to_owned),
    })
}

async fn complete_link(
    uow: &crate::application::uow::UnitOfWork<'_>,
    benutzer_id: crate::domain::BenutzerId,
    verified: &crate::domain::konto::VerifiedOidcIdentity,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<OidcCallbackOutcome, Report<CallbackAbort>> {
    match uow
        .external_identities()
        .find_by_provider_subject(&verified.provider_id, &verified.subject)
        .await
    {
        Ok(existing) if existing.benutzer_id() != benutzer_id => Err(Report::new(
            CallbackAbort::Reason(OidcCallbackErrorReason::AlreadyLinked),
        )),
        Ok(_) => Ok(OidcCallbackOutcome::Linked {
            provider_id: verified.provider_id.clone(),
        }),
        Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
            let mut benutzer = uow
                .benutzer()
                .find_by_id(benutzer_id)
                .await
                .map_err(IntoReport::into_report)
                .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence))?;
            let verified_email = verified.email.clone().filter(|_| verified.email_verified);
            let new_identity = NewExternalIdentity::new(
                benutzer_id,
                verified.provider_id.clone(),
                verified.subject.clone(),
                verified_email,
                now,
            )
            .change_context(CallbackAbort::Error(OidcUseCaseError::StartFailed))?;
            let identity = match uow.external_identities().create(new_identity).await {
                Ok(created) => created,
                Err(err) if matches!(err.current_context(), RepositoryError::Conflict) => {
                    return Err(Report::new(CallbackAbort::Reason(
                        OidcCallbackErrorReason::AlreadyLinked,
                    )));
                }
                Err(err) => {
                    return Err(err)
                        .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence));
                }
            };
            benutzer.attach_external_identity(&verified.provider_id, identity.id());
            // Roll back the new external_identity row if Benutzer changed concurrently.
            match uow.benutzer().update(&mut benutzer).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(CallbackAbort::Reason(
                        OidcCallbackErrorReason::ExchangeFailed,
                    )));
                }
                Err(err) => {
                    return Err(err)
                        .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence));
                }
            }
            tracing::info!(
                provider = %verified.provider_id,
                benutzer_id = ?benutzer_id,
                "oidc identity linked"
            );
            Ok(OidcCallbackOutcome::Linked {
                provider_id: verified.provider_id.clone(),
            })
        }
        Err(err) => Err(err).change_context(CallbackAbort::Error(OidcUseCaseError::Persistence)),
    }
}

async fn complete_delete_reauth(
    uow: &crate::application::uow::UnitOfWork<'_>,
    benutzer_id: crate::domain::BenutzerId,
    verified: &crate::domain::konto::VerifiedOidcIdentity,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<OidcCallbackOutcome, Report<CallbackAbort>> {
    match uow
        .external_identities()
        .find_by_provider_subject(&verified.provider_id, &verified.subject)
        .await
    {
        Ok(existing) if existing.benutzer_id() == benutzer_id => {
            let exchange_token = SecretToken::random()
                .change_context(CallbackAbort::Error(OidcUseCaseError::StartFailed))?;
            let exchange_raw = exchange_token.base64url();
            uow.oidc_exchange_codes()
                .create(NewOidcExchangeCode::new(
                    exchange_token.hash(),
                    benutzer_id,
                    OidcExchangePurpose::DeleteReauth,
                    now,
                ))
                .await
                .map_err(IntoReport::into_report)
                .change_context(CallbackAbort::Error(OidcUseCaseError::Persistence))?;
            Ok(OidcCallbackOutcome::DeleteReauthCode {
                code: exchange_raw.to_string(),
            })
        }
        Ok(_) => Err(Report::new(CallbackAbort::Reason(
            OidcCallbackErrorReason::ReauthMismatch,
        ))),
        Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => Err(Report::new(
            CallbackAbort::Reason(OidcCallbackErrorReason::ReauthMismatch),
        )),
        Err(err) => Err(err).change_context(CallbackAbort::Error(OidcUseCaseError::Persistence)),
    }
}

/// Exchange a 120s single-use OIDC browser code for an active `Session`.
#[derive(Debug, Clone)]
pub struct OidcExchangeCodeForSession {
    pub code: SecretToken,
    pub client_ip: IpAddr,
}

#[async_trait]
impl UseCase<SessionAusgestellt> for OidcExchangeCodeForSession {
    type Error = Report<OidcUseCaseError>;

    #[instrument(skip_all, fields(client_ip = %self.client_ip), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<SessionAusgestellt, Self::Error> {
        let now = ctx.clock().now();

        ctx.throttle()
            .check_and_increment(
                &ThrottleKey::ip(self.client_ip),
                ThrottleAction::OidcExchange,
                now,
            )
            .await
            .change_context(OidcUseCaseError::Throttled)?;

        let refresh_token =
            RefreshToken::random().change_context(OidcUseCaseError::SessionFailed)?;

        let uow = ctx
            .enter()
            .await
            .change_context(OidcUseCaseError::Persistence)?;

        let outcome = async {
            let exchange = match uow
                .oidc_exchange_codes()
                .find_by_code_hash(&self.code.hash())
                .await
            {
                Ok(found) => found,
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                    return Err(Report::new(OidcUseCaseError::InvalidCode));
                }
                Err(err) => return Err(err).change_context(OidcUseCaseError::Persistence),
            };

            exchange
                .validate_for(OidcExchangePurpose::Session, now)
                .change_context(OidcUseCaseError::InvalidCode)?;
            let benutzer_id = exchange.benutzer_id();

            match uow.oidc_exchange_codes().delete(exchange).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::NotFound | RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(OidcUseCaseError::InvalidCode));
                }
                Err(err) => return Err(err).change_context(OidcUseCaseError::Persistence),
            }

            let benutzer = uow
                .benutzer()
                .find_by_id(benutzer_id)
                .await
                .map_err(IntoReport::into_report)
                .change_context(OidcUseCaseError::Persistence)?;

            let session = uow
                .sessions()
                .create(new_session(&ctx, benutzer.id(), &refresh_token, now))
                .await
                .map_err(IntoReport::into_report)
                .change_context(OidcUseCaseError::SessionFailed)?;

            let email_verified = is_user_verified(&uow, &benutzer)
                .await
                .change_context(OidcUseCaseError::Persistence)?;
            let claims = claims_for_session(&ctx, benutzer.id(), session.id(), now);
            Ok::<_, Report<OidcUseCaseError>>(SessionAusgestellt {
                benutzer: benutzer.into_data(),
                email_verified,
                session_id: session.id(),
                refresh_token,
                claims,
            })
        }
        .await;

        uow.finish(outcome, OidcUseCaseError::Persistence).await
    }
}

/// Remove a linked external identity from the caller's `Benutzer`.
///
/// Refuses with [`OidcUseCaseError::LastLoginMethod`] when removing the final login method.
/// Bumps `Versioned<Benutzer>` on unlink so concurrent unlinks serialize in both fakes and SQLite.
#[derive(Debug, Clone, Copy)]
pub struct UnlinkExternalIdentity {
    pub identity_id: ExternalIdentityId,
}

#[async_trait]
impl UseCase<()> for UnlinkExternalIdentity {
    type Error = Report<OidcUseCaseError>;

    #[instrument(skip_all, fields(identity_id = ?self.identity_id), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<(), Self::Error> {
        let caller = ctx
            .auth()
            .require_benutzer_id()
            .change_context(OidcUseCaseError::Unauthorized)?;

        let uow = ctx
            .enter()
            .await
            .change_context(OidcUseCaseError::Persistence)?;

        let outcome = async {
            let mut benutzer = uow
                .benutzer()
                .find_by_id(caller)
                .await
                .map_err(IntoReport::into_report)
                .change_context(OidcUseCaseError::Persistence)?;

            let identity = match uow.external_identities().find_by_id(self.identity_id).await {
                Ok(found) => found,
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                    return Err(Report::new(OidcUseCaseError::IdentityNotFound));
                }
                Err(err) => return Err(err).change_context(OidcUseCaseError::Persistence),
            };
            if identity.benutzer_id() != caller {
                return Err(Report::new(OidcUseCaseError::IdentityNotFound));
            }

            let konten = uow
                .konten()
                .find_by_benutzer(caller)
                .await
                .map_err(IntoReport::into_report)
                .change_context(OidcUseCaseError::Persistence)?;
            let identities = uow
                .external_identities()
                .find_by_benutzer(caller)
                .await
                .map_err(IntoReport::into_report)
                .change_context(OidcUseCaseError::Persistence)?;

            if konten.len() + identities.len() <= 1 {
                return Err(Report::new(OidcUseCaseError::LastLoginMethod));
            }

            let provider_id = identity.provider_id().clone();
            benutzer.detach_external_identity(identity.id());
            // Always update Benutzer so concurrent unlink requests hit VersionMismatch.
            match uow.benutzer().update(&mut benutzer).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(OidcUseCaseError::Conflict));
                }
                Err(err) => return Err(err).change_context(OidcUseCaseError::Persistence),
            }

            match uow.external_identities().delete(identity).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::NotFound | RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(OidcUseCaseError::IdentityNotFound));
                }
                Err(err) => return Err(err).change_context(OidcUseCaseError::Persistence),
            }

            tracing::info!(
                provider = %provider_id,
                benutzer_id = ?caller,
                "oidc identity unlinked"
            );
            Ok::<_, Report<OidcUseCaseError>>(())
        }
        .await;

        uow.finish(outcome, OidcUseCaseError::Persistence).await
    }
}

fn validated_relative_path(raw: &str) -> Result<String, Report<OidcUseCaseError>> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('/')
        || trimmed.starts_with("//")
        || trimmed.contains('\\')
        || trimmed.len() > MAX_RETURN_TO_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return Err(Report::new(OidcUseCaseError::InvalidRequest));
    }
    Ok(trimmed.to_owned())
}

fn choose_display_name(
    provider_name: Option<&str>,
    hint_name: Option<&str>,
    email: &EmailAdresse,
) -> NonEmptyString {
    if let Some(candidate) = provider_name.and_then(truncated_non_empty) {
        return candidate;
    }
    if let Some(candidate) = hint_name.and_then(truncated_non_empty) {
        return candidate;
    }
    let local = email
        .as_ref()
        .split_once('@')
        .map(|(prefix, _)| prefix)
        .unwrap_or("Spieler");
    truncated_non_empty(local).unwrap_or_else(|| NonEmptyString::neu("Spieler").unwrap())
}

fn truncated_non_empty(raw: &str) -> Option<NonEmptyString> {
    let clipped: String = raw.trim().chars().take(MAX_DISPLAY_NAME_CHARS).collect();
    let candidate = NonEmptyString::neu(clipped).ok()?;
    validate_display_name(&candidate).ok()?;
    Some(candidate)
}
