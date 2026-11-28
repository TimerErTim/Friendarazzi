use async_trait::async_trait;
use molting::UpMigration;

/// Persist external OIDC identities, FK links on `benutzer`, auth states, and exchange codes.
pub struct Migration;

#[async_trait]
impl UpMigration<libsql::Transaction, libsql::Error> for Migration {
    fn version(&self) -> usize {
        7
    }

    fn description(&self) -> Option<&'static str> {
        Some("Add external_identity, benutzer OIDC FKs, oidc_auth_state, and oidc_exchange_code")
    }

    async fn up(&self, transaction: &mut libsql::Transaction) -> Result<(), libsql::Error> {
        transaction
            .execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS "external_identity" (
                    id TEXT PRIMARY KEY,
                    benutzer_id TEXT NOT NULL REFERENCES "benutzer" (id) ON DELETE CASCADE,
                    provider_id TEXT NOT NULL,
                    subject TEXT NOT NULL,
                    provider_email TEXT,
                    created_at TEXT NOT NULL,
                    _version INTEGER NOT NULL DEFAULT 0,
                    UNIQUE (provider_id, subject),
                    UNIQUE (benutzer_id, provider_id)
                );

                CREATE INDEX IF NOT EXISTS "idx_external_identity_benutzer_id"
                    ON "external_identity" (benutzer_id);

                ALTER TABLE "benutzer"
                    ADD COLUMN google_oidc_id TEXT REFERENCES "external_identity" (id) ON DELETE SET NULL;

                ALTER TABLE "benutzer"
                    ADD COLUMN apple_oidc_id TEXT REFERENCES "external_identity" (id) ON DELETE SET NULL;

                CREATE UNIQUE INDEX IF NOT EXISTS "idx_benutzer_google_oidc_id"
                    ON "benutzer" (google_oidc_id)
                    WHERE google_oidc_id IS NOT NULL;

                CREATE UNIQUE INDEX IF NOT EXISTS "idx_benutzer_apple_oidc_id"
                    ON "benutzer" (apple_oidc_id)
                    WHERE apple_oidc_id IS NOT NULL;

                CREATE TABLE IF NOT EXISTS "oidc_auth_state" (
                    id TEXT PRIMARY KEY,
                    provider_id TEXT NOT NULL,
                    state_hash TEXT NOT NULL UNIQUE,
                    browser_binding_hash TEXT NOT NULL,
                    nonce TEXT NOT NULL,
                    pkce_verifier TEXT NOT NULL,
                    mode TEXT NOT NULL,
                    benutzer_id TEXT REFERENCES "benutzer" (id) ON DELETE CASCADE,
                    return_to TEXT,
                    created_at TEXT NOT NULL,
                    expires_at TEXT NOT NULL,
                    _version INTEGER NOT NULL DEFAULT 0
                );

                CREATE INDEX IF NOT EXISTS "idx_oidc_auth_state_benutzer_id"
                    ON "oidc_auth_state" (benutzer_id);

                CREATE INDEX IF NOT EXISTS "idx_oidc_auth_state_expires_at"
                    ON "oidc_auth_state" (expires_at);

                CREATE TABLE IF NOT EXISTS "oidc_exchange_code" (
                    id TEXT PRIMARY KEY,
                    code_hash TEXT NOT NULL UNIQUE,
                    benutzer_id TEXT NOT NULL REFERENCES "benutzer" (id) ON DELETE CASCADE,
                    purpose TEXT NOT NULL,
                    expires_at TEXT NOT NULL,
                    _version INTEGER NOT NULL DEFAULT 0
                );

                CREATE INDEX IF NOT EXISTS "idx_oidc_exchange_code_benutzer_id"
                    ON "oidc_exchange_code" (benutzer_id);

                CREATE INDEX IF NOT EXISTS "idx_oidc_exchange_code_expires_at"
                    ON "oidc_exchange_code" (expires_at);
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
            konto::{
                NewExternalIdentity, NewOidcAuthState, NewOidcExchangeCode, OidcExchangePurpose,
                OidcFlowMode, OidcProviderId, SecretToken,
            },
        },
        ports::RepositoryError,
        uow::UnitOfWorkProvider,
    };

    use crate::{SQLiteInstance, migrations::MIGRATIONS};

    #[test_log::test(tokio::test)]
    async fn upgrades_from_v6_with_oidc_fks_constraints_and_binding_hash() {
        let sqlite = SQLiteInstance::in_temp_dir().await.unwrap();
        let mut conn = sqlite.create_connection().await.unwrap();
        MIGRATIONS.apply(&mut conn, Some(6)).await.unwrap();
        drop(conn);

        sqlite.migrate_repos_to_latest().await.unwrap();

        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let uow = sqlite.begin().await.unwrap();
        let mut user = uow
            .benutzer()
            .create(NeuerBenutzer::registrierung(
                EmailAdresse::normalisiert("oidc@example.at").unwrap(),
                now,
            ))
            .await
            .unwrap();
        let identity = uow
            .external_identities()
            .create(
                NewExternalIdentity::new(
                    user.id(),
                    OidcProviderId::parse("google").unwrap(),
                    "sub-123",
                    Some(user.email_address().clone()),
                    now,
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(identity.provider_id().as_str(), "google");

        // Second Google identity for the same user violates UNIQUE (benutzer_id, provider_id).
        let dup = uow
            .external_identities()
            .create(
                NewExternalIdentity::new(
                    user.id(),
                    OidcProviderId::parse("google").unwrap(),
                    "sub-456",
                    None,
                    now,
                )
                .unwrap(),
            )
            .await;
        assert!(matches!(
            dup.unwrap_err().current_context(),
            RepositoryError::Conflict
        ));

        user.attach_external_identity(identity.provider_id(), identity.id());
        uow.benutzer().update(&mut user).await.unwrap();
        let reloaded = uow.benutzer().find_by_id(user.id()).await.unwrap();
        assert_eq!(reloaded.google_oidc_id(), Some(identity.id()));
        assert_eq!(reloaded.apple_oidc_id(), None);

        let state_tok = SecretToken::random().unwrap();
        let bind_tok = SecretToken::random().unwrap();
        let state = uow
            .oidc_auth_states()
            .create(NewOidcAuthState::new(
                OidcProviderId::parse("google").unwrap(),
                state_tok.hash(),
                bind_tok.hash(),
                "nonce",
                "verifier",
                OidcFlowMode::Login,
                None,
                now,
            ))
            .await
            .unwrap();
        assert!(state.matches_binding_hash(&bind_tok.hash()));
        uow.oidc_auth_states().delete(state).await.unwrap();

        let code_tok = SecretToken::random().unwrap();
        let code = uow
            .oidc_exchange_codes()
            .create(NewOidcExchangeCode::new(
                code_tok.hash(),
                user.id(),
                OidcExchangePurpose::Session,
                now,
            ))
            .await
            .unwrap();
        uow.oidc_exchange_codes().delete(code).await.unwrap();

        // Deleting external_identity directly relies on ON DELETE SET NULL for benutzer.google_oidc_id.
        uow.external_identities().delete(identity).await.unwrap();
        let after_delete = uow.benutzer().find_by_id(user.id()).await.unwrap();
        assert_eq!(after_delete.google_oidc_id(), None);

        assert!(
            uow.konten()
                .find_by_benutzer(user.id())
                .await
                .unwrap()
                .is_empty()
        );
        uow.commit().await.unwrap();
    }
}
