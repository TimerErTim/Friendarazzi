//! Password recovery: request a link, set a new Passwort.
//!
//! One error enum per use case. The `sende_mail` wrapper is gone: the flow is linear here,
//! the mail is sent once after the unit of work commits, and a failure is a warning
//! (NFR-5).

use async_trait::async_trait;
use error_stack::{IntoReport, Report, ResultExt};
use tracing::instrument;

use crate::{
    application::ExecutionContext,
    domain::{
        EmailAdresse,
        konto::{
            KlartextPasswort, NeuePasswortWiederherstellung, NeuesKonto, SecretToken, hash_password,
        },
    },
    ports::{Mail, RepositoryError, ThrottleAction, ThrottleKey},
    service::UseCase,
};

use super::{is_user_verified, revoke_all_sessions};

/// Every way `PasswortVergessen` may refuse.
#[derive(Debug, thiserror::Error)]
pub enum PasswortVergessenFehler {
    #[error("die Anfrage ist ungültig")]
    UngültigeAnfrage,
    #[error("zu viele Versuche; bitte später erneut versuchen")]
    Gedrosselt,
    #[error("das Token konnte nicht erzeugt werden")]
    TokenErzeugen,
    #[error("das Konto konnte nicht geladen werden")]
    KontoLaden,
    #[error("die Wiederherstellung konnte nicht gespeichert werden")]
    WiederherstellungSpeichern,
}

/// Request a Passwort-Wiederherstellung. Always the same `Ok(())` (rule 7, AC-10).
///
/// Only a real Konto receives mail, and requesting again spends the previous token, so at
/// most one link per Konto is usable.
#[derive(Debug, Clone)]
pub struct PasswortVergessen {
    pub email: EmailAdresse,
    pub throttle_key: ThrottleKey,
}

#[async_trait]
impl UseCase<()> for PasswortVergessen {
    type Error = Report<PasswortVergessenFehler>;

    #[instrument(skip_all, fields(email = ?self.email), err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<(), Self::Error> {
        let jetzt = ctx.clock().now();

        ctx.throttle()
            .check_and_increment(&self.throttle_key, ThrottleAction::Wiederherstellung, jetzt)
            .await
            .change_context(PasswortVergessenFehler::Gedrosselt)?;

        let token = SecretToken::random().change_context(PasswortVergessenFehler::TokenErzeugen)?;

        let uow = ctx
            .enter()
            .await
            .change_context(PasswortVergessenFehler::KontoLaden)?;

        let ergebnis = async {
            let benutzer = match uow.benutzer().find_by_email(&self.email).await {
                Ok(b) => b,
                Err(fehler) if matches!(fehler.current_context(), RepositoryError::NotFound) => {
                    return Ok::<_, Report<PasswortVergessenFehler>>(false);
                }
                Err(fehler) => {
                    return Err(fehler).change_context(PasswortVergessenFehler::KontoLaden);
                }
            };
            let konten = uow
                .konten()
                .find_by_benutzer(benutzer.id())
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortVergessenFehler::KontoLaden)?;
            let Some(konto) = konten.into_iter().next() else {
                return Ok::<_, Report<PasswortVergessenFehler>>(false);
            };

            // One usable link per Konto: spend the outstanding ones first (rule 7).
            spend_open_recoveries(&uow, konto.id(), jetzt).await?;

            uow.wiederherstellungen()
                .create(NeuePasswortWiederherstellung::neu(
                    konto.id(),
                    (&token).into(),
                    jetzt,
                ))
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortVergessenFehler::WiederherstellungSpeichern)?;

            Ok(true)
        }
        .await;

        let verschickt = uow
            .finish(ergebnis, PasswortVergessenFehler::KontoLaden)
            .await?;
        if !verschickt {
            tracing::info!("wiederherstellung angefordert für eine unbekannte adresse");
            return Ok(());
        }

        if let Err(fehler) = ctx
            .mail_sender()
            .send(Mail::passwort_wiederherstellung(
                self.email,
                token.base64url().as_str(),
            ))
            .await
        {
            tracing::warn!(fehler = %fehler, "Transaktionsmail konnte nicht zugestellt werden");
        }
        Ok(())
    }
}

async fn spend_open_recoveries(
    uow: &crate::application::uow::UnitOfWork<'_>,
    konto_id: crate::domain::konto::KontoId,
    jetzt: chrono::DateTime<chrono::Utc>,
) -> Result<(), Report<PasswortVergessenFehler>> {
    let offene = uow
        .wiederherstellungen()
        .find_by_konto(konto_id)
        .await
        .map_err(IntoReport::into_report)
        .change_context(PasswortVergessenFehler::WiederherstellungSpeichern)?;
    for wiederherstellung in offene {
        if wiederherstellung.ist_verbraucht() {
            continue;
        }
        let mut geladen = wiederherstellung;
        geladen.verbrauchen(jetzt);
        uow.wiederherstellungen()
            .update(&mut geladen)
            .await
            .map_err(IntoReport::into_report)
            .change_context(PasswortVergessenFehler::WiederherstellungSpeichern)?;
    }
    Ok(())
}

/// Every way `PasswortWiederherstellen` may refuse.
#[derive(Debug, thiserror::Error)]
pub enum PasswortWiederherstellenFehler {
    #[error("die Anfrage ist ungültig")]
    UngültigeAnfrage,
    #[error("das Passwort konnte nicht gespeichert werden")]
    PasswortSetzen,
    #[error("die Wiederherstellung konnte nicht geladen werden")]
    WiederherstellungLaden,
    #[error("die Wiederherstellung konnte nicht gespeichert werden")]
    WiederherstellungSpeichern,
    #[error("das Konto konnte nicht gespeichert werden")]
    KontoSpeichern,
    #[error("die Sitzung konnte nicht geladen werden")]
    SessionLaden,
    #[error("die Sitzung konnte nicht gespeichert werden")]
    SessionSpeichern,
}

/// Set a new Passwort with a recovery token. Single use, ends every session (AC-11).
#[derive(Debug)]
pub struct PasswortWiederherstellen {
    pub token: SecretToken,
    pub neues_passwort: KlartextPasswort,
}

#[async_trait]
impl UseCase<()> for PasswortWiederherstellen {
    type Error = Report<PasswortWiederherstellenFehler>;

    #[instrument(skip_all, err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<(), Self::Error> {
        let jetzt = ctx.clock().now();

        // Hash before spending the token, so a too-short Passwort does not burn the
        // recipient's only link (AC-4). The length rule already ran at construction.
        let password_hash = hash_password(&self.neues_passwort)
            .change_context(PasswortWiederherstellenFehler::PasswortSetzen)?;

        let uow = ctx
            .enter()
            .await
            .change_context(PasswortWiederherstellenFehler::WiederherstellungLaden)?;

        let ergebnis = async {
            let wiederherstellung = match uow
                .wiederherstellungen()
                .find_by_hash(&(&self.token).into())
                .await
            {
                Ok(wiederherstellung) => wiederherstellung,
                Err(fehler) if matches!(fehler.current_context(), RepositoryError::NotFound) => {
                    return Err(Report::new(
                        PasswortWiederherstellenFehler::UngültigeAnfrage,
                    ));
                }
                Err(fehler) => {
                    return Err(fehler)
                        .change_context(PasswortWiederherstellenFehler::WiederherstellungLaden);
                }
            };

            if !wiederherstellung.ist_gültig(jetzt) {
                return Err(Report::new(
                    PasswortWiederherstellenFehler::UngültigeAnfrage,
                ));
            }

            let konto_id = wiederherstellung.konto_id();
            // Delete-on-spent prevents unbounded token growth; concurrent replay maps to 400.
            match uow.wiederherstellungen().delete(wiederherstellung).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::NotFound | RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(
                        PasswortWiederherstellenFehler::UngültigeAnfrage,
                    ));
                }
                Err(err) => {
                    return Err(err).map_err(IntoReport::into_report).change_context(
                        PasswortWiederherstellenFehler::WiederherstellungSpeichern,
                    );
                }
            }

            let mut konto = uow
                .konten()
                .find_by_id(konto_id)
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortWiederherstellenFehler::UngültigeAnfrage)?;

            konto.set_password_hash(password_hash);
            // Password recovery proves inbox ownership, so verify unverified accounts too.
            konto.verify(jetzt);
            uow.konten()
                .update(&mut konto)
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortWiederherstellenFehler::KontoSpeichern)?;

            let benutzer = uow
                .benutzer()
                .find_by_id(konto.benutzer_id())
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortWiederherstellenFehler::KontoSpeichern)?;
            uow.bestätigungen()
                .delete_by_email(benutzer.email_address())
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortWiederherstellenFehler::WiederherstellungSpeichern)?;

            // Every Anmelde-Sitzung of the owner ends, including their access tokens
            // (rule 6, AC-11): whoever held a stolen token is out.
            revoke_all_sessions(&uow, konto.benutzer_id(), jetzt, || {
                PasswortWiederherstellenFehler::SessionSpeichern
            })
            .await?;

            Ok::<_, Report<PasswortWiederherstellenFehler>>(())
        }
        .await;

        uow.finish(
            ergebnis,
            PasswortWiederherstellenFehler::WiederherstellungLaden,
        )
        .await
    }
}

/// Every way `PasswortErstmaligSetzen` may refuse.
#[derive(Debug, thiserror::Error)]
pub enum PasswortErstmaligSetzenFehler {
    #[error("die Anfrage ist ungültig")]
    UngültigeAnfrage,
    #[error("für diese Aktion ist eine Anmeldung erforderlich")]
    NichtAngemeldet,
    #[error("es ist bereits ein Passwort hinterlegt")]
    PasswortBereitsVorhanden,
    #[error("das Passwort konnte nicht gespeichert werden")]
    PasswortSetzen,
    #[error("das Konto konnte nicht geladen werden")]
    KontoLaden,
    #[error("das Konto konnte nicht gespeichert werden")]
    KontoSpeichern,
}

/// Set an initial Passwort on a passwordless (OIDC-created) Benutzer.
#[derive(Debug)]
pub struct PasswortErstmaligSetzen {
    pub neues_passwort: KlartextPasswort,
}

#[async_trait]
impl UseCase<()> for PasswortErstmaligSetzen {
    type Error = Report<PasswortErstmaligSetzenFehler>;

    #[instrument(skip_all, err(Debug))]
    async fn perform(self, ctx: ExecutionContext<'_>) -> Result<(), Self::Error> {
        let now = ctx.clock().now();
        let (benutzer_id, _) = ctx
            .auth()
            .require_authenticated()
            .change_context(PasswortErstmaligSetzenFehler::NichtAngemeldet)?;

        let password_hash = hash_password(&self.neues_passwort)
            .change_context(PasswortErstmaligSetzenFehler::PasswortSetzen)?;

        let uow = ctx
            .enter()
            .await
            .change_context(PasswortErstmaligSetzenFehler::KontoLaden)?;

        let ergebnis = async {
            let mut benutzer = uow
                .benutzer()
                .find_by_id(benutzer_id)
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortErstmaligSetzenFehler::KontoLaden)?;
            let konten = uow
                .konten()
                .find_by_benutzer(benutzer_id)
                .await
                .map_err(IntoReport::into_report)
                .change_context(PasswortErstmaligSetzenFehler::KontoLaden)?;
            if !konten.is_empty() {
                return Err(Report::new(
                    PasswortErstmaligSetzenFehler::PasswortBereitsVorhanden,
                ));
            }
            let verified = is_user_verified(&uow, &benutzer)
                .await
                .change_context(PasswortErstmaligSetzenFehler::KontoLaden)?;
            let draft = if verified {
                NeuesKonto::neu(benutzer_id, password_hash, now).with_verified_at(Some(now))
            } else {
                NeuesKonto::neu(benutzer_id, password_hash, now)
            };
            let konto = match uow.konten().create(draft).await {
                Ok(created) => created,
                Err(err) if matches!(err.current_context(), RepositoryError::Conflict) => {
                    return Err(Report::new(
                        PasswortErstmaligSetzenFehler::PasswortBereitsVorhanden,
                    ));
                }
                Err(err) => {
                    return Err(err).change_context(PasswortErstmaligSetzenFehler::KontoSpeichern);
                }
            };
            benutzer.attach_konto(konto.id());
            match uow.benutzer().update(&mut benutzer).await {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.current_context(),
                        RepositoryError::VersionMismatch { .. }
                    ) =>
                {
                    return Err(Report::new(
                        PasswortErstmaligSetzenFehler::PasswortBereitsVorhanden,
                    ));
                }
                Err(err) => {
                    return Err(err).change_context(PasswortErstmaligSetzenFehler::KontoSpeichern);
                }
            }
            Ok::<_, Report<PasswortErstmaligSetzenFehler>>(())
        }
        .await;

        uow.finish(ergebnis, PasswortErstmaligSetzenFehler::KontoLaden)
            .await
    }
}
