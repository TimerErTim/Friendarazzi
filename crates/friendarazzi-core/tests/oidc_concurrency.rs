//! Fakes-specific concurrency and rollback regression tests for OIDC flows.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use chrono::DateTime;
use error_stack::Report;
use friendarazzi_core::{
    App,
    application::{
        AuthContext, IdentityProviderConfiguration,
        uow::{UnitOfWorkImpl, UnitOfWorkProvider, Versioned},
    },
    domain::{
        Benutzer, BenutzerId, EmailAdresse, NeuerBenutzer,
        konto::{
            ExternalIdentity, ExternalIdentityId, NewExternalIdentity, OidcFlowMode,
            OidcProviderDescriptor, OidcProviderId, OidcProviderKind, VerifiedOidcIdentity,
        },
    },
    ports::{
        BenachrichtigungRepository, BenutzerRepository, BoardRepository, CaptureRepository,
        DeckRepository, EmailBestätigungRepository, ExternalIdentityRepository, GameRepository,
        KontoRepository, OidcAuthStateRepository, OidcExchangeCodeRepository, OidcProviderClient,
        PasswortWiederherstellungRepository, RepositoryError, RepositoryResult, SessionRepository,
    },
    service::{OidcCallbackErrorReason, OidcCallbackOutcome, OidcCompleteCallback, OidcStartAuth},
};
use friendarazzi_fakes::{
    FakeBenachrichtigungRepository, FakeBenutzerRepository, FakeBoardRepository,
    FakeCaptureRepository, FakeDatastore, FakeDeckRepository, FakeEmailBestätigungRepository,
    FakeExternalIdentityRepository, FakeGameRepository, FakeKontoRepository,
    FakeOidcAuthStateRepository, FakeOidcExchangeCodeRepository, FakeOidcProviderClient,
    FakePasswortWiederherstellungRepository, FakeSessionRepository, FakeUnitOfWorkProvider,
    FixedClock,
};

struct FaultyFlags {
    conflict_identity_create: AtomicBool,
    mismatch_benutzer_update: AtomicBool,
}

struct FaultyUowProvider {
    datastore: Arc<FakeDatastore>,
    flags: Arc<FaultyFlags>,
}

#[async_trait]
impl UnitOfWorkProvider for FaultyUowProvider {
    async fn begin(&self) -> RepositoryResult<Box<dyn UnitOfWorkImpl>> {
        let snapshotted = FakeDatastore::clone(&self.datastore);
        let tx = Arc::new(snapshotted.clone());
        Ok(Box::new(FaultyUow {
            backing: Arc::clone(&self.datastore),
            snapshotted,
            tx: Arc::clone(&tx),
            games: FakeGameRepository::new(Arc::clone(&tx)),
            boards: FakeBoardRepository::new(Arc::clone(&tx)),
            captures: FakeCaptureRepository::new(Arc::clone(&tx)),
            decks: FakeDeckRepository::new(Arc::clone(&tx)),
            benutzer: FaultyBenutzerRepo {
                inner: FakeBenutzerRepository::new(Arc::clone(&tx)),
                flags: Arc::clone(&self.flags),
            },
            konten: FakeKontoRepository::new(Arc::clone(&tx)),
            sessions: FakeSessionRepository::new(Arc::clone(&tx)),
            bestätigungen: FakeEmailBestätigungRepository::new(Arc::clone(&tx)),
            wiederherstellungen: FakePasswortWiederherstellungRepository::new(Arc::clone(&tx)),
            benachrichtigungen: FakeBenachrichtigungRepository::new(Arc::clone(&tx)),
            external_identities: FaultyExternalIdentityRepo {
                inner: FakeExternalIdentityRepository::new(Arc::clone(&tx)),
                flags: Arc::clone(&self.flags),
            },
            oidc_auth_states: FakeOidcAuthStateRepository::new(Arc::clone(&tx)),
            oidc_exchange_codes: FakeOidcExchangeCodeRepository::new(tx),
        }))
    }
}

struct FaultyUow {
    backing: Arc<FakeDatastore>,
    snapshotted: FakeDatastore,
    tx: Arc<FakeDatastore>,
    games: FakeGameRepository,
    boards: FakeBoardRepository,
    captures: FakeCaptureRepository,
    decks: FakeDeckRepository,
    benutzer: FaultyBenutzerRepo,
    konten: FakeKontoRepository,
    sessions: FakeSessionRepository,
    bestätigungen: FakeEmailBestätigungRepository,
    wiederherstellungen: FakePasswortWiederherstellungRepository,
    benachrichtigungen: FakeBenachrichtigungRepository,
    external_identities: FaultyExternalIdentityRepo,
    oidc_auth_states: FakeOidcAuthStateRepository,
    oidc_exchange_codes: FakeOidcExchangeCodeRepository,
}

#[async_trait]
impl UnitOfWorkImpl for FaultyUow {
    async fn commit(mut self: Box<Self>) -> RepositoryResult<()> {
        let merged = FakeDatastore::merge(&self.backing, &self.snapshotted, &self.tx)
            .map_err(Report::new)?;
        self.tx.replace_with(&merged);
        self.snapshotted = merged;
        Ok(())
    }

    async fn rollback(self: Box<Self>) -> RepositoryResult<()> {
        Ok(())
    }

    fn games(&self) -> &dyn GameRepository {
        &self.games
    }
    fn boards(&self) -> &dyn BoardRepository {
        &self.boards
    }
    fn captures(&self) -> &dyn CaptureRepository {
        &self.captures
    }
    fn decks(&self) -> &dyn DeckRepository {
        &self.decks
    }
    fn benutzer(&self) -> &dyn BenutzerRepository {
        &self.benutzer
    }
    fn konten(&self) -> &dyn KontoRepository {
        &self.konten
    }
    fn sessions(&self) -> &dyn SessionRepository {
        &self.sessions
    }
    fn bestätigungen(&self) -> &dyn EmailBestätigungRepository {
        &self.bestätigungen
    }
    fn wiederherstellungen(&self) -> &dyn PasswortWiederherstellungRepository {
        &self.wiederherstellungen
    }
    fn benachrichtigungen(&self) -> &dyn BenachrichtigungRepository {
        &self.benachrichtigungen
    }
    fn external_identities(&self) -> &dyn ExternalIdentityRepository {
        &self.external_identities
    }
    fn oidc_auth_states(&self) -> &dyn OidcAuthStateRepository {
        &self.oidc_auth_states
    }
    fn oidc_exchange_codes(&self) -> &dyn OidcExchangeCodeRepository {
        &self.oidc_exchange_codes
    }
}

struct FaultyBenutzerRepo {
    inner: FakeBenutzerRepository,
    flags: Arc<FaultyFlags>,
}

#[async_trait]
impl BenutzerRepository for FaultyBenutzerRepo {
    async fn create(&self, benutzer: NeuerBenutzer) -> RepositoryResult<Versioned<Benutzer>> {
        self.inner.create(benutzer).await
    }
    async fn find_by_id(&self, id: BenutzerId) -> RepositoryResult<Versioned<Benutzer>> {
        self.inner.find_by_id(id).await
    }
    async fn find_by_ids(&self, ids: &[BenutzerId]) -> RepositoryResult<Vec<Versioned<Benutzer>>> {
        self.inner.find_by_ids(ids).await
    }
    async fn find_by_email(&self, email: &EmailAdresse) -> RepositoryResult<Versioned<Benutzer>> {
        self.inner.find_by_email(email).await
    }
    async fn update(&self, benutzer: &mut Versioned<Benutzer>) -> RepositoryResult<()> {
        if self.flags.mismatch_benutzer_update.load(Ordering::SeqCst) {
            return Err(Report::new(RepositoryError::VersionMismatch {
                expected: benutzer.v(),
                actual: Some(benutzer.v() + 1),
            }));
        }
        self.inner.update(benutzer).await
    }
    async fn delete(&self, benutzer: Versioned<Benutzer>) -> RepositoryResult<()> {
        self.inner.delete(benutzer).await
    }
}

struct FaultyExternalIdentityRepo {
    inner: FakeExternalIdentityRepository,
    flags: Arc<FaultyFlags>,
}

#[async_trait]
impl ExternalIdentityRepository for FaultyExternalIdentityRepo {
    async fn create(
        &self,
        identity: NewExternalIdentity,
    ) -> RepositoryResult<Versioned<ExternalIdentity>> {
        if self.flags.conflict_identity_create.load(Ordering::SeqCst) {
            return Err(Report::new(RepositoryError::Conflict));
        }
        self.inner.create(identity).await
    }
    async fn find_by_id(
        &self,
        id: ExternalIdentityId,
    ) -> RepositoryResult<Versioned<ExternalIdentity>> {
        self.inner.find_by_id(id).await
    }
    async fn find_by_provider_subject(
        &self,
        provider_id: &OidcProviderId,
        subject: &str,
    ) -> RepositoryResult<Versioned<ExternalIdentity>> {
        self.inner
            .find_by_provider_subject(provider_id, subject)
            .await
    }
    async fn find_by_benutzer(
        &self,
        benutzer_id: BenutzerId,
    ) -> RepositoryResult<Vec<Versioned<ExternalIdentity>>> {
        self.inner.find_by_benutzer(benutzer_id).await
    }
    async fn delete(&self, identity: Versioned<ExternalIdentity>) -> RepositoryResult<()> {
        self.inner.delete(identity).await
    }
    async fn delete_by_benutzer(&self, benutzer_id: BenutzerId) -> RepositoryResult<()> {
        self.inner.delete_by_benutzer(benutzer_id).await
    }
}

fn query_param(url: &str, name: &str) -> String {
    url.split_once('?')
        .unwrap()
        .1
        .split('&')
        .find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == name).then(|| v.to_owned())
        })
        .unwrap()
}

fn setup_app(
    datastore: Arc<FakeDatastore>,
    flags: Arc<FaultyFlags>,
    oidc: Arc<FakeOidcProviderClient>,
    now: DateTime<chrono::Utc>,
) -> App {
    oidc.set_providers(vec![OidcProviderDescriptor {
        id: OidcProviderId::parse("google").unwrap(),
        kind: OidcProviderKind::Google,
        display_name: "Google".to_owned(),
    }]);
    App::builder()
        .uow_provider(Box::new(FaultyUowProvider { datastore, flags }))
        .clock(Arc::new(FixedClock::new(now)))
        .oidc_client(oidc as Arc<dyn OidcProviderClient>)
        .konto(IdentityProviderConfiguration::neu(
            "friendarazzi.app",
            "friendarazzi-api",
        ))
        .build()
}

#[test_log::test(pollster::test)]
async fn oidc_login_identity_conflict_rolls_back_new_benutzer() {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let datastore = Arc::new(FakeDatastore::new());
    let flags = Arc::new(FaultyFlags {
        conflict_identity_create: AtomicBool::new(true),
        mismatch_benutzer_update: AtomicBool::new(false),
    });
    let oidc = Arc::new(FakeOidcProviderClient::new(Vec::new()));
    let app = setup_app(
        Arc::clone(&datastore),
        Arc::clone(&flags),
        Arc::clone(&oidc),
        now,
    );
    let google = OidcProviderId::parse("google").unwrap();
    let client_ip = "192.0.2.20".parse().unwrap();

    let started = app
        .execute(
            AuthContext::Anonymous,
            OidcStartAuth {
                provider_id: google.clone(),
                mode: OidcFlowMode::Login,
                return_to: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    let state = query_param(&started.authorization_url, "state");
    oidc.stub_exchange(
        "code-conflict",
        Ok(VerifiedOidcIdentity {
            provider_id: google.clone(),
            subject: "sub-race".to_owned(),
            email: Some(EmailAdresse::normalisiert("orphan@example.at").unwrap()),
            email_verified: true,
            display_name: Some("Orphan".to_owned()),
        }),
    );

    let outcome = app
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google,
                code: Some("code-conflict".to_owned()),
                state: Some(state),
                binding_token: Some(started.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        outcome,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Login,
            reason: OidcCallbackErrorReason::ExchangeFailed,
        }
    );
    assert!(datastore.benutzer.lock().unwrap().is_empty());
    assert!(datastore.external_identities.lock().unwrap().is_empty());
}

#[test_log::test(pollster::test)]
async fn oidc_link_benutzer_version_mismatch_rolls_back_new_identity() {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let datastore = Arc::new(FakeDatastore::new());
    let flags = Arc::new(FaultyFlags {
        conflict_identity_create: AtomicBool::new(false),
        mismatch_benutzer_update: AtomicBool::new(true),
    });
    let oidc = Arc::new(FakeOidcProviderClient::new(Vec::new()));
    let app = setup_app(
        Arc::clone(&datastore),
        Arc::clone(&flags),
        Arc::clone(&oidc),
        now,
    );

    let setup_uow = FakeUnitOfWorkProvider::new(Arc::clone(&datastore))
        .begin()
        .await
        .unwrap();
    let user = setup_uow
        .benutzer()
        .create(NeuerBenutzer::registrierung(
            EmailAdresse::normalisiert("linker@example.at").unwrap(),
            now,
        ))
        .await
        .unwrap();
    setup_uow.commit().await.unwrap();

    let google = OidcProviderId::parse("google").unwrap();
    let client_ip = "192.0.2.21".parse().unwrap();
    let started = app
        .execute(
            AuthContext::Authenticated {
                benutzer_id: user.id(),
                session_id: friendarazzi_core::domain::konto::SessionId(uuid::Uuid::new_v4()),
            },
            OidcStartAuth {
                provider_id: google.clone(),
                mode: OidcFlowMode::Link {
                    benutzer_id: user.id(),
                },
                return_to: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    let state = query_param(&started.authorization_url, "state");
    oidc.stub_exchange(
        "code-link-race",
        Ok(VerifiedOidcIdentity {
            provider_id: google.clone(),
            subject: "sub-link-race".to_owned(),
            email: Some(EmailAdresse::normalisiert("linker@example.at").unwrap()),
            email_verified: true,
            display_name: None,
        }),
    );

    let outcome = app
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google,
                code: Some("code-link-race".to_owned()),
                state: Some(state),
                binding_token: Some(started.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        outcome,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Link {
                benutzer_id: user.id(),
            },
            reason: OidcCallbackErrorReason::ExchangeFailed,
        }
    );
    assert!(datastore.external_identities.lock().unwrap().is_empty());
}

#[test_log::test(pollster::test)]
async fn overlapping_unlink_transactions_conflict_on_benutzer_version() {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let datastore = Arc::new(FakeDatastore::new());
    let uow_provider = FakeUnitOfWorkProvider::new(Arc::clone(&datastore));

    let setup = uow_provider.begin().await.unwrap();
    let mut user = setup
        .benutzer()
        .create(NeuerBenutzer::registrierung(
            EmailAdresse::normalisiert("race@example.at").unwrap(),
            now,
        ))
        .await
        .unwrap();
    let g = setup
        .external_identities()
        .create(
            NewExternalIdentity::new(
                user.id(),
                OidcProviderId::parse("google").unwrap(),
                "sub-g",
                None,
                now,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let a = setup
        .external_identities()
        .create(
            NewExternalIdentity::new(
                user.id(),
                OidcProviderId::parse("apple").unwrap(),
                "sub-a",
                None,
                now,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    user.attach_external_identity(g.provider_id(), g.id());
    user.attach_external_identity(a.provider_id(), a.id());
    setup.benutzer().update(&mut user).await.unwrap();
    setup.commit().await.unwrap();

    // Two overlapping transactions both observe two linked methods and race to unlink one.
    let tx1 = uow_provider.begin().await.unwrap();
    let tx2 = uow_provider.begin().await.unwrap();

    let mut u1 = tx1.benutzer().find_by_id(user.id()).await.unwrap();
    let id1 = tx1.external_identities().find_by_id(g.id()).await.unwrap();
    let mut u2 = tx2.benutzer().find_by_id(user.id()).await.unwrap();
    let id2 = tx2.external_identities().find_by_id(a.id()).await.unwrap();

    u1.detach_external_identity(id1.id());
    tx1.benutzer().update(&mut u1).await.unwrap();
    tx1.external_identities().delete(id1).await.unwrap();
    tx1.commit().await.unwrap();

    u2.detach_external_identity(id2.id());
    tx2.benutzer().update(&mut u2).await.unwrap();
    tx2.external_identities().delete(id2).await.unwrap();
    let conflict = tx2.commit().await.unwrap_err();
    assert!(
        matches!(
            conflict.current_context(),
            RepositoryError::VersionMismatch { .. }
        ),
        "expected VersionMismatch on second overlapping unlink, got {conflict:?}"
    );

    let check = uow_provider.begin().await.unwrap();
    let remaining = check
        .external_identities()
        .find_by_benutzer(user.id())
        .await
        .unwrap();
    check.rollback().await.unwrap();
    assert_eq!(remaining.len(), 1);
}
