//! Shared `konto` cases, run twice: against the fakes and against SQLite.
//!
//! One case per acceptance criterion, phrased against the use cases rather than against a
//! repository, so a passing run says the product behaviour holds on this adapter — not
//! merely that a `SELECT` round-trips.

use std::net::{IpAddr, Ipv4Addr};

use chrono::Duration;
use friendarazzi_core::{
    application::AuthContext,
    domain::{
        BenachrichtigungArt, BenutzerId, EmailAdresse, GridSize, NeuerBenutzer, NonEmptyString,
        VisibilityMode,
        konto::{ACCESS_TOKEN_LIFETIME, KlartextPasswort, SecretToken, SessionId, TokenId},
    },
    ports::{RepositoryError, ThrottleKey},
    service::{
        Abmeldung, Anmeldung, BenutzerLöschen, CreateGame, EmailBestätigen, EmailBestätigenFehler,
        EmailBestätigungErneutSenden, EmailBestätigungSendenFehler, Erneuerung, GameUseCaseError,
        JoinGame, PasswortVergessen, PasswortWiederherstellen, Registrieren, RegistrierenFehler,
        SessionAusgestellt, StartDrafting, is_user_verified,
    },
};

use super::{
    super::base_app_builder,
    helpers::{FRONTEND_BASIS_URL, Harness, fremder_schluessel, pruefen, pruefen_mit},
};

const PASSWORT: &str = "korrekt-pferd-batterie";

fn throttle_key(ip: u8) -> ThrottleKey {
    ThrottleKey::ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, ip)))
}

fn passwort() -> KlartextPasswort {
    KlartextPasswort::neu(PASSWORT).expect("Testpasswort ist gültig")
}

fn passwort_wie(wert: &str) -> KlartextPasswort {
    KlartextPasswort::neu(wert).expect("Testpasswort ist gültig")
}

fn adresse(wert: &str) -> EmailAdresse {
    EmailAdresse::normalisiert(wert).expect("Testadresse ist gültig")
}

async fn harness() -> Harness {
    // No key registration: the session row itself carries the public key its access token
    // must verify against (AC-17).
    super::helpers::build(base_app_builder().await)
}

/// Single-step register and return `(session, mailed_token)` (leaves email unverified).
async fn registriere_unbestaetigt(
    harness: &Harness,
    email: &str,
    throttle_key: ThrottleKey,
) -> (SessionAusgestellt, SecretToken) {
    let session = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse(email),
                passwort: passwort(),
                display_name: None,
                throttle_key,
            },
        )
        .await
        .expect("single-step registration issues a session");
    let text = harness.letztes_token();
    let token = SecretToken::try_from(text.as_str()).expect("die Mail trägt ein SecretToken");
    (session, token)
}

/// Register in one step and confirm e-mail so existing AC tests have a verified user.
async fn registriere(harness: &Harness, email: &str) -> SessionAusgestellt {
    let (session, token) = registriere_unbestaetigt(harness, email, throttle_key(1)).await;
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token,
                throttle_key: throttle_key(1),
            },
        )
        .await
        .expect("email confirmation succeeds");
    session
}

async fn anmelden(harness: &Harness, email: &str) -> SessionAusgestellt {
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse(email),
                passwort: passwort(),
                throttle_key: throttle_key(2),
            },
        )
        .await
        .expect("login issues a session")
}

/// What the API will inject after decoding a bearer token.
fn auth_aus(ausgestellt: &SessionAusgestellt) -> AuthContext {
    AuthContext::Authenticated {
        benutzer_id: ausgestellt.benutzer.id(),
        session_id: ausgestellt.session_id,
    }
}

/// The message of an error report, whatever the use case's own error enum is.
fn text<E>(report: error_stack::Report<E>) -> String
where
    E: std::error::Error + Send + Sync + 'static,
{
    report.current_context().to_string()
}

// ---------------------------------------------------------------- Single-step registration & verification

#[test_log::test(pollster::test)]
async fn ac1_registrierung_in_einem_schritt_eroeffnet_session_und_sendet_bestaetigungsmail() {
    let harness = harness().await;

    let (ausgestellt, token) =
        registriere_unbestaetigt(&harness, "anna@muster.at", throttle_key(1)).await;

    assert_eq!(harness.mail().sent().len(), 1);
    assert_eq!(token.base64url().len(), 43);
    assert!(!ausgestellt.email_verified);
    assert_eq!(ausgestellt.claims.sub, ausgestellt.benutzer.id());
    assert_eq!(ausgestellt.claims.sid, ausgestellt.session_id);
    assert_eq!(ausgestellt.refresh_token.base64url().len(), 43);
}

#[test_log::test(pollster::test)]
async fn ac2_vergebene_adresse_wird_mit_konflikt_abgelehnt_und_mailt_nicht() {
    let harness = harness().await;
    registriere(&harness, "belegt@muster.at").await;
    harness.mail().clear();

    let err = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Registrieren {
                email: adresse("belegt@muster.at"),
                passwort: passwort(),
                display_name: None,
                throttle_key: throttle_key(3),
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(
        err.current_context(),
        RegistrierenFehler::EmailAlreadyTaken
    ));
    assert_eq!(text(err), "Diese E-Mail-Adresse ist bereits vergeben");
    assert!(harness.mail().sent().is_empty());
}

#[test_log::test(pollster::test)]
async fn ac4_email_bestaetigung_prueft_token_und_erlaubt_resend() {
    let harness = harness().await;
    let (ausgestellt, old_token) =
        registriere_unbestaetigt(&harness, "anna@muster.at", throttle_key(4)).await;

    // Unknown token fails cleanly without verifying the account.
    let err = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token: SecretToken::try_from("A".repeat(43).as_str()).unwrap(),
                throttle_key: throttle_key(5),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err.current_context(),
        EmailBestätigenFehler::InvalidLink
    ));

    // Resend invalidates old token and mails a fresh one.
    harness
        .app()
        .execute(auth_aus(&ausgestellt), EmailBestätigungErneutSenden)
        .await
        .expect("resend succeeds");
    let new_token =
        SecretToken::try_from(harness.letztes_token().as_str()).expect("fresh token mailed");
    assert_ne!(old_token.base64url(), new_token.base64url());

    let old_err = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token: old_token,
                throttle_key: throttle_key(7),
            },
        )
        .await;
    assert!(old_err.is_err(), "superseded token must fail");

    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token: new_token.clone(),
                throttle_key: throttle_key(8),
            },
        )
        .await
        .expect("fresh token confirms address");

    let reuse = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token: new_token.clone(),
                throttle_key: throttle_key(9),
            },
        )
        .await;
    assert!(matches!(
        reuse.unwrap_err().current_context(),
        EmailBestätigenFehler::InvalidLink
    ));

    // Row was deleted on spend rather than retained with spent_at.
    let remaining = harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async move |ctx| {
            let uow = ctx.enter().await?;
            let rows = uow
                .bestätigungen()
                .find_by_email(&adresse("anna@muster.at"))
                .await?;
            uow.rollback().await?;
            Ok(rows.len())
        })
        .await
        .unwrap();
    assert_eq!(remaining, 0);

    // Resending after verification returns BereitsBestätigt (409).
    let already = harness
        .app()
        .execute(auth_aus(&ausgestellt), EmailBestätigungErneutSenden)
        .await
        .unwrap_err();
    assert!(matches!(
        already.current_context(),
        EmailBestätigungSendenFehler::AlreadyVerified
    ));
}

#[test_log::test(pollster::test)]
async fn unverified_user_allowed_one_game_blocked_on_second_until_verified() {
    let harness = harness().await;
    let (session, token) =
        registriere_unbestaetigt(&harness, "trial@muster.at", throttle_key(11)).await;
    let auth = auth_aus(&session);

    // Unverified user suppresses game-event emails, then enables them once verified.
    assert!(
        !session
            .benutzer
            .allows_email(BenachrichtigungArt::SpielGestartet, session.email_verified)
    );

    // 1st game creation succeeds.
    harness
        .app()
        .execute(
            auth,
            CreateGame {
                title: NonEmptyString::neu("Erste Runde").unwrap(),
                grid_size: GridSize::Three,
                visibility_mode: VisibilityMode::LiveFeed,
            },
        )
        .await
        .expect("unverified player can create 1 game");

    // 2nd game create & join fail with EmailVerificationRequired.
    let err = harness
        .app()
        .execute(
            auth,
            CreateGame {
                title: NonEmptyString::neu("Zweite Runde").unwrap(),
                grid_size: GridSize::Three,
                visibility_mode: VisibilityMode::LiveFeed,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err.current_context(),
        GameUseCaseError::EmailVerificationRequired
    ));

    // Verified host creates a game; unverified player cannot join a second game.
    let host = registriere(&harness, "host-other@muster.at").await;
    let host_game = harness
        .app()
        .execute(
            auth_aus(&host),
            CreateGame {
                title: NonEmptyString::neu("Fremde Runde").unwrap(),
                grid_size: GridSize::Three,
                visibility_mode: VisibilityMode::LiveFeed,
            },
        )
        .await
        .unwrap();
    let join_err = harness
        .app()
        .execute(
            auth,
            JoinGame {
                invite_code: host_game.invite_code().clone(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        join_err.current_context(),
        GameUseCaseError::EmailVerificationRequired
    ));

    // Joining a non-Lobby game returns Conflict (state checked before quota).
    let guest_a = registriere(&harness, "guest-a@muster.at").await;
    let guest_b = registriere(&harness, "guest-b@muster.at").await;
    for guest in [&guest_a, &guest_b] {
        harness
            .app()
            .execute(
                auth_aus(guest),
                JoinGame {
                    invite_code: host_game.invite_code().clone(),
                },
            )
            .await
            .unwrap();
    }
    harness
        .app()
        .execute(
            auth_aus(&host),
            StartDrafting {
                game_id: host_game.id(),
            },
        )
        .await
        .unwrap();
    let non_lobby_err = harness
        .app()
        .execute(
            auth,
            JoinGame {
                invite_code: host_game.invite_code().clone(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        non_lobby_err.current_context(),
        GameUseCaseError::Conflict
    ));

    // Create a fresh lobby, confirm email -> limit lifts permanently and game emails re-enable.
    let open_lobby = harness
        .app()
        .execute(
            auth_aus(&host),
            CreateGame {
                title: NonEmptyString::neu("Offene Lobby").unwrap(),
                grid_size: GridSize::Three,
                visibility_mode: VisibilityMode::LiveFeed,
            },
        )
        .await
        .unwrap();
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token,
                throttle_key: throttle_key(12),
            },
        )
        .await
        .unwrap();

    harness
        .app()
        .execute(
            auth,
            JoinGame {
                invite_code: open_lobby.invite_code().clone(),
            },
        )
        .await
        .expect("verified user can join a second game");
}

#[test_log::test(pollster::test)]
async fn password_reset_verifies_unverified_konto_and_deletes_confirmations() {
    let harness = harness().await;
    let (session, confirm_token) =
        registriere_unbestaetigt(&harness, "reset-verify@muster.at", throttle_key(25)).await;
    let auth = auth_aus(&session);
    harness.mail().clear();

    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortVergessen {
                email: adresse("reset-verify@muster.at"),
                throttle_key: throttle_key(26),
            },
        )
        .await
        .unwrap();
    let reset_token = SecretToken::try_from(harness.letztes_token().as_str()).unwrap();
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortWiederherstellen {
                token: reset_token,
                neues_passwort: passwort_wie("neues-sicheres-passwort"),
            },
        )
        .await
        .unwrap();

    let verified = harness
        .app()
        .execute_fn::<_, _, RepositoryError>(auth, async move |ctx| {
            let uow = ctx.enter().await?;
            let user = uow.benutzer().find_by_id(session.benutzer.id()).await?;
            let v = is_user_verified(&uow, &user).await?;
            uow.rollback().await?;
            Ok(v)
        })
        .await
        .unwrap();
    assert!(verified);

    let confirm_err = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            EmailBestätigen {
                token: confirm_token,
                throttle_key: throttle_key(27),
            },
        )
        .await;
    assert!(confirm_err.is_err());
}

// ------------------------------------------------------------------------- AC-5, AC-6

#[test_log::test(pollster::test)]
async fn ac5_anmeldung_eröffnet_eine_gültige_session() {
    let harness = harness().await;
    registriere(&harness, "anna@muster.at").await;

    let ausgestellt = anmelden(&harness, "anna@muster.at").await;

    let geprüft = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, ausgestellt.claims.clone()),
        )
        .await
        .expect("ein frisches Access-Token wird akzeptiert");

    assert_eq!(geprüft, auth_aus(&ausgestellt));
}

#[test_log::test(pollster::test)]
async fn ac6_falsches_passwort_und_unbekannte_adresse_sind_ununterscheidbar() {
    let harness = harness().await;
    registriere(&harness, "anna@muster.at").await;

    let falsch = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("anna@muster.at"),
                passwort: passwort_wie("falsches-passwort"),
                throttle_key: throttle_key(10),
            },
        )
        .await;
    let unbekannt = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("niemand@muster.at"),
                passwort: passwort(),
                throttle_key: throttle_key(11),
            },
        )
        .await;

    assert_eq!(
        text(falsch.unwrap_err()),
        text(unbekannt.unwrap_err()),
        "die Antwort darf die Existenz der Adresse nicht verraten"
    );

    // A token naming a session that does not exist is refused, never accepted.
    assert!(
        harness
            .app()
            .execute(
                AuthContext::Anonymous,
                pruefen(
                    &harness,
                    friendarazzi_core::domain::konto::AccessTokenClaims {
                        sub: BenutzerId(uuid::Uuid::nil()),
                        sid: SessionId(uuid::Uuid::nil()),
                        iss: "friendarazzi.app".into(),
                        aud: "friendarazzi-api".into(),
                        iat: harness.jetzt(),
                        exp: harness.jetzt() + ACCESS_TOKEN_LIFETIME,
                        jti: TokenId(uuid::Uuid::nil()),
                    }
                )
            )
            .await
            .is_err()
    );
}

// ------------------------------------------------------------------------- AC-7, AC-8

#[test_log::test(pollster::test)]
async fn ac7_erneuerung_rotiert_und_das_alte_access_token_lebt_weiter() {
    let harness = harness().await;
    let alt = registriere(&harness, "anna@muster.at").await;

    let neu = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Erneuerung {
                refresh_token: alt.refresh_token.clone(),
                throttle_key: throttle_key(12),
            },
        )
        .await
        .expect("die Erneuerung liefert ein neues Paar");

    assert_ne!(
        neu.refresh_token.base64url().as_str(),
        alt.refresh_token.base64url().as_str()
    );

    // The pre-rotation access token still works: only revocation ends it (AC-9, AC-17).
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, alt.claims.clone()),
        )
        .await
        .expect("das alte Access-Token bleibt bis zum Ablauf gültig");

    // The new one works as well.
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, neu.claims.clone()),
        )
        .await
        .expect("das neue Access-Token ist gültig");
}

#[test_log::test(pollster::test)]
async fn ac8_verbrauchtes_refresh_token_wird_abgelehnt_und_beendet_die_familie() {
    let harness = harness().await;
    let alt = registriere(&harness, "anna@muster.at").await;

    let neu = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Erneuerung {
                refresh_token: alt.refresh_token.clone(),
                throttle_key: throttle_key(13),
            },
        )
        .await
        .expect("erste Erneuerung gelingt");

    // Replay of the spent token: refused, and treated as theft.
    let replay = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Erneuerung {
                refresh_token: alt.refresh_token.clone(),
                throttle_key: throttle_key(14),
            },
        )
        .await;
    assert!(replay.is_err());

    // The family is now revoked, so even the successor is unusable.
    let nachfolger = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Erneuerung {
                refresh_token: neu.refresh_token.clone(),
                throttle_key: throttle_key(15),
            },
        )
        .await;
    assert!(
        nachfolger.is_err(),
        "ein Replay beendet die ganze Session-Familie"
    );
}

#[test_log::test(pollster::test)]
async fn ac8_abgelaufenes_refresh_token_wird_abgelehnt() {
    let harness = harness().await;
    let alt = registriere(&harness, "anna@muster.at").await;

    harness.vorspulen(Duration::days(31));

    let erneuerung = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Erneuerung {
                refresh_token: alt.refresh_token.clone(),
                throttle_key: throttle_key(16),
            },
        )
        .await;
    assert!(erneuerung.is_err(), "ein Monat ist das Ende der Sitzung");
}

// ------------------------------------------------------------------------- AC-9

#[test_log::test(pollster::test)]
async fn ac9_abmeldung_widerruft_und_das_access_token_fällt_sofort() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    harness
        .app()
        .execute(auth_aus(&ausgestellt), Abmeldung)
        .await
        .expect("die Abmeldung gelingt");

    let danach = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, ausgestellt.claims.clone()),
        )
        .await;
    assert!(
        danach.is_err(),
        "ein widerrufenes Sitzungs-Token ist sofort ungültig, auch unverbraucht"
    );
}

// ------------------------------------------------------------------------ AC-10, AC-11

#[test_log::test(pollster::test)]
async fn ac10_wiederherstellung_antwortet_für_jede_adresse_gleich() {
    let harness = harness().await;
    registriere(&harness, "anna@muster.at").await;
    harness.mail().clear();

    let bekannt = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortVergessen {
                email: adresse("anna@muster.at"),
                throttle_key: throttle_key(17),
            },
        )
        .await;
    let unbekannt = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortVergessen {
                email: adresse("niemand@muster.at"),
                throttle_key: throttle_key(18),
            },
        )
        .await;

    assert!(bekannt.is_ok());
    assert!(unbekannt.is_ok());
    assert_eq!(
        harness.mail().sent().len(),
        1,
        "nur ein vorhandenes Konto bekommt Mail"
    );
}

#[test_log::test(pollster::test)]
async fn ac11_neues_passwort_beendet_alle_sessions_und_ist_einmalig() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;
    harness.mail().clear();

    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortVergessen {
                email: adresse("anna@muster.at"),
                throttle_key: throttle_key(19),
            },
        )
        .await
        .expect("die Wiederherstellung wird angefordert");
    let token = SecretToken::try_from(harness.letztes_token().as_str())
        .expect("die Mail trägt ein SecretToken");

    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortWiederherstellen {
                token: token.clone(),
                neues_passwort: passwort_wie("ein-ganz-neues-passwort"),
            },
        )
        .await
        .expect("das neue Passwort wird gesetzt");

    // Every session ended, including the access token issued before.
    let alte_session = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, ausgestellt.claims.clone()),
        )
        .await;
    assert!(alte_session.is_err(), "alle Sitzungen sind beendet");

    // Single use.
    let zweiter = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            PasswortWiederherstellen {
                token,
                neues_passwort: passwort_wie("noch-ein-passwort"),
            },
        )
        .await;
    assert!(
        zweiter.is_err(),
        "das Wiederherstellungs-Token ist einmalig"
    );

    // The new Passwort is what logs in now.
    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("anna@muster.at"),
                passwort: passwort_wie("ein-ganz-neues-passwort"),
                throttle_key: throttle_key(20),
            },
        )
        .await
        .expect("das neue Passwort gilt");
}

// ------------------------------------------------------------------------ AC-12, AC-13

#[test_log::test(pollster::test)]
async fn ac12_löschung_entfernt_identität_und_gibt_die_adresse_frei() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    harness
        .app()
        .execute(
            auth_aus(&ausgestellt),
            BenutzerLöschen {
                passwort: Some(passwort()),
                reauth_code: None,
                bestätigt: true,
            },
        )
        .await
        .expect("die Löschung gelingt");

    let anmeldung = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("anna@muster.at"),
                passwort: passwort(),
                throttle_key: throttle_key(21),
            },
        )
        .await;
    assert!(
        anmeldung.is_err(),
        "die alten Zugangsdaten gelten nicht mehr"
    );

    // The freed address can register again (rule 8).
    registriere(&harness, "anna@muster.at").await;
}

#[test_log::test(pollster::test)]
async fn ac12_löschung_ohne_bestätigung_oder_mit_falschem_passwort_scheitert() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    let ohne_flag = harness
        .app()
        .execute(
            auth_aus(&ausgestellt),
            BenutzerLöschen {
                passwort: Some(passwort()),
                reauth_code: None,
                bestätigt: false,
            },
        )
        .await;
    assert!(ohne_flag.is_err());

    let falsch = harness
        .app()
        .execute(
            auth_aus(&ausgestellt),
            BenutzerLöschen {
                passwort: Some(passwort_wie("falsch-falsch")),
                reauth_code: None,
                bestätigt: true,
            },
        )
        .await;
    assert!(falsch.is_err());

    harness
        .app()
        .execute(
            AuthContext::Anonymous,
            Anmeldung {
                email: adresse("anna@muster.at"),
                passwort: passwort(),
                throttle_key: throttle_key(24),
            },
        )
        .await
        .expect("der Benutzer existiert weiterhin");
}

// ------------------------------------------------------------------------------- AC-17

/// AC-17: a token is checked against the public key stored **on its own session row**.
///
/// Deleting the row is not a way out either: an unknown `sid` is a 401, never a 500 and
/// never an implicit acceptance.
#[test_log::test(pollster::test)]
async fn ac17_unbekannte_session_wird_abgelehnt() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    let mut claims = ausgestellt.claims.clone();
    claims.sid = SessionId(uuid::Uuid::new_v4());

    let danach = harness
        .app()
        .execute(AuthContext::Anonymous, pruefen(&harness, claims))
        .await;
    assert!(danach.is_err(), "eine unbekannte Sitzung ist ein 401");
}

/// A signature that is well-formed but was made by another key does not verify against
/// the public key the row carries.
#[test_log::test(pollster::test)]
async fn ac17_fremder_schlüssel_passt_nicht_zur_session_zeile() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    let fremd = fremder_schluessel();
    let danach = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen_mit(&fremd, ausgestellt.claims.clone()),
        )
        .await;
    assert!(
        danach.is_err(),
        "die Signatur muss zum gespeicherten public_key passen"
    );
}

#[test_log::test(pollster::test)]
async fn ac17_widerrufene_session_wird_trotz_gültigem_schlüssel_abgelehnt() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    harness
        .app()
        .execute(auth_aus(&ausgestellt), Abmeldung)
        .await
        .expect("abgemeldet");

    let danach = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, ausgestellt.claims.clone()),
        )
        .await;
    assert!(
        danach.is_err(),
        "ein widerrufenes Sitzungs-Token ist ein 401, auch mit gültiger Signatur"
    );
}

// ------------------------------------------------------------------------------- AC-18

#[test_log::test(pollster::test)]
async fn ac18_abgelaufenes_access_token_wird_abgelehnt() {
    let harness = harness().await;
    let ausgestellt = registriere(&harness, "anna@muster.at").await;

    harness.vorspulen(ACCESS_TOKEN_LIFETIME + Duration::minutes(5));

    let danach = harness
        .app()
        .execute(
            AuthContext::Anonymous,
            pruefen(&harness, ausgestellt.claims.clone()),
        )
        .await;
    assert!(danach.is_err(), "nach 24 Stunden ist das Token abgelaufen");
}

// ------------------------------------------------------------------------------ AC-19

#[test_log::test(pollster::test)]
async fn ac19_die_mail_trägt_einen_aufrufbaren_link() {
    let harness = harness().await;

    registriere_unbestaetigt(&harness, "anna@muster.at", throttle_key(40)).await;

    let mail = harness.mail().single();
    assert_eq!(mail.betreff(), "Bestätige deine E-Mail-Adresse");
    let text = mail.text(FRONTEND_BASIS_URL);
    assert!(
        text.contains("https://friendarazzi.app/registrierung/bestaetigen?token="),
        "die Mail trägt den Frontend-Link: {text}"
    );
    assert_eq!(mail.empfänger.as_ref(), "anna@muster.at");
}
// ------------------------------------------------------ repository contract

/// The reference contract every repository follows: `update` writes a whole row back and
/// bumps the version **in place**, `delete` takes the aggregate as it was loaded. A stale
/// version is a conflict in both directions, which is what keeps two writers from silently
/// overwriting or deleting each other's change.
#[test_log::test(pollster::test)]
async fn speicher_vertrag_aktualisiert_die_version_und_schuetzt_das_loeschen() {
    let harness = harness().await;

    let (benutzer_id, geladen) = harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async |ctx| {
            let uow = ctx.enter().await?;
            let erstellt = uow
                .benutzer()
                .create(NeuerBenutzer::registrierung(
                    adresse("unbestätigt@muster.at"),
                    ctx.clock().now(),
                ))
                .await?;
            let geladen = uow.benutzer().find_by_id(erstellt.id()).await?;
            uow.commit().await?;
            Ok((erstellt.id(), geladen))
        })
        .await
        .expect("ein Benutzer wird angelegt und zurückgelesen");

    let mut zu_aktualisieren = geladen.clone();
    zu_aktualisieren.award_gold_medal();
    harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async |ctx| {
            let uow = ctx.enter().await?;
            uow.benutzer().update(&mut zu_aktualisieren).await?;
            uow.commit().await
        })
        .await
        .expect("eine Domain-Mutation wird zurückgeschrieben");

    assert_eq!(
        zu_aktualisieren.v(),
        geladen.v() + 1,
        "update hebt die Version des Aufrufers in place an"
    );

    // Writing the same row again at its now-stale version is a conflict, not a rewrite.
    let mut veraltet = geladen.clone();
    veraltet.award_gold_medal();
    let zweiter_schreibversuch = harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async |ctx| {
            let uow = ctx.enter().await?;
            let ergebnis = uow.benutzer().update(&mut veraltet).await;
            uow.finish(ergebnis, RepositoryError::Unknown).await
        })
        .await;
    assert!(
        matches!(
            zweiter_schreibversuch.unwrap_err().current_context(),
            RepositoryError::VersionMismatch { .. }
        ),
        "eine veraltete Version wird abgelehnt"
    );

    // A delete that carries the stale row is refused; the fresh row deletes.
    let veraltetes_loeschen = harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async |ctx| {
            let uow = ctx.enter().await?;
            let ergebnis = uow.benutzer().delete(geladen.clone()).await;
            uow.finish(ergebnis, RepositoryError::Unknown).await
        })
        .await;
    assert!(
        matches!(
            veraltetes_loeschen.unwrap_err().current_context(),
            RepositoryError::VersionMismatch { .. }
        ),
        "delete prüft die Version des übergebenen Aggregats"
    );

    harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async |ctx| {
            let uow = ctx.enter().await?;
            uow.benutzer().delete(zu_aktualisieren).await?;
            uow.commit().await
        })
        .await
        .expect("die aktuelle Version löscht die Zeile");

    let nachher = harness
        .app()
        .execute_fn::<_, _, RepositoryError>(AuthContext::Anonymous, async |ctx| {
            let uow = ctx.enter().await?;
            let ergebnis = uow.benutzer().find_by_id(benutzer_id).await;
            uow.commit().await?;
            Ok(ergebnis)
        })
        .await
        .expect("die Suche läuft");
    assert!(
        nachher.is_err(),
        "die gelöschte Zeile ist danach nicht mehr auffindbar"
    );
}
