use asm_admin_core::bundle::{Bundle, BundleFile};
use serde::Serialize;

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

    fn failure(&mut self, error: OrchestratorError) -> bool {
        let signed_out = matches!(error, OrchestratorError::Backend { status: 401, .. });
        self.sync_error = Some(SyncError {
            code: if signed_out { "signed_out" } else { "failed" },
            message: error.to_string(),
        });

        signed_out
    }
}

impl LocalDatabase {
    fn download(&mut self, read: &Refresh<'_>, text: &str) -> Result<(), String> {
        let file = BundleFile::from_json(text).map_err(|error| error.to_string())?;
        let checked = read.check(file)?;
        self.merge(read, checked.bundle, false)?;

        Ok(())
    }

    /// A refusal or acknowledgment only consumes the work actually sent.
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

        let complete = sent.current_signatures(read.authority).all(|(key, _)| {
            answer
                .current_signatures(read.authority)
                .any(|(other, _)| key == other)
        });
        // An answer may add signatures itself. Only a local change since the
        // request was prepared needs another upload after a complete answer.
        let unchanged = self.get(&sent.id().to_string())?.bundle == *sent;
        let id = self.merge(read, answer, false)?;

        if !complete {
            return Err(format!(
                "The coordinator did not acknowledge every signer of {id}"
            ));
        }

        if unchanged {
            if let Some(held) = self.held.get_mut(&id) {
                held.queued = false;
            }
        }

        Ok(())
    }

    pub async fn synchronize(
        &mut self,
        read: &Refresh<'_>,
        client: &impl OrchestratorClient,
    ) -> Sync {
        let mut sync = Sync::default();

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
                    return sync;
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

        sync
    }
}
