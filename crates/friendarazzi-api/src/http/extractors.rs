use std::net::{IpAddr, Ipv4Addr};

use friendarazzi_core::ports::ThrottleKey;
use poem::{Request, RequestBody, web::RealIp};
use poem_openapi::{
    ApiExtractor, ApiExtractorType, ExtractParamOptions,
    registry::{MetaParamIn, MetaSchemaRef, MetaSecurityScheme, Registry},
    types::Type,
};

/// The name the `Authorization` scheme is published under.
pub const BEARER_SCHEME: &str = "bearerAuth";

fn register_bearer(registry: &mut Registry) {
    registry.create_security_scheme(
        BEARER_SCHEME,
        MetaSecurityScheme {
            ty: "http",
            description: Some(
                "Access token from registration, sign-in, or session renewal, sent as \
                 `Authorization: Bearer <token>`.",
            ),
            name: None,
            key_in: None,
            scheme: Some("bearer"),
            bearer_format: Some("JWT"),
            flows: None,
            openid_connect_url: None,
        },
    );
}

async fn bearer_from_request(request: &Request, name: &str) -> Option<String> {
    request
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

macro_rules! bearer_extractor {
    ($(#[$meta:meta])* $name:ident, fallback = $fallback:expr) => {
        $(#[$meta])*
        pub struct $name(pub Option<String>);

        impl<'a> ApiExtractor<'a> for $name {
            const TYPES: &'static [ApiExtractorType] = &[
                ApiExtractorType::Parameter,
                ApiExtractorType::SecurityScheme,
            ];

            type ParamType = Option<String>;
            type ParamRawType = String;

            fn register(registry: &mut Registry) {
                register_bearer(registry);
            }

            fn security_schemes() -> Vec<&'static str> {
                vec![BEARER_SCHEME]
            }

            fn has_security_fallback() -> bool {
                $fallback
            }

            fn param_in() -> Option<MetaParamIn> {
                Some(MetaParamIn::Header)
            }

            fn param_schema_ref() -> Option<MetaSchemaRef> {
                Some(<Option<String> as Type>::schema_ref())
            }

            fn param_raw_type(&self) -> Option<&Self::ParamRawType> {
                self.0.as_ref()
            }

            async fn from_request(
                request: &'a Request,
                _body: &mut RequestBody,
                param_opts: ExtractParamOptions<Self::ParamType>,
            ) -> poem::Result<Self> {
                Ok(Self(bearer_from_request(request, &param_opts.name).await))
            }
        }
    };
}

bearer_extractor!(
    /// The optional `Authorization` header of a route that also serves anonymous callers.
    ///
    /// It is deliberately both a parameter and a security scheme: the scheme says what the
    /// header carries, while the parameter stays optional so "no header means anonymous" is
    /// expressible. Extraction never fails — an unusable token is the handler's refusal, not
    /// a parse error, so the `401` keeps its own error envelope.
    BearerAuthorization,
    fallback = true
);

bearer_extractor!(
    /// The required `Authorization` header of a route that has no anonymous answer.
    ///
    /// It publishes the same scheme as [`BearerAuthorization`] but without the anonymous
    /// alternative, so a reader sees which operations are callable without a token. It still
    /// extracts a missing header as `None`: the handler answers `401` in its own error
    /// envelope rather than poem's parameter error.
    RequiredBearerAuthorization,
    fallback = false
);

/// Client IP from the socket/proxy layer, defaulting to loopback when absent.
pub fn client_ip(real_ip: RealIp) -> IpAddr {
    real_ip.0.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

/// Throttle key for unauthenticated requests: real IP only, dropping spoofable client headers.
pub fn client_ip_key(real_ip: RealIp) -> ThrottleKey {
    ThrottleKey::ip(client_ip(real_ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_log::test]
    fn maps_real_ip_and_defaults_to_loopback() {
        let addr: IpAddr = "203.0.113.7".parse().expect("static address");
        assert_eq!(client_ip_key(RealIp(Some(addr))), ThrottleKey::ip(addr));
        assert_eq!(
            client_ip_key(RealIp(None)),
            ThrottleKey::ip(IpAddr::V4(Ipv4Addr::LOCALHOST))
        );
    }
}
