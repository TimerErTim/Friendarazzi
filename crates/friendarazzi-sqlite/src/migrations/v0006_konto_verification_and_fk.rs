use async_trait::async_trait;
use molting::UpMigration;

/// Move email verification ownership onto `konto.verified_at` and add `benutzer.konto_id`.
pub struct Migration;

#[async_trait]
impl UpMigration<libsql::Transaction, libsql::Error> for Migration {
    fn version(&self) -> usize {
        6
    }

    fn description(&self) -> Option<&'static str> {
        Some("Move verification timestamp to konto.verified_at and add benutzer.konto_id FK")
    }

    async fn up(&self, transaction: &mut libsql::Transaction) -> Result<(), libsql::Error> {
        transaction
            .execute_batch(
                r#"
                ALTER TABLE "konto" ADD COLUMN verified_at TEXT;
                UPDATE "konto" SET verified_at = bestätigt_am;
                ALTER TABLE "konto" DROP COLUMN bestätigt_am;
                DROP INDEX IF EXISTS "idx_konto_benutzer_id";
                CREATE UNIQUE INDEX IF NOT EXISTS "idx_konto_benutzer_id_unique"
                    ON "konto" (benutzer_id);
                ALTER TABLE "benutzer" ADD COLUMN konto_id TEXT REFERENCES "konto" (id) ON DELETE SET NULL;
                CREATE UNIQUE INDEX IF NOT EXISTS "idx_benutzer_konto_id"
                    ON "benutzer" (konto_id) WHERE konto_id IS NOT NULL;
                UPDATE "benutzer"
                    SET konto_id = (
                        SELECT k.id FROM "konto" k
                        WHERE k.benutzer_id = "benutzer".id
                        LIMIT 1
                    );
                "#,
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use friendarazzi_core::{
        domain::{
            EmailAdresse, NeuerBenutzer,
            konto::{KlartextPasswort, NeuesKonto, hash_password},
        },
        uow::UnitOfWorkProvider,
    };

    use crate::{SQLiteInstance, migrations::MIGRATIONS};

    #[test_log::test(tokio::test)]
    async fn upgrades_from_v5_backfills_konto_verified_at_and_fk() {
        let sqlite = SQLiteInstance::in_temp_dir().await.unwrap();
        let mut conn = sqlite.create_connection().await.unwrap();
        MIGRATIONS.apply(&mut conn, Some(5)).await.unwrap();

        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let ts = "2026-10-01T10:00:00+00:00";
        let pw = KlartextPasswort::neu("korrekt-pferd-batterie").unwrap();
        let hashed = hash_password(&pw).unwrap();
        conn.execute(
            r#"INSERT INTO "benutzer" (
                id, email_address, display_name,
                default_watch_updated_at, email_game_started_updated_at,
                email_capture_posted_updated_at, email_game_completed_updated_at,
                registered_at, _version
            ) VALUES (?1, ?2, ?3, ?4, ?4, ?4, ?4, ?4, 0)"#,
            (
                "00000000-0000-0000-0000-000000000001",
                "legacy@example.at",
                "Legacy",
                ts,
            ),
        )
        .await
        .unwrap();
        conn.execute(
            r#"INSERT INTO "konto" (
                id, benutzer_id, password_hash, bestätigt_am, created_at, _version
            ) VALUES (?1, ?2, ?3, ?4, ?4, 0)"#,
            (
                "00000000-0000-0000-0000-000000000002",
                "00000000-0000-0000-0000-000000000001",
                hashed.as_str(),
                ts,
            ),
        )
        .await
        .unwrap();
        drop(conn);

        sqlite.migrate_repos_to_latest().await.unwrap();

        let uow = sqlite.begin().await.unwrap();
        let legacy = uow
            .benutzer()
            .find_by_email(&EmailAdresse::normalisiert("legacy@example.at").unwrap())
            .await
            .unwrap();
        let legacy_konto_id = legacy.konto_id().expect("legacy user must have konto_id");
        let legacy_konto = uow.konten().find_by_id(legacy_konto_id).await.unwrap();
        assert!(legacy_konto.is_verified());

        let fresh_user = uow
            .benutzer()
            .create(NeuerBenutzer::registrierung(
                EmailAdresse::normalisiert("fresh@example.at").unwrap(),
                now,
            ))
            .await
            .unwrap();
        assert_eq!(fresh_user.konto_id(), None);
        let fresh_konto = uow
            .konten()
            .create(NeuesKonto::neu(fresh_user.id(), hashed, now))
            .await
            .unwrap();
        assert!(!fresh_konto.is_verified());
        uow.rollback().await.unwrap();
    }
}
