//! Single-step registration with immediate session and async email confirmation.

use async_trait::async_trait;
use error_stack::{IntoReport, Report, ResultExt};
use tracing::{info, instrument, warn};

use crate::{
    application::ExecutionContext,
    domain::{
        EmailAdresse, NeuerBenutzer, NonEmptyString,
        konto::{
            KlartextPasswort, NeueBestätigung, NeuesKonto, RefreshToken, SecretToken, hash_password,
        },
        validate_display_name,
    },
    ports::{Mail, RepositoryError, ThrottleAction, ThrottleKey},
    service::{SessionAusgestellt, UseCase},
};

use super::{claims_for_session, is_user_verified, new_session};

/// Every way `Registrieren` may refuse.
#[derive(Debug, thiserror::Error)]
pub enum RegistrierenFehler {
    #[error("die Anfrage ist ungültig")]
    InvalidRequest,
    #[error("Diese E-Mail-Adresse ist bereits vergeben")]
    EmailAlreadyTaken,
    #[error("zu viele Versuche; bitte später erneut versuchen")]
    Throttled,
    #[error("das Passwort konnte nicht gespeichert werden")]
    PasswordHashFailed,
    #[error("das Token konnte nicht erzeugt werden")]
    TokenGenerationFailed,
    #[error("die Registrierung konnte nicht gespeichert werden")]
    Persistence,
}

/// Register in one step: create Benutzer + unverified password Konto, open Session, and mail confirmation.
///
/// The newly created Benutzer starts unverified (`konto.verified_at = None`) and can participate
/// in one game before confirming the address.
#[derive(Debug)]
pub struct Registrieren {
    pub email: EmailAdresse,
    pub passwort: KlartextPasswort,
    pub display_name: Option<NonEmptyString>,
    pub throttle_key: ThrottleKey,
}

#[async_trait]
impl UseCase<SessionAusgestellt> for Registrieren {
    type Error = Report<RegistrierenFehler>;

    #[instrument(skip_all, fields(email = ?self.email), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<SessionAusgestellt, Self::Error> {
        let now = ctx.clock().now();

        if let Some(ref name) = self.display_name {
            validate_display_name(name).change_context(RegistrierenFehler::InvalidRequest)?;
        }

        ctx.throttle()
            .check_and_increment(&self.throttle_key, ThrottleAction::Registrierung, now)
            .await
            .change_context(RegistrierenFehler::Throttled)?;

        let email = self.email;
        let display_name = self.display_name;

        // Pre-check duplicate email in a short UoW before running expensive Argon2 hashing.
        let check_uow = ctx
            .enter()
            .await
            .change_context(RegistrierenFehler::Persistence)?;
        let email_free = async {
            match check_uow.benutzer().find_by_email(&email).await {
                Ok(_) => Err(Report::new(RegistrierenFehler::EmailAlreadyTaken)),
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => Ok(()),
                Err(err) => Err(err).change_context(RegistrierenFehler::Persistence),
            }
        }
        .await;
        check_uow
            .finish(email_free, RegistrierenFehler::Persistence)
            .await?;

        let hashed_passwort =
            hash_password(&self.passwort).change_context(RegistrierenFehler::PasswordHashFailed)?;
        let confirmation_token =
            SecretToken::random().change_context(RegistrierenFehler::TokenGenerationFailed)?;
        let refresh_token =
            RefreshToken::random().change_context(RegistrierenFehler::TokenGenerationFailed)?;

        let uow = ctx
            .enter()
            .await
            .change_context(RegistrierenFehler::Persistence)?;

        let result = async {
            match uow.benutzer().find_by_email(&email).await {
                Ok(_) => return Err(Report::new(RegistrierenFehler::EmailAlreadyTaken)),
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {}
                Err(err) => return Err(err).change_context(RegistrierenFehler::Persistence),
            }

            let neuer_benutzer = match display_name {
                Some(name) => NeuerBenutzer::neu(email.clone(), name, now),
                None => NeuerBenutzer::registrierung(email.clone(), now),
            };

            let mut benutzer = match uow.benutzer().create(neuer_benutzer).await {
                Ok(b) => b,
                Err(err) if matches!(err.current_context(), RepositoryError::Conflict) => {
                    return Err(Report::new(RegistrierenFehler::EmailAlreadyTaken));
                }
                Err(err) => {
                    return Err(err)
                        .map_err(IntoReport::into_report)
                        .change_context(RegistrierenFehler::Persistence);
                }
            };

            let konto = uow
                .konten()
                .create(NeuesKonto::neu(benutzer.id(), hashed_passwort, now))
                .await
                .map_err(IntoReport::into_report)
                .change_context(RegistrierenFehler::Persistence)?;

            benutzer.attach_konto(konto.id());
            uow.benutzer()
                .update(&mut benutzer)
                .await
                .map_err(IntoReport::into_report)
                .change_context(RegistrierenFehler::Persistence)?;

            uow.bestätigungen()
                .delete_by_email(&email)
                .await
                .map_err(IntoReport::into_report)
                .change_context(RegistrierenFehler::Persistence)?;

            let bestätigung =
                NeueBestätigung::neu(email.clone(), (&confirmation_token).into(), now);
            uow.bestätigungen()
                .create(bestätigung)
                .await
                .map_err(IntoReport::into_report)
                .change_context(RegistrierenFehler::Persistence)?;

            let session = uow
                .sessions()
                .create(new_session(&ctx, benutzer.id(), &refresh_token, now))
                .await
                .map_err(IntoReport::into_report)
                .change_context(RegistrierenFehler::Persistence)?;

            Ok::<_, Report<RegistrierenFehler>>(SessionAusgestellt {
                benutzer: benutzer.cloned_data(),
                email_verified: false,
                session_id: session.id(),
                refresh_token,
                claims: claims_for_session(&ctx, benutzer.id(), session.id(), now),
            })
        }
        .await;

        let ausgestellt = uow.finish(result, RegistrierenFehler::Persistence).await?;

        if let Err(err) = ctx
            .mail_sender()
            .send(Mail::email_bestätigung(
                email,
                confirmation_token.base64url().as_str(),
            ))
            .await
        {
            warn!(error = %err, "confirmation email could not be delivered after signup");
        }

        info!(
            benutzer_id = ?ausgestellt.benutzer.id(),
            "single-step registration completed"
        );
        Ok(ausgestellt)
    }
}

/// Every way `EmailBestätigen` may refuse.
#[derive(Debug, thiserror::Error)]
pub enum EmailBestätigenFehler {
    #[error("der Bestätigungslink ist ungültig oder abgelaufen")]
    InvalidLink,
    #[error("zu viele Versuche; bitte später erneut versuchen")]
    Throttled,
    #[error("die Bestätigung konnte nicht gespeichert werden")]
    Persistence,
}

/// Confirm the Benutzer's e-mail address with the single-use confirmation token.
#[derive(Debug)]
pub struct EmailBestätigen {
    pub token: SecretToken,
    pub throttle_key: ThrottleKey,
}

#[async_trait]
impl UseCase<()> for EmailBestätigen {
    type Error = Report<EmailBestätigenFehler>;

    #[instrument(skip_all, fields(throttle_key = %self.throttle_key), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<(), Self::Error> {
        let now = ctx.clock().now();

        ctx.throttle()
            .check_and_increment(&self.throttle_key, ThrottleAction::EmailBestätigung, now)
            .await
            .change_context(EmailBestätigenFehler::Throttled)?;

        let uow = ctx
            .enter()
            .await
            .change_context(EmailBestätigenFehler::Persistence)?;

        let result = async {
            let bestätigung = match uow
                .bestätigungen()
                .find_by_hash(&(&self.token).into())
                .await
            {
                Ok(b) => b,
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                    return Err(Report::new(EmailBestätigenFehler::InvalidLink));
                }
                Err(err) => {
                    return Err(err).change_context(EmailBestätigenFehler::Persistence);
                }
            };

            if !bestätigung.ist_gültig(now) {
                return Err(Report::new(EmailBestätigenFehler::InvalidLink));
            }

            let email = bestätigung.email().clone();
            // Delete-on-spent prevents unbounded token growth; concurrent double-clicks map
            // NotFound/VersionMismatch to InvalidLink (400) rather than 500.
            match uow.bestätigungen().delete(bestätigung).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::NotFound | RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(EmailBestätigenFehler::InvalidLink));
                }
                Err(err) => {
                    return Err(err)
                        .map_err(IntoReport::into_report)
                        .change_context(EmailBestätigenFehler::Persistence);
                }
            }

            let mut benutzer = match uow.benutzer().find_by_email(&email).await {
                Ok(b) => b,
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                    return Err(Report::new(EmailBestätigenFehler::InvalidLink));
                }
                Err(err) => {
                    return Err(err).change_context(EmailBestätigenFehler::Persistence);
                }
            };

            let mut konto = if let Some(konto_id) = benutzer.konto_id() {
                match uow.konten().find_by_id(konto_id).await {
                    Ok(k) => k,
                    Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                        return Err(Report::new(EmailBestätigenFehler::InvalidLink));
                    }
                    Err(err) => return Err(err).change_context(EmailBestätigenFehler::Persistence),
                }
            } else {
                let Some(k) = uow
                    .konten()
                    .find_by_benutzer(benutzer.id())
                    .await
                    .map_err(IntoReport::into_report)
                    .change_context(EmailBestätigenFehler::Persistence)?
                    .into_iter()
                    .next()
                else {
                    return Err(Report::new(EmailBestätigenFehler::InvalidLink));
                };
                benutzer.attach_konto(k.id());
                uow.benutzer()
                    .update(&mut benutzer)
                    .await
                    .map_err(IntoReport::into_report)
                    .change_context(EmailBestätigenFehler::Persistence)?;
                k
            };

            konto.verify(now);
            uow.konten()
                .update(&mut konto)
                .await
                .map_err(IntoReport::into_report)
                .change_context(EmailBestätigenFehler::Persistence)?;

            uow.bestätigungen()
                .delete_by_email(&email)
                .await
                .map_err(IntoReport::into_report)
                .change_context(EmailBestätigenFehler::Persistence)?;

            Ok::<_, Report<EmailBestätigenFehler>>(benutzer.id())
        }
        .await;

        let benutzer_id = uow
            .finish(result, EmailBestätigenFehler::Persistence)
            .await?;
        info!(?benutzer_id, "email address verified on konto");
        Ok(())
    }
}

/// Every way `EmailBestätigungErneutSenden` may refuse.
#[derive(Debug, thiserror::Error)]
pub enum EmailBestätigungSendenFehler {
    #[error("für diese Aktion ist eine Anmeldung erforderlich")]
    Unauthorized,
    #[error("deine E-Mail-Adresse ist bereits bestätigt")]
    AlreadyVerified,
    #[error("zu viele Versuche; bitte später erneut versuchen")]
    Throttled,
    #[error("die Bestätigungs-Mail konnte gerade nicht gesendet werden")]
    MailDeliveryFailed,
    #[error("das Bestätigungs-Token konnte nicht erzeugt werden")]
    TokenGenerationFailed,
    #[error("die Bestätigung konnte nicht gespeichert werden")]
    Persistence,
}

/// Issue a fresh confirmation token and email for the currently signed-in unverified Benutzer.
///
/// Throttled per authenticated `BenutzerId`. Existing confirmation links remain valid if SMTP
/// delivery fails, and the new row is removed on delivery failure.
#[derive(Debug, Clone, Copy, Default)]
pub struct EmailBestätigungErneutSenden;

#[async_trait]
impl UseCase<()> for EmailBestätigungErneutSenden {
    type Error = Report<EmailBestätigungSendenFehler>;

    #[instrument(skip_all, err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<(), Self::Error> {
        let user_id = ctx
            .auth()
            .require_benutzer_id()
            .change_context(EmailBestätigungSendenFehler::Unauthorized)?;
        let now = ctx.clock().now();

        let check_uow = ctx
            .enter()
            .await
            .change_context(EmailBestätigungSendenFehler::Persistence)?;
        let check_result = async {
            let benutzer = match check_uow.benutzer().find_by_id(user_id).await {
                Ok(b) => b,
                Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {
                    return Err(Report::new(EmailBestätigungSendenFehler::Unauthorized));
                }
                Err(err) => {
                    return Err(err).change_context(EmailBestätigungSendenFehler::Persistence);
                }
            };
            let verified = is_user_verified(&check_uow, &benutzer)
                .await
                .change_context(EmailBestätigungSendenFehler::Persistence)?;
            if verified {
                return Err(Report::new(EmailBestätigungSendenFehler::AlreadyVerified));
            }
            Ok::<_, Report<EmailBestätigungSendenFehler>>(benutzer.email_address().clone())
        }
        .await;
        let email = check_uow
            .finish(check_result, EmailBestätigungSendenFehler::Persistence)
            .await?;

        ctx.throttle()
            .check_and_increment(
                &ThrottleKey::user(user_id),
                ThrottleAction::EmailBestätigungErneut,
                now,
            )
            .await
            .change_context(EmailBestätigungSendenFehler::Throttled)?;

        let token = SecretToken::random()
            .change_context(EmailBestätigungSendenFehler::TokenGenerationFailed)?;

        let insert_uow = ctx
            .enter()
            .await
            .change_context(EmailBestätigungSendenFehler::Persistence)?;
        let created = insert_uow
            .bestätigungen()
            .create(NeueBestätigung::neu(email.clone(), (&token).into(), now))
            .await
            .map_err(IntoReport::into_report)
            .change_context(EmailBestätigungSendenFehler::Persistence);
        let created = insert_uow
            .finish(created, EmailBestätigungSendenFehler::Persistence)
            .await?;

        if let Err(err) = ctx
            .mail_sender()
            .send(Mail::email_bestätigung(
                email.clone(),
                token.base64url().as_str(),
            ))
            .await
        {
            warn!(?user_id, error = %err, "confirmation email resend delivery failed");
            // Best-effort rollback of only the newly created token so prior links keep working.
            if let Ok(cleanup_uow) = ctx.enter().await {
                let res = cleanup_uow.bestätigungen().delete(created).await;
                let _ = cleanup_uow.finish(res, RepositoryError::Unknown).await;
            }
            return Err(Report::new(
                EmailBestätigungSendenFehler::MailDeliveryFailed,
            ));
        }

        cleanup_other_confirmations(&ctx, &email, created.id(), created.expires_at()).await;
        info!(?user_id, "confirmation email resent");
        Ok(())
    }
}

async fn cleanup_other_confirmations(
    ctx: &ExecutionContext<'_>,
    email: &EmailAdresse,
    keep_id: crate::domain::konto::BestätigungId,
    keep_expires_at: chrono::DateTime<chrono::Utc>,
) {
    let uow = match ctx.enter().await {
        Ok(uow) => uow,
        Err(err) => {
            warn!(error = ?err, "failed to open cleanup transaction for confirmation tokens");
            return;
        }
    };
    let res = async {
        let open = uow.bestätigungen().find_by_email(email).await?;
        for row in open {
            // Leave strictly newer tokens from concurrent resends untouched.
            if row.id() != keep_id && row.expires_at() <= keep_expires_at {
                if let Err(err) = uow.bestätigungen().delete(row).await {
                    warn!(error = ?err, "failed to delete superseded confirmation token");
                }
            }
        }
        Ok::<_, Report<RepositoryError>>(())
    }
    .await;
    if let Err(err) = uow.finish(res, RepositoryError::Unknown).await {
        warn!(error = ?err, "failed to commit confirmation token cleanup");
    }
}
