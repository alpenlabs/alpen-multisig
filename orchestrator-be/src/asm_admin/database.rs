//! One network per database. ASM bundles are never deleted.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Result};
use asm_admin_core::bundle::{Bundle, BundleFile};
use bitcoin::Network;
use sqlx::PgPool;
use strata_asm_admin_types::Role;
use tokio::sync::Mutex;

type Rows = BTreeMap<String, (String, String)>;

#[derive(Clone)]
pub(crate) enum Database {
    Memory(Arc<Mutex<Rows>>),
    Postgres(PgPool),
}

fn read(id: &str, body: &str, role: Role, network: Network) -> Result<BundleFile> {
    let file = BundleFile::from_json(body)?;
    file.validate_stored(network, role, id)?;

    Ok(file)
}

fn merge(upload: &Bundle, stored: Option<&(String, String)>) -> Result<BundleFile> {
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

    pub(super) async fn list(&self, role: Role, network: Network) -> Result<Vec<BundleFile>> {
        match self {
            Self::Memory(rows) => rows
                .lock()
                .await
                .iter()
                .filter(|(_, (stored_role, _))| stored_role == role.name())
                .map(|(id, (_, body))| read(id, body, role, network))
                .collect(),
            Self::Postgres(pool) => {
                let rows: Vec<(String, String)> = sqlx::query_as(
                    "SELECT id, body FROM asm_admin_bundles WHERE role = $1 ORDER BY id",
                )
                .bind(role.name())
                .fetch_all(pool)
                .await?;

                rows.iter()
                    .map(|(id, body)| read(id, body, role, network))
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
                let file = merge(upload, rows.get(&id))?;
                rows.insert(id, (role.into(), file.to_json()));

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
                let stored =
                    sqlx::query_as("SELECT role, body FROM asm_admin_bundles WHERE id = $1")
                        .bind(&id)
                        .fetch_optional(&mut *transaction)
                        .await?;
                let file = merge(upload, stored.as_ref())?;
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
}
