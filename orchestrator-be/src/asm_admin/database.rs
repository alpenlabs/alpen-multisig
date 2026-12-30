//! One network per database. ASM bundles are never deleted.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Result};
use asm_admin_core::{
    bundle::{Bundle, BundleFile},
    status::Outcome,
    wire::OutcomesResponse,
};
use sqlx::PgPool;
use strata_asm_admin_types::Role;
use tokio::sync::Mutex;

/// Role, bundle and outcome by ID.
type Rows = BTreeMap<String, (String, String, Option<Outcome>)>;

#[derive(Clone)]
pub(crate) enum Database {
    Memory(Arc<Mutex<Rows>>),
    Postgres(PgPool),
}

fn merge(upload: &Bundle, stored: Option<(&str, &str)>) -> Result<BundleFile> {
    let Some((role, body)) = stored else {
        return Ok(upload.to_file());
    };
    ensure!(role == upload.role().name(), "incorrect stored role");

    Ok(upload.merge_into_stored(BundleFile::from_json(body)?)?)
}

impl Database {
    pub(crate) fn new(pool: Option<PgPool>) -> Self {
        match pool {
            Some(pool) => Self::Postgres(pool),
            None => Self::Memory(Default::default()),
        }
    }

    pub(super) async fn list(&self, role: Role) -> Result<Vec<BundleFile>> {
        match self {
            Self::Memory(rows) => rows
                .lock()
                .await
                .values()
                .filter(|(stored_role, _, _)| stored_role == role.name())
                .map(|(_, body, _)| BundleFile::from_json(body).map_err(Into::into))
                .collect(),
            Self::Postgres(pool) => {
                let bodies: Vec<String> = sqlx::query_scalar(
                    "SELECT body FROM asm_admin_bundles WHERE role = $1 ORDER BY id",
                )
                .bind(role.name())
                .fetch_all(pool)
                .await?;

                bodies
                    .iter()
                    .map(|body| BundleFile::from_json(body).map_err(Into::into))
                    .collect()
            }
        }
    }

    /// If uploads overlap, the second merge must see the first one's signatures.
    pub(super) async fn save(&self, upload: &Bundle) -> Result<BundleFile> {
        let id = upload.id().to_string();
        let role = upload.role().name();

        match self {
            Self::Memory(rows) => {
                let mut rows = rows.lock().await;
                let stored = rows.get(&id);
                let file = merge(upload, stored.map(|(role, body, _)| (&**role, &**body)))?;
                let outcome = stored.and_then(|(_, _, outcome)| *outcome);
                rows.insert(id, (role.into(), file.to_json(), outcome));

                Ok(file)
            }
            Self::Postgres(pool) => {
                let mut transaction = pool.begin().await?;
                // As in payout, take the lock before the read at READ COMMITTED.
                // A row lock alone cannot protect two simultaneous first uploads.
                const ASM_BUNDLE_LOCK: i64 = 0x0061_736d;
                sqlx::query("SELECT pg_advisory_xact_lock($1)")
                    .bind(ASM_BUNDLE_LOCK)
                    .execute(&mut *transaction)
                    .await?;
                let stored: Option<(String, String)> =
                    sqlx::query_as("SELECT role, body FROM asm_admin_bundles WHERE id = $1")
                        .bind(&id)
                        .fetch_optional(&mut *transaction)
                        .await?;
                let file = merge(
                    upload,
                    stored.as_ref().map(|(role, body)| (&**role, &**body)),
                )?;
                sqlx::query(
                    "INSERT INTO asm_admin_bundles (id, role, body) VALUES ($1, $2, $3)
                     ON CONFLICT (id) DO UPDATE SET body = EXCLUDED.body",
                )
                .bind(id)
                .bind(role)
                .bind(file.to_json())
                .execute(&mut *transaction)
                .await?;
                transaction.commit().await?;

                Ok(file)
            }
        }
    }

    async fn rows(&self) -> Result<Rows> {
        match self {
            Self::Memory(rows) => Ok(rows.lock().await.clone()),
            Self::Postgres(pool) => {
                let rows: Vec<(String, String, String, Option<String>)> =
                    sqlx::query_as("SELECT id, role, body, outcome FROM asm_admin_bundles")
                        .fetch_all(pool)
                        .await?;

                // An outcome that cannot be read is looked up again.
                Ok(rows
                    .into_iter()
                    .map(|(id, role, body, outcome)| {
                        let outcome = outcome.and_then(|text| serde_json::from_str(&text).ok());

                        (id, (role, body, outcome))
                    })
                    .collect())
            }
        }
    }

    pub(super) async fn outcomes(&self, role: Role) -> Result<OutcomesResponse> {
        let rows = self.rows().await?;

        Ok(rows
            .into_iter()
            .filter(|(_, (stored_role, _, _))| stored_role == role.name())
            .filter_map(|(id, (_, _, outcome))| Some((id, outcome?)))
            .collect())
    }

    /// The bundles to look up if the ASM node's newest block is at `newest_height`. If the node is
    /// still below a saved outcome, then it cannot say anything about it.
    pub(super) async fn without_final_outcome(&self, newest_height: u32) -> Result<Vec<String>> {
        let rows = self.rows().await?;

        Ok(rows
            .into_values()
            .filter(|(_, _, outcome)| {
                outcome.is_none_or(|outcome| !outcome.is_final && outcome.height <= newest_height)
            })
            .map(|(_, body, _)| body)
            .collect())
    }

    pub(super) async fn set_outcome(&self, id: &str, outcome: Option<Outcome>) -> Result<()> {
        match self {
            Self::Memory(rows) => {
                if let Some((_, _, saved)) = rows.lock().await.get_mut(id) {
                    *saved = outcome;
                }
            }
            Self::Postgres(pool) => {
                let outcome = outcome
                    .map(|outcome| serde_json::to_string(&outcome))
                    .transpose()?;
                sqlx::query(
                    "UPDATE asm_admin_bundles SET outcome = $2
                     WHERE id = $1 AND outcome IS DISTINCT FROM $2",
                )
                .bind(id)
                .bind(outcome)
                .execute(pool)
                .await?;
            }
        }

        Ok(())
    }
}
