//! Fakes integration tests for resend SMTP failure rollback and unverified game quota locking.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use chrono::DateTime;
use error_stack::Report;
use friendarazzi_core::{
    App, ResultReport,
    application::{AuthContext, IdentityProviderConfiguration},
    domain::{
        EmailAdresse,
        konto::{KlartextPasswort, SecretToken},
    },
    ports::{Mail, MailError, MailSender, RepositoryError, ThrottleKey},
    service::{
        EmailBestätigen, EmailBestätigungErneutSenden, EmailBestätigungSendenFehler, Registrieren,
    },
    uow::UnitOfWorkProvider,
};
use friendarazzi_fakes::{FakeDatastore, FakeUnitOfWorkProvider, FixedClock};

struct ToggleFailMailSender {
    fail: AtomicBool,
    sent: Mutex<Vec<Mail>>,
}

impl ToggleFailMailSender {
    fn new() -> Self {
        Self {
            fail: AtomicBool::new(false),
            sent: Mutex::new(Vec::new()),
        }
    }

    fn set_fail(&self, value: bool) {
        self.fail.store(value, Ordering::SeqCst);
    }

    fn last_token(&self) -> SecretToken {
        let body = self
            .sent
            .lock()
            .unwrap()
            .last()
            .expect("mail sent")
            .text("https://friendarazzi.app");
        let after = body.split_once("token=").expect("token param").1;
        let raw = after
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .next()
            .expect("token value");
        SecretToken::try_from(raw).expect("valid token")
    }
}

#[async_trait]
impl MailSender for ToggleFailMailSender {
    async fn send(&self, mail: Mail) -> ResultReport<(), MailError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(Report::new(MailError::Zustellung));
        }
        self.sent.lock().unwrap().push(mail);
        Ok(())
    }

    async fn prüfe_verbindung(&self) -> ResultReport<(), MailError> {
        Ok(())
    }
}

#[test_log::test(pollster::test)]
async fn resend_smtp_failure_returns_mail_delivery_failed_and_preserves_prior_link() {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let datastore = Arc::new(FakeDatastore::new());
    let mail = Arc::new(ToggleFailMailSender::new());
    let app = App::builder()
        .uow_provider(Box::new(FakeUnitOfWorkProvider::new(Arc::clone(
            &datastore,
        ))))
        .clock(Arc::new(FixedClock::new(now)))
        .mail_sender(Arc::clone(&mail) as Arc<dyn MailSender>)
        .konto(IdentityProviderConfiguration::neu(
            "friendarazzi.app",
            "friendarazzi-api",
        ))
        .build();

    let ip = "192.0.2.10".parse().unwrap();
    let session = app
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: EmailAdresse::normalisiert("smtp@example.at").unwrap(),
                passwort: KlartextPasswort::neu("korrekt-pferd-batterie").unwrap(),
                display_name: None,
                throttle_key: ThrottleKey::ip(ip),
            },
        )
        .await
        .unwrap();
    let initial_token = mail.last_token();
    let auth = AuthContext::Authenticated {
        benutzer_id: session.benutzer.id(),
        session_id: session.session_id,
    };

    mail.set_fail(true);
    let err = app
        .execute(auth, EmailBestätigungErneutSenden)
        .await
        .unwrap_err();
    assert!(matches!(
        err.current_context(),
        EmailBestätigungSendenFehler::MailDeliveryFailed
    ));

    // Initial signup link still works because resend rolled back only its own new token.
    app.execute(
        AuthContext::Anonymous,
        EmailBestätigen {
            token: initial_token,
            throttle_key: ThrottleKey::ip(ip),
        },
    )
    .await
    .unwrap();
}

#[test_log::test(pollster::test)]
async fn overlapping_unverified_game_transactions_conflict_on_benutzer_version() {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let datastore = Arc::new(FakeDatastore::new());
    let provider = FakeUnitOfWorkProvider::new(Arc::clone(&datastore));

    let setup = provider.begin().await.unwrap();
    let user = setup
        .benutzer()
        .create(friendarazzi_core::domain::NeuerBenutzer::registrierung(
            EmailAdresse::normalisiert("quota@example.at").unwrap(),
            now,
        ))
        .await
        .unwrap();
    setup.commit().await.unwrap();

    // Two overlapping transactions both bump Versioned<Benutzer> like ensure_unverified_game_quota.
    let tx1 = provider.begin().await.unwrap();
    let tx2 = provider.begin().await.unwrap();

    let mut u1 = tx1.benutzer().find_by_id(user.id()).await.unwrap();
    let mut u2 = tx2.benutzer().find_by_id(user.id()).await.unwrap();

    tx1.benutzer().update(&mut u1).await.unwrap();
    tx1.commit().await.unwrap();

    tx2.benutzer().update(&mut u2).await.unwrap();
    let err = tx2.commit().await.unwrap_err();
    assert!(
        matches!(
            err.current_context(),
            RepositoryError::VersionMismatch { .. }
        ),
        "expected VersionMismatch, got {err:?}"
    );
}
