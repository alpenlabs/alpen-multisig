use std::time::Duration;

use asm_admin_core::bundle::{Bundle, BundleFile};
use serde::Serialize;
use tokio::time::timeout;

use super::local_database::{LocalDatabase, Refresh};
use crate::application::orchestrator_client::{OrchestratorClient, OrchestratorError};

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

    /// Return whether to stop this refresh instead of trying the next upload.
    fn failure(&mut self, error: OrchestratorError) -> bool {
        let signed_out = matches!(error, OrchestratorError::Backend { status: 401, .. });
        self.sync_error = Some(SyncError {
            code: if signed_out { "signed_out" } else { "failed" },
            message: error.to_string(),
        });

        signed_out || matches!(error, OrchestratorError::Request(_))
    }
}

const SYNC_TIMEOUT: Duration = Duration::from_secs(30);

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
        let complete = read.covers_signers(&answer, sent);
        let id = self.merge(read, answer, false)?;

        if !complete {
            return Err(format!(
                "The coordinator did not acknowledge all signers of {id}"
            ));
        }

        Ok(())
    }

    pub async fn synchronize(
        &mut self,
        read: &Refresh<'_>,
        client: &impl OrchestratorClient,
    ) -> Sync {
        self.synchronize_with_limit(read, client, SYNC_TIMEOUT)
            .await
    }

    pub(super) async fn synchronize_with_limit(
        &mut self,
        read: &Refresh<'_>,
        client: &impl OrchestratorClient,
        limit: Duration,
    ) -> Sync {
        let mut sync = Sync::default();

        if timeout(limit, self.sync_bundles(read, client, &mut sync))
            .await
            .is_err()
        {
            sync.sync_error = Some(SyncError {
                code: "failed",
                message: "Coordinator sync timed out.".into(),
            });
        }

        sync
    }

    async fn sync_bundles(
        &mut self,
        read: &Refresh<'_>,
        client: &impl OrchestratorClient,
        sync: &mut Sync,
    ) {
        match client.bundles().await {
            Ok(files) => {
                for file in files {
                    if let Err(reason) = self.download(read, file.get()) {
                        sync.refused.push(Refusal {
                            direction: "download",
                            bundle_id: None,
                            reason,
                        });
                    }
                }
            }
            Err(error) => {
                if sync.failure(error) {
                    return;
                }
            }
        }

        let pending: Vec<_> = self
            .held
            .values()
            .filter(|held| held.queued)
            .map(|held| held.bundle.clone())
            .collect();

        for sent in pending {
            let reason = match client.upload(&read.current_file(&sent)).await {
                Ok(reply) => match self.reply(read, &sent, reply.get()) {
                    Ok(()) => continue,
                    Err(reason) => reason,
                },
                Err(OrchestratorError::Backend {
                    status: 400 | 409 | 413 | 415 | 422,
                    message,
                }) => {
                    self.finish_upload(&sent);
                    message
                }
                Err(error) => {
                    if sync.failure(error) {
                        break;
                    }

                    continue;
                }
            };
            sync.refused.push(Refusal {
                direction: "upload",
                bundle_id: Some(sent.id().to_string()),
                reason,
            });
        }
    }
}
