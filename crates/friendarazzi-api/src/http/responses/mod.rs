use std::time::Duration;

use error_stack::Report;
use friendarazzi_core::{
    ResultReport, ThreadSafeError, domain::konto::OIDC_AUTH_STATE_LIFETIME, ports::ObjectStream,
    service::OidcStarted,
};
use futures::StreamExt;
use http::StatusCode;
use poem::{Body, IntoResponse, Response};
use poem_openapi::{
    ApiResponse,
    payload::{Json, Payload, PlainText},
    registry::{MetaSchema, MetaSchemaRef},
    types::ToJSON,
};

use crate::{
    errors::{
        BadGatewayError, HttpStatusMapping, InternalServerError, StructuredError,
        status_from_report,
    },
    http::cookie::{CookieConfig, SameSite, clear_cookie_header, set_cookie_header},
    schema::OidcAuthorizationRedirect,
};

mod session;
pub use session::*;

/// Never store an auth response.
const NO_STORE: &str = "no-store";

/// Cookie binding an in-flight OIDC state to the browser that started the flow.
///
/// `SameSite=None` is required so Apple Sign In's cross-site `form_post` callback carries it.
pub const OIDC_STATE_COOKIE: &str = "__Host-friendarazzi_oidc_state";

fn oidc_state_cookie_config() -> CookieConfig {
    CookieConfig {
        path: Some("/".to_owned()),
        secure: true,
        http_only: true,
        same_site: SameSite::None,
        max_age: Some(
            OIDC_AUTH_STATE_LIFETIME
                .to_std()
                .unwrap_or_else(|_| Duration::from_secs(600)),
        ),
        ..Default::default()
    }
}

#[derive(ApiResponse)]
pub enum TypicalJsonResponse<T: ToJSON> {
    #[oai(status = 200)]
    Ok(Json<T>),
    #[oai(status_range = "4XX")]
    ClientError(StatusCode, Json<StructuredError>),
    #[oai(status = 500)]
    InternalError(PlainText<InternalServerError>),
}

impl<T: ToJSON, C: ThreadSafeError + HttpStatusMapping> From<Result<T, Report<C>>>
    for TypicalJsonResponse<T>
{
    fn from(result: Result<T, Report<C>>) -> Self {
        match result {
            Ok(value) => TypicalJsonResponse::Ok(Json(value)),
            Err(error) => {
                let status = status_from_report(&error);
                if status.is_server_error() {
                    return TypicalJsonResponse::InternalError(PlainText(InternalServerError));
                }
                TypicalJsonResponse::ClientError(status, Json(error.into()))
            }
        }
    }
}

/// Streaming WebP image body for OpenAPI.
pub struct ImageStreamBody(Response);

impl Payload for ImageStreamBody {
    const CONTENT_TYPE: &'static str = "image/webp";

    fn check_content_type(_content_type: &str) -> bool {
        true
    }

    fn schema_ref() -> MetaSchemaRef {
        MetaSchemaRef::Inline(Box::new(MetaSchema {
            format: Some("binary"),
            ..MetaSchema::new("string")
        }))
    }
}

impl IntoResponse for ImageStreamBody {
    fn into_response(self) -> Response {
        self.0
    }
}

#[derive(ApiResponse)]
pub enum StreamImageResponse {
    #[oai(status = 200, content_type = "image/webp")]
    Ok(ImageStreamBody),
    #[oai(status = 404)]
    NotFound(Json<StructuredError>),
    #[oai(status_range = "4XX")]
    ClientError(StatusCode, Json<StructuredError>),
    #[oai(status = 500)]
    InternalError(PlainText<InternalServerError>),
}

impl<C: ThreadSafeError + HttpStatusMapping> From<Result<ObjectStream, Report<C>>>
    for StreamImageResponse
{
    fn from(result: Result<ObjectStream, Report<C>>) -> Self {
        match result {
            Ok(stream) => {
                let body = Body::from_bytes_stream(
                    stream.map(|chunk| chunk.map_err(|err| std::io::Error::other(err.to_string()))),
                );
                StreamImageResponse::Ok(ImageStreamBody(
                    Response::builder()
                        .content_type("image/webp")
                        .header("Cache-Control", "private, max-age=3600")
                        .body(body),
                ))
            }
            Err(error) => {
                let status = status_from_report(&error);
                if status == StatusCode::NOT_FOUND {
                    return StreamImageResponse::NotFound(Json(error.into()));
                }
                if status.is_server_error() {
                    return StreamImageResponse::InternalError(PlainText(InternalServerError));
                }
                StreamImageResponse::ClientError(status, Json(error.into()))
            }
        }
    }
}

/// A plain answer that requires no caching
#[derive(ApiResponse)]
pub enum UncachedJsonResponse<T: ToJSON> {
    #[oai(status = 200)]
    Ok(Json<T>, #[oai(header = "Cache-Control")] String),
    #[oai(status_range = "4XX")]
    ClientError(
        StatusCode,
        Json<StructuredError>,
        #[oai(header = "Cache-Control")] String,
    ),
    #[oai(status = 500)]
    InternalError(
        PlainText<InternalServerError>,
        #[oai(header = "Cache-Control")] String,
    ),
}

impl<T, E> From<Result<T, Report<E>>> for UncachedJsonResponse<T>
where
    T: ToJSON,
    E: ThreadSafeError + HttpStatusMapping,
{
    fn from(ergebnis: Result<T, Report<E>>) -> Self {
        match TypicalJsonResponse::from(ergebnis) {
            TypicalJsonResponse::Ok(value) => Self::Ok(value, NO_STORE.to_owned()),
            TypicalJsonResponse::ClientError(status, error) => {
                Self::ClientError(status, error, NO_STORE.to_owned())
            }
            TypicalJsonResponse::InternalError(error) => {
                Self::InternalError(error, NO_STORE.to_owned())
            }
        }
    }
}

/// Response returned when starting an OIDC flow (`POST /start`).
#[derive(ApiResponse)]
pub enum OidcStartResponse {
    /// Returns the provider URL while setting the browser-binding state cookie.
    #[oai(status = 200)]
    Ok(
        Json<OidcAuthorizationRedirect>,
        #[oai(header = "Set-Cookie")] String,
        #[oai(header = "Cache-Control")] String,
    ),
    /// Validation, missing provider, or rate-limit failure.
    #[oai(status_range = "4XX")]
    ClientError(
        StatusCode,
        Json<StructuredError>,
        #[oai(header = "Cache-Control")] String,
    ),
    /// Upstream OIDC discovery or provider failure.
    #[oai(status = 502)]
    BadGateway(
        PlainText<BadGatewayError>,
        #[oai(header = "Cache-Control")] String,
    ),
    /// Internal server error.
    #[oai(status = 500)]
    InternalError(
        PlainText<InternalServerError>,
        #[oai(header = "Cache-Control")] String,
    ),
}

impl<E: ThreadSafeError + HttpStatusMapping> From<ResultReport<OidcStarted, E>>
    for OidcStartResponse
{
    fn from(result: ResultReport<OidcStarted, E>) -> Self {
        match result {
            Ok(started) => Self::Ok(
                Json(OidcAuthorizationRedirect {
                    authorization_url: started.authorization_url,
                }),
                set_cookie_header(
                    OIDC_STATE_COOKIE,
                    &started.binding_token,
                    oidc_state_cookie_config(),
                ),
                NO_STORE.to_owned(),
            ),
            Err(error) => {
                let status = status_from_report(&error);
                if status == StatusCode::BAD_GATEWAY {
                    return Self::BadGateway(PlainText(BadGatewayError), NO_STORE.to_owned());
                }
                if status.is_server_error() {
                    return Self::InternalError(
                        PlainText(InternalServerError),
                        NO_STORE.to_owned(),
                    );
                }
                Self::ClientError(status, Json(error.into()), NO_STORE.to_owned())
            }
        }
    }
}

/// Redirect target produced by an OIDC callback handler.
pub struct OidcCallbackRedirect {
    pub location: String,
    pub clear_state_cookie: bool,
}

/// Redirect response for OIDC callbacks, clearing the state cookie only when state was matched.
#[derive(ApiResponse)]
pub enum OidcCallbackRedirectResponse {
    /// Redirect back to the frontend without caching, clearing the cookie only when appropriate.
    #[oai(status = 302)]
    Found(
        #[oai(header = "Location")] String,
        #[oai(header = "Set-Cookie")] Option<String>,
        #[oai(header = "Cache-Control")] String,
    ),
    /// Rate-limit or validation client failure (leaves any unrelated state cookie intact).
    #[oai(status_range = "4XX")]
    ClientError(
        StatusCode,
        Json<StructuredError>,
        #[oai(header = "Cache-Control")] String,
    ),
    /// Internal server error.
    #[oai(status = 500)]
    InternalError(
        PlainText<InternalServerError>,
        #[oai(header = "Set-Cookie")] String,
        #[oai(header = "Cache-Control")] String,
    ),
}

impl<E: ThreadSafeError + HttpStatusMapping> From<ResultReport<OidcCallbackRedirect, E>>
    for OidcCallbackRedirectResponse
{
    fn from(result: ResultReport<OidcCallbackRedirect, E>) -> Self {
        let clear = clear_cookie_header(OIDC_STATE_COOKIE, oidc_state_cookie_config());
        match result {
            Ok(redirect) => Self::Found(
                redirect.location,
                redirect.clear_state_cookie.then_some(clear),
                NO_STORE.to_owned(),
            ),
            Err(error) => {
                let status = status_from_report(&error);
                if status.is_server_error() {
                    return Self::InternalError(
                        PlainText(InternalServerError),
                        clear,
                        NO_STORE.to_owned(),
                    );
                }
                Self::ClientError(status, Json(error.into()), NO_STORE.to_owned())
            }
        }
    }
}
