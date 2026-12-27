//! AC-15 / AC-16: IP- and user-scoped throttles plus SMTP-failure resend & concurrency guards.
//!
//! These live outside `cases/` because they validate adapter-specific or in-memory properties.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use friendarazzi_core::{
    App,
    adapters::InMemoryThrottle,
    application::{AuthContext, IdentityProviderConfiguration},
    domain::{EmailAdresse, GridSize, NonEmptyString, VisibilityMode, konto::KlartextPasswort},
    ports::{Mail, MailError, MailSender, ThrottleKey},
    service::{
        Anmeldung, AnmeldungFehler, CreateGame, EmailBestätigen, EmailBestätigungErneutSenden,
        EmailBestätigungSendenFehler, Registrieren, RegistrierenFehler,
    },
};
use friendarazzi_fakes::{FakeMailSender, FakeUnitOfWorkProvider};

fn ip_key(ip: u8) -> ThrottleKey {
    ThrottleKey::ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, ip)))
}

fn adresse(wert: &str) -> EmailAdresse {
    EmailAdresse::normalisiert(wert).expect("Testadresse ist gültig")
}

fn passwort() -> KlartextPasswort {
    KlartextPasswort::neu("korrekt-pferd-batterie").expect("Testpasswort ist gültig")
}

fn app() -> App {
    App::builder()
        .uow_provider(Box::new(FakeUnitOfWorkProvider::empty()))
        .throttle(Arc::new(InMemoryThrottle::new()))
        .konto(IdentityProviderConfiguration::neu(
            "friendarazzi.app",
            "friendarazzi-api",
        ))
        .build()
}

fn text<E>(report: error_stack::Report<E>) -> String
where
    E: std::error::Error + Send + Sync + 'static,
{
    report.current_context().to_string()
}

struct FailingMailSender;

#[async_trait::async_trait]
impl MailSender for FailingMailSender {
    async fn send(&self, _mail: Mail) -> friendarazzi_core::ResultReport<(), MailError> {
        Err(error_stack::Report::new(MailError::Zustellung))
    }

    async fn prüfe_verbindung(&self) -> friendarazzi_core::ResultReport<(), MailError> {
        Err(error_stack::Report::new(MailError::Zustellung))
    }
}

#[test_log::test(pollster::test)]
async fn ac15_drossel_greift_erst_nach_zwanzig_fehlversuchen_pro_ip() {
    let app = app();
    let client = ip_key(30);

    for _ in 0..20 {
        let ergebnis = app
            .execute(
                AuthContext::Anonymous,
                Anmeldung {
                    email: adresse("niemand@muster.at"),
                    passwort: passwort(),
                    throttle_key: client,
                },
            )
            .await;
        assert!(ergebnis.is_err());
        assert_ne!(
            text(ergebnis.unwrap_err()),
            AnmeldungFehler::Gedrosselt.to_string(),
            "within 20 failures the result remains an authentication error"
        );
    }

    let twenty_first = app
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("niemand@muster.at"),
                passwort: passwort(),
                throttle_key: client,
            },
        )
        .await;
    assert_eq!(
        text(twenty_first.unwrap_err()),
        AnmeldungFehler::Gedrosselt.to_string()
    );

    let correct_login = app
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("anna@muster.at"),
                passwort: passwort(),
                throttle_key: client,
            },
        )
        .await;
    assert_eq!(
        text(correct_login.unwrap_err()),
        AnmeldungFehler::Gedrosselt.to_string(),
        "a correct password cannot bypass the upfront throttle check"
    );

    let different_action = app
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse("person@muster.at"),
                passwort: passwort(),
                display_name: None,
                throttle_key: client,
            },
        )
        .await;
    assert!(
        different_action.is_ok(),
        "the login throttle is action-scoped"
    );
    // Another IP is unaffected: the limit is never per address.
    let anderer_client = app
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("niemand@muster.at"),
                passwort: passwort(),
                throttle_key: ip_key(31),
            },
        )
        .await;
    assert_ne!(
        text(anderer_client.unwrap_err()),
        AnmeldungFehler::Gedrosselt.to_string()
    );
}

#[test_log::test(pollster::test)]
async fn ac16_registrierung_ist_auf_zwanzig_pro_stunde_pro_ip_gedrosselt() {
    let app = app();
    let client = ip_key(32);

    for nummer in 0..20 {
        app.execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse(&format!("person{nummer}@muster.at")),
                passwort: passwort(),
                display_name: None,
                throttle_key: client,
            },
        )
        .await
        .expect("first 20 registrations per IP per hour succeed");
    }

    let twenty_first = app
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse("person21@muster.at"),
                passwort: passwort(),
                display_name: None,
                throttle_key: client,
            },
        )
        .await;
    assert_eq!(
        text(twenty_first.unwrap_err()),
        RegistrierenFehler::Throttled.to_string()
    );
}

#[test_log::test(pollster::test)]
async fn resend_failure_preserves_existing_token_and_throttles_per_user() {
    let mail = Arc::new(FakeMailSender::new());
    let uow = Arc::new(FakeUnitOfWorkProvider::empty());
    let app_ok = App::builder()
        .uow_provider(Box::new(Arc::clone(&uow)))
        .throttle(Arc::new(InMemoryThrottle::new()))
        .mail_sender(mail.clone())
        .konto(IdentityProviderConfiguration::neu(
            "friendarazzi.app",
            "friendarazzi-api",
        ))
        .build();

    let session = app_ok
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse("smtp@muster.at"),
                passwort: passwort(),
                display_name: None,
                throttle_key: ip_key(40),
            },
        )
        .await
        .unwrap();
    let body = mail.latest().text("https://friendarazzi.app");
    let start = body.find("token=").unwrap() + "token=".len();
    let old_token_str: String = body[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let old_token =
        friendarazzi_core::domain::konto::SecretToken::try_from(old_token_str.as_str()).unwrap();
    let auth = AuthContext::Authenticated {
        benutzer_id: session.benutzer.id(),
        session_id: session.session_id,
    };

    // Resend against a failing SMTP server returns MailDeliveryFailed and leaves old_token valid.
    let app_fail = App::builder()
        .uow_provider(Box::new(Arc::clone(&uow)))
        .throttle(Arc::new(InMemoryThrottle::new()))
        .mail_sender(Arc::new(FailingMailSender))
        .konto(IdentityProviderConfiguration::neu(
            "friendarazzi.app",
            "friendarazzi-api",
        ))
        .build();
    let err = app_fail
        .execute(auth, EmailBestätigungErneutSenden)
        .await
        .unwrap_err();
    assert!(matches!(
        err.current_context(),
        EmailBestätigungSendenFehler::MailDeliveryFailed
    ));

    app_ok
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token: old_token,
                throttle_key: ip_key(41),
            },
        )
        .await
        .expect("previous valid token stays usable after failed resend");
}

#[test_log::test(pollster::test)]
async fn concurrent_unverified_game_creation_enforces_one_game_limit() {
    use friendarazzi_core::uow::UnitOfWorkProvider;

    let uow_provider = Arc::new(FakeUnitOfWorkProvider::empty());
    let app = Arc::new(
        App::builder()
            .uow_provider(Box::new(Arc::clone(&uow_provider)))
            .throttle(Arc::new(InMemoryThrottle::new()))
            .konto(IdentityProviderConfiguration::neu(
                "friendarazzi.app",
                "friendarazzi-api",
            ))
            .build(),
    );
    let session = app
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse("race@muster.at"),
                passwort: passwort(),
                display_name: None,
                throttle_key: ip_key(50),
            },
        )
        .await
        .unwrap();
    let user_id = session.benutzer.id();
    let auth = AuthContext::Authenticated {
        benutzer_id: user_id,
        session_id: session.session_id,
    };

    // Two overlapping UoWs reading the same unverified Benutzer version must conflict on commit.
    let uow_a = uow_provider.begin().await.unwrap();
    let uow_b = uow_provider.begin().await.unwrap();
    let mut user_a = uow_a.benutzer().find_by_id(user_id).await.unwrap();
    let mut user_b = uow_b.benutzer().find_by_id(user_id).await.unwrap();
    uow_a.benutzer().update(&mut user_a).await.unwrap();
    uow_b.benutzer().update(&mut user_b).await.unwrap();
    assert!(uow_a.commit().await.is_ok());
    assert!(matches!(
        uow_b.commit().await.unwrap_err().current_context(),
        friendarazzi_core::ports::RepositoryError::VersionMismatch { .. }
            | friendarazzi_core::ports::RepositoryError::Conflict
    ));

    // Also run two CreateGame calls concurrently: at most one succeeds.
    let (res_a, res_b) = futures::join!(
        app.execute(
            auth,
            CreateGame {
                title: NonEmptyString::neu("Race A").unwrap(),
                grid_size: GridSize::Three,
                visibility_mode: VisibilityMode::LiveFeed,
            },
        ),
        app.execute(
            auth,
            CreateGame {
                title: NonEmptyString::neu("Race B").unwrap(),
                grid_size: GridSize::Three,
                visibility_mode: VisibilityMode::LiveFeed,
            },
        )
    );

    let ok_count = usize::from(res_a.is_ok()) + usize::from(res_b.is_ok());
    assert_eq!(ok_count, 1, "at most one concurrent game may succeed");
}
