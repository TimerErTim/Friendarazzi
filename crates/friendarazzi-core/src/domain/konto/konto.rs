use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::HashedPasswort;
use crate::domain::BenutzerId;

/// Identity of one Konto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KontoId(pub Uuid);

/// Creation input: everything of a Konto except its identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeuesKonto {
    benutzer_id: BenutzerId,
    password_hash: HashedPasswort,
    verified_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl NeuesKonto {
    /// New password credentials start unverified (fail-closed) until inbox ownership is proved.
    pub fn neu(
        benutzer_id: BenutzerId,
        password_hash: HashedPasswort,
        created_at: DateTime<Utc>,
    ) -> Self {
        Self {
            benutzer_id,
            password_hash,
            verified_at: None,
            created_at,
        }
    }

    pub fn with_verified_at(mut self, verified_at: Option<DateTime<Utc>>) -> Self {
        self.verified_at = verified_at;
        self
    }

    pub fn benutzer_id(&self) -> BenutzerId {
        self.benutzer_id
    }

    pub fn password_hash(&self) -> &HashedPasswort {
        &self.password_hash
    }

    pub fn verified_at(&self) -> Option<DateTime<Utc>> {
        self.verified_at
    }

    pub fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }
}

/// Authentication credential of a Benutzer (email lives on `Benutzer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Konto {
    id: KontoId,
    benutzer_id: BenutzerId,
    password_hash: HashedPasswort,
    verified_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl Konto {
    pub fn neu(id: KontoId, neu: NeuesKonto) -> Self {
        Self {
            id,
            benutzer_id: neu.benutzer_id,
            password_hash: neu.password_hash,
            verified_at: neu.verified_at,
            created_at: neu.created_at,
        }
    }

    pub fn from_parts(
        id: KontoId,
        benutzer_id: BenutzerId,
        password_hash: HashedPasswort,
        verified_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            benutzer_id,
            password_hash,
            verified_at,
            created_at,
        }
    }

    pub fn id(&self) -> KontoId {
        self.id
    }

    pub fn benutzer_id(&self) -> BenutzerId {
        self.benutzer_id
    }

    pub fn password_hash(&self) -> &HashedPasswort {
        &self.password_hash
    }

    pub fn verified_at(&self) -> Option<DateTime<Utc>> {
        self.verified_at
    }

    pub fn is_verified(&self) -> bool {
        self.verified_at.is_some()
    }

    /// Record email confirmation time once; repeated confirmations keep the original timestamp.
    pub fn verify(&mut self, at: DateTime<Utc>) {
        if self.verified_at.is_none() {
            self.verified_at = Some(at);
        }
    }

    pub fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    /// Replace the credential. Used by `PasswortWiederherstellen`; every Anmelde-Sitzung
    /// of the owner is ended separately by that use case.
    pub fn set_password_hash(&mut self, password_hash: HashedPasswort) {
        self.password_hash = password_hash;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::konto::{KlartextPasswort, hash_password};

    fn jetzt() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).unwrap()
    }

    /// One real argon2id hash, computed once for this module's tests.
    fn hash() -> &'static HashedPasswort {
        static HASH: std::sync::OnceLock<HashedPasswort> = std::sync::OnceLock::new();
        HASH.get_or_init(|| {
            let passwort = KlartextPasswort::neu("korrekt-pferd-batterie").unwrap();
            hash_password(&passwort).unwrap()
        })
    }

    #[test_log::test]
    fn new_konto_defaults_to_unverified() {
        let neu = NeuesKonto::neu(BenutzerId(Uuid::nil()), hash().clone(), jetzt());
        assert_eq!(neu.verified_at(), None);
        let konto = Konto::neu(KontoId(Uuid::nil()), neu);
        assert!(!konto.is_verified());
    }

    #[test_log::test]
    fn verify_sets_timestamp_once() {
        let mut konto = Konto::neu(
            KontoId(Uuid::nil()),
            NeuesKonto::neu(BenutzerId(Uuid::nil()), hash().clone(), jetzt()),
        );
        let later = jetzt() + chrono::Duration::minutes(10);
        konto.verify(jetzt());
        konto.verify(later);
        assert!(konto.is_verified());
        assert_eq!(konto.verified_at(), Some(jetzt()));
    }

    #[test_log::test]
    fn from_parts_roundtrip() {
        let neu = NeuesKonto::neu(BenutzerId(Uuid::nil()), hash().clone(), jetzt())
            .with_verified_at(Some(jetzt()));
        let original = Konto::neu(KontoId(Uuid::nil()), neu);
        let geladen = Konto::from_parts(
            original.id(),
            original.benutzer_id(),
            original.password_hash().clone(),
            original.verified_at(),
            original.created_at(),
        );
        assert_eq!(original, geladen);
    }
}
