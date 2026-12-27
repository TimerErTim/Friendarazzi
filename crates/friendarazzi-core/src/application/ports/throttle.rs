use std::net::IpAddr;

use chrono::{DateTime, Duration, Utc};

use crate::{application::ResultReport, domain::BenutzerId};

/// What a caller is trying to do, so each action has its own budget.
///
/// Variants keep the German use-case nouns they name (`Anmeldung`, `Registrierung`,
/// …): those are domain language. The type itself is application code and is English.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThrottleAction {
    /// Failed logins: 20 per 15 minutes (SPEC-konto rule 5, AC-15).
    Anmeldung,
    /// Single-step registration: 20 per hour per IP (allows party Wi-Fi groups).
    Registrierung,
    /// Confirmation link verification: 20 per hour per IP.
    EmailBestätigung,
    /// Confirmation email resend: 3 per hour per user.
    EmailBestätigungErneut,
    /// Password recovery request: 5 per hour (rule 5, AC-16).
    Wiederherstellung,
    /// Session renewal: 5 per hour (rule 5, AC-16).
    Erneuerung,
    /// Public invite preview lookup: 60 per 15 minutes per IP.
    InvitePreview,
    /// OIDC authorization initiation: 20 per 15 minutes.
    OidcStart,
    /// OIDC provider callback handling: 30 per 15 minutes per IP.
    OidcCallback,
    /// OIDC one-time code exchange: 20 per 15 minutes per IP.
    OidcExchange,
}

impl ThrottleAction {
    /// Attempts allowed inside one window.
    pub fn threshold(self) -> u32 {
        match self {
            Self::InvitePreview => 60,
            Self::OidcCallback => 30,
            Self::Anmeldung
            | Self::Registrierung
            | Self::EmailBestätigung
            | Self::OidcStart
            | Self::OidcExchange => 20,
            Self::EmailBestätigungErneut => 3,
            Self::Wiederherstellung | Self::Erneuerung => 5,
        }
    }

    /// Length of the window the threshold applies to.
    pub fn window(self) -> Duration {
        match self {
            Self::Anmeldung
            | Self::InvitePreview
            | Self::OidcStart
            | Self::OidcCallback
            | Self::OidcExchange => Duration::minutes(15),
            Self::Registrierung
            | Self::EmailBestätigung
            | Self::EmailBestätigungErneut
            | Self::Wiederherstellung
            | Self::Erneuerung => Duration::hours(1),
        }
    }

    /// Stable key of one action's counter, for a log line and a store key.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anmeldung => "anmeldung",
            Self::Registrierung => "registrierung",
            Self::EmailBestätigung => "email-bestaetigung",
            Self::EmailBestätigungErneut => "email-bestaetigung-erneut",
            Self::Wiederherstellung => "wiederherstellung",
            Self::Erneuerung => "erneuerung",
            Self::InvitePreview => "invite-preview",
            Self::OidcStart => "oidc-start",
            Self::OidcCallback => "oidc-callback",
            Self::OidcExchange => "oidc-exchange",
        }
    }
}

/// Who is being throttled: either an IP address (unauthenticated routes) or a user ID
/// (authenticated routes). Never an email address, and never spoofable client headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThrottleKey {
    Ip(IpAddr),
    User(BenutzerId),
}

impl ThrottleKey {
    pub fn ip(ip: IpAddr) -> Self {
        Self::Ip(ip)
    }

    pub fn user(user_id: BenutzerId) -> Self {
        Self::User(user_id)
    }
}

impl std::fmt::Display for ThrottleKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ip(ip) => write!(f, "ip:{ip}"),
            Self::User(id) => write!(f, "user:{}", id.0),
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ThrottleError {
    #[error("zu viele Versuche; bitte später erneut versuchen")]
    TooManyAttempts,
    #[error("die Drossel ist nicht erreichbar")]
    Unavailable,
}

/// Client-scoped rate limiting. An infrastructure port, not domain behaviour: the
/// thresholds above are the product rule, the store is an adapter choice.
#[async_trait::async_trait]
pub trait Throttle: Send + Sync {
    /// Check whether this caller has exhausted an action's budget.
    async fn check(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
        now: DateTime<Utc>,
    ) -> ResultReport<(), ThrottleError>;

    /// Count an invalid attempt toward the action's budget.
    async fn increment(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
        now: DateTime<Utc>,
    ) -> ResultReport<(), ThrottleError>;

    /// Count an attempt and refuse it once the budget is exhausted.
    async fn check_and_increment(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
        now: DateTime<Utc>,
    ) -> ResultReport<(), ThrottleError>;

    /// Forget one action's counter for this caller after a successful login (rule 5).
    async fn reset(
        &self,
        key: &ThrottleKey,
        action: ThrottleAction,
    ) -> ResultReport<(), ThrottleError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_log::test]
    fn schwellen_entsprechen_der_spezifikation() {
        assert_eq!(ThrottleAction::Anmeldung.threshold(), 20);
        assert_eq!(ThrottleAction::Anmeldung.window(), Duration::minutes(15));
        assert_eq!(ThrottleAction::InvitePreview.threshold(), 60);
        assert_eq!(
            ThrottleAction::InvitePreview.window(),
            Duration::minutes(15)
        );
        assert_eq!(ThrottleAction::OidcStart.threshold(), 20);
        assert_eq!(ThrottleAction::OidcStart.window(), Duration::minutes(15));
        assert_eq!(ThrottleAction::OidcCallback.threshold(), 30);
        assert_eq!(ThrottleAction::OidcCallback.window(), Duration::minutes(15));
        assert_eq!(ThrottleAction::OidcExchange.threshold(), 20);
        assert_eq!(ThrottleAction::OidcExchange.window(), Duration::minutes(15));
        assert_eq!(ThrottleAction::Registrierung.threshold(), 20);
        assert_eq!(ThrottleAction::Registrierung.window(), Duration::hours(1));
        assert_eq!(ThrottleAction::EmailBestätigung.threshold(), 20);
        assert_eq!(ThrottleAction::EmailBestätigungErneut.threshold(), 3);
        for aktion in [
            ThrottleAction::Wiederherstellung,
            ThrottleAction::Erneuerung,
        ] {
            assert_eq!(aktion.threshold(), 5);
            assert_eq!(aktion.window(), Duration::hours(1));
        }
    }
}
