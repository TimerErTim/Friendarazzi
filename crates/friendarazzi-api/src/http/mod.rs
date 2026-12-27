//! The HTTP edge: one thin `#[OpenApi]` wrapper over [`FriendarazziAppApi`].

use std::sync::{Arc, RwLock, atomic::AtomicBool};

use error_stack::ResultExt;
use friendarazzi_core::{
    App, ResultReport,
    application::AuthContext,
    domain::{BenachrichtigungId, BenutzerId, BoardTileId, GameId, konto::ExternalIdentityId},
    service::{
        AbmeldungFehler, BenutzerLöschenFehler, CaptureUseCaseError, OidcCallbackErrorReason,
        OidcCallbackOutcome, OidcUseCaseError, PasswortWiederherstellenFehler, ProfileUseCaseError,
    },
};
use poem::web::RealIp;
use poem_openapi::{
    Multipart, Object, OpenApi, OpenApiService, ServerObject, Tags,
    param::{Cookie, Path, Query},
    payload::{Form, Json},
    types::multipart::Upload,
};
use uuid::Uuid;

mod auth;
mod cookie;
mod extractors;
mod health;
pub mod jwt;
mod responses;
use extractors::*;
pub use responses::*;

use crate::{
    api::{
        FriendarazziAppApi,
        requests::{
            AnmeldungRequest, BenutzerLoeschungRequest, CreateGameRequest, EmailBestaetigenRequest,
            JoinGameRequest, OidcExchangeRequest, PasswortVergessenRequest,
            PasswortWiederherstellenRequest, RegistrierungRequest, SaveDraftPromptsRequest,
            SetGameWatchRequest, SetInitialPasswordRequest, StartOidcAccountActionRequest,
            StartOidcLoginRequest, UnsubscribeNotificationRequest, UpdateGameSettingsRequest,
            UpdateNotificationPreferencesRequest, UpdateProfileRequest,
        },
    },
    schema::{
        AuthenticatedBenutzer, BuildVersion, CaptureOutcome, GameDetail, GameInvitePreview,
        GameSummary, LoginMethodsResponse, MailHealth, NotificationPreferences, NotificationsInbox,
        OidcProvidersResponse, Ok, StarterDeck, UnsubscribeOutcome, UserGallery, UserProfile,
    },
};

/// The sections the published API is grouped into.
#[derive(Tags)]
pub enum ApiTag {
    /// Friendarazzi game lobbies, drafting, and active play.
    Games,
    /// Photo proof uploads and media streaming.
    Captures,
    /// Player profiles, Gold Medals, and photo galleries.
    Profiles,
    /// In-app notifications and email opt-out preferences.
    Notifications,
    /// Curated Quick-Start starter decks.
    Decks,
    /// Registration, sign-in, session, password recovery, and account settings.
    Konto,
    /// Liveness of the service.
    Betrieb,
}

/// Multipart form payload containing a single uploaded photo file.
#[derive(Multipart)]
pub struct PhotoUploadMultipart {
    /// Uploaded image file (JPEG, PNG, or WebP).
    pub file: Upload,
}

/// Form payload received from Apple Sign In (`response_mode=form_post`).
#[derive(Debug, Clone, Object, serde::Deserialize)]
pub struct OidcCallbackForm {
    /// Authorization code from the external OIDC provider.
    #[serde(default)]
    pub code: Option<String>,
    /// Single-use anti-CSRF state value.
    #[serde(default)]
    pub state: Option<String>,
    /// Optional OAuth error code reported by the provider.
    #[serde(default)]
    pub error: Option<String>,
    /// Optional Apple initial login `user` JSON payload carrying the display name.
    #[serde(default)]
    pub user: Option<String>,
}

pub struct FriendarazziApiSpec {
    app_api: FriendarazziAppApi,
    frontend_base_url: String,
    mail_health: Arc<RwLock<MailHealth>>,
    mail_probe_running: Arc<AtomicBool>,
}

impl FriendarazziApiSpec {
    pub fn new(app_api: FriendarazziAppApi, frontend_base_url: impl Into<String>) -> Self {
        Self {
            app_api,
            frontend_base_url: frontend_base_url.into().trim_end_matches('/').to_owned(),
            mail_health: Arc::default(),
            mail_probe_running: Arc::default(),
        }
    }
}

impl From<FriendarazziAppApi> for FriendarazziApiSpec {
    fn from(app_api: FriendarazziAppApi) -> Self {
        Self::new(app_api, "")
    }
}

impl From<App> for FriendarazziApiSpec {
    fn from(app: App) -> Self {
        Self::new(FriendarazziAppApi::new(app), "")
    }
}

#[OpenApi]
impl FriendarazziApiSpec {
    /// Report that the service is up.
    ///
    /// Returns `OK` when the service is running.
    #[oai(path = "/health", method = "get", tag = "ApiTag::Betrieb")]
    async fn health(&self) -> Json<String> {
        Json("OK".to_string())
    }

    /// Report the latest result from the mail relay check.
    ///
    /// The response describes the latest probe result, or `Unknown` before the first probe.
    #[oai(path = "/health/mail", method = "get", tag = "ApiTag::Betrieb")]
    async fn health_mail(&self) -> Json<MailHealth> {
        Json(self.mail_health())
    }

    /// Report the service build identity.
    ///
    /// Returns the package version, compile-time UTC build timestamp, and optional build commit.
    #[oai(path = "/version", method = "get", tag = "ApiTag::Betrieb")]
    async fn version(&self) -> Json<BuildVersion> {
        Json(FriendarazziAppApi::build_version())
    }

    // ------------------------------------------------------------------ decks

    /// List curated Quick-Start starter decks.
    ///
    /// Returns themed prompt collections used during the drafting phase.
    #[oai(path = "/decks", method = "get", tag = "ApiTag::Decks")]
    async fn decks_list(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> TypicalJsonResponse<Vec<StarterDeck>> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.decks_list(auth).await.into()
    }

    // ------------------------------------------------------------------ games

    /// List all games the caller participates in.
    ///
    /// Sorted newest first, including active lobbies, ongoing hunts, and completed games.
    #[oai(path = "/games", method = "get", tag = "ApiTag::Games")]
    async fn games_list(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> TypicalJsonResponse<Vec<GameSummary>> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.games_list(auth).await.into()
    }

    /// Create a new Friendarazzi game lobby.
    ///
    /// The caller becomes the host and first player of the lobby.
    #[oai(path = "/games", method = "post", tag = "ApiTag::Games")]
    async fn game_create(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        body: Json<CreateGameRequest>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.game_create(auth, body.0).await.into()
    }

    /// Look up a safe public game preview by invite code.
    ///
    /// Used by `/join` invite links to preview lobby details before signing in or joining.
    #[oai(
        path = "/games/by-code/:invite_code",
        method = "get",
        tag = "ApiTag::Games"
    )]
    async fn game_by_invite_code(
        &self,
        real_ip: RealIp,
        invite_code: Path<String>,
    ) -> TypicalJsonResponse<GameInvitePreview> {
        self.app_api
            .game_by_invite_code(invite_code.0, client_ip_key(real_ip))
            .await
            .into()
    }

    /// Join an existing game lobby using its invite code.
    ///
    /// Joining an already-joined lobby is idempotent and returns the game state.
    #[oai(path = "/games/join", method = "post", tag = "ApiTag::Games")]
    async fn game_join(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        body: Json<JoinGameRequest>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.game_join(auth, body.0).await.into()
    }

    /// Read full adaptive state for a game.
    ///
    /// Adapts payload contents to the game's current status and visibility mode.
    #[oai(path = "/games/:game_id", method = "get", tag = "ApiTag::Games")]
    async fn game_detail(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_detail(auth, GameId(game_id.0))
            .await
            .into()
    }

    /// Update lobby settings before drafting begins.
    ///
    /// Host only; allows configuring title, grid size, and visibility mode.
    #[oai(
        path = "/games/:game_id/settings",
        method = "put",
        tag = "ApiTag::Games"
    )]
    async fn game_update_settings(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
        body: Json<UpdateGameSettingsRequest>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_update_settings(auth, GameId(game_id.0), body.0)
            .await
            .into()
    }

    /// Transition a game from Lobby to Drafting.
    ///
    /// Host only; requires at least 3 players in the lobby.
    #[oai(
        path = "/games/:game_id/start-drafting",
        method = "post",
        tag = "ApiTag::Games"
    )]
    async fn game_start_drafting(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_start_drafting(auth, GameId(game_id.0))
            .await
            .into()
    }

    /// Save or replace the caller's draft prompts for a game.
    ///
    /// Rejects self-targeted prompts and resets the caller's draft lock.
    #[oai(
        path = "/games/:game_id/prompts",
        method = "put",
        tag = "ApiTag::Games"
    )]
    async fn game_save_prompts(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
        body: Json<SaveDraftPromptsRequest>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_save_prompts(auth, GameId(game_id.0), body.0)
            .await
            .into()
    }

    /// Mark the caller ready during drafting and start the shared 60-second countdown once all players lock.
    ///
    /// Validates equal-distribution quotas and begins the 60-second pre-game grace period once every player is ready.
    #[oai(
        path = "/games/:game_id/prompts/lock",
        method = "post",
        tag = "ApiTag::Games"
    )]
    async fn game_lock_prompts(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_lock_prompts(auth, GameId(game_id.0))
            .await
            .into()
    }

    /// Withdraw the caller's readiness lock before play starts and cancel any pending countdown.
    ///
    /// Preserves the caller's saved prompts so they can edit again before locking back in.
    #[oai(
        path = "/games/:game_id/prompts/unlock",
        method = "post",
        tag = "ApiTag::Games"
    )]
    async fn game_unlock_prompts(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_unlock_prompts(auth, GameId(game_id.0))
            .await
            .into()
    }

    /// Watch or unwatch a game's notifications.
    ///
    /// Sets whether the authenticated participant receives in-app and email notifications for a game.
    #[oai(path = "/games/:game_id/watch", method = "put", tag = "ApiTag::Games")]
    async fn game_set_watch(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
        body: Json<SetGameWatchRequest>,
    ) -> TypicalJsonResponse<GameDetail> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .game_set_watch(auth, GameId(game_id.0), body.0)
            .await
            .into()
    }

    // ------------------------------------------------------------------ captures & media

    /// Upload photo proof for a tile on the caller's Bingo board.
    ///
    /// Compresses the photo, generates a 64px blurred teaser, evaluates Bingo win atomically, and awards a Gold Medal on victory.
    #[oai(
        path = "/games/:game_id/tiles/:tile_id/capture",
        method = "post",
        tag = "ApiTag::Captures"
    )]
    async fn capture_submit(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        game_id: Path<Uuid>,
        tile_id: Path<Uuid>,
        multipart: PhotoUploadMultipart,
    ) -> TypicalJsonResponse<CaptureOutcome> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        let bytes = match multipart
            .file
            .into_vec()
            .await
            .change_context(CaptureUseCaseError::InvalidImage)
        {
            Ok(b) => b,
            Err(err) => {
                return TypicalJsonResponse::from(Err(err));
            }
        };
        self.app_api
            .capture_submit(auth, GameId(game_id.0), BoardTileId(tile_id.0), bytes)
            .await
            .into()
    }

    /// Retrieve an uploaded capture photo, blurred teaser, or user avatar.
    ///
    /// Enforces game membership and visibility-mode rules before streaming the image.
    #[oai(path = "/media/:storage_key", method = "get", tag = "ApiTag::Captures")]
    async fn media_get(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        storage_key: Path<String>,
    ) -> StreamImageResponse {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.media_get(auth, storage_key.0).await.into()
    }

    // ------------------------------------------------------------------ profiles & galleries

    /// Read a user's public profile, Gold Medals, and statistics.
    ///
    /// Returns rank titles unlocked by Gold Medals and lifetime capture counts.
    #[oai(path = "/users/:user_id", method = "get", tag = "ApiTag::Profiles")]
    async fn profile_get(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        user_id: Path<Uuid>,
    ) -> TypicalJsonResponse<UserProfile> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .profile_get(auth, BenutzerId(user_id.0))
            .await
            .into()
    }

    /// Read a user's Caught and Captured photo galleries grouped by game.
    ///
    /// Respects active visibility mode restrictions so undercover captures are never leaked early.
    #[oai(
        path = "/users/:user_id/gallery",
        method = "get",
        tag = "ApiTag::Profiles"
    )]
    async fn user_gallery(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        user_id: Path<Uuid>,
    ) -> TypicalJsonResponse<UserGallery> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .user_gallery(auth, BenutzerId(user_id.0))
            .await
            .into()
    }

    /// Update the authenticated caller's display name and equipped rank title.
    ///
    /// Rejects locked rank titles.
    #[oai(path = "/profil", method = "put", tag = "ApiTag::Profiles")]
    async fn profile_update(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        body: Json<UpdateProfileRequest>,
    ) -> TypicalJsonResponse<UserProfile> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.profile_update(auth, body.0).await.into()
    }

    /// Upload and set the authenticated caller's avatar image.
    ///
    /// Normalizes the image to a 400x400 WebP stored in the object store.
    #[oai(path = "/profil/avatar", method = "post", tag = "ApiTag::Profiles")]
    async fn profile_upload_avatar(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        multipart: PhotoUploadMultipart,
    ) -> TypicalJsonResponse<UserProfile> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        let bytes = match multipart
            .file
            .into_vec()
            .await
            .change_context(ProfileUseCaseError::BadRequest)
        {
            Ok(b) => b,
            Err(err) => {
                return TypicalJsonResponse::from(Err(err));
            }
        };
        self.app_api.profile_upload_avatar(auth, bytes).await.into()
    }

    // ------------------------------------------------------------------ konto

    /// Register in a single step and issue an active session immediately.
    ///
    /// Creates an unverified account (1-game trial limit) and sends a verification email asynchronously.
    #[oai(path = "/registrierung", method = "post", tag = "ApiTag::Konto")]
    async fn registrieren(
        &self,
        real_ip: RealIp,
        body: Json<RegistrierungRequest>,
    ) -> NewSessionResponse {
        NewSessionResponse::from(
            self.app_api
                .registrieren(body.0, client_ip_key(real_ip))
                .await
                .map(|ausgestellt| {
                    jwt::encode_session(ausgestellt, self.app_api.inner_app().signing.as_ref())
                        .expect("the JOSE header serialises")
                }),
        )
    }

    /// Confirm ownership of an e-mail address using the mailed verification token.
    ///
    /// Lifts the unverified 1-game trial limit and enables game-event emails according to preferences.
    #[oai(
        path = "/konto/email/bestaetigen",
        method = "post",
        tag = "ApiTag::Konto"
    )]
    async fn email_bestaetigen(
        &self,
        real_ip: RealIp,
        body: Json<EmailBestaetigenRequest>,
    ) -> UncachedJsonResponse<Ok> {
        UncachedJsonResponse::from(
            self.app_api
                .email_bestätigen(body.0, client_ip_key(real_ip))
                .await
                .map(|()| Ok { ok: true }),
        )
    }

    /// Resend the e-mail verification link to the authenticated unverified Benutzer.
    ///
    /// Throttled per authenticated user to prevent confirmation mail abuse.
    #[oai(
        path = "/konto/email/bestaetigung-erneut",
        method = "post",
        tag = "ApiTag::Konto"
    )]
    async fn email_bestaetigung_erneut_senden(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> UncachedJsonResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        UncachedJsonResponse::from(
            self.app_api
                .email_bestätigung_erneut_senden(auth)
                .await
                .map(|()| Ok { ok: true }),
        )
    }

    /// Sign in with e-mail address and password.
    ///
    /// Returns the new session credentials.
    #[oai(path = "/anmeldung", method = "post", tag = "ApiTag::Konto")]
    async fn anmelden(&self, real_ip: RealIp, body: Json<AnmeldungRequest>) -> NewSessionResponse {
        NewSessionResponse::from(
            self.app_api
                .anmelden(body.0, client_ip_key(real_ip))
                .await
                .map(|ausgestellt| {
                    jwt::encode_session(ausgestellt, self.app_api.inner_app().signing.as_ref())
                        .expect("the JOSE header serialises")
                }),
        )
    }

    /// Renew the current session.
    ///
    /// Returns a new session when the refresh token is valid.
    #[oai(path = "/session/erneuern", method = "post", tag = "ApiTag::Konto")]
    async fn session_erneuern(
        &self,
        real_ip: RealIp,
        #[oai(name = "__Host-friendarazzi_refresh")] refresh: Cookie<Option<String>>,
    ) -> NewSessionResponse {
        let ergebnis = self
            .app_api
            .session_erneuern(refresh.0.unwrap_or_default(), client_ip_key(real_ip))
            .await;
        NewSessionResponse::from(ergebnis.map(|ausgestellt| {
            jwt::encode_session(ausgestellt, self.app_api.inner_app().signing.as_ref())
                .expect("the JOSE header serialises")
        }))
    }

    /// End the current session.
    ///
    /// The current session is ended.
    #[oai(path = "/session/abmelden", method = "post", tag = "ApiTag::Konto")]
    async fn abmelden(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> EndSessionResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        let ergebnis: ResultReport<(), AbmeldungFehler> = self.app_api.abmelden(auth).await;
        EndSessionResponse::from(ergebnis.map(|()| Ok { ok: true }))
    }

    /// Request a password reset mail for an e-mail address.
    ///
    /// Returns the same response whether the address belongs to an account or not.
    #[oai(path = "/passwort/vergessen", method = "post", tag = "ApiTag::Konto")]
    async fn passwort_vergessen(
        &self,
        real_ip: RealIp,
        body: Json<PasswortVergessenRequest>,
    ) -> UncachedJsonResponse<Ok> {
        UncachedJsonResponse::from(
            self.app_api
                .passwort_vergessen(body.0, client_ip_key(real_ip))
                .await
                .map(|()| Ok { ok: true }),
        )
    }

    /// Set a new password from a mailed reset token.
    ///
    /// The reset token can be used once. All existing sessions end when the password changes.
    #[oai(
        path = "/passwort/wiederherstellen",
        method = "post",
        tag = "ApiTag::Konto"
    )]
    async fn passwort_wiederherstellen(
        &self,
        body: Json<PasswortWiederherstellenRequest>,
    ) -> EndSessionResponse<Ok> {
        let ergebnis: ResultReport<(), PasswortWiederherstellenFehler> =
            self.app_api.passwort_wiederherstellen(body.0).await;
        EndSessionResponse::from(ergebnis.map(|()| Ok { ok: true }))
    }

    /// Read the authenticated caller, including profile summary and Gold Medals.
    ///
    /// Requires a valid sign-in.
    #[oai(path = "/benutzer", method = "get", tag = "ApiTag::Konto")]
    async fn benutzer_anzeigen(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> UncachedJsonResponse<AuthenticatedBenutzer> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        UncachedJsonResponse::from(self.app_api.benutzer_anzeigen(auth).await)
    }

    /// Delete the caller's own Benutzer.
    ///
    /// The caller confirms deletion by re-entering their password or supplying a fresh OIDC re-authentication code.
    #[oai(path = "/benutzer/loeschung", method = "post", tag = "ApiTag::Konto")]
    async fn benutzer_löschen(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        body: Json<BenutzerLoeschungRequest>,
    ) -> EndSessionOnSuccessResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        let ergebnis: ResultReport<(), BenutzerLöschenFehler> =
            self.app_api.benutzer_löschen(auth, body.0).await;
        EndSessionOnSuccessResponse::from(ergebnis.map(|()| Ok { ok: true }))
    }

    /// List configured external OpenID Connect identity providers.
    ///
    /// Returns only the providers enabled in this deployment so clients can show sign-in buttons dynamically.
    #[oai(path = "/auth/providers", method = "get", tag = "ApiTag::Konto")]
    async fn auth_providers(&self) -> TypicalJsonResponse<OidcProvidersResponse> {
        TypicalJsonResponse::Ok(Json(self.app_api.oidc_providers().await))
    }

    /// Start an unauthenticated OIDC sign-in flow.
    ///
    /// Creates single-use PKCE/state/nonce material, sets a browser-binding cookie, and returns the provider URL.
    #[oai(
        path = "/auth/oidc/:provider/start",
        method = "post",
        tag = "ApiTag::Konto"
    )]
    async fn oidc_start_login(
        &self,
        real_ip: RealIp,
        provider: Path<String>,
        body: Json<StartOidcLoginRequest>,
    ) -> OidcStartResponse {
        self.app_api
            .oidc_start_login(&provider.0, body.0, client_ip(real_ip))
            .await
            .into()
    }

    /// Complete an OIDC redirect callback via query parameters.
    ///
    /// Validates browser binding and single-use state, verifies ID token claims, and redirects to the frontend with a 120s opaque code.
    #[oai(
        path = "/auth/oidc/:provider/callback",
        method = "get",
        tag = "ApiTag::Konto"
    )]
    async fn oidc_callback_get(
        &self,
        real_ip: RealIp,
        #[oai(name = "__Host-friendarazzi_oidc_state")] state_cookie: Cookie<Option<String>>,
        provider: Path<String>,
        code: Query<Option<String>>,
        state: Query<Option<String>>,
        error: Query<Option<String>>,
    ) -> OidcCallbackRedirectResponse {
        let redirect = self
            .app_api
            .oidc_complete_callback(
                &provider.0,
                code.0,
                state.0,
                state_cookie.0,
                error.0,
                None,
                client_ip(real_ip),
            )
            .await
            .map(|outcome| oidc_outcome_redirect(&self.frontend_base_url, outcome));
        redirect.into()
    }

    /// Complete an Apple Sign In OIDC form_post callback.
    ///
    /// Accepts form-encoded authorization parameters from Apple, verifies the ID token, and redirects to the frontend with a 120s opaque code.
    #[oai(
        path = "/auth/oidc/:provider/callback",
        method = "post",
        tag = "ApiTag::Konto"
    )]
    async fn oidc_callback_post(
        &self,
        real_ip: RealIp,
        #[oai(name = "__Host-friendarazzi_oidc_state")] state_cookie: Cookie<Option<String>>,
        provider: Path<String>,
        body: Form<OidcCallbackForm>,
    ) -> OidcCallbackRedirectResponse {
        let display_name_hint = body
            .0
            .user
            .as_deref()
            .and_then(parse_apple_user_display_name);
        let redirect = self
            .app_api
            .oidc_complete_callback(
                &provider.0,
                body.0.code,
                body.0.state,
                state_cookie.0,
                body.0.error,
                display_name_hint,
                client_ip(real_ip),
            )
            .await
            .map(|outcome| oidc_outcome_redirect(&self.frontend_base_url, outcome));
        redirect.into()
    }

    /// Exchange a short-lived single-use OIDC callback code for a session.
    ///
    /// Issues a new access token and refresh cookie when the code is valid and unused.
    #[oai(path = "/auth/oidc/exchange", method = "post", tag = "ApiTag::Konto")]
    async fn oidc_exchange(
        &self,
        real_ip: RealIp,
        body: Json<OidcExchangeRequest>,
    ) -> NewSessionResponse {
        let ergebnis = self.app_api.oidc_exchange(body.0, client_ip(real_ip)).await;
        NewSessionResponse::from(ergebnis.map(|ausgestellt| {
            jwt::encode_session(ausgestellt, self.app_api.inner_app().signing.as_ref())
                .expect("the JOSE header serialises")
        }))
    }

    /// List password and linked OIDC login methods for the signed-in caller.
    ///
    /// Shows whether a local password exists alongside linked external provider identities.
    #[oai(path = "/konto/anmeldemethoden", method = "get", tag = "ApiTag::Konto")]
    async fn login_methods(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> UncachedJsonResponse<LoginMethodsResponse> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        UncachedJsonResponse::from(self.app_api.login_methods(auth).await)
    }

    /// Start an authenticated OIDC ceremony to link a provider or re-authenticate deletion.
    ///
    /// Returns the provider authorization URL so the browser can redirect while bearing its access token beforehand.
    #[oai(
        path = "/konto/anmeldemethoden/:provider/start",
        method = "post",
        tag = "ApiTag::Konto"
    )]
    async fn oidc_start_account_action(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        real_ip: RealIp,
        provider: Path<String>,
        body: Json<StartOidcAccountActionRequest>,
    ) -> OidcStartResponse {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .oidc_start_account_action(auth, &provider.0, body.0, client_ip(real_ip))
            .await
            .into()
    }

    /// Remove a linked external OIDC identity from the signed-in caller.
    ///
    /// Refuses with a conflict status if removing the last remaining login method.
    #[oai(
        path = "/konto/anmeldemethoden/:identity_id",
        method = "delete",
        tag = "ApiTag::Konto"
    )]
    async fn unlink_external_identity(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        identity_id: Path<Uuid>,
    ) -> TypicalJsonResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        let ergebnis: ResultReport<(), OidcUseCaseError> = self
            .app_api
            .unlink_external_identity(auth, ExternalIdentityId(identity_id.0))
            .await;
        TypicalJsonResponse::from(ergebnis.map(|()| Ok { ok: true }))
    }

    /// Set an initial password on a passwordless OIDC account.
    ///
    /// Fails with a conflict status if the account already has a password credential.
    #[oai(path = "/konto/passwort", method = "post", tag = "ApiTag::Konto")]
    async fn set_initial_password(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        body: Json<SetInitialPasswordRequest>,
    ) -> TypicalJsonResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        TypicalJsonResponse::from(
            self.app_api
                .set_initial_password(auth, body.0)
                .await
                .map(|()| Ok { ok: true }),
        )
    }

    // ------------------------------------------------------------------ notifications

    /// List in-app notifications.
    ///
    /// Returns the authenticated caller's inbox newest first together with the unread count.
    #[oai(path = "/notifications", method = "get", tag = "ApiTag::Notifications")]
    async fn notifications_list(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> TypicalJsonResponse<NotificationsInbox> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.notifications_list(auth).await.into()
    }

    /// Mark a notification as read.
    ///
    /// Marks one notification in the authenticated caller's inbox as read idempotently.
    #[oai(
        path = "/notifications/:notification_id/read",
        method = "post",
        tag = "ApiTag::Notifications"
    )]
    async fn notification_mark_read(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        notification_id: Path<Uuid>,
    ) -> TypicalJsonResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .notification_mark_read(auth, BenachrichtigungId(notification_id.0))
            .await
            .map(|()| Ok { ok: true })
            .into()
    }

    /// Mark all notifications as read.
    ///
    /// Marks every unread notification in the authenticated caller's inbox as read.
    #[oai(
        path = "/notifications/read-all",
        method = "post",
        tag = "ApiTag::Notifications"
    )]
    async fn notifications_mark_all_read(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> TypicalJsonResponse<Ok> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .notifications_mark_all_read(auth)
            .await
            .map(|()| Ok { ok: true })
            .into()
    }

    /// Read notification preferences.
    ///
    /// Returns the caller's account-wide game watch default and per-event email opt-out settings.
    #[oai(
        path = "/notifications/preferences",
        method = "get",
        tag = "ApiTag::Notifications"
    )]
    async fn notification_preferences_get(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
    ) -> TypicalJsonResponse<NotificationPreferences> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api.notification_preferences_get(auth).await.into()
    }

    /// Update notification preferences.
    ///
    /// Updates the caller's default game watch preference and per-event email opt-out toggles.
    #[oai(
        path = "/notifications/preferences",
        method = "put",
        tag = "ApiTag::Notifications"
    )]
    async fn notification_preferences_update(
        &self,
        #[oai(name = "Authorization")] authorization: RequiredBearerAuthorization,
        body: Json<UpdateNotificationPreferencesRequest>,
    ) -> TypicalJsonResponse<NotificationPreferences> {
        let auth = self
            .auth_context(authorization.0.as_deref())
            .await
            .unwrap_or(AuthContext::Anonymous);
        self.app_api
            .notification_preferences_update(auth, body.0)
            .await
            .into()
    }

    /// Unsubscribe via email token.
    ///
    /// Applies an expiring persisted unsubscribe token for one notification email type without login.
    #[oai(
        path = "/notifications/unsubscribe",
        method = "post",
        tag = "ApiTag::Notifications"
    )]
    async fn notification_unsubscribe(
        &self,
        body: Json<UnsubscribeNotificationRequest>,
    ) -> UncachedJsonResponse<UnsubscribeOutcome> {
        UncachedJsonResponse::from(self.app_api.notification_unsubscribe(body.0).await)
    }
}

fn oidc_outcome_redirect(base_url: &str, outcome: OidcCallbackOutcome) -> OidcCallbackRedirect {
    // Preserve the browser's state cookie on InvalidState so forged bounces cannot DoS real flows.
    let clear_state_cookie = !matches!(
        &outcome,
        OidcCallbackOutcome::Failed {
            reason: OidcCallbackErrorReason::InvalidState,
            ..
        }
    );
    let location = match outcome {
        OidcCallbackOutcome::LoginCode { code, return_to } => {
            let mut params = vec![("code", code.as_str())];
            if let Some(next_path) = return_to.as_deref() {
                params.push(("next", next_path));
            }
            build_redirect(base_url, "/anmeldung/oidc/", &params)
        }
        OidcCallbackOutcome::Linked { provider_id } => build_redirect(
            base_url,
            "/optionen/",
            &[("oidc_linked", provider_id.as_str())],
        ),
        OidcCallbackOutcome::DeleteReauthCode { code } => build_redirect(
            base_url,
            "/optionen/",
            &[("delete_reauth_code", code.as_str())],
        ),
        OidcCallbackOutcome::Failed { mode, reason } => {
            let (code, provider) = match &reason {
                OidcCallbackErrorReason::InvalidState => ("invalid_state", None),
                OidcCallbackErrorReason::ProviderMismatch => ("provider_mismatch", None),
                OidcCallbackErrorReason::Cancelled => ("cancelled", None),
                OidcCallbackErrorReason::MissingCode => ("missing_code", None),
                OidcCallbackErrorReason::EmailNotVerified => ("email_not_verified", None),
                OidcCallbackErrorReason::ExchangeFailed => ("exchange_failed", None),
                OidcCallbackErrorReason::EmailConflict { provider_id } => {
                    ("email_conflict", Some(provider_id.as_str()))
                }
                OidcCallbackErrorReason::AlreadyLinked => ("already_linked", None),
                OidcCallbackErrorReason::ReauthMismatch => ("reauth_mismatch", None),
            };
            match mode {
                friendarazzi_core::domain::konto::OidcFlowMode::Login => {
                    let mut params = vec![("error", code)];
                    if let Some(p) = provider {
                        params.push(("provider", p));
                    }
                    build_redirect(base_url, "/anmeldung/oidc/", &params)
                }
                friendarazzi_core::domain::konto::OidcFlowMode::Link { .. }
                | friendarazzi_core::domain::konto::OidcFlowMode::DeleteReauth { .. } => {
                    build_redirect(base_url, "/optionen/", &[("oidc_error", code)])
                }
            }
        }
    };
    OidcCallbackRedirect {
        location,
        clear_state_cookie,
    }
}

fn build_redirect(base_url: &str, path: &str, params: &[(&str, &str)]) -> String {
    let mut url = String::from(base_url.trim_end_matches('/'));
    url.push_str(path);
    if !params.is_empty() {
        url.push('?');
        for (idx, (key, value)) in params.iter().enumerate() {
            if idx > 0 {
                url.push('&');
            }
            push_percent_encoded(&mut url, key);
            url.push('=');
            push_percent_encoded(&mut url, value);
        }
    }
    url
}

fn push_percent_encoded(out: &mut String, raw: &str) {
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
}

fn parse_apple_user_display_name(raw_json: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct AppleName {
        #[serde(rename = "firstName")]
        first_name: Option<String>,
        #[serde(rename = "lastName")]
        last_name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct AppleUser {
        name: Option<AppleName>,
    }
    let parsed: AppleUser = serde_json::from_str(raw_json).ok()?;
    let name = parsed.name?;
    let parts: Vec<&str> = [name.first_name.as_deref(), name.last_name.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

pub fn openapi_service(
    app: App,
    frontend_base_url: impl Into<String>,
    server_urls: impl IntoIterator<Item = impl Into<ServerObject>>,
) -> OpenApiService<FriendarazziApiSpec, ()> {
    openapi_service_from_api(FriendarazziAppApi::new(app), frontend_base_url, server_urls)
}

pub fn openapi_service_from_api(
    app_api: FriendarazziAppApi,
    frontend_base_url: impl Into<String>,
    server_urls: impl IntoIterator<Item = impl Into<ServerObject>>,
) -> OpenApiService<FriendarazziApiSpec, ()> {
    let build = FriendarazziAppApi::build_version();
    let mut service = OpenApiService::new(
        FriendarazziApiSpec::new(app_api, frontend_base_url),
        "Friendarazzi API",
        build.version,
    )
    .summary("Social photo-hunting Bingo API: lobbies, drafting, captures, and galleries.")
    .description(include_str!("README.md"));
    for server_url in server_urls {
        service = service.server(server_url);
    }
    service
}
