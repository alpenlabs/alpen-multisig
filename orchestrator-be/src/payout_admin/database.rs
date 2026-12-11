//! Payout-only storage of block payouts bundles and the Past list. Merging under one lock preserves
//! signatures across server instances.
use super::*;
use async_trait::async_trait;
use bitcoin::Txid;
use payout_admin_core::bundle::{Bundle, BundleStatus};
use payout_admin_core::past::{self, ChainFacts, Ending, PastTransaction};

/// The timestamp and status of each bundle classified by this cleanup pass.
pub(super) type Classified = BTreeMap<BundleId, (SystemTime, BundleStatus)>;

#[async_trait]
pub(super) trait Database: Send + Sync {
    /// Every stored bundle, ordered by bundle ID.
    async fn list(&self) -> Result<Vec<BundleFile>>;

    /// If two uploads of the same bundle arrive at the same time, then the stored bundle
    /// holds the signatures of both. Read, merge and write under the same lock.
    async fn save(
        &self,
        deployment: &Deployment,
        upload: &Bundle,
        now: SystemTime,
    ) -> Result<BundleFile>;

    /// The Past list, ascending by transaction ID. Entries stay here permanently.
    async fn past(&self) -> Result<Vec<PastTransaction>>;

    /// If the coordinator deletes a bundle, then its creation timestamp is the one the
    /// cleanup pass classified. Signatures do not affect whether a bundle has ended, but a
    /// later creation timestamp can make an expired bundle live again.
    async fn end(
        &self,
        classified: &Classified,
        facts: &BTreeMap<Txid, ChainFacts>,
    ) -> Result<Ending>;
}

fn merge(
    stored: Option<&BundleFile>,
    deployment: &Deployment,
    upload: &Bundle,
    now: SystemTime,
) -> Result<BundleFile> {
    match stored {
        Some(file) => Ok(StoredBundle::from_file(file)
            .map_err(internal)?
            .merge(deployment, upload, now)
            .map_err(refused)?
            .to_file()),
        None => Ok(upload.to_file()),
    }
}

/// Apply the cleanup pass to the bundles held under the write lock. A new or renewed
/// bundle stays and keeps any shared transaction from moving to Past.
fn ending<'a>(
    files: impl Iterator<Item = &'a BundleFile>,
    classified: &Classified,
    facts: &BTreeMap<Txid, ChainFacts>,
) -> Ending {
    let mut held = BTreeMap::new();
    let mut statuses = BTreeMap::new();

    for file in files {
        let txids = file.txids();
        let id = BundleId::from_txids(txids.iter().copied());
        held.insert(id, txids);

        if let Some((timestamp, status)) = classified.get(&id) {
            if *timestamp == file.created_at {
                statuses.insert(id, status.clone());
            }
        }
    }

    past::end_bundles(&held, &statuses, facts, |_| true)
}

#[derive(Default)]
struct Store {
    bundles: BTreeMap<BundleId, BundleFile>,
    past: BTreeMap<Txid, Option<SystemTime>>,
}

/// Process-local bundles keyed by bundle ID and the Past list, used when no database pool is
/// supplied.
#[derive(Default)]
pub struct InMemory(tokio::sync::Mutex<Store>);

#[async_trait]
impl Database for InMemory {
    async fn list(&self) -> Result<Vec<BundleFile>> {
        Ok(self.0.lock().await.bundles.values().cloned().collect())
    }

    async fn save(
        &self,
        deployment: &Deployment,
        upload: &Bundle,
        now: SystemTime,
    ) -> Result<BundleFile> {
        let mut store = self.0.lock().await;
        let stored = store.bundles.get(&upload.id());
        let file = merge(stored, deployment, upload, now)?;

        if stored != Some(&file) {
            store.bundles.insert(upload.id(), file.clone());
        }

        Ok(file)
    }

    async fn past(&self) -> Result<Vec<PastTransaction>> {
        Ok(self
            .0
            .lock()
            .await
            .past
            .iter()
            .map(|(txid, block_time)| PastTransaction {
                txid: *txid,
                block_time: *block_time,
            })
            .collect())
    }

    async fn end(
        &self,
        classified: &Classified,
        facts: &BTreeMap<Txid, ChainFacts>,
    ) -> Result<Ending> {
        let mut store = self.0.lock().await;
        let ending = ending(store.bundles.values(), classified, facts);
        store.bundles.retain(|id, _| !ending.deleted.contains(id));
        for entry in &ending.past {
            store.past.entry(entry.txid).or_insert(entry.block_time);
        }

        Ok(ending)
    }
}

/// Stores bundles in PostgreSQL table `payout_admin_bundles` and the Past list in
/// `payout_admin_past`.
pub struct Postgres(pub sqlx::PgPool);

/// Serializes uploads and cleanup across coordinator instances. Relies on READ COMMITTED, the
/// Postgres default: a statement after the lock sees every write committed before the lock was
/// granted.
const BUNDLE_LOCK: i64 = 0x7061_796f_7574;

async fn lock(transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(BUNDLE_LOCK)
        .execute(&mut **transaction)
        .await
        .map_err(internal)?;

    Ok(())
}

/// A row of `payout_admin_past`.
fn past_entry((txid, block_time): (String, Option<i64>)) -> Result<PastTransaction> {
    Ok(PastTransaction {
        txid: txid.parse().map_err(internal)?,
        block_time: block_time
            .map(|seconds| {
                let seconds = u64::try_from(seconds).map_err(internal)?;

                unix_seconds::moment(seconds).map_err(bad)
            })
            .transpose()?,
    })
}

fn block_time_seconds(block_time: Option<SystemTime>) -> Result<Option<i64>> {
    block_time
        .map(|time| {
            let seconds = unix_seconds::seconds(time).map_err(internal)?;

            i64::try_from(seconds).map_err(internal)
        })
        .transpose()
}

#[async_trait]
impl Database for Postgres {
    async fn list(&self) -> Result<Vec<BundleFile>> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT id, body FROM payout_admin_bundles ORDER BY id")
                .fetch_all(&self.0)
                .await
                .map_err(internal)?;
        let mut stored = Vec::with_capacity(rows.len());
        for (id, body) in rows {
            match BundleFile::from_json(&body) {
                Ok(file) => stored.push(file),
                Err(error) => tracing::warn!(%id, %error, "skipping unreadable stored bundle"),
            }
        }

        Ok(stored)
    }

    async fn save(
        &self,
        deployment: &Deployment,
        upload: &Bundle,
        now: SystemTime,
    ) -> Result<BundleFile> {
        let mut transaction = self.0.begin().await.map_err(internal)?;
        lock(&mut transaction).await?;
        let body: Option<String> =
            sqlx::query_scalar("SELECT body FROM payout_admin_bundles WHERE id=$1")
                .bind(upload.id().to_string())
                .fetch_optional(&mut *transaction)
                .await
                .map_err(internal)?;
        let stored = body
            .as_deref()
            .map(BundleFile::from_json)
            .transpose()
            .map_err(internal)?;
        let file = merge(stored.as_ref(), deployment, upload, now)?;

        if stored.as_ref() == Some(&file) {
            return Ok(file);
        }

        sqlx::query("INSERT INTO payout_admin_bundles (id, body) VALUES ($1, $2) ON CONFLICT (id) DO UPDATE SET body=EXCLUDED.body")
            .bind(upload.id().to_string())
            .bind(serde_json::to_string(&file).map_err(internal)?)
            .execute(&mut *transaction).await.map_err(internal)?;
        transaction.commit().await.map_err(internal)?;

        Ok(file)
    }

    async fn past(&self) -> Result<Vec<PastTransaction>> {
        let rows: Vec<(String, Option<i64>)> =
            sqlx::query_as("SELECT txid, block_time FROM payout_admin_past")
                .fetch_all(&self.0)
                .await
                .map_err(internal)?;
        let mut entries = rows
            .into_iter()
            .map(past_entry)
            .collect::<Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.txid);

        Ok(entries)
    }

    async fn end(
        &self,
        classified: &Classified,
        facts: &BTreeMap<Txid, ChainFacts>,
    ) -> Result<Ending> {
        let mut transaction = self.0.begin().await.map_err(internal)?;
        lock(&mut transaction).await?;
        let bodies: Vec<String> = sqlx::query_scalar("SELECT body FROM payout_admin_bundles")
            .fetch_all(&mut *transaction)
            .await
            .map_err(internal)?;
        let files = bodies
            .iter()
            .map(|body| BundleFile::from_json(body).map_err(internal))
            .collect::<Result<Vec<_>>>()?;
        let ending = ending(files.iter(), classified, facts);
        let deleted: Vec<String> = ending.deleted.iter().map(ToString::to_string).collect();
        sqlx::query("DELETE FROM payout_admin_bundles WHERE id = ANY($1)")
            .bind(&deleted)
            .execute(&mut *transaction)
            .await
            .map_err(internal)?;
        for entry in &ending.past {
            sqlx::query("INSERT INTO payout_admin_past (txid, block_time) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                .bind(entry.txid.to_string())
                .bind(block_time_seconds(entry.block_time)?)
                .execute(&mut *transaction)
                .await
                .map_err(internal)?;
        }
        transaction.commit().await.map_err(internal)?;

        Ok(ending)
    }
}
