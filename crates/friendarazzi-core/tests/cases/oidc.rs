use friendarazzi_core::{
    application::AuthContext,
    domain::{
        EmailAdresse, NonEmptyString,
        konto::{
            KlartextPasswort, OidcFlowMode, OidcProviderDescriptor, OidcProviderId,
            OidcProviderKind, SecretToken, VerifiedOidcIdentity,
        },
    },
    ports::{OidcClientError, RepositoryError},
    service::{
        Anmeldung, BenutzerLöschen, BenutzerLöschenFehler, OidcCallbackErrorReason,
        OidcCallbackOutcome, OidcCompleteCallback, OidcExchangeCodeForSession, OidcStartAuth,
        OidcUseCaseError, PasswortErstmaligSetzen, PasswortErstmaligSetzenFehler, Registrieren,
        UnlinkExternalIdentity, is_user_verified,
    },
};

use crate::base_app_builder;

use super::helpers::{Harness, TEST_PASSWORT, build};

fn ip(last: u8) -> std::net::IpAddr {
    std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, last))
}

async fn harness_with_providers() -> Harness {
    let h = build(base_app_builder().await);
    h.oidc().set_providers(vec![
        OidcProviderDescriptor {
            id: OidcProviderId::parse("google").unwrap(),
            kind: OidcProviderKind::Google,
            display_name: "Google".to_owned(),
        },
        OidcProviderDescriptor {
            id: OidcProviderId::parse("apple").unwrap(),
            kind: OidcProviderKind::Apple,
            display_name: "Apple".to_owned(),
        },
        OidcProviderDescriptor {
            id: OidcProviderId::parse("sso").unwrap(),
            kind: OidcProviderKind::Generic,
            display_name: "Corp SSO".to_owned(),
        },
    ]);
    h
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

#[test_log::test(pollster::test)]
async fn oidc_first_login_attaches_fk_deletes_state_and_code_on_spend() {
    let h = harness_with_providers().await;
    let google = OidcProviderId::parse("google").unwrap();
    let client_ip = ip(1);

    let started = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcStartAuth {
                provider_id: google.clone(),
                mode: OidcFlowMode::Login,
                return_to: Some("/games".to_owned()),
                client_ip,
            },
        )
        .await
        .unwrap();
    let state = query_param(&started.authorization_url, "state").unwrap();
    let state_hash = SecretToken::try_from(state.as_str()).unwrap().hash();

    h.oidc().stub_exchange(
        "auth-code-1",
        Ok(VerifiedOidcIdentity {
            provider_id: google.clone(),
            subject: "sub-google-1".to_owned(),
            email: Some(EmailAdresse::normalisiert("mia@example.at").unwrap()),
            email_verified: true,
            display_name: Some("Mia".to_owned()),
        }),
    );

    // Login CSRF: missing or wrong binding token returns InvalidState WITHOUT burning state.
    let bad_binding = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google.clone(),
                code: Some("auth-code-1".to_owned()),
                state: Some(state.clone()),
                binding_token: Some(SecretToken::random().unwrap().base64url().to_string()),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        bad_binding,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Login,
            reason: OidcCallbackErrorReason::InvalidState,
        }
    );
    let missing_binding = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google.clone(),
                code: Some("auth-code-1".to_owned()),
                state: Some(state.clone()),
                binding_token: None,
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        missing_binding,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Login,
            reason: OidcCallbackErrorReason::InvalidState,
        }
    );

    // Victim completes with the matching binding token.
    let callback = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google,
                code: Some("auth-code-1".to_owned()),
                state: Some(state),
                binding_token: Some(started.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    let OidcCallbackOutcome::LoginCode {
        code: exchange_code,
        return_to,
    } = callback
    else {
        panic!("expected LoginCode, got {callback:?}");
    };
    assert_eq!(return_to.as_deref(), Some("/games"));

    // auth_state row is deleted on spend.
    let state_gone = h
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async move |ctx| {
            let uow = ctx.enter().await?;
            let found = uow.oidc_auth_states().find_by_state_hash(&state_hash).await;
            uow.rollback().await?;
            Ok(matches!(
                found.unwrap_err().current_context(),
                RepositoryError::NotFound
            ))
        })
        .await
        .unwrap();
    assert!(state_gone);

    let exchange_hash = SecretToken::try_from(exchange_code.as_str())
        .unwrap()
        .hash();
    let session = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcExchangeCodeForSession {
                code: SecretToken::try_from(exchange_code.as_str()).unwrap(),
                client_ip,
            },
        )
        .await
        .unwrap();
    assert!(session.email_verified);
    assert_eq!(session.benutzer.display_name().as_str(), "Mia");
    assert!(session.benutzer.google_oidc_id().is_some());

    // exchange_code row is deleted on spend; replay fails with InvalidCode.
    let code_gone = h
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async move |ctx| {
            let uow = ctx.enter().await?;
            let found = uow
                .oidc_exchange_codes()
                .find_by_code_hash(&exchange_hash)
                .await;
            uow.rollback().await?;
            Ok(matches!(
                found.unwrap_err().current_context(),
                RepositoryError::NotFound
            ))
        })
        .await
        .unwrap();
    assert!(code_gone);

    let replay = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcExchangeCodeForSession {
                code: SecretToken::try_from(exchange_code.as_str()).unwrap(),
                client_ip,
            },
        )
        .await;
    assert!(matches!(
        replay.unwrap_err().current_context(),
        OidcUseCaseError::InvalidCode
    ));

    // No password Konto row exists; is_user_verified returns true via Google FK.
    let (konten_count, verified) = h
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async move |ctx| {
            let uow = ctx.enter().await?;
            let count = uow
                .konten()
                .find_by_benutzer(session.benutzer.id())
                .await?
                .len();
            let verified = is_user_verified(&uow, &session.benutzer).await?;
            uow.rollback().await?;
            Ok((count, verified))
        })
        .await
        .unwrap();
    assert_eq!(konten_count, 0);
    assert!(verified);
}

#[test_log::test(pollster::test)]
async fn oidc_login_never_silently_links_existing_email_and_rejects_unverified_email() {
    let h = harness_with_providers().await;
    let client_ip = ip(2);

    h.app()
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: EmailAdresse::normalisiert("lena@example.at").unwrap(),
                passwort: KlartextPasswort::neu(TEST_PASSWORT).unwrap(),
                display_name: Some(NonEmptyString::neu("Lena").unwrap()),
                throttle_key: friendarazzi_core::ports::ThrottleKey::ip(client_ip),
            },
        )
        .await
        .unwrap();

    let google = OidcProviderId::parse("google").unwrap();
    let started = h
        .app()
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
    let state = query_param(&started.authorization_url, "state").unwrap();

    h.oidc().stub_exchange(
        "auth-code-conflict",
        Ok(VerifiedOidcIdentity {
            provider_id: google.clone(),
            subject: "sub-lena".to_owned(),
            email: Some(EmailAdresse::normalisiert("lena@example.at").unwrap()),
            email_verified: true,
            display_name: Some("Lena OIDC".to_owned()),
        }),
    );

    let callback = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google.clone(),
                code: Some("auth-code-conflict".to_owned()),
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
        callback,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Login,
            reason: OidcCallbackErrorReason::EmailConflict {
                provider_id: google.clone(),
            },
        }
    );

    // Unverified or missing email on first-time signup returns EmailNotVerified.
    let s2 = h
        .app()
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
    h.oidc().stub_exchange(
        "unverified-email",
        Ok(VerifiedOidcIdentity {
            provider_id: google.clone(),
            subject: "sub-unver".to_owned(),
            email: Some(EmailAdresse::normalisiert("unver@example.at").unwrap()),
            email_verified: false,
            display_name: None,
        }),
    );
    let unver_cb = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google.clone(),
                code: Some("unverified-email".to_owned()),
                state: query_param(&s2.authorization_url, "state"),
                binding_token: Some(s2.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        unver_cb,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Login,
            reason: OidcCallbackErrorReason::EmailNotVerified,
        }
    );

    // Transport error maps gracefully to ExchangeFailed.
    let s3 = h
        .app()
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
    h.oidc()
        .stub_exchange("bad-token", Err(OidcClientError::InvalidIdToken));
    let fail_cb = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: google,
                code: Some("bad-token".to_owned()),
                state: query_param(&s3.authorization_url, "state"),
                binding_token: Some(s3.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        fail_cb,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Login,
            reason: OidcCallbackErrorReason::ExchangeFailed,
        }
    );
}

#[test_log::test(pollster::test)]
async fn apple_repeat_login_password_setup_unlink_duplicate_and_delete_guards() {
    let h = harness_with_providers().await;
    let apple = OidcProviderId::parse("apple").unwrap();
    let client_ip = ip(3);

    // 1. First Apple login sets apple_oidc_id FK.
    let started = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcStartAuth {
                provider_id: apple.clone(),
                mode: OidcFlowMode::Login,
                return_to: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    h.oidc().stub_exchange(
        "apple-code-1",
        Ok(VerifiedOidcIdentity {
            provider_id: apple.clone(),
            subject: "sub-apple-1".to_owned(),
            email: Some(EmailAdresse::normalisiert("relay123@privaterelay.appleid.com").unwrap()),
            email_verified: true,
            display_name: None,
        }),
    );
    let cb = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: apple.clone(),
                code: Some("apple-code-1".to_owned()),
                state: query_param(&started.authorization_url, "state"),
                binding_token: Some(started.binding_token),
                provider_error: None,
                display_name_hint: Some("Max".to_owned()),
                client_ip,
            },
        )
        .await
        .unwrap();
    let OidcCallbackOutcome::LoginCode { code, .. } = cb else {
        panic!("expected LoginCode");
    };
    let session = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcExchangeCodeForSession {
                code: SecretToken::try_from(code.as_str()).unwrap(),
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(session.benutzer.display_name().as_str(), "Max");
    assert!(session.benutzer.apple_oidc_id().is_some());

    // 2. Repeat Apple login with email: None succeeds because identity already exists.
    let repeat_start = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcStartAuth {
                provider_id: apple.clone(),
                mode: OidcFlowMode::Login,
                return_to: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    h.oidc().stub_exchange(
        "apple-repeat",
        Ok(VerifiedOidcIdentity {
            provider_id: apple.clone(),
            subject: "sub-apple-1".to_owned(),
            email: None,
            email_verified: false,
            display_name: None,
        }),
    );
    let repeat_cb = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: apple.clone(),
                code: Some("apple-repeat".to_owned()),
                state: query_param(&repeat_start.authorization_url, "state"),
                binding_token: Some(repeat_start.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert!(matches!(repeat_cb, OidcCallbackOutcome::LoginCode { .. }));

    let caller = AuthContext::Authenticated {
        benutzer_id: session.benutzer.id(),
        session_id: session.session_id,
    };
    let benutzer_id = session.benutzer.id();
    let apple_identity_id = session.benutzer.apple_oidc_id().unwrap();

    // 3. Linking a second Apple identity for the same Benutzer fails with AlreadyLinked.
    let dup_link_start = h
        .app()
        .execute(
            caller,
            OidcStartAuth {
                provider_id: apple.clone(),
                mode: OidcFlowMode::Link { benutzer_id },
                return_to: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    h.oidc().stub_exchange(
        "apple-other-sub",
        Ok(VerifiedOidcIdentity {
            provider_id: apple.clone(),
            subject: "sub-apple-different".to_owned(),
            email: Some(EmailAdresse::normalisiert("other@privaterelay.appleid.com").unwrap()),
            email_verified: true,
            display_name: None,
        }),
    );
    let dup_link_cb = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: apple.clone(),
                code: Some("apple-other-sub".to_owned()),
                state: query_param(&dup_link_start.authorization_url, "state"),
                binding_token: Some(dup_link_start.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        dup_link_cb,
        OidcCallbackOutcome::Failed {
            mode: OidcFlowMode::Link { benutzer_id },
            reason: OidcCallbackErrorReason::AlreadyLinked,
        }
    );

    // 4. Unlinking the only method fails cleanly.
    let unlink_err = h
        .app()
        .execute(
            caller,
            UnlinkExternalIdentity {
                identity_id: apple_identity_id,
            },
        )
        .await;
    assert!(matches!(
        unlink_err.unwrap_err().current_context(),
        OidcUseCaseError::LastLoginMethod
    ));

    // 5. Re-auth deletion rejects mutually present password + reauth_code.
    let reauth_start = h
        .app()
        .execute(
            caller,
            OidcStartAuth {
                provider_id: apple.clone(),
                mode: OidcFlowMode::DeleteReauth { benutzer_id },
                return_to: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    h.oidc().stub_exchange(
        "apple-reauth-code",
        Ok(VerifiedOidcIdentity {
            provider_id: apple.clone(),
            subject: "sub-apple-1".to_owned(),
            email: None,
            email_verified: false,
            display_name: None,
        }),
    );
    let reauth_cb = h
        .app()
        .execute(
            AuthContext::Anonymous,
            OidcCompleteCallback {
                provider_id: apple,
                code: Some("apple-reauth-code".to_owned()),
                state: query_param(&reauth_start.authorization_url, "state"),
                binding_token: Some(reauth_start.binding_token),
                provider_error: None,
                display_name_hint: None,
                client_ip,
            },
        )
        .await
        .unwrap();
    let OidcCallbackOutcome::DeleteReauthCode { code: reauth_code } = reauth_cb else {
        panic!("expected DeleteReauthCode");
    };

    let both_err = h
        .app()
        .execute(
            caller,
            BenutzerLöschen {
                passwort: Some(KlartextPasswort::neu(TEST_PASSWORT).unwrap()),
                reauth_code: Some(SecretToken::try_from(reauth_code.as_str()).unwrap()),
                bestätigt: true,
            },
        )
        .await;
    assert!(matches!(
        both_err.unwrap_err().current_context(),
        BenutzerLöschenFehler::UngültigeAnfrage
    ));

    // 6. Setting initial password marks new Konto verified so unlinking Apple stays verified.
    h.app()
        .execute(
            caller,
            PasswortErstmaligSetzen {
                neues_passwort: KlartextPasswort::neu(TEST_PASSWORT).unwrap(),
            },
        )
        .await
        .unwrap();
    let dup_pw = h
        .app()
        .execute(
            caller,
            PasswortErstmaligSetzen {
                neues_passwort: KlartextPasswort::neu(TEST_PASSWORT).unwrap(),
            },
        )
        .await;
    assert!(matches!(
        dup_pw.unwrap_err().current_context(),
        PasswortErstmaligSetzenFehler::PasswortBereitsVorhanden
    ));

    h.app()
        .execute(
            caller,
            UnlinkExternalIdentity {
                identity_id: apple_identity_id,
            },
        )
        .await
        .unwrap();

    let (apple_fk_cleared, still_verified) = h
        .app()
        .execute_fn::<_, _, RepositoryError>(caller, async move |ctx| {
            let uow = ctx.enter().await?;
            let user = uow.benutzer().find_by_id(benutzer_id).await?;
            let verified = is_user_verified(&uow, &user).await?;
            uow.rollback().await?;
            Ok((user.apple_oidc_id().is_none(), verified))
        })
        .await
        .unwrap();
    assert!(apple_fk_cleared);
    assert!(still_verified);

    // Password login works after unlinking Apple.
    h.app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: EmailAdresse::normalisiert("relay123@privaterelay.appleid.com").unwrap(),
                passwort: KlartextPasswort::neu(TEST_PASSWORT).unwrap(),
                throttle_key: friendarazzi_core::ports::ThrottleKey::ip(client_ip),
            },
        )
        .await
        .unwrap();

    // Delete account with valid reauth code (deletes code on spend and detaches FKs).
    h.app()
        .execute(
            caller,
            BenutzerLöschen {
                passwort: None,
                reauth_code: Some(SecretToken::try_from(reauth_code.as_str()).unwrap()),
                bestätigt: true,
            },
        )
        .await
        .unwrap();
}
