//! Use cases, grouped by journey.

mod benachrichtigung;
mod capture;
mod game;
mod login;
mod oidc;
mod password;
mod profile;
mod registration;
mod session;
mod user;

pub use benachrichtigung::*;
pub use capture::*;
pub use game::*;
pub use login::*;
pub use oidc::*;
pub use password::*;
pub use profile::*;
pub use registration::*;
pub use session::*;
pub use user::*;

use chrono::{DateTime, Utc};

use crate::{
    ResultReport,
    application::{ExecutionContext, uow::UnitOfWork},
    domain::{
        Benutzer, BenutzerId,
        konto::{AccessTokenClaims, NeueSession, RefreshToken, SessionId, TokenId},
    },
    ports::RepositoryError,
};

#[derive(Debug, Clone)]
pub struct SessionAusgestellt {
    pub benutzer: Benutzer,
    pub email_verified: bool,
    pub session_id: SessionId,
    pub refresh_token: RefreshToken,
    pub claims: AccessTokenClaims,
}

/// Derive whether a Benutzer has at least one verified authentication method.
///
/// Verified when a linked Google/Apple FK is set, when the linked Konto is verified, or
/// when any generic external OIDC identity is linked (OIDC counts as verified).
pub async fn is_user_verified(
    uow: &UnitOfWork<'_>,
    user: &Benutzer,
) -> ResultReport<bool, RepositoryError> {
    if user.google_oidc_id().is_some() || user.apple_oidc_id().is_some() {
        return Ok(true);
    }
    if let Some(konto_id) = user.konto_id() {
        match uow.konten().find_by_id(konto_id).await {
            Ok(konto) if konto.is_verified() => return Ok(true),
            Ok(_) => {}
            Err(err) if matches!(err.current_context(), RepositoryError::NotFound) => {}
            Err(err) => return Err(err),
        }
    }
    let identities = uow
        .external_identities()
        .find_by_benutzer(user.id())
        .await?;
    Ok(!identities.is_empty())
}

pub(crate) fn new_session(
    ctx: &ExecutionContext<'_>,
    benutzer_id: BenutzerId,
    refresh_token: &RefreshToken,
    jetzt: DateTime<Utc>,
) -> NeueSession {
    NeueSession::neu(
        benutzer_id,
        refresh_token.hash(),
        ctx.signing().public_key_hex(),
        jetzt,
    )
}

pub(crate) fn claims_for_session(
    ctx: &ExecutionContext<'_>,
    benutzer_id: BenutzerId,
    session_id: SessionId,
    jetzt: DateTime<Utc>,
) -> AccessTokenClaims {
    let konfiguration = ctx.identity_provider_conf();
    AccessTokenClaims::neu(
        benutzer_id,
        session_id,
        &konfiguration.issuer,
        &konfiguration.audience,
        jetzt,
        TokenId(uuid::Uuid::new_v4()),
    )
}
