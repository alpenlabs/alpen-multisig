use super::*;
use async_trait::async_trait;
use bdk_electrum::electrum_client::{Client, ConfigBuilder};
use bitcoin::Txid;
use payout_admin_core::electrum::{chain_facts, spent_outputs, HistoryScan, ParentRequest};
use payout_admin_core::past::{ChainCheck, ChainFacts};

#[async_trait]
pub trait Blockchain: Send + Sync {
    /// The outputs that `outpoints` name, from confirmed or unconfirmed transactions. An outpoint
    /// that the server does not know is missing from the map. Fails with
    /// [`AppError::Unavailable`] when the server cannot be asked.
    async fn outputs(&self, outpoints: BTreeSet<OutPoint>) -> Result<HashMap<OutPoint, TxOut>>;

    /// What the server says about each transaction of `checks`: its confirmations and block
    /// time, and, while the server does not know it, the confirmations of a conflicting spend.
    async fn facts(&self, checks: Vec<ChainCheck>) -> Result<BTreeMap<Txid, ChainFacts>>;
}

fn unavailable(error: impl std::fmt::Display) -> AppError {
    AppError::Unavailable(format!("Electrum: {error}"))
}

pub struct Electrum {
    url: String,
    connection: Arc<std::sync::Mutex<Option<Client>>>,
}

impl Electrum {
    pub fn new(url: &str) -> Self {
        Self {
            url: url.into(),
            connection: Default::default(),
        }
    }
}

impl Electrum {
    /// Runs `operation` on the connection, connecting first if needed. A failed operation drops
    /// the connection, so the next call connects again.
    pub(crate) async fn with_client<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Client) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let url = self.url.clone();
        let connection = self.connection.clone();

        tokio::task::spawn_blocking(move || {
            let mut client = connection
                .lock()
                .map_err(|_| internal(anyhow::anyhow!("Electrum connection lock poisoned")))?;
            if client.is_none() {
                *client = Some(
                    Client::from_config(
                        &url,
                        ConfigBuilder::new()
                            .timeout(Some(Duration::from_secs(10)))
                            .build(),
                    )
                    .map_err(unavailable)?,
                );
            }

            let result = operation(client.as_ref().expect("connected above"));

            if result.is_err() {
                *client = None;
            }

            result
        })
        .await
        .map_err(internal)?
    }
}

#[async_trait]
impl Blockchain for Electrum {
    async fn outputs(&self, outpoints: BTreeSet<OutPoint>) -> Result<HashMap<OutPoint, TxOut>> {
        self.with_client(move |client| {
            spent_outputs(client, &outpoints, ParentRequest::Raw).map_err(unavailable)
        })
        .await
    }

    async fn facts(&self, checks: Vec<ChainCheck>) -> Result<BTreeMap<Txid, ChainFacts>> {
        self.with_client(move |client| {
            chain_facts(client, &checks, HistoryScan::FirstConflict).map_err(unavailable)
        })
        .await
    }
}
