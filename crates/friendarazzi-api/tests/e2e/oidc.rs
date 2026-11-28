use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use base64::{
    Engine as _, engine::general_purpose::STANDARD, engine::general_purpose::URL_SAFE_NO_PAD,
};
use friendarazzi_core::domain::konto::OidcProviderId;
use friendarazzi_oidc::{
    AppleOidcConfig, GenericOidcConfig, GoogleOidcConfig, HttpOidcProviderClient,
    OidcProvidersConfig,
};
use poem::{
    EndpointExt, Route, Server, handler,
    http::StatusCode,
    listener::TcpAcceptor,
    web::{Data, Form, Json},
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::{Value, json};

use crate::{E2eHarness, PASSWORT};

#[derive(Clone)]
struct StubIdTokenClaim {
    sub: String,
    email: String,
    email_verified: bool,
    nonce: String,
    name: Option<String>,
    aud: String,
}

#[derive(Clone)]
struct StubOidcState {
    base_url: String,
    key_pair: Arc<EcdsaKeyPair>,
    kid: String,
    issued_by_code: Arc<Mutex<HashMap<String, StubIdTokenClaim>>>,
}

#[handler]
async fn discovery(state: Data<&StubOidcState>) -> Json<Value> {
    Json(json!({
        "issuer": state.base_url,
        "authorization_endpoint": format!("{}/authorize", state.base_url),
        "token_endpoint": format!("{}/token", state.base_url),
        "jwks_uri": format!("{}/jwks.json", state.base_url),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["ES256"],
    }))
}

#[handler]
async fn jwks(state: Data<&StubOidcState>) -> Json<Value> {
    let pub_bytes = state.key_pair.public_key().as_ref();
    Json(json!({
        "keys": [{
            "kty": "EC",
            "use": "sig",
            "kid": state.kid,
            "alg": "ES256",
            "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]),
        }]
    }))
}

#[handler]
async fn token(
    state: Data<&StubOidcState>,
    Form(form): Form<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let Some(code) = form.get("code") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing_code" })),
        );
    };
    let Some(claim) = state.issued_by_code.lock().unwrap().remove(code) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant" })),
        );
    };

    let header = json!({
        "alg": "ES256",
        "kid": state.kid,
        "typ": "JWT",
    });
    let payload = json!({
        "iss": state.base_url,
        "sub": claim.sub,
        "aud": claim.aud,
        "exp": 1_700_000_600i64,
        "iat": 1_700_000_000i64,
        "nonce": claim.nonce,
        "email": claim.email,
        "email_verified": claim.email_verified,
        "name": claim.name,
    });
    let h_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
    let p_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
    let signing_input = format!("{h_b64}.{p_b64}");
    let sig = state
        .key_pair
        .sign(&SystemRandom::new(), signing_input.as_bytes())
        .unwrap();
    let id_token = format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));

    (
        StatusCode::OK,
        Json(json!({
            "access_token": "stub-access",
            "token_type": "Bearer",
            "id_token": id_token,
        })),
    )
}

async fn start_stub_idp() -> (StubOidcState, tokio::task::JoinHandle<()>) {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = std_listener.local_addr().unwrap();
    std_listener.set_nonblocking(true).unwrap();
    let acceptor = TcpAcceptor::from_std(std_listener).unwrap();

    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let key_pair =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).unwrap();

    let state = StubOidcState {
        base_url: format!("http://{addr}"),
        key_pair: Arc::new(key_pair),
        kid: "stub-es256-1".to_owned(),
        issued_by_code: Arc::new(Mutex::new(HashMap::new())),
    };

    let app = Route::new()
        .at("/.well-known/openid-configuration", poem::get(discovery))
        .at("/jwks.json", poem::get(jwks))
        .at("/token", poem::post(token))
        .data(state.clone());

    let handle = tokio::spawn(async move {
        let _ = Server::new_with_acceptor(acceptor).run(app).await;
    });

    (state, handle)
}

fn apple_dummy_pem() -> String {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let body = STANDARD.encode(pkcs8.as_ref());
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n")
}

fn query_param(url: &str, name: &str) -> Option<String> {
    let (_, query) = url.split_once('?')?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == name {
            return Some(v.to_owned());
        }
    }
    None
}

fn extract_cookie_pair(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .expect("cookie pair")
        .trim()
        .to_owned()
}

fn harness_oidc_client(issuer: &str) -> Arc<HttpOidcProviderClient> {
    Arc::new(
        HttpOidcProviderClient::new(OidcProvidersConfig {
            callback_base_url: "https://api.friendarazzi.app/api".to_owned(),
            google: Some(GoogleOidcConfig {
                client_id: "google-client-1".to_owned(),
                client_secret: "google-secret-1".to_owned(),
                issuer_url: issuer.to_owned(),
            }),
            apple: Some(AppleOidcConfig {
                client_id: "apple-client-1".to_owned(),
                team_id: "TEAMID".to_owned(),
                key_id: "KEYID".to_owned(),
                private_key_pem: apple_dummy_pem(),
                issuer_url: issuer.to_owned(),
            }),
            generic: vec![GenericOidcConfig {
                id: OidcProviderId::parse("authentik").unwrap(),
                display_name: "Authentik".to_owned(),
                issuer_url: issuer.to_owned(),
                client_id: "generic-client-1".to_owned(),
                client_secret: "generic-secret-1".to_owned(),
                scopes: None,
            }],
        })
        .unwrap(),
    )
}

async fn start_login(h: &E2eHarness, provider: &str, next: Option<&str>) -> (String, String) {
    let body = match next {
        Some(n) => json!({ "next": n }),
        None => json!({}),
    };
    let resp = h
        .client
        .client()
        .post(format!("/api/auth/oidc/{provider}/start"))
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await;
    assert_eq!(resp.0.status(), StatusCode::OK);
    assert_eq!(
        resp.0
            .headers()
            .get("Cache-Control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    let set_cookie = resp
        .0
        .headers()
        .get("Set-Cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(set_cookie.starts_with("__Host-friendarazzi_oidc_state="));
    assert!(set_cookie.contains("Path=/"));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("Secure"));
    assert!(set_cookie.contains("SameSite=None"));
    assert!(set_cookie.contains("Max-Age=600"));
    let json_body: Value =
        serde_json::from_slice(&resp.0.into_body().into_vec().await.unwrap()).unwrap();
    (
        json_body["authorizationUrl"].as_str().unwrap().to_owned(),
        extract_cookie_pair(&set_cookie),
    )
}

#[test_log::test(tokio::test)]
async fn oidc_end_to_end_flows_with_real_http_client_and_stub_idp() {
    let (idp, server_handle) = start_stub_idp().await;
    let oidc_client = harness_oidc_client(&idp.base_url);
    let h = E2eHarness::with_oidc(oidc_client).await;

    // 1. Discovery of configured providers.
    let (status, providers_body) = h.client.get_json("/api/auth/providers").await;
    assert_eq!(status, StatusCode::OK);
    let providers = providers_body["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 3);

    // 2. POST start returns authorizationUrl + __Host-friendarazzi_oidc_state cookie.
    let (auth_url, state_cookie) = start_login(&h, "google", Some("/games")).await;
    let state = query_param(&auth_url, "state").unwrap();
    let nonce = query_param(&auth_url, "nonce").unwrap();

    idp.issued_by_code.lock().unwrap().insert(
        "g-code-1".to_owned(),
        StubIdTokenClaim {
            sub: "google-sub-1".to_owned(),
            email: "lena.oidc@example.at".to_owned(),
            email_verified: true,
            nonce,
            name: Some("Lena OIDC".to_owned()),
            aud: "google-client-1".to_owned(),
        },
    );

    // Callback without state cookie returns invalid_state WITHOUT consuming the state row.
    let missing_cookie_cb = h
        .client
        .client()
        .get(format!(
            "/api/auth/oidc/google/callback?code=g-code-1&state={state}"
        ))
        .send()
        .await;
    assert_eq!(missing_cookie_cb.0.status(), StatusCode::FOUND);
    let bad_loc = missing_cookie_cb
        .0
        .headers()
        .get("Location")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(bad_loc.starts_with("https://friendarazzi.app/anmeldung/oidc/?"));
    assert_eq!(
        query_param(bad_loc, "error").as_deref(),
        Some("invalid_state")
    );
    assert!(
        missing_cookie_cb.0.headers().get("Set-Cookie").is_none(),
        "invalid_state callback must not clear the victim's state cookie"
    );

    // Valid callback with browser-binding cookie succeeds, uses trailing slash, clears cookie.
    let cb_resp = h
        .client
        .client()
        .get(format!(
            "/api/auth/oidc/google/callback?code=g-code-1&state={state}"
        ))
        .header("Cookie", &state_cookie)
        .send()
        .await;
    assert_eq!(cb_resp.0.status(), StatusCode::FOUND);
    let clear_cookie = cb_resp
        .0
        .headers()
        .get("Set-Cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(clear_cookie.starts_with("__Host-friendarazzi_oidc_state=;"));
    assert!(clear_cookie.contains("Max-Age=0"));
    let redirect = cb_resp
        .0
        .headers()
        .get("Location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(redirect.starts_with("https://friendarazzi.app/anmeldung/oidc/?"));
    assert!(!redirect.contains("accessToken"));
    assert!(!redirect.contains("refreshToken"));
    let exchange_code = query_param(&redirect, "code").unwrap();

    let (st, session_body, cookie) = h
        .client
        .post_json_cookie(
            "/api/auth/oidc/exchange",
            json!({ "code": exchange_code }),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{session_body}");
    assert!(cookie.is_some());
    let lena_token = session_body["accessToken"].as_str().unwrap().to_owned();

    let (st, me) = h.client.get_json_auth("/api/benutzer", &lena_token).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["emailVerified"], true);
    assert_eq!(me["displayName"], "Lena OIDC");

    // 3. No silent email linking.
    let (reg_st, _, _) = h
        .client
        .post_json_cookie(
            "/api/registrierung",
            json!({ "eMailAdresse": "existing@example.at", "passwort": PASSWORT }),
            None,
        )
        .await;
    assert_eq!(reg_st, StatusCode::OK);
    let (conflict_loc, conflict_cookie) = start_login(&h, "google", None).await;
    let conflict_state = query_param(&conflict_loc, "state").unwrap();
    let conflict_nonce = query_param(&conflict_loc, "nonce").unwrap();
    idp.issued_by_code.lock().unwrap().insert(
        "g-conflict".to_owned(),
        StubIdTokenClaim {
            sub: "google-sub-conflict".to_owned(),
            email: "existing@example.at".to_owned(),
            email_verified: true,
            nonce: conflict_nonce,
            name: None,
            aud: "google-client-1".to_owned(),
        },
    );
    let conflict_cb = h
        .client
        .client()
        .get(format!(
            "/api/auth/oidc/google/callback?code=g-conflict&state={conflict_state}"
        ))
        .header("Cookie", &conflict_cookie)
        .send()
        .await;
    assert_eq!(conflict_cb.0.status(), StatusCode::FOUND);
    assert_eq!(
        query_param(
            conflict_cb
                .0
                .headers()
                .get("Location")
                .unwrap()
                .to_str()
                .unwrap(),
            "error"
        )
        .as_deref(),
        Some("email_conflict")
    );

    // 4. Apple form_post callback with user display name JSON.
    let (apple_loc, apple_cookie) = start_login(&h, "apple", None).await;
    assert!(apple_loc.contains("response_mode=form_post"));
    let apple_state = query_param(&apple_loc, "state").unwrap();
    let apple_nonce = query_param(&apple_loc, "nonce").unwrap();
    idp.issued_by_code.lock().unwrap().insert(
        "apple-code-1".to_owned(),
        StubIdTokenClaim {
            sub: "apple-sub-1".to_owned(),
            email: "xyz99@privaterelay.appleid.com".to_owned(),
            email_verified: true,
            nonce: apple_nonce,
            name: None,
            aud: "apple-client-1".to_owned(),
        },
    );
    let encoded_user =
        r#"%7B%22name%22%3A%7B%22firstName%22%3A%22Max%22%2C%22lastName%22%3A%22Muster%22%7D%7D"#;
    let apple_user = format!("code=apple-code-1&state={apple_state}&user={encoded_user}");
    let apple_cb = h
        .client
        .client()
        .post("/api/auth/oidc/apple/callback")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Cookie", &apple_cookie)
        .body(apple_user)
        .send()
        .await;
    assert_eq!(apple_cb.0.status(), StatusCode::FOUND);
    let apple_code = query_param(
        apple_cb
            .0
            .headers()
            .get("Location")
            .unwrap()
            .to_str()
            .unwrap(),
        "code",
    )
    .unwrap();
    let (st, apple_sess, _) = h
        .client
        .post_json_cookie(
            "/api/auth/oidc/exchange",
            json!({ "code": apple_code }),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let apple_token = apple_sess["accessToken"].as_str().unwrap().to_owned();
    let (_, apple_me) = h.client.get_json_auth("/api/benutzer", &apple_token).await;
    assert_eq!(apple_me["displayName"], "Max Muster");

    // 5. Authenticated login methods, last-method unlink guard, link, set initial password, unlink.
    let (st, methods) = h
        .client
        .get_json_auth("/api/konto/anmeldemethoden", &lena_token)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(methods["hasPassword"], false);
    let google_identity_id = methods["externalIdentities"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let del_last = h
        .client
        .client()
        .delete(format!("/api/konto/anmeldemethoden/{google_identity_id}"))
        .header("Authorization", format!("Bearer {lena_token}"))
        .send()
        .await;
    assert_eq!(del_last.0.status(), StatusCode::CONFLICT);

    let link_resp = h
        .client
        .client()
        .post("/api/konto/anmeldemethoden/authentik/start")
        .header("Authorization", format!("Bearer {lena_token}"))
        .header("Content-Type", "application/json")
        .body(json!({ "mode": "link" }).to_string())
        .send()
        .await;
    assert_eq!(link_resp.0.status(), StatusCode::OK);
    let link_cookie = extract_cookie_pair(
        link_resp
            .0
            .headers()
            .get("Set-Cookie")
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let link_start: Value =
        serde_json::from_slice(&link_resp.0.into_body().into_vec().await.unwrap()).unwrap();
    let link_url = link_start["authorizationUrl"].as_str().unwrap();
    let link_state = query_param(link_url, "state").unwrap();
    let link_nonce = query_param(link_url, "nonce").unwrap();
    idp.issued_by_code.lock().unwrap().insert(
        "link-code-1".to_owned(),
        StubIdTokenClaim {
            sub: "authentik-sub-lena".to_owned(),
            email: "lena.alt@example.at".to_owned(),
            email_verified: true,
            nonce: link_nonce,
            name: None,
            aud: "generic-client-1".to_owned(),
        },
    );
    let link_cb = h
        .client
        .client()
        .get(format!(
            "/api/auth/oidc/authentik/callback?code=link-code-1&state={link_state}"
        ))
        .header("Cookie", &link_cookie)
        .send()
        .await;
    assert_eq!(link_cb.0.status(), StatusCode::FOUND);
    let link_loc = link_cb
        .0
        .headers()
        .get("Location")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(link_loc.starts_with("https://friendarazzi.app/optionen/?"));
    assert_eq!(
        query_param(link_loc, "oidc_linked").as_deref(),
        Some("authentik")
    );

    let (st, _) = h
        .client
        .post_json_auth(
            "/api/konto/passwort",
            json!({ "passwort": PASSWORT }),
            &lena_token,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, pw_login, _) = h
        .client
        .post_json_cookie(
            "/api/anmeldung",
            json!({ "eMailAdresse": "lena.oidc@example.at", "passwort": PASSWORT }),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{pw_login}");

    let del_ok = h
        .client
        .client()
        .delete(format!("/api/konto/anmeldemethoden/{google_identity_id}"))
        .header("Authorization", format!("Bearer {lena_token}"))
        .send()
        .await;
    assert_eq!(del_ok.0.status(), StatusCode::OK);

    // 6. Failed deletion with bad reauthCode returns 401 WITHOUT clearing refresh cookie.
    let bad_del = h
        .client
        .client()
        .post("/api/benutzer/loeschung")
        .header("Authorization", format!("Bearer {apple_token}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "reauthCode": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "bestaetigt": true
            })
            .to_string(),
        )
        .send()
        .await;
    assert_eq!(bad_del.0.status(), StatusCode::UNAUTHORIZED);
    assert!(bad_del.0.headers().get("Set-Cookie").is_none());

    // 7. Passwordless Apple user deletes account via deleteReauth ceremony.
    let reauth_resp = h
        .client
        .client()
        .post("/api/konto/anmeldemethoden/apple/start")
        .header("Authorization", format!("Bearer {apple_token}"))
        .header("Content-Type", "application/json")
        .body(json!({ "mode": "deleteReauth" }).to_string())
        .send()
        .await;
    assert_eq!(reauth_resp.0.status(), StatusCode::OK);
    let reauth_cookie = extract_cookie_pair(
        reauth_resp
            .0
            .headers()
            .get("Set-Cookie")
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let reauth_start: Value =
        serde_json::from_slice(&reauth_resp.0.into_body().into_vec().await.unwrap()).unwrap();
    let reauth_url = reauth_start["authorizationUrl"].as_str().unwrap();
    let reauth_state = query_param(reauth_url, "state").unwrap();
    let reauth_nonce = query_param(reauth_url, "nonce").unwrap();
    idp.issued_by_code.lock().unwrap().insert(
        "apple-reauth".to_owned(),
        StubIdTokenClaim {
            sub: "apple-sub-1".to_owned(),
            email: "xyz99@privaterelay.appleid.com".to_owned(),
            email_verified: true,
            nonce: reauth_nonce,
            name: None,
            aud: "apple-client-1".to_owned(),
        },
    );
    let reauth_cb = h
        .client
        .client()
        .post("/api/auth/oidc/apple/callback")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Cookie", &reauth_cookie)
        .body(format!("code=apple-reauth&state={reauth_state}"))
        .send()
        .await;
    assert_eq!(reauth_cb.0.status(), StatusCode::FOUND);
    let reauth_code = query_param(
        reauth_cb
            .0
            .headers()
            .get("Location")
            .unwrap()
            .to_str()
            .unwrap(),
        "delete_reauth_code",
    )
    .unwrap();

    let ok_del = h
        .client
        .client()
        .post("/api/benutzer/loeschung")
        .header("Authorization", format!("Bearer {apple_token}"))
        .header("Content-Type", "application/json")
        .body(json!({ "reauthCode": reauth_code, "bestaetigt": true }).to_string())
        .send()
        .await;
    assert_eq!(ok_del.0.status(), StatusCode::OK);
    let cleared = ok_del
        .0
        .headers()
        .get("Set-Cookie")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(cleared.contains("Max-Age=0"));

    // 8. Callback throttling enforces 30 requests per 15 min per IP.
    let mut saw_429 = false;
    for _ in 0..35 {
        let resp = h
            .client
            .client()
            .get("/api/auth/oidc/google/callback?code=x&state=y")
            .send()
            .await;
        if resp.0.status() == StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
    }
    assert!(saw_429, "expected callback throttle to return 429");

    server_handle.abort();
}
