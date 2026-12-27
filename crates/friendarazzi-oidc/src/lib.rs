use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use error_stack::{Report, ResultExt};
use friendarazzi_core::{
    ResultReport,
    domain::{
        EmailAdresse,
        konto::{OidcProviderDescriptor, OidcProviderId, OidcProviderKind, VerifiedOidcIdentity},
    },
    ports::{OidcClientError, OidcProviderClient},
};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
    core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata},
    reqwest as oidc_reqwest,
};
use tokio::sync::RwLock;

mod apple;

use apple::AppleClientSecretSigner;

const DISCOVERY_TTL: Duration = Duration::from_secs(3600);
const REFRESH_COOLDOWN: Duration = Duration::from_secs(30);
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct GoogleOidcConfig {
    pub client_id: String,
    pub client_secret: String,
    pub issuer_url: String,
}

impl GoogleOidcConfig {
    pub fn new(client_id: impl Into<String>, client_secret: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            issuer_url: "https://accounts.google.com".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppleOidcConfig {
    pub client_id: String,
    pub team_id: String,
    pub key_id: String,
    pub private_key_pem: String,
    pub issuer_url: String,
}

impl AppleOidcConfig {
    pub fn new(
        client_id: impl Into<String>,
        team_id: impl Into<String>,
        key_id: impl Into<String>,
        private_key_pem: impl Into<String>,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            team_id: team_id.into(),
            key_id: key_id.into(),
            private_key_pem: private_key_pem.into(),
            issuer_url: "https://appleid.apple.com".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GenericOidcConfig {
    pub id: OidcProviderId,
    pub display_name: String,
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OidcProvidersConfig {
    pub callback_base_url: String,
    pub google: Option<GoogleOidcConfig>,
    pub apple: Option<AppleOidcConfig>,
    pub generic: Vec<GenericOidcConfig>,
}

#[derive(Clone)]
enum ProviderCredentials {
    Secret(String),
    Apple(AppleClientSecretSigner),
}

struct ConfiguredProvider {
    descriptor: OidcProviderDescriptor,
    issuer_url: IssuerUrl,
    client_id: ClientId,
    redirect_uri: RedirectUrl,
    credentials: ProviderCredentials,
    scopes: Vec<String>,
    response_mode: &'static str,
    cache: RwLock<Option<CachedMetadata>>,
}

#[derive(Clone)]
struct CachedMetadata {
    metadata: CoreProviderMetadata,
    fetched_at: Instant,
}

enum VerifyFailure {
    Signature(Report<OidcClientError>),
    Claims(Report<OidcClientError>),
}

pub struct HttpOidcProviderClient {
    http: oidc_reqwest::Client,
    providers: Vec<ConfiguredProvider>,
}

impl HttpOidcProviderClient {
    /// Validate provider issuer URLs and Apple's ES256 private key at startup.
    pub fn new(config: OidcProvidersConfig) -> Result<Self, Report<OidcClientError>> {
        let http = oidc_reqwest::ClientBuilder::new()
            .redirect(oidc_reqwest::redirect::Policy::none())
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .timeout(HTTP_TIMEOUT)
            .build()
            .change_context(OidcClientError::DiscoveryFailed)?;

        let callback_base = config.callback_base_url.trim_end_matches('/').to_owned();
        let mut providers = Vec::new();

        if let Some(google) = config.google {
            let id = OidcProviderId::parse("google").expect("static slug");
            providers.push(ConfiguredProvider {
                redirect_uri: build_redirect_uri(&callback_base, &id)?,
                descriptor: OidcProviderDescriptor {
                    id,
                    kind: OidcProviderKind::Google,
                    display_name: "Google".to_owned(),
                },
                issuer_url: IssuerUrl::new(google.issuer_url)
                    .change_context(OidcClientError::DiscoveryFailed)?,
                client_id: ClientId::new(google.client_id),
                credentials: ProviderCredentials::Secret(google.client_secret),
                scopes: vec![
                    "openid".to_owned(),
                    "email".to_owned(),
                    "profile".to_owned(),
                ],
                response_mode: "query",
                cache: RwLock::new(None),
            });
        }

        if let Some(apple) = config.apple {
            let id = OidcProviderId::parse("apple").expect("static slug");
            let signer = AppleClientSecretSigner::new(
                apple.team_id,
                apple.client_id.clone(),
                apple.key_id,
                &apple.private_key_pem,
            )?;
            providers.push(ConfiguredProvider {
                redirect_uri: build_redirect_uri(&callback_base, &id)?,
                descriptor: OidcProviderDescriptor {
                    id,
                    kind: OidcProviderKind::Apple,
                    display_name: "Apple".to_owned(),
                },
                issuer_url: IssuerUrl::new(apple.issuer_url)
                    .change_context(OidcClientError::DiscoveryFailed)?,
                client_id: ClientId::new(apple.client_id),
                credentials: ProviderCredentials::Apple(signer),
                scopes: vec!["openid".to_owned(), "email".to_owned(), "name".to_owned()],
                response_mode: "form_post",
                cache: RwLock::new(None),
            });
        }

        for generic in config.generic {
            let scopes = generic
                .scopes
                .unwrap_or_else(|| "openid email profile".to_owned())
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            providers.push(ConfiguredProvider {
                redirect_uri: build_redirect_uri(&callback_base, &generic.id)?,
                descriptor: OidcProviderDescriptor {
                    id: generic.id,
                    kind: OidcProviderKind::Generic,
                    display_name: generic.display_name,
                },
                issuer_url: IssuerUrl::new(generic.issuer_url)
                    .change_context(OidcClientError::DiscoveryFailed)?,
                client_id: ClientId::new(generic.client_id),
                credentials: ProviderCredentials::Secret(generic.client_secret),
                scopes,
                response_mode: "query",
                cache: RwLock::new(None),
            });
        }

        Ok(Self { http, providers })
    }

    fn provider(
        &self,
        provider_id: &OidcProviderId,
    ) -> Result<&ConfiguredProvider, Report<OidcClientError>> {
        self.providers
            .iter()
            .find(|p| &p.descriptor.id == provider_id)
            .ok_or_else(|| Report::new(OidcClientError::ProviderNotConfigured))
    }

    async fn metadata(
        &self,
        provider: &ConfiguredProvider,
        force_refresh: bool,
    ) -> Result<CoreProviderMetadata, Report<OidcClientError>> {
        if let Some(cached) = provider.cache.read().await.clone() {
            let elapsed = cached.fetched_at.elapsed();
            if !force_refresh && elapsed < DISCOVERY_TTL {
                return Ok(cached.metadata);
            }
            if force_refresh && elapsed < REFRESH_COOLDOWN {
                return Err(Report::new(OidcClientError::InvalidIdToken));
            }
        }

        // Lock only this provider so a slow IdP never stalls other providers.
        let mut slot = provider.cache.write().await;
        if let Some(cached) = slot.as_ref() {
            let elapsed = cached.fetched_at.elapsed();
            if !force_refresh && elapsed < DISCOVERY_TTL {
                return Ok(cached.metadata.clone());
            }
            if force_refresh && elapsed < REFRESH_COOLDOWN {
                return Err(Report::new(OidcClientError::InvalidIdToken));
            }
        }

        let metadata =
            CoreProviderMetadata::discover_async(provider.issuer_url.clone(), &self.http)
                .await
                .change_context(OidcClientError::DiscoveryFailed)?;
        if metadata.issuer().as_str().trim_end_matches('/')
            != provider.issuer_url.as_str().trim_end_matches('/')
        {
            return Err(Report::new(OidcClientError::DiscoveryFailed));
        }

        *slot = Some(CachedMetadata {
            metadata: metadata.clone(),
            fetched_at: Instant::now(),
        });
        Ok(metadata)
    }

    fn verify_id_token(
        &self,
        provider: &ConfiguredProvider,
        metadata: &CoreProviderMetadata,
        client_secret: ClientSecret,
        id_token: &openidconnect::core::CoreIdToken,
        expected_nonce: &Nonce,
        now: DateTime<Utc>,
    ) -> Result<VerifiedOidcIdentity, VerifyFailure> {
        let client = CoreClient::from_provider_metadata(
            metadata.clone(),
            provider.client_id.clone(),
            Some(client_secret),
        )
        .set_redirect_uri(provider.redirect_uri.clone());

        let verifier = client.id_token_verifier().set_time_fn(move || now);
        let claims = match id_token.claims(&verifier, expected_nonce) {
            Ok(claims) => claims,
            Err(err) => {
                let is_sig = matches!(
                    err,
                    openidconnect::ClaimsVerificationError::SignatureVerification(_)
                );
                let report = Report::new(err).change_context(OidcClientError::InvalidIdToken);
                return Err(if is_sig {
                    VerifyFailure::Signature(report)
                } else {
                    VerifyFailure::Claims(report)
                });
            }
        };

        let subject = claims.subject().as_str().to_owned();
        let email = claims
            .email()
            .and_then(|value| EmailAdresse::normalisiert(value.as_str()).ok());
        let email_verified = claims.email_verified().unwrap_or(false);
        let display_name = claims
            .name()
            .and_then(|localized| localized.get(None))
            .map(|name| name.as_str().to_owned());

        Ok(VerifiedOidcIdentity {
            provider_id: provider.descriptor.id.clone(),
            subject,
            email,
            email_verified,
            display_name,
        })
    }
}

fn build_redirect_uri(
    callback_base: &str,
    provider_id: &OidcProviderId,
) -> Result<RedirectUrl, Report<OidcClientError>> {
    RedirectUrl::new(format!(
        "{callback_base}/auth/oidc/{}/callback",
        provider_id.as_str()
    ))
    .change_context(OidcClientError::DiscoveryFailed)
}

#[async_trait]
impl OidcProviderClient for HttpOidcProviderClient {
    fn configured_providers(&self) -> Vec<OidcProviderDescriptor> {
        self.providers
            .iter()
            .map(|p| p.descriptor.clone())
            .collect()
    }

    async fn build_authorization_url(
        &self,
        provider_id: &OidcProviderId,
        state: &str,
        nonce: &str,
        code_challenge: &str,
    ) -> ResultReport<String, OidcClientError> {
        let provider = self.provider(provider_id)?;
        let metadata = self.metadata(provider, false).await?;
        let client = CoreClient::from_provider_metadata(metadata, provider.client_id.clone(), None)
            .set_redirect_uri(provider.redirect_uri.clone());

        let state_owned = state.to_owned();
        let nonce_owned = nonce.to_owned();
        let mut req = client.authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            move || CsrfToken::new(state_owned),
            move || Nonce::new(nonce_owned),
        );
        for scope in &provider.scopes {
            req = req.add_scope(Scope::new(scope.clone()));
        }
        let (url, _, _) = req
            .add_extra_param("response_mode", provider.response_mode)
            .add_extra_param("code_challenge", code_challenge)
            .add_extra_param("code_challenge_method", "S256")
            .url();
        Ok(url.into())
    }

    async fn exchange_and_verify(
        &self,
        provider_id: &OidcProviderId,
        authorization_code: &str,
        pkce_verifier: &str,
        expected_nonce: &str,
        now: DateTime<Utc>,
    ) -> ResultReport<VerifiedOidcIdentity, OidcClientError> {
        let provider = self.provider(provider_id)?;
        let metadata = self.metadata(provider, false).await?;
        let client_secret = match &provider.credentials {
            ProviderCredentials::Secret(secret) => ClientSecret::new(secret.clone()),
            ProviderCredentials::Apple(signer) => {
                ClientSecret::new(signer.sign(metadata.issuer().as_str(), now)?)
            }
        };

        let mut client = CoreClient::from_provider_metadata(
            metadata.clone(),
            provider.client_id.clone(),
            Some(client_secret.clone()),
        )
        .set_redirect_uri(provider.redirect_uri.clone());
        // Apple requires client_secret_post (AuthType::RequestBody) rather than HTTP Basic.
        if matches!(provider.credentials, ProviderCredentials::Apple(_)) {
            client = client.set_auth_type(openidconnect::AuthType::RequestBody);
        }

        let token_res = client
            .exchange_code(AuthorizationCode::new(authorization_code.to_owned()))
            .change_context(OidcClientError::TokenExchangeFailed)?
            .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier.to_owned()))
            .request_async(&self.http)
            .await
            .change_context(OidcClientError::TokenExchangeFailed)?;

        let id_token = token_res
            .id_token()
            .ok_or_else(|| Report::new(OidcClientError::InvalidIdToken))?;
        let nonce = Nonce::new(expected_nonce.to_owned());

        let (mut verified, active_metadata) = match self.verify_id_token(
            provider,
            &metadata,
            client_secret.clone(),
            id_token,
            &nonce,
            now,
        ) {
            Ok(identity) => (identity, metadata),
            Err(VerifyFailure::Claims(err)) => return Err(err),
            Err(VerifyFailure::Signature(_)) => {
                let refreshed = self.metadata(provider, true).await?;
                let identity = self
                    .verify_id_token(
                        provider,
                        &refreshed,
                        client_secret.clone(),
                        id_token,
                        &nonce,
                        now,
                    )
                    .map_err(|failure| match failure {
                        VerifyFailure::Signature(err) | VerifyFailure::Claims(err) => err,
                    })?;
                (identity, refreshed)
            }
        };

        // Best-effort userinfo fallback when the ID token omits email.
        if verified.email.is_none() && active_metadata.userinfo_endpoint().is_some() {
            let userinfo_client = CoreClient::from_provider_metadata(
                active_metadata,
                provider.client_id.clone(),
                Some(client_secret),
            )
            .set_redirect_uri(provider.redirect_uri.clone());
            let subject = openidconnect::SubjectIdentifier::new(verified.subject.clone());
            if let Ok(req) =
                userinfo_client.user_info(token_res.access_token().clone(), Some(subject))
                && let Ok(info) = req
                    .request_async::<openidconnect::EmptyAdditionalClaims, _, openidconnect::core::CoreGenderClaim>(
                        &self.http,
                    )
                    .await
            {
                if let Some(email) = info.email() {
                    verified.email = EmailAdresse::normalisiert(email.as_str()).ok();
                }
                if let Some(flag) = info.email_verified() {
                    verified.email_verified = flag;
                }
                if verified.display_name.is_none() {
                    verified.display_name = info
                        .name()
                        .and_then(|localized| localized.get(None))
                        .map(|name| name.as_str().to_owned());
                }
            }
        }

        Ok(verified)
    }
}

#[cfg(test)]
impl HttpOidcProviderClient {
    async fn backdate_cache_for_test(&self, provider_id: &OidcProviderId, age: Duration) {
        if let Ok(provider) = self.provider(provider_id)
            && let Some(entry) = provider.cache.write().await.as_mut()
        {
            entry.fetched_at = Instant::now() - age;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use base64::{
        Engine as _,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    };
    use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
    use poem::{
        EndpointExt, IntoResponse, Route, Server, get, handler,
        listener::{Acceptor, Listener, TcpListener},
        post,
        web::Data,
        web::Json,
    };
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
    };
    use rsa::{RsaPrivateKey, pkcs8::EncodePrivateKey, traits::PublicKeyParts};
    use serde_json::{Value, json};

    use super::*;

    struct TestRsaKey {
        kid: String,
        encoding_key: EncodingKey,
        jwk: Value,
    }

    fn make_rsa_key(kid: &str) -> TestRsaKey {
        let mut rng = rand::rngs::OsRng;
        let priv_key = RsaPrivateKey::new(&mut rng, 2048).expect("rsa keygen");
        let n = URL_SAFE_NO_PAD.encode(priv_key.n().to_bytes_be());
        let e = URL_SAFE_NO_PAD.encode(priv_key.e().to_bytes_be());
        let pem = priv_key
            .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .expect("rsa pem");
        let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes()).expect("encoding key");
        TestRsaKey {
            kid: kid.to_owned(),
            encoding_key,
            jwk: json!({
                "kty": "RSA",
                "use": "sig",
                "alg": "RS256",
                "kid": kid,
                "n": n,
                "e": e,
            }),
        }
    }

    struct TestEcKey {
        kid: String,
        pem: String,
        encoding_key: EncodingKey,
        jwk: Value,
    }

    fn make_ec_key(kid: &str) -> TestEcKey {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key_pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                .unwrap();
        let pub_bytes = key_pair.public_key().as_ref();
        assert_eq!(pub_bytes[0], 0x04);
        let x = URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]);
        let y = URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]);
        let body = STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n");
        let encoding_key = EncodingKey::from_ec_pem(pem.as_bytes()).expect("ec encoding key");
        TestEcKey {
            kid: kid.to_owned(),
            pem,
            encoding_key,
            jwk: json!({
                "kty": "EC",
                "use": "sig",
                "crv": "P-256",
                "alg": "ES256",
                "kid": kid,
                "x": x,
                "y": y,
            }),
        }
    }

    #[derive(Clone)]
    struct MockState {
        issuer: String,
        discovery_issuer: String,
        jwks: Arc<Mutex<Value>>,
        jwks_hits: Arc<AtomicUsize>,
        id_token: Arc<Mutex<String>>,
        userinfo: Arc<Mutex<Option<Value>>>,
        last_token_form: Arc<Mutex<Option<String>>>,
    }

    #[handler]
    fn discovery(state: Data<&MockState>) -> Json<Value> {
        let base = &state.issuer;
        let mut doc = json!({
            "issuer": state.discovery_issuer,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "jwks_uri": format!("{base}/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256", "ES256"],
        });
        if state.userinfo.lock().unwrap().is_some() {
            doc["userinfo_endpoint"] = json!(format!("{base}/userinfo"));
        }
        Json(doc)
    }

    #[handler]
    fn jwks(state: Data<&MockState>) -> Json<Value> {
        state.jwks_hits.fetch_add(1, Ordering::SeqCst);
        Json(state.jwks.lock().unwrap().clone())
    }

    #[handler]
    async fn token(state: Data<&MockState>, body: String) -> impl IntoResponse {
        *state.last_token_form.lock().unwrap() = Some(body);
        let id_token = state.id_token.lock().unwrap().clone();
        Json(json!({
            "access_token": "mock-access-token",
            "token_type": "Bearer",
            "expires_in": 3600,
            "id_token": id_token,
        }))
    }

    #[handler]
    fn userinfo(state: Data<&MockState>) -> impl IntoResponse {
        match state.userinfo.lock().unwrap().clone() {
            Some(payload) => Json(payload).into_response(),
            None => poem::Response::builder()
                .status(poem::http::StatusCode::NOT_FOUND)
                .finish(),
        }
    }

    async fn spawn_mock_idp(
        discovery_issuer_override: Option<String>,
        initial_jwks: Value,
        initial_id_token: String,
        userinfo_payload: Option<Value>,
    ) -> (MockState, tokio::task::JoinHandle<()>) {
        let acceptor = TcpListener::bind("127.0.0.1:0")
            .into_acceptor()
            .await
            .unwrap();
        let addr = acceptor.local_addr()[0]
            .as_socket_addr()
            .unwrap()
            .to_owned();
        let issuer = format!("http://{addr}");
        let state = MockState {
            issuer: issuer.clone(),
            discovery_issuer: discovery_issuer_override.unwrap_or(issuer),
            jwks: Arc::new(Mutex::new(initial_jwks)),
            jwks_hits: Arc::new(AtomicUsize::new(0)),
            id_token: Arc::new(Mutex::new(initial_id_token)),
            userinfo: Arc::new(Mutex::new(userinfo_payload)),
            last_token_form: Arc::new(Mutex::new(None)),
        };
        let app = Route::new()
            .at("/.well-known/openid-configuration", get(discovery))
            .at("/jwks", get(jwks))
            .at("/token", post(token))
            .at("/userinfo", get(userinfo))
            .data(state.clone());
        let handle = tokio::spawn(async move {
            let _ = Server::new_with_acceptor(acceptor).run(app).await;
        });
        (state, handle)
    }

    fn sign_jwt(alg: Algorithm, kid: &str, key: &EncodingKey, claims: &Value) -> String {
        let mut header = Header::new(alg);
        header.kid = Some(kid.to_owned());
        encode(&header, claims, key).expect("sign jwt")
    }

    #[test_log::test(tokio::test)]
    async fn rs256_happy_path_and_auth_url() {
        let key = make_rsa_key("rsa-1");
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let (state, server) =
            spawn_mock_idp(None, json!({ "keys": [key.jwk] }), String::new(), None).await;
        let claims = json!({
            "iss": state.issuer,
            "sub": "user-rsa-1",
            "aud": "client-1",
            "exp": now.timestamp() + 300,
            "iat": now.timestamp(),
            "nonce": "nonce-123",
            "email": "anna@example.at",
            "email_verified": true,
            "name": "Anna",
        });
        *state.id_token.lock().unwrap() =
            sign_jwt(Algorithm::RS256, &key.kid, &key.encoding_key, &claims);

        let provider_id = OidcProviderId::parse("google").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "client-1".to_owned(),
                client_secret: "secret-1".to_owned(),
                issuer_url: state.issuer.clone(),
            }),
            apple: None,
            generic: Vec::new(),
        })
        .unwrap();

        let auth_url = client
            .build_authorization_url(&provider_id, "st-1", "nonce-123", "chal-1")
            .await
            .unwrap();
        assert!(auth_url.contains("state=st-1"));
        assert!(auth_url.contains("nonce=nonce-123"));
        assert!(auth_url.contains("code_challenge=chal-1"));
        assert!(auth_url.contains("code_challenge_method=S256"));

        let verified = client
            .exchange_and_verify(&provider_id, "code-1", "ver-1", "nonce-123", now)
            .await
            .unwrap();
        assert_eq!(verified.subject, "user-rsa-1");
        assert_eq!(
            verified.email.as_ref().map(|e| e.as_ref()),
            Some("anna@example.at")
        );
        assert!(verified.email_verified);
        assert_eq!(verified.display_name.as_deref(), Some("Anna"));
        server.abort();
    }

    #[test_log::test(tokio::test)]
    async fn apple_es256_string_email_verified_and_repeat_login_without_email() {
        let idp_key = make_ec_key("apple-idp-1");
        let app_key = make_ec_key("APPKEY");
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let (state, server) =
            spawn_mock_idp(None, json!({ "keys": [idp_key.jwk] }), String::new(), None).await;
        let first_claims = json!({
            "iss": state.issuer,
            "sub": "apple-sub-1",
            "aud": "app.friendarazzi.web",
            "exp": now.timestamp() + 300,
            "iat": now.timestamp(),
            "nonce": "nonce-apple",
            "email": "priv@privaterelay.appleid.com",
            "email_verified": "true",
        });
        *state.id_token.lock().unwrap() = sign_jwt(
            Algorithm::ES256,
            &idp_key.kid,
            &idp_key.encoding_key,
            &first_claims,
        );

        let provider_id = OidcProviderId::parse("apple").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: None,
            apple: Some(AppleOidcConfig {
                client_id: "app.friendarazzi.web".to_owned(),
                team_id: "TEAM1".to_owned(),
                key_id: app_key.kid,
                private_key_pem: app_key.pem,
                issuer_url: state.issuer.clone(),
            }),
            generic: Vec::new(),
        })
        .unwrap();

        let first = client
            .exchange_and_verify(&provider_id, "code-1", "ver-1", "nonce-apple", now)
            .await
            .unwrap();
        assert_eq!(first.subject, "apple-sub-1");
        assert!(first.email_verified);
        assert_eq!(
            first.email.as_ref().map(|e| e.as_ref()),
            Some("priv@privaterelay.appleid.com")
        );
        let form = state.last_token_form.lock().unwrap().clone().unwrap();
        assert!(form.contains("client_secret="));

        // Repeat Apple login omits email entirely; transport returns email: None.
        let repeat_claims = json!({
            "iss": state.issuer,
            "sub": "apple-sub-1",
            "aud": "app.friendarazzi.web",
            "exp": now.timestamp() + 300,
            "iat": now.timestamp(),
            "nonce": "nonce-apple-2",
        });
        *state.id_token.lock().unwrap() = sign_jwt(
            Algorithm::ES256,
            &idp_key.kid,
            &idp_key.encoding_key,
            &repeat_claims,
        );
        let repeat = client
            .exchange_and_verify(&provider_id, "code-2", "ver-2", "nonce-apple-2", now)
            .await
            .unwrap();
        assert_eq!(repeat.subject, "apple-sub-1");
        assert_eq!(repeat.email, None);
        assert!(!repeat.email_verified);
        server.abort();
    }

    #[test_log::test(tokio::test)]
    async fn rejects_discovery_issuer_mismatch() {
        let key = make_ec_key("k1");
        let (state, server) = spawn_mock_idp(
            Some("https://evil.example.test".to_owned()),
            json!({ "keys": [key.jwk] }),
            String::new(),
            None,
        )
        .await;
        let provider_id = OidcProviderId::parse("google").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "c1".to_owned(),
                client_secret: "s1".to_owned(),
                issuer_url: state.issuer.clone(),
            }),
            apple: None,
            generic: Vec::new(),
        })
        .unwrap();

        let err = client
            .build_authorization_url(&provider_id, "s", "n", "c")
            .await
            .unwrap_err();
        assert_eq!(*err.current_context(), OidcClientError::DiscoveryFailed);
        server.abort();
    }

    #[test_log::test(tokio::test)]
    async fn jwks_rotation_refreshes_after_cooldown_and_throttles_within_cooldown() {
        let old_key = make_ec_key("k-old");
        let new_key = make_ec_key("k-new");
        let unknown_key = make_ec_key("k-unknown");
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let (state, server) =
            spawn_mock_idp(None, json!({ "keys": [old_key.jwk] }), String::new(), None).await;

        let provider_id = OidcProviderId::parse("google").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "c1".to_owned(),
                client_secret: "s1".to_owned(),
                issuer_url: state.issuer.clone(),
            }),
            apple: None,
            generic: Vec::new(),
        })
        .unwrap();

        let _ = client
            .build_authorization_url(&provider_id, "s", "n", "c")
            .await
            .unwrap();
        assert_eq!(state.jwks_hits.load(Ordering::SeqCst), 1);

        // Rotate JWKS and sign with k-new, then backdate cache past the 30s cooldown.
        *state.jwks.lock().unwrap() = json!({ "keys": [new_key.jwk] });
        let claims = json!({
            "iss": state.issuer,
            "sub": "sub-rot",
            "aud": "c1",
            "exp": now.timestamp() + 300,
            "iat": now.timestamp(),
            "nonce": "n-rot",
            "email": "rot@example.at",
            "email_verified": true,
        });
        *state.id_token.lock().unwrap() = sign_jwt(
            Algorithm::ES256,
            &new_key.kid,
            &new_key.encoding_key,
            &claims,
        );
        client
            .backdate_cache_for_test(&provider_id, REFRESH_COOLDOWN + Duration::from_secs(1))
            .await;

        let verified = client
            .exchange_and_verify(&provider_id, "code", "ver", "n-rot", now)
            .await
            .unwrap();
        assert_eq!(verified.subject, "sub-rot");
        assert_eq!(state.jwks_hits.load(Ordering::SeqCst), 2);

        // Immediate unknown kid within cooldown fails without hitting JWKS again.
        *state.id_token.lock().unwrap() = sign_jwt(
            Algorithm::ES256,
            &unknown_key.kid,
            &unknown_key.encoding_key,
            &claims,
        );
        let err = client
            .exchange_and_verify(&provider_id, "code", "ver", "n-rot", now)
            .await
            .unwrap_err();
        assert_eq!(*err.current_context(), OidcClientError::InvalidIdToken);
        assert_eq!(state.jwks_hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[test_log::test(tokio::test)]
    async fn claim_errors_do_not_trigger_jwks_refresh_or_burn_cooldown() {
        let old_key = make_ec_key("k-old");
        let new_key = make_ec_key("k-new");
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let (state, server) =
            spawn_mock_idp(None, json!({ "keys": [old_key.jwk] }), String::new(), None).await;
        let provider_id = OidcProviderId::parse("google").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "c1".to_owned(),
                client_secret: "s1".to_owned(),
                issuer_url: state.issuer.clone(),
            }),
            apple: None,
            generic: Vec::new(),
        })
        .unwrap();

        let _ = client
            .build_authorization_url(&provider_id, "s", "n", "c")
            .await
            .unwrap();
        assert_eq!(state.jwks_hits.load(Ordering::SeqCst), 1);

        // Put the cache past cooldown so a mistaken refresh on claim errors would hit JWKS.
        client
            .backdate_cache_for_test(&provider_id, REFRESH_COOLDOWN + Duration::from_secs(1))
            .await;

        let bad_claims = [
            json!({
                "iss": state.issuer, "sub": "u", "aud": "c1",
                "exp": now.timestamp() - 10, "iat": now.timestamp() - 600, "nonce": "ok"
            }),
            json!({
                "iss": state.issuer, "sub": "u", "aud": "c1",
                "exp": now.timestamp() + 300, "iat": now.timestamp(), "nonce": "wrong"
            }),
        ];
        for claims in bad_claims {
            *state.id_token.lock().unwrap() = sign_jwt(
                Algorithm::ES256,
                &old_key.kid,
                &old_key.encoding_key,
                &claims,
            );
            let err = client
                .exchange_and_verify(&provider_id, "code", "ver", "ok", now)
                .await
                .unwrap_err();
            assert_eq!(*err.current_context(), OidcClientError::InvalidIdToken);
            assert_eq!(state.jwks_hits.load(Ordering::SeqCst), 1);
        }

        // Now rotate JWKS to k-new; cooldown was never burned so signature failure refreshes once.
        *state.jwks.lock().unwrap() = json!({ "keys": [new_key.jwk] });
        let valid_claims = json!({
            "iss": state.issuer,
            "sub": "sub-after-claims",
            "aud": "c1",
            "exp": now.timestamp() + 300,
            "iat": now.timestamp(),
            "nonce": "ok",
            "email": "ok@example.at",
            "email_verified": true,
        });
        *state.id_token.lock().unwrap() = sign_jwt(
            Algorithm::ES256,
            &new_key.kid,
            &new_key.encoding_key,
            &valid_claims,
        );
        let verified = client
            .exchange_and_verify(&provider_id, "code", "ver", "ok", now)
            .await
            .unwrap();
        assert_eq!(verified.subject, "sub-after-claims");
        assert_eq!(state.jwks_hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[test_log::test(tokio::test)]
    async fn rejects_expired_wrong_nonce_and_wrong_aud() {
        let key = make_ec_key("k-val");
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let (state, server) =
            spawn_mock_idp(None, json!({ "keys": [key.jwk] }), String::new(), None).await;
        let provider_id = OidcProviderId::parse("google").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "c1".to_owned(),
                client_secret: "s1".to_owned(),
                issuer_url: state.issuer.clone(),
            }),
            apple: None,
            generic: Vec::new(),
        })
        .unwrap();

        let bad_cases = [
            json!({
                "iss": state.issuer, "sub": "u", "aud": "c1",
                "exp": now.timestamp() - 10, "iat": now.timestamp() - 600, "nonce": "ok"
            }),
            json!({
                "iss": state.issuer, "sub": "u", "aud": "c1",
                "exp": now.timestamp() + 300, "iat": now.timestamp(), "nonce": "wrong"
            }),
            json!({
                "iss": state.issuer, "sub": "u", "aud": "other-client",
                "exp": now.timestamp() + 300, "iat": now.timestamp(), "nonce": "ok"
            }),
        ];
        for claims in bad_cases {
            *state.id_token.lock().unwrap() =
                sign_jwt(Algorithm::ES256, &key.kid, &key.encoding_key, &claims);
            assert!(
                client
                    .exchange_and_verify(&provider_id, "code", "ver", "ok", now)
                    .await
                    .is_err()
            );
        }
        server.abort();
    }

    #[test_log::test(tokio::test)]
    async fn userinfo_fallback_populates_missing_email() {
        let key = make_ec_key("k-ui");
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let (state, server) = spawn_mock_idp(
            None,
            json!({ "keys": [key.jwk] }),
            String::new(),
            Some(json!({
                "sub": "sub-ui",
                "email": "ui@example.at",
                "email_verified": true,
                "name": "UI User",
            })),
        )
        .await;
        let claims = json!({
            "iss": state.issuer,
            "sub": "sub-ui",
            "aud": "c1",
            "exp": now.timestamp() + 300,
            "iat": now.timestamp(),
            "nonce": "n-ui",
        });
        *state.id_token.lock().unwrap() =
            sign_jwt(Algorithm::ES256, &key.kid, &key.encoding_key, &claims);

        let provider_id = OidcProviderId::parse("google").unwrap();
        let client = HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.example.test".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "c1".to_owned(),
                client_secret: "s1".to_owned(),
                issuer_url: state.issuer.clone(),
            }),
            apple: None,
            generic: Vec::new(),
        })
        .unwrap();

        let verified = client
            .exchange_and_verify(&provider_id, "code", "ver", "n-ui", now)
            .await
            .unwrap();
        assert_eq!(
            verified.email.as_ref().map(|e| e.as_ref()),
            Some("ui@example.at")
        );
        assert!(verified.email_verified);
        assert_eq!(verified.display_name.as_deref(), Some("UI User"));
        server.abort();
    }
}
