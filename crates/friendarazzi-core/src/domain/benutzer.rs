//! Benutzer aggregate: core user identity, profile, avatar processing, Gold Medals, and rank tiers.

use chrono::{DateTime, Utc};
use error_stack::{Report, ResultExt};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ResultReport,
    domain::{
        BenachrichtigungArt, BenachrichtigungsEinstellungen, EmailAdresse, NonEmptyString,
        konto::{ExternalIdentityId, KontoId, OidcProviderId},
        media::{MediaProcessingError, decode_image_within_limit, encode_webp, resize_square},
    },
};

const CONSTRUCTING: &str = "while constructing benutzer";
const AVATAR_EDGE: u32 = 400;
const MAX_AVATAR_BYTES: usize = 10 * 1024 * 1024;
/// Maximum display name length in Unicode scalar values.
pub const MAX_DISPLAY_NAME_CHARS: usize = 60;
/// Lifetime game count allowed before a Benutzer has any verified authentication method.
pub const UNVERIFIED_LIFETIME_GAME_LIMIT: usize = 1;

/// Ordered rank tiers unlocked by cumulative Gold Medals.
pub const RANK_TIERS: &[(u32, &str)] = &[
    (0, "Neuling"),
    (1, "Schnappschuss-Jäger"),
    (3, "Paparazzo"),
    (5, "Paparazzi King"),
    (10, "Grandmaster"),
];

/// Identity of one Benutzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BenutzerId(pub Uuid);

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("Profilangabe darf nicht leer sein")]
    EmptyField,
    #[error("Der Anzeigename darf höchstens {MAX_DISPLAY_NAME_CHARS} Zeichen lang sein")]
    DisplayNameTooLong,
    #[error("Dieser Titel wurde noch nicht freigeschaltet")]
    TitleLocked,
    #[error("ungültige Avatar-Bilddatei")]
    InvalidAvatar,
}

/// Ensure a display name fits within [`MAX_DISPLAY_NAME_CHARS`].
pub fn validate_display_name(name: &NonEmptyString) -> Result<(), ProfileError> {
    if name.as_str().chars().count() > MAX_DISPLAY_NAME_CHARS {
        return Err(ProfileError::DisplayNameTooLong);
    }
    Ok(())
}

/// Creation input: everything of a Benutzer except its identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeuerBenutzer {
    email_address: EmailAdresse,
    display_name: NonEmptyString,
    registered_at: DateTime<Utc>,
}

impl NeuerBenutzer {
    pub fn neu(
        email_address: EmailAdresse,
        display_name: NonEmptyString,
        registered_at: DateTime<Utc>,
    ) -> Self {
        Self {
            email_address,
            display_name,
            registered_at,
        }
    }

    pub fn registrierung(email_address: EmailAdresse, registered_at: DateTime<Utc>) -> Self {
        let display_name = default_display_name_from_email(&email_address);
        Self::neu(email_address, display_name, registered_at)
    }

    pub fn email_address(&self) -> &EmailAdresse {
        &self.email_address
    }

    pub fn display_name(&self) -> &NonEmptyString {
        &self.display_name
    }

    pub fn registered_at(&self) -> DateTime<Utc> {
        self.registered_at
    }
}

/// The logical identity and player profile the product knows: one person's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Benutzer {
    id: BenutzerId,
    email_address: EmailAdresse,
    display_name: NonEmptyString,
    avatar_storage_key: Option<String>,
    gold_medal_count: u32,
    equipped_title: Option<String>,
    notification_preferences: BenachrichtigungsEinstellungen,
    konto_id: Option<KontoId>,
    google_oidc_id: Option<ExternalIdentityId>,
    apple_oidc_id: Option<ExternalIdentityId>,
    registered_at: DateTime<Utc>,
}

impl Benutzer {
    /// Fresh Benutzer with a caller-provided identity.
    pub fn neu(id: BenutzerId, neu: NeuerBenutzer) -> Self {
        Self {
            id,
            email_address: neu.email_address,
            display_name: neu.display_name,
            avatar_storage_key: None,
            gold_medal_count: 0,
            equipped_title: None,
            notification_preferences: BenachrichtigungsEinstellungen::standard(neu.registered_at),
            konto_id: None,
            google_oidc_id: None,
            apple_oidc_id: None,
            registered_at: neu.registered_at,
        }
    }

    /// Rebuild a persisted Benutzer.
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        id: BenutzerId,
        email_address: EmailAdresse,
        display_name: String,
        avatar_storage_key: Option<String>,
        gold_medal_count: u32,
        equipped_title: Option<String>,
        notification_preferences: BenachrichtigungsEinstellungen,
        konto_id: Option<KontoId>,
        google_oidc_id: Option<ExternalIdentityId>,
        apple_oidc_id: Option<ExternalIdentityId>,
        registered_at: DateTime<Utc>,
    ) -> ResultReport<Self, ProfileError> {
        let display_name = NonEmptyString::neu(display_name)
            .change_context(ProfileError::EmptyField)
            .attach(CONSTRUCTING)?;
        Ok(Self {
            id,
            email_address,
            display_name,
            avatar_storage_key,
            gold_medal_count,
            equipped_title,
            notification_preferences,
            konto_id,
            google_oidc_id,
            apple_oidc_id,
            registered_at,
        })
    }

    pub fn id(&self) -> BenutzerId {
        self.id
    }

    pub fn email_address(&self) -> &EmailAdresse {
        &self.email_address
    }

    pub fn display_name(&self) -> &NonEmptyString {
        &self.display_name
    }

    pub fn avatar_storage_key(&self) -> Option<&str> {
        self.avatar_storage_key.as_deref()
    }

    pub fn gold_medal_count(&self) -> u32 {
        self.gold_medal_count
    }

    pub fn equipped_title(&self) -> Option<&str> {
        self.equipped_title.as_deref()
    }

    pub fn notification_preferences(&self) -> BenachrichtigungsEinstellungen {
        self.notification_preferences
    }

    pub fn konto_id(&self) -> Option<KontoId> {
        self.konto_id
    }

    pub fn google_oidc_id(&self) -> Option<ExternalIdentityId> {
        self.google_oidc_id
    }

    pub fn apple_oidc_id(&self) -> Option<ExternalIdentityId> {
        self.apple_oidc_id
    }

    pub fn attach_konto(&mut self, konto_id: KontoId) {
        self.konto_id = Some(konto_id);
    }

    pub fn detach_konto(&mut self) {
        self.konto_id = None;
    }

    pub fn attach_external_identity(
        &mut self,
        provider_id: &OidcProviderId,
        identity_id: ExternalIdentityId,
    ) {
        match provider_id.as_str() {
            "google" => self.google_oidc_id = Some(identity_id),
            "apple" => self.apple_oidc_id = Some(identity_id),
            _ => {}
        }
    }

    pub fn detach_external_identity(&mut self, identity_id: ExternalIdentityId) {
        if self.google_oidc_id == Some(identity_id) {
            self.google_oidc_id = None;
        }
        if self.apple_oidc_id == Some(identity_id) {
            self.apple_oidc_id = None;
        }
    }

    pub fn detach_all_identities(&mut self) {
        self.konto_id = None;
        self.google_oidc_id = None;
        self.apple_oidc_id = None;
    }

    pub fn set_default_watch_games(&mut self, active: bool, now: DateTime<Utc>) {
        self.notification_preferences
            .setze_standard_spiel_beobachten(active, now);
    }

    pub fn set_email_preference(
        &mut self,
        art: BenachrichtigungArt,
        active: bool,
        now: DateTime<Utc>,
    ) {
        self.notification_preferences.setze_email(art, active, now);
    }

    pub fn default_watch_games(&self) -> bool {
        self.notification_preferences
            .standard_spiel_beobachten()
            .aktiv()
    }

    pub fn allows_email(&self, art: BenachrichtigungArt, is_verified: bool) -> bool {
        is_verified && self.notification_preferences.email_erlaubt(art)
    }

    pub fn can_participate_in_additional_game(
        &self,
        existing_game_count: usize,
        is_verified: bool,
    ) -> bool {
        is_verified || existing_game_count < UNVERIFIED_LIFETIME_GAME_LIMIT
    }

    pub fn registered_at(&self) -> DateTime<Utc> {
        self.registered_at
    }

    /// All rank titles unlocked by this user's Gold Medal count.
    pub fn unlocked_titles(&self) -> Vec<&'static str> {
        RANK_TIERS
            .iter()
            .filter(|(min, _)| self.gold_medal_count >= *min)
            .map(|(_, title)| *title)
            .collect()
    }

    /// Highest unlocked title, or the user's chosen equipped title if unlocked.
    pub fn effective_title(&self) -> &'static str {
        let unlocked = self.unlocked_titles();
        if let Some(equipped) = &self.equipped_title
            && let Some(found) = unlocked.iter().find(|t| **t == equipped.as_str())
        {
            return found;
        }
        unlocked.last().copied().unwrap_or("Neuling")
    }

    pub fn update_details(
        &mut self,
        display_name: NonEmptyString,
        equipped_title: Option<NonEmptyString>,
    ) -> ResultReport<(), ProfileError> {
        validate_display_name(&display_name).map_err(Report::new)?;
        let normalized_title = match equipped_title {
            Some(title) => {
                let unlocked = self.unlocked_titles();
                if !unlocked.iter().any(|allowed| *allowed == title.as_str()) {
                    return Err(Report::new(ProfileError::TitleLocked));
                }
                Some(title.into_string())
            }
            None => None,
        };

        self.display_name = display_name;
        self.equipped_title = normalized_title;
        Ok(())
    }

    pub fn set_avatar(&mut self, storage_key: Option<String>) {
        self.avatar_storage_key = storage_key;
    }

    pub fn award_gold_medal(&mut self) {
        self.gold_medal_count = self.gold_medal_count.saturating_add(1);
    }

    /// Normalize a user avatar image to a square 400x400 WebP.
    pub fn process_avatar_photo(bytes: &[u8]) -> Result<Vec<u8>, MediaProcessingError> {
        let img = decode_image_within_limit(bytes, MAX_AVATAR_BYTES)?;
        let square = resize_square(&img, AVATAR_EDGE);
        encode_webp(&square)
    }
}

fn default_display_name_from_email(email: &EmailAdresse) -> NonEmptyString {
    let local: String = email
        .as_ref()
        .split('@')
        .next()
        .unwrap_or("Spieler")
        .chars()
        .take(MAX_DISPLAY_NAME_CHARS)
        .collect();
    NonEmptyString::neu(local)
        .unwrap_or_else(|_| NonEmptyString::neu("Spieler").expect("non-empty"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::media::tests::{
        QuadrantColor::{Blue as B, Green as G, Red as R, Yellow as Y},
        assert_no_exif_metadata, assert_quadrants, encode_with_exif, exif_tiff_chunk,
        png_bytes_for_test, quadrant_image_for_test,
    };

    fn jetzt() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).unwrap()
    }

    fn email(raw: &str) -> EmailAdresse {
        EmailAdresse::normalisiert(raw).unwrap()
    }

    #[test_log::test]
    fn registrierung_setzt_anzeigename_und_registrierungszeitpunkt() {
        let benutzer = Benutzer::neu(
            BenutzerId(Uuid::nil()),
            NeuerBenutzer::registrierung(email("anna@example.at"), jetzt()),
        );
        assert_eq!(benutzer.display_name().as_str(), "anna");
        assert_eq!(benutzer.email_address().as_ref(), "anna@example.at");
        assert_eq!(benutzer.registered_at(), jetzt());
        assert_eq!(benutzer.konto_id(), None);
    }

    #[test_log::test]
    fn display_name_length_is_capped_and_email_prefix_truncates() {
        let too_long = NonEmptyString::neu("a".repeat(MAX_DISPLAY_NAME_CHARS + 1)).unwrap();
        assert!(matches!(
            validate_display_name(&too_long),
            Err(ProfileError::DisplayNameTooLong)
        ));

        let mut user = Benutzer::neu(
            BenutzerId(Uuid::nil()),
            NeuerBenutzer::registrierung(email(&format!("{}@example.at", "x".repeat(64))), jetzt()),
        );
        assert_eq!(
            user.display_name().as_str().chars().count(),
            MAX_DISPLAY_NAME_CHARS
        );
        assert!(matches!(
            user.update_details(too_long, None)
                .unwrap_err()
                .current_context(),
            ProfileError::DisplayNameTooLong
        ));
    }

    #[test_log::test]
    fn medal_progression_unlocks_titles_and_equips() {
        let mut benutzer = Benutzer::neu(
            BenutzerId(Uuid::nil()),
            NeuerBenutzer::registrierung(email("tim.peko@example.at"), jetzt()),
        );
        assert_eq!(benutzer.gold_medal_count(), 0);
        assert_eq!(benutzer.effective_title(), "Neuling");
        assert!(
            benutzer
                .update_details(
                    NonEmptyString::neu("Tim").unwrap(),
                    Some(NonEmptyString::neu("Paparazzi King").unwrap()),
                )
                .is_err()
        );

        for _ in 0..5 {
            benutzer.award_gold_medal();
        }
        assert_eq!(benutzer.gold_medal_count(), 5);
        assert_eq!(benutzer.effective_title(), "Paparazzi King");
        assert!(
            benutzer
                .update_details(
                    NonEmptyString::neu("Tim P.").unwrap(),
                    Some(NonEmptyString::neu("Paparazzo").unwrap()),
                )
                .is_ok()
        );
        assert_eq!(benutzer.effective_title(), "Paparazzo");
    }

    #[test_log::test]
    fn avatar_processing_produces_400px_square_webp() {
        let raw = png_bytes_for_test(900, 600);
        let webp = Benutzer::process_avatar_photo(&raw).unwrap();
        let decoded = image::load_from_memory(&webp).unwrap();
        assert_eq!(decoded.width(), 400);
        assert_eq!(decoded.height(), 400);
    }

    #[test_log::test]
    fn avatar_processing_applies_exif_orientation_and_removes_exif() {
        let src = quadrant_image_for_test(600, 600);
        let raw = encode_with_exif(&src, image::ImageFormat::Jpeg, exif_tiff_chunk(6, false));
        let webp = Benutzer::process_avatar_photo(&raw).unwrap();

        assert_no_exif_metadata(&webp);
        let decoded = image::load_from_memory(&webp).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (400, 400));
        assert_quadrants(&decoded, [B, R, Y, G]);
    }

    #[test_log::test]
    fn from_parts_roundtrip() {
        let neu = NeuerBenutzer::neu(
            email("anna@example.at"),
            NonEmptyString::neu("Anna").unwrap(),
            jetzt(),
        );
        let mut original = Benutzer::neu(BenutzerId(Uuid::nil()), neu);
        original.attach_konto(KontoId(Uuid::from_u128(42)));
        original.attach_external_identity(
            &OidcProviderId::parse("google").unwrap(),
            ExternalIdentityId(Uuid::from_u128(7)),
        );
        let geladen = Benutzer::from_parts(
            original.id(),
            original.email_address().clone(),
            original.display_name().as_str().to_owned(),
            original.avatar_storage_key().map(str::to_owned),
            original.gold_medal_count(),
            original.equipped_title().map(str::to_owned),
            original.notification_preferences(),
            original.konto_id(),
            original.google_oidc_id(),
            original.apple_oidc_id(),
            original.registered_at(),
        )
        .unwrap();
        assert_eq!(original, geladen);
    }

    #[test_log::test]
    fn unverified_status_gates_game_emails_and_additional_games() {
        let benutzer = Benutzer::neu(
            BenutzerId(Uuid::nil()),
            NeuerBenutzer::registrierung(email("unver@example.at"), jetzt()),
        );
        assert!(!benutzer.allows_email(BenachrichtigungArt::SpielGestartet, false));
        assert!(benutzer.allows_email(BenachrichtigungArt::SpielGestartet, true));
        assert!(benutzer.can_participate_in_additional_game(0, false));
        assert!(!benutzer.can_participate_in_additional_game(1, false));
        assert!(benutzer.can_participate_in_additional_game(5, true));
    }
}
