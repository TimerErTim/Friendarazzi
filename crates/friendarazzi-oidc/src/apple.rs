use chrono::{DateTime, Utc};
use error_stack::{Report, ResultExt};
use friendarazzi_core::ports::OidcClientError;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::Serialize;

#[derive(Serialize)]
struct AppleJwtClaims<'a> {
    iss: &'a str,
    iat: i64,
    exp: i64,
    aud: &'a str,
    sub: &'a str,
}

/// Pre-parsed ES256 signer for Apple Sign In client-secret JWTs.
#[derive(Clone)]
pub(crate) struct AppleClientSecretSigner {
    team_id: String,
    client_id: String,
    key_id: String,
    encoding_key: EncodingKey,
}

impl AppleClientSecretSigner {
    /// Validate and parse Apple's PKCS#8 EC private key once at startup.
    pub(crate) fn new(
        team_id: impl Into<String>,
        client_id: impl Into<String>,
        key_id: impl Into<String>,
        private_key_pem: &str,
    ) -> Result<Self, Report<OidcClientError>> {
        let encoding_key = EncodingKey::from_ec_pem(private_key_pem.as_bytes())
            .change_context(OidcClientError::CryptoError)?;
        Ok(Self {
            team_id: team_id.into(),
            client_id: client_id.into(),
            key_id: key_id.into(),
            encoding_key,
        })
    }

    pub(crate) fn sign(
        &self,
        audience: &str,
        now: DateTime<Utc>,
    ) -> Result<String, Report<OidcClientError>> {
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.key_id.clone());
        let iat = now.timestamp();
        let claims = AppleJwtClaims {
            iss: &self.team_id,
            iat,
            exp: iat + 300,
            aud: audience,
            sub: &self.client_id,
        };
        encode(&header, &claims, &self.encoding_key).change_context(OidcClientError::CryptoError)
    }
}

#[cfg(test)]
mod tests {
    use base64::{
        Engine as _,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    };
    use ring::{
        rand::SystemRandom,
        signature::{
            ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair,
            UnparsedPublicKey,
        },
    };

    use super::*;

    fn test_p256_pem() -> (EcdsaKeyPair, String) {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key_pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                .unwrap();
        let body = STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n");
        (key_pair, pem)
    }

    #[test_log::test]
    fn apple_client_secret_signs_and_verifies_with_es256() {
        let (key_pair, pem) = test_p256_pem();
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        let signer =
            AppleClientSecretSigner::new("TEAM123", "app.friendarazzi.web", "KEY456", &pem)
                .unwrap();
        let jwt = signer.sign("https://appleid.apple.com", now).unwrap();

        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let signing_input = format!("{}.{}", parts[0], parts[1]);
        let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        let pub_key = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key_pair.public_key());
        pub_key.verify(signing_input.as_bytes(), &sig).unwrap();

        let header: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["kid"], "KEY456");

        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "TEAM123");
        assert_eq!(claims["sub"], "app.friendarazzi.web");
        assert_eq!(claims["aud"], "https://appleid.apple.com");
    }

    #[test_log::test]
    fn invalid_apple_pem_fails_at_startup() {
        let res = AppleClientSecretSigner::new("TEAM", "CLIENT", "KEY", "not-a-valid-pem");
        assert!(res.is_err());
    }
}
