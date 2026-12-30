use std::time::Duration;

use asm_admin_core::bundle::{Bundle, BundleFile};
use serde::Serialize;
use tokio::time::timeout;

use super::{AsmAdminState, Authority, LocalDatabase, PublicKey, Refresh};
use crate::application::{
    orchestrator_auth,
    orchestrator_client::{OrchestratorClient, OrchestratorError},
};

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sync {
    pub sync_error: Option<SyncError>,
    pub refused: Vec<Refusal>,
}

#[derive(Debug, Serialize)]
pub struct SyncError {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub direction: &'static str,
    pub bundle_id: Option<String>,
    pub reason: String,
}

impl Sync {
    pub fn signed_out(message: String) -> Self {
        Self {
            sync_error: Some(SyncError {
                code: "signed_out",
                message,
            }),
            refused: vec![],
        }
    }

    /// Return whether to stop this pass instead of trying the next upload.
    fn failure(&mut self, error: OrchestratorError) -> bool {
        let signed_out = matches!(error, OrchestratorError::Backend { status: 401, .. });
        self.sync_error = Some(SyncError {
            code: if signed_out { "signed_out" } else { "failed" },
            message: error.to_string(),
        });

        signed_out || matches!(error, OrchestratorError::Request(_))
    }
}

pub(super) const SYNC_TIMEOUT: Duration = Duration::from_secs(30);

impl LocalDatabase {
    fn download(&mut self, read: &Refresh<'_>, text: &str) -> Result<(), String> {
        let file = BundleFile::from_json(text).map_err(|error| error.to_string())?;
        let checked = read.check(file)?;
        self.merge(read, checked.bundle, false)?;

        Ok(())
    }

    /// A final refusal only consumes the work actually sent.
    fn finish_upload(&mut self, sent: &Bundle) {
        if let Some(held) = self.held.get_mut(&sent.id().to_string()) {
            if &held.bundle == sent {
                held.queued = false;
            }
        }
    }

    pub(super) fn reply(
        &mut self,
        read: &Refresh<'_>,
        sent: &Bundle,
        text: &str,
    ) -> Result<(), String> {
        let file = BundleFile::from_json(text).map_err(|error| error.to_string())?;
        let answer = read.check(file)?.bundle;

        if answer.id() != sent.id() {
            return Err("The coordinator answered with a different bundle".into());
        }

        // Check the response against what was sent. Merge compares it with
        // what we hold now, including any signatures added during the upload.
        let complete = read.covers_entries(&answer, sent);
        let id = self.merge(read, answer, false)?;

        if !complete {
            return Err(format!(
                "The coordinator did not acknowledge all signers and reveals of {id}"
            ));
        }

        Ok(())
    }
}

const WALLET_CHANGED: &str = "The connected wallet changed during sync";

impl AsmAdminState {
    pub async fn synchronize(&self, authority: Authority, base_url: &str) -> Sync {
        self.synchronize_with_limit(authority, SYNC_TIMEOUT, || {
            orchestrator_auth::authenticated_client_for(base_url, authority.as_str())
        })
        .await
    }

    pub(super) async fn synchronize_with_limit<Client: OrchestratorClient>(
        &self,
        authority: Authority,
        limit: Duration,
        connect: impl FnOnce() -> Result<Client, String>,
    ) -> Sync {
        let signer = self.store.lock().await.signer;
        let _pass = self.sync.lock().await;
        let client = match connect() {
            Ok(client) => client,
            Err(message) => return Sync::signed_out(message),
        };
        let mut sync = Sync::default();
        let result = timeout(
            limit,
            self.sync_bundles(authority, signer, &client, &mut sync),
        )
        .await
        .unwrap_or_else(|_| Err("Coordinator sync timed out.".into()));

        if let Err(message) = result {
            sync.sync_error = Some(SyncError {
                code: "failed",
                message,
            });
        }

        sync
    }

    async fn sync_bundles(
        &self,
        authority: Authority,
        signer: Option<PublicKey>,
        client: &impl OrchestratorClient,
        sync: &mut Sync,
    ) -> Result<(), String> {
        let signer = signer.ok_or("Select a wallet before choosing a role")?;
        let files = match client.bundles().await {
            Ok(files) => files,
            Err(error) => {
                if sync.failure(error) {
                    return Ok(());
                }

                vec![]
            }
        };

        let pending = self
            .local(authority, |database, read| {
                if signer != read.signer {
                    return Err(WALLET_CHANGED.into());
                }

                for file in files {
                    if let Err(reason) = database.download(read, file.get()) {
                        sync.refused.push(Refusal {
                            direction: "download",
                            bundle_id: None,
                            reason,
                        });
                    }
                }

                Ok(database
                    .held
                    .values()
                    .filter(|held| held.queued)
                    .map(|held| (held.bundle.clone(), read.current_file(&held.bundle)))
                    .collect::<Vec<_>>())
            })
            .await?;

        for (sent, file) in pending {
            let response = match client.upload(&file).await {
                Ok(reply) => Ok(reply),
                Err(OrchestratorError::Backend {
                    status: 400 | 409 | 413 | 415 | 422,
                    message,
                }) => Err(message),
                Err(error) => {
                    if sync.failure(error) {
                        return Ok(());
                    }

                    continue;
                }
            };

            self.local(authority, |database, read| {
                if signer != read.signer {
                    return Err(WALLET_CHANGED.into());
                }

                let result = match response {
                    Ok(reply) => {
                        // Only signers included in the file need an acknowledgment.
                        let uploaded = read.check(file)?.bundle;

                        database.reply(read, &uploaded, reply.get())
                    }
                    Err(message) => {
                        database.finish_upload(&sent);

                        Err(message)
                    }
                };

                if let Err(reason) = result {
                    sync.refused.push(Refusal {
                        direction: "upload",
                        bundle_id: Some(sent.id().to_string()),
                        reason,
                    });
                }

                Ok(())
            })
            .await?;
        }

        // Bundles come first. If this call fails, then the app keeps the outcomes it has.
        match client.outcomes().await {
            Ok(outcomes) => {
                let mut store = self.store.lock().await;

                if store.signer != Some(signer) {
                    return Err(WALLET_CHANGED.into());
                }

                if let Some(database) = store.roles.get_mut(&authority) {
                    for (id, held) in &mut database.held {
                        held.unverified = outcomes.get(id).copied();
                    }
                }
            }
            Err(error) => tracing::debug!(%error, "cannot read the coordinator's outcomes"),
        }

        Ok(())
    }
}
