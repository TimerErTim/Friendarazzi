mod config;
mod seed;
mod tracing_setup;

use std::{collections::HashSet, sync::Arc};

use error_stack::{Report, ResultExt};
use friendarazzi_api::{errors::InternalServerError, openapi_service};
use friendarazzi_core::{
    App,
    adapters::{InMemorySigning, InMemoryThrottle, NullMailSender, NullOidcProviderClient},
    application::IdentityProviderConfiguration,
    domain::{EmailAdresse, konto::OidcProviderId},
    ports::{MailSender, OidcProviderClient},
};
use friendarazzi_filesystemstore::FileSystemObjectStore;
use friendarazzi_oidc::{
    AppleOidcConfig, GenericOidcConfig, GoogleOidcConfig, HttpOidcProviderClient,
    OidcProvidersConfig,
};
use friendarazzi_scheduler::{FriendarazziScheduler, FriendarazziSchedulerConfig};
use friendarazzi_smtp::{SmtpKonfiguration, SmtpMailSender, Verschlüsselung};
use friendarazzi_sqlite::{
    SQLiteInstance,
    event_queue::{self, SqliteEventQueue},
    job_store::SQLiteStateStore,
};
use poem::http::StatusCode;
use poem::middleware::{CatchPanic, Compression, Cors, Middleware, RequestId, ReuseId, Tracing};
use poem::{EndpointExt, IntoResponse, Route, Server, listener::TcpListener};
use poem_openapi::payload::PlainText;
use thiserror::Error;
use tracing_setup::init_tracing;

#[derive(Debug, Error)]
#[error("Backend server fatal error")]
pub struct BackendServerError;

/// Read the configured PEM, or generate a throwaway key.
///
/// A malformed configured file is fatal: a deployment that points at a key expects that
/// key. Without a path every restart invalidates the sessions it issued.
fn build_signing_key(
    config: &config::ServerConfig,
) -> Result<InMemorySigning, Report<BackendServerError>> {
    let Some(path) = &config.signing_key_path else {
        tracing::info!("no signing key configured; generated a throwaway key for this process");
        return Ok(InMemorySigning::random());
    };

    let pem = std::fs::read_to_string(path).map_err(|source| {
        Report::new(BackendServerError).attach(format!(
            "signing key `{}` cannot be read ({source})",
            path.display()
        ))
    })?;

    let keypair =
        friendarazzi_core::domain::konto::SigningKeypair::from_pkcs8_pem(&pem).map_err(|_| {
            Report::new(BackendServerError).attach(format!(
                "signing key `{}` is not a valid PKCS#8 Ed25519 key",
                path.display()
            ))
        })?;
    Ok(InMemorySigning::new(keypair))
}

fn catch_panic() -> CatchPanic<impl poem::middleware::PanicHandler> {
    CatchPanic::new().with_handler(|err| {
        tracing::error!("Panic: {:?}", dbg!(err));
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            PlainText(InternalServerError),
        )
            .into_response()
    })
}

/// Build the mail port. No relay is not an error: mail fails and is logged (NFR-5).
fn lade_mail_sender(
    config: &config::ServerConfig,
) -> Result<Arc<dyn MailSender>, Report<BackendServerError>> {
    let Some(host) = &config.smtp_host else {
        tracing::warn!(
            "kein SMTP-Relay konfiguriert; Transaktionsmails schlagen fehl und werden geloggt"
        );
        return Ok(Arc::new(NullMailSender));
    };

    let absender = EmailAdresse::normalisiert(&config.smtp_absender).map_err(|_| {
        Report::new(BackendServerError).attach(format!(
            "SMTP sender `{}` is not an address",
            config.smtp_absender
        ))
    })?;

    let smtp = SmtpKonfiguration {
        host: host.clone(),
        port: config.smtp_port,
        verschlüsselung: match config.smtp_verschlüsselung {
            config::SmtpVerschlüsselung::Klar => Verschlüsselung::Klar,
            config::SmtpVerschlüsselung::StartTls => Verschlüsselung::StartTls,
            config::SmtpVerschlüsselung::Implizit => Verschlüsselung::Implizit,
        },
        benutzername: config.smtp_benutzername.clone(),
        passwort: config.smtp_passwort.clone(),
        absender,
        absender_name: Some("Friendarazzi".to_owned()),
        frontend_basis_url: config.frontend_basis_url.clone(),
    };

    let sender = Arc::new(SmtpMailSender::neu(smtp).change_context(BackendServerError)?);
    prüfe_mail_verbindung(Arc::clone(&sender));
    Ok(sender)
}

/// Probe the relay without delaying startup: a bootstrapping relay must not stop the API
/// from serving (NFR-5), and the verdict belongs in the log where a failed send would
/// otherwise be the only evidence.
fn prüfe_mail_verbindung(sender: Arc<SmtpMailSender>) {
    tokio::spawn(async move {
        // A first boot has to write its configuration and restart before it listens.
        const VERSUCHE: u32 = 12;
        let mut letzter_fehler = String::new();
        for versuch in 1..=VERSUCHE {
            match sender.prüfe_verbindung().await {
                Ok(()) => {
                    tracing::info!("SMTP-Relay erreichbar; Mailversand ist verfügbar");
                    return;
                }
                Err(fehler) => letzter_fehler = format!("{fehler:?}"),
            }
            if versuch == VERSUCHE {
                break;
            }
            tracing::debug!(
                versuch,
                "SMTP-Relay noch nicht erreichbar: {letzter_fehler}"
            );
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        tracing::error!(
            "SMTP-Relay nicht erreichbar; Transaktionsmails schlagen fehl: {letzter_fehler}"
        );
    });
}

#[derive(Debug, PartialEq, Eq)]
struct PublicUrl {
    origin: String,
    api_url: String,
}

/// Normalize `public_url` (which may be a bare hostname like `api.friendarazzi.app`)
/// into an HTTP origin for CORS and an `/api`-mounted server URL for OpenAPI.
fn normalize_public_url(raw: &str) -> Option<PublicUrl> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };

    let api_url = if with_scheme.ends_with("/api") {
        with_scheme.clone()
    } else {
        format!("{with_scheme}/api")
    };

    let origin = with_scheme
        .parse::<poem::http::Uri>()
        .ok()
        .and_then(|uri| {
            let scheme = uri.scheme_str()?;
            let authority = uri.authority()?;
            Some(format!("{scheme}://{authority}"))
        })
        .unwrap_or(with_scheme);

    Some(PublicUrl { origin, api_url })
}

/// Origin allowlist: the configured frontend plus the documented dev-server ports.
fn allowed_origins(config: &config::ServerConfig) -> Vec<poem::http::HeaderValue> {
    let mut origins: HashSet<String> = vec![config.frontend_basis_url.clone()]
        .into_iter()
        .collect();

    origins.extend(
        [4173u16, 3001, 3002, 3003, 3004, 3005, 3006]
            .into_iter()
            .flat_map(|port| {
                [
                    format!("http://127.0.0.1:{port}"),
                    format!("http://localhost:{port}"),
                ]
            }),
    );

    origins.insert(format!(
        "http://{}:{}",
        config.bind_address, config.bind_port
    ));
    if let Some(public_url) = config.public_url.as_deref().and_then(normalize_public_url) {
        origins.insert(public_url.origin);
    }

    if let Ok(extra) = std::env::var("FRIENDARAZZI_CORS_ORIGIN") {
        origins.extend(
            extra
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_owned),
        );
    }

    origins
        .into_iter()
        .filter_map(|origin| origin.parse().ok())
        .collect()
}

/// CORS for the browser app; credentials are allowed because the refresh cookie is one.
fn cors(config: &config::ServerConfig) -> Cors {
    Cors::new()
        .allow_credentials(true)
        .allow_origins(allowed_origins(config))
        .allow_methods([
            poem::http::Method::GET,
            poem::http::Method::POST,
            poem::http::Method::PUT,
            poem::http::Method::PATCH,
            poem::http::Method::DELETE,
            poem::http::Method::OPTIONS,
        ])
        .allow_headers([
            poem::http::header::AUTHORIZATION,
            poem::http::header::CONTENT_TYPE,
        ])
}

/// Create the directory a configured database path lives in.
///
/// libsql creates the database file but not its parent, and the configured path is only
/// resolved here, so this is where a missing directory has to be made. In-memory URLs and
/// a bare file name have no parent to create.
fn ensure_database_directory(database_url: &str) -> Result<(), Report<BackendServerError>> {
    let Some(parent) = std::path::Path::new(database_url)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)
        .change_context(BackendServerError)
        .attach(format!(
            "while creating the database directory `{}`",
            parent.display()
        ))?;
    Ok(())
}

struct AppRuntime {
    app: App,
    event_queue: Arc<SqliteEventQueue>,
    scheduler_store: SQLiteStateStore,
}

fn lade_oidc_client(
    config: &config::ServerConfig,
    callback_base_url: &str,
) -> Result<Arc<dyn OidcProviderClient>, Report<BackendServerError>> {
    let google = match (
        config
            .oidc_google_client_id
            .as_deref()
            .filter(|s| !s.is_empty()),
        config
            .oidc_google_client_secret
            .as_deref()
            .filter(|s| !s.is_empty()),
    ) {
        (Some(id), Some(secret)) => Some(GoogleOidcConfig::new(id, secret)),
        (None, None) => None,
        _ => {
            return Err(Report::new(BackendServerError)
                .attach("Google OIDC requires both client ID and client secret"));
        }
    };

    let apple = match (
        config
            .oidc_apple_client_id
            .as_deref()
            .filter(|s| !s.is_empty()),
        config
            .oidc_apple_team_id
            .as_deref()
            .filter(|s| !s.is_empty()),
        config
            .oidc_apple_key_id
            .as_deref()
            .filter(|s| !s.is_empty()),
    ) {
        (Some(client_id), Some(team_id), Some(key_id)) => {
            let pem = if let Some(inline) = config
                .oidc_apple_private_key_pem
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                inline.to_owned()
            } else if let Some(path) = &config.oidc_apple_private_key_path {
                std::fs::read_to_string(path).map_err(|source| {
                    Report::new(BackendServerError).attach(format!(
                        "Apple OIDC key `{}` cannot be read ({source})",
                        path.display()
                    ))
                })?
            } else {
                return Err(Report::new(BackendServerError)
                    .attach("Apple OIDC requires private key PEM or path"));
            };
            Some(AppleOidcConfig::new(client_id, team_id, key_id, pem))
        }
        (None, None, None) => None,
        _ => {
            return Err(Report::new(BackendServerError)
                .attach("Apple OIDC requires client_id, team_id, key_id, and private key"));
        }
    };

    let mut generic = Vec::new();
    match (
        config.oidc_generic_id.as_deref().filter(|s| !s.is_empty()),
        config
            .oidc_generic_display_name
            .as_deref()
            .filter(|s| !s.is_empty()),
        config
            .oidc_generic_issuer
            .as_deref()
            .filter(|s| !s.is_empty()),
        config
            .oidc_generic_client_id
            .as_deref()
            .filter(|s| !s.is_empty()),
        config
            .oidc_generic_client_secret
            .as_deref()
            .filter(|s| !s.is_empty()),
    ) {
        (Some(id_raw), display_opt, Some(issuer), Some(client_id), Some(client_secret)) => {
            let id = OidcProviderId::parse(id_raw).map_err(|err| {
                Report::new(BackendServerError).attach(format!(
                    "invalid generic OIDC provider id `{id_raw}`: {err}"
                ))
            })?;
            generic.push(GenericOidcConfig {
                id,
                display_name: display_opt.unwrap_or("SSO").to_owned(),
                issuer_url: issuer.to_owned(),
                client_id: client_id.to_owned(),
                client_secret: client_secret.to_owned(),
                scopes: config.oidc_generic_scopes.clone(),
            });
        }
        (None, _, None, None, None) => {}
        _ => {
            return Err(Report::new(BackendServerError)
                .attach("Generic OIDC requires id, issuer, client_id, and client_secret"));
        }
    }

    if google.is_none() && apple.is_none() && generic.is_empty() {
        return Ok(Arc::new(NullOidcProviderClient));
    }

    Ok(Arc::new(HttpOidcProviderClient::new(OidcProvidersConfig {
        callback_base_url: callback_base_url.to_owned(),
        google,
        apple,
        generic,
    })))
}

async fn build_app_runtime(
    config: &config::ServerConfig,
    with_mail_relay: bool,
) -> Result<AppRuntime, Report<BackendServerError>> {
    ensure_database_directory(&config.database_url)?;
    let sqlite = Arc::new(
        SQLiteInstance::local(&config.database_url)
            .await
            .change_context(BackendServerError)?,
    );
    sqlite
        .migrate_repos_to_latest()
        .await
        .change_context(BackendServerError)?;

    let mut event_queue = SqliteEventQueue::new(Arc::clone(&sqlite));
    event_queue
        .migrate_to_latest()
        .await
        .change_context(BackendServerError)?;
    let event_queue = Arc::new(event_queue);

    let mut scheduler_store = SQLiteStateStore::new(Arc::clone(&sqlite));
    scheduler_store
        .migrate_to_latest()
        .await
        .change_context(BackendServerError)?;

    let object_store = FileSystemObjectStore::new(config.object_store_dir.clone())
        .change_context(BackendServerError)?;

    let local_api_url = format!("http://{}:{}/api", config.bind_address, config.bind_port);
    let api_url = config
        .public_url
        .as_deref()
        .and_then(normalize_public_url)
        .map(|public_url| public_url.api_url)
        .unwrap_or(local_api_url);

    let signing_key = build_signing_key(config)?;
    let mail_sender: Arc<dyn MailSender> = if with_mail_relay {
        lade_mail_sender(config)?
    } else {
        Arc::new(NullMailSender)
    };
    let oidc_client = lade_oidc_client(config, &api_url)?;
    let konto = IdentityProviderConfiguration::neu(
        config.token_issuer.clone(),
        config.token_audience.clone(),
    )
    .with_frontend_basis_url(config.frontend_basis_url.clone());

    let app = App::builder()
        .uow_provider(Box::new(sqlite))
        .object_store(Arc::new(object_store))
        .signing(Arc::new(signing_key))
        .throttle(Arc::new(InMemoryThrottle::new()))
        .mail_sender(mail_sender)
        .oidc_client(oidc_client)
        .event_queue(Arc::clone(&event_queue))
        .konto(konto)
        .build();

    Ok(AppRuntime {
        app,
        event_queue,
        scheduler_store,
    })
}

#[tokio::main]
async fn main() -> Result<(), Report<BackendServerError>> {
    let (config, cli) = config::load().change_context(BackendServerError)?;
    let tracing_guard = init_tracing(&config);

    if let Some(config::Command::Seed) = cli.command {
        let runtime = build_app_runtime(&config, false).await?;
        let result = seed::seed(&runtime.app)
            .await
            .change_context(BackendServerError);
        tracing_guard.shutdown();
        return result;
    }

    let AppRuntime {
        app,
        event_queue,
        scheduler_store,
    } = build_app_runtime(&config, true).await?;

    if cli.seed {
        seed::seed(&app).await.change_context(BackendServerError)?;
    }

    let (eq_shutdown_tx, mut eq_shutdown_rx) = tokio::sync::watch::channel(false);
    let eq_worker = tokio::spawn(event_queue::run(
        Arc::clone(&event_queue),
        app.clone(),
        async move {
            let _ = eq_shutdown_rx.wait_for(|&stopped| stopped).await;
        },
    ));

    let (sched_handle, sched_fut) = FriendarazziScheduler::new(app.clone())
        .state_store(scheduler_store)
        .start_with_handle(FriendarazziSchedulerConfig::default());
    let sched_worker = tokio::spawn(sched_fut);

    let local_api_url = format!("http://{}:{}/api", config.bind_address, config.bind_port);
    let api_url = config
        .public_url
        .as_deref()
        .and_then(normalize_public_url)
        .map(|public_url| public_url.api_url)
        .unwrap_or_else(|| local_api_url.clone());

    let api_service = openapi_service(app, [api_url.clone()]);

    let tracing = Tracing.combine(RequestId::new().reuse_id(ReuseId::Use));

    let app = Route::new()
        .nest("/swagger", api_service.swagger_ui())
        .nest("/redoc", api_service.redoc())
        .nest("/spec.json", api_service.spec_endpoint())
        .nest(
            "/spec.yaml",
            api_service.spec_endpoint_yaml().after(|res| async move {
                res.map(IntoResponse::into_response).map(|mut resp| {
                    resp.headers_mut().remove("content-disposition");
                    resp
                })
            }),
        )
        .nest("/api", api_service)
        .with(Compression::new())
        .with(tracing)
        .with(catch_panic())
        .with(cors(&config));

    tracing::info!(local_api_url = local_api_url, "server started at {api_url}");
    let result = Server::new(TcpListener::bind(format!(
        "{}:{}",
        config.bind_address, config.bind_port
    )))
    .run_with_graceful_shutdown(app, shutdown_signal(), None)
    .await
    .change_context(BackendServerError);

    tracing::info!("stopping sqlite scheduler and event queue workers");
    sched_handle.shutdown();
    let _ = eq_shutdown_tx.send(true);

    let mut sched_worker = sched_worker;
    tokio::select! {
        res = &mut sched_worker => match res {
            Ok(Ok(report)) => {
                tracing::info!(?report, "scheduler stopped");
            }
            Ok(Err(err)) => {
                tracing::error!(?err, "scheduler exited with error");
            }
            Err(err) => {
                tracing::error!(?err, "scheduler task failed");
            }
        },
        () = tokio::time::sleep(std::time::Duration::from_millis(250)) => {
            sched_worker.abort();
            let _ = sched_worker.await;
            tracing::info!("scheduler aborted after shutdown timeout");
        }
    }

    match eq_worker.await {
        Ok(Ok(report)) => {
            tracing::info!(
                processed = report.processed,
                failed = report.failed,
                retried = report.retried,
                recovered = report.recovered,
                "sqlite event queue worker stopped"
            );
        }
        Ok(Err(err)) => {
            tracing::error!(?err, "sqlite event queue worker exited with error");
        }
        Err(err) => {
            tracing::error!(?err, "sqlite event queue worker task failed");
        }
    }

    tracing_guard.shutdown();
    result
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: a configured database path may name a directory that does not exist
    /// yet. libsql creates the file but not its parent, so a first run with a nested path
    /// failed with `Unable to open connection ... (14)`. Creating the parent is the
    /// consumer's job, because the path is only known here.
    #[test_log::test]
    fn a_missing_database_directory_is_created() {
        let root = tempdir::TempDir::new("friendarazzi-db-directory").unwrap();
        let database = root.path().join("data.local").join("friendarazzi.db");
        assert!(
            !database.parent().unwrap().exists(),
            "the test needs a parent that does not exist yet"
        );

        ensure_database_directory(database.to_str().unwrap()).expect("create the directory");

        assert!(database.parent().unwrap().is_dir());
    }

    /// A bare file name has no directory to create, and an in-memory database has none
    /// either; neither may fail.
    #[test_log::test]
    fn a_bare_file_name_needs_no_directory() {
        ensure_database_directory("friendarazzi.db").expect("no directory to create");
        ensure_database_directory(":memory:").expect("no directory to create");
    }

    #[test_log::test]
    fn normalizes_bare_domain_public_url_for_openapi_and_cors() {
        assert_eq!(
            normalize_public_url("api.friendarazzi.app"),
            Some(PublicUrl {
                origin: "https://api.friendarazzi.app".into(),
                api_url: "https://api.friendarazzi.app/api".into(),
            })
        );
        assert_eq!(
            normalize_public_url("  api.friendarazzi.app/ "),
            Some(PublicUrl {
                origin: "https://api.friendarazzi.app".into(),
                api_url: "https://api.friendarazzi.app/api".into(),
            })
        );
    }

    #[test_log::test]
    fn preserves_explicit_scheme_and_avoids_duplicate_api_prefix() {
        assert_eq!(
            normalize_public_url("http://test.friendarazzi.app/"),
            Some(PublicUrl {
                origin: "http://test.friendarazzi.app".into(),
                api_url: "http://test.friendarazzi.app/api".into(),
            })
        );
        assert_eq!(
            normalize_public_url("https://api.friendarazzi.app/api/"),
            Some(PublicUrl {
                origin: "https://api.friendarazzi.app".into(),
                api_url: "https://api.friendarazzi.app/api".into(),
            })
        );
        assert_eq!(normalize_public_url("   "), None);
    }

    #[test_log::test]
    fn allowed_origins_uses_normalized_origin_for_bare_public_url() {
        let config = config::ServerConfig {
            public_url: Some("api.friendarazzi.app".into()),
            ..config::ServerConfig::default()
        };
        let origins = allowed_origins(&config);
        assert!(
            origins
                .iter()
                .any(|origin| origin == "https://api.friendarazzi.app")
        );
        assert!(
            !origins
                .iter()
                .any(|origin| origin == "api.friendarazzi.app")
        );
    }
}
