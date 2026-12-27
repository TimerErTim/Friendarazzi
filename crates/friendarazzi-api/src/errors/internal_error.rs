use thiserror::Error;

/// The constant body of a `500`.
///
/// A server failure answers this and nothing more, so an internal cause never reaches a
/// caller.
#[derive(Debug, Error)]
#[error("Internal server error")]
#[cfg_attr(feature = "openapi", derive(poem_openapi::Object))]
#[cfg_attr(feature = "openapi", oai(rename_all = "camelCase"))]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternalServerError;

impl From<InternalServerError> for String {
    fn from(value: InternalServerError) -> Self {
        format!("{}", value)
    }
}

/// Constant body of a `502` upstream provider failure.
#[derive(Debug, Error)]
#[error("Bad gateway")]
#[cfg_attr(feature = "openapi", derive(poem_openapi::Object))]
#[cfg_attr(feature = "openapi", oai(rename_all = "camelCase"))]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BadGatewayError;

impl From<BadGatewayError> for String {
    fn from(value: BadGatewayError) -> Self {
        format!("{}", value)
    }
}
