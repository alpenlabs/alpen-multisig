use std::sync::Arc;

use bitcoin::{key::UntweakedKeypair, Transaction};
use serde::{Deserialize, Serialize};

use super::AsmAdminState;
use crate::{
    application::{
        commit_funding::{
            build_pair, check_pair, AdminWalletCommitFunding, CommitFunding, PairPreview,
        },
        tx_broadcaster::{broadcast_pair_with_fallback, FailureKind, TxBroadcaster, TxOutcome},
        wallet_service::WalletService,
    },
    domain::{
        authority::Authority,
        fee_rate::{FeeRate, FALLBACK_MIN_RELAY_SAT_PER_KVB},
    },
    infrastructure::{
        bitcoin_rpc::HttpBitcoinRpcClient,
        broadcast_env::{load_broadcast_env, BroadcastEnv},
        broadcast_tx::{self, Reveal},
        electrum_broadcaster::ElectrumBroadcaster,
        node_broadcaster::NodeBroadcaster,
    },
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SendPreview {
    pub bundle_id: String,
    #[serde(flatten)]
    pub pair: PairPreview,
    pub commit_vbytes: u64,
    pub reveal_vbytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnSend {
    pub commit_txid: String,
    pub reveal_txid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<BroadcastFailure>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastFailure {
    pub code: &'static str,
    pub message: String,
    pub commit_tx_hex: String,
    pub reveal_tx_hex: String,
}

struct Plan {
    preview: SendPreview,
    wallet: Arc<WalletService>,
    environment: BroadcastEnv,
    keypair: UntweakedKeypair,
    reveal: Reveal,
    rate: FeeRate,
}

impl AsmAdminState {
    async fn plan(
        &self,
        authority: Authority,
        id: &str,
        fee_rate: u64,
        sending: bool,
    ) -> Result<Plan, String> {
        let rate = FeeRate::new(fee_rate, FALLBACK_MIN_RELAY_SAT_PER_KVB)
            .map_err(|error| error.to_string())?;
        let environment = load_broadcast_env(&self.wallet, &self.config()?)?;
        let wallet = self.wallet.current().ok_or("Connect the Admin Wallet")?;

        if wallet.network() != self.network || environment.network != self.network {
            return Err("The Admin Wallet network changed".into());
        }

        wallet.sync().await.map_err(|error| error.to_string())?;
        self.plan_with_wallet(authority, id, rate, sending, wallet, environment)
            .await
    }

    async fn plan_with_wallet(
        &self,
        authority: Authority,
        id: &str,
        rate: FeeRate,
        sending: bool,
        wallet: Arc<WalletService>,
        environment: BroadcastEnv,
    ) -> Result<Plan, String> {
        let (file, signers) = self
            .local(authority, |database, read| {
                Ok((database.approved(read, id)?, read.signers()))
            })
            .await?;
        let digest = broadcast_tx::compute_sighash(file.seq_no, &file.action_hex, self.network)?;
        let payload = broadcast_tx::build_signed_payload_bytes(
            file.seq_no,
            &file.action_hex,
            &file.signatures,
            &signers,
            &digest,
        )?;
        let keypair = if sending {
            self.envelopes
                .take(&payload)
                .ok_or("The preview changed or expired. Review it again before sending.")?
        } else {
            self.envelopes.get_or_generate(&payload)
        };
        let change = if sending {
            wallet
                .reveal_change_address()
                .await
                .map_err(|error| error.to_string())?
                .script_pubkey()
        } else {
            wallet.preview_change_script().await
        };
        let reveal = Reveal::new(
            &keypair,
            &payload,
            self.network,
            &file.action_hex,
            environment.magic_bytes,
            change,
        )?;
        let amount = reveal.commit_amount(rate)?;
        let (fee, commit_vbytes) = wallet
            .preview_commit(&reveal.commit_address, amount, rate)
            .await
            .ok_or("Insufficient funds")?;
        let pair = PairPreview::new(
            &reveal.commit_address,
            amount,
            fee,
            rate,
            self.network,
            environment.hw_device,
        )
        .map_err(|error| error.to_string())?;
        let preview = SendPreview {
            bundle_id: id.into(),
            pair,
            commit_vbytes,
            reveal_vbytes: reveal.vbytes(),
        };

        Ok(Plan {
            preview,
            wallet,
            environment,
            keypair,
            reveal,
            rate,
        })
    }

    pub async fn prepare_send(
        &self,
        authority: Authority,
        id: &str,
        fee_rate: u64,
    ) -> Result<SendPreview, String> {
        Ok(self.plan(authority, id, fee_rate, false).await?.preview)
    }

    pub async fn send(
        &self,
        authority: Authority,
        preview: SendPreview,
    ) -> Result<OwnSend, String> {
        let plan = self
            .plan(
                authority,
                &preview.bundle_id,
                preview.pair.fee_rate_sat_per_kvb,
                true,
            )
            .await?;

        let environment = &plan.environment;
        let broadcasters: Vec<Arc<dyn TxBroadcaster>> = vec![
            Arc::new(ElectrumBroadcaster::new(self.config()?.electrum_url())),
            Arc::new(NodeBroadcaster::new(Arc::new(HttpBitcoinRpcClient::new(
                &environment.btc_rpc_url,
                &environment.btc_rpc_user,
                &environment.btc_rpc_pass,
            )))),
        ];
        self.submit(authority, preview, plan, &broadcasters).await
    }

    async fn submit(
        &self,
        authority: Authority,
        preview: SendPreview,
        plan: Plan,
        broadcasters: &[Arc<dyn TxBroadcaster>],
    ) -> Result<OwnSend, String> {
        if plan.preview != preview {
            return Err("The preview changed. Review the new amounts before sending.".into());
        }

        let funding = AdminWalletCommitFunding {
            wallet_service: plan.wallet,
            preview: preview.pair,
            device: plan.environment.hw_device,
        };
        let (commit, reveal, paid) =
            build_pair(&funding, plan.reveal, &plan.keypair, plan.rate).await?;
        // From here on, every error must leave both signed transactions with the bundle.
        let delivery = match check_pair(&commit, paid, &reveal, plan.rate) {
            Ok(()) => broadcast(&funding, broadcasters, &commit, &reveal).await,
            Err(error) => {
                funding.release(commit.compute_txid());

                Err(format!("Pair not sent. {error}"))
            }
        };
        let sent = OwnSend {
            commit_txid: commit.compute_txid().to_string(),
            reveal_txid: reveal.compute_txid().to_string(),
            failure: delivery.err().map(|message| BroadcastFailure {
                code: "broadcast_failed",
                message,
                commit_tx_hex: broadcast_tx::tx_to_hex(&commit),
                reveal_tx_hex: broadcast_tx::tx_to_hex(&reveal),
            }),
        };
        let mut store = self.store.lock().await;

        // Bundles cannot be deleted while the process runs.
        if let Some(held) = store
            .roles
            .get_mut(&authority)
            .and_then(|database| database.held.get_mut(&preview.bundle_id))
        {
            held.own_sends.push(sent.clone());
        }

        if let Some(failure) = sent.failure {
            return Err(serde_json::json!(failure).to_string());
        }

        Ok(sent)
    }
}

async fn broadcast(
    funding: &dyn CommitFunding,
    broadcasters: &[Arc<dyn TxBroadcaster>],
    commit: &Transaction,
    reveal: &Transaction,
) -> Result<(), String> {
    let commit_hex = broadcast_tx::tx_to_hex(commit);
    let reveal_hex = broadcast_tx::tx_to_hex(reveal);

    if let Err(failure) = broadcast_pair_with_fallback(broadcasters, &commit_hex, &reveal_hex).await
    {
        let message = match failure.outcome {
            TxOutcome::Accepted => {
                funding.record_broadcast(commit).await;

                if failure
                    .errors
                    .iter()
                    .any(|error| error.kind == FailureKind::Ambiguous)
                {
                    "Commit accepted. Reveal delivery is uncertain."
                } else {
                    "Commit accepted. Reveal rejected or not delivered."
                }
            }
            TxOutcome::Ambiguous | TxOutcome::NotDelivered => {
                // Both raw transactions can still be submitted by hand.
                funding.track_unsettled(commit);

                if failure.outcome == TxOutcome::Ambiguous {
                    "Commit delivery is uncertain."
                } else {
                    "Commit not delivered."
                }
            }
            TxOutcome::Rejected => {
                funding.release(commit.compute_txid());
                "Commit rejected."
            }
        };

        return Err(format!("{message} {}", failure.message()));
    }

    funding.record_broadcast(commit).await;
    funding.record_broadcast(reveal).await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::{
            asm_admin::tests::{app, during_download, file, genesis, serve, LOCAL_LIMIT},
            psbt_signer::MnemonicPsbtSigner,
            tx_broadcaster::tests::MockBroadcaster,
        },
        infrastructure::admin_wallet::load_admin_wallet,
    };
    use axum::{routing::post, Json, Router};
    use bdk_wallet::{
        chain::BlockId,
        test_utils::{insert_checkpoint, receive_output_in_latest_block},
    };
    use bitcoin::{hashes::Hash, Amount, BlockHash, Network};
    use serde_json::{json, Value};
    use strata_l1_txfmt::MagicBytes;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const COUNCIL: Authority = Authority::SecurityCouncil;

    #[tokio::test]
    async fn signed_pair_matches_preview_and_unsettled_commits_keep_their_coins() {
        let url = serve(Router::new().route(
            "/",
            post(|| async { Json(json!({"result":{"cur_state":genesis()}})) }),
        ))
        .await;
        let application = app(&url, 1).await;
        let mut approved = file(1, &[1, 2]);
        approved.created_at_unix_seconds = u64::MAX;
        let id = application
            .import_bundle(COUNCIL, &approved.to_json())
            .await
            .unwrap()
            .bundle_id;
        let mut wallet = load_admin_wallet(MNEMONIC, Network::Regtest).unwrap();
        insert_checkpoint(
            &mut wallet,
            BlockId {
                height: 1000,
                hash: BlockHash::all_zeros(),
            },
        );

        for value in [100_000, 110_000, 120_000, 130_000] {
            receive_output_in_latest_block(&mut wallet, Amount::from_sat(value));
        }

        let wallet = Arc::new(WalletService::with_signer(
            wallet,
            Arc::new(MnemonicPsbtSigner::new()),
            Default::default(),
        ));
        let rate = FeeRate::new(2530, 1000).unwrap();
        let plan = |sending| {
            application.plan_with_wallet(
                COUNCIL,
                &id,
                rate,
                sending,
                wallet.clone(),
                BroadcastEnv {
                    btc_rpc_url: String::new(),
                    btc_rpc_user: String::new(),
                    btc_rpc_pass: String::new(),
                    magic_bytes: MagicBytes::new(*b"ALPN"),
                    network: Network::Regtest,
                    hw_device: None,
                },
            )
        };
        let mut changed = plan(false).await.unwrap().preview;
        changed.commit_vbytes += 1;
        assert!(application
            .submit(COUNCIL, changed, plan(true).await.unwrap(), &[])
            .await
            .unwrap_err()
            .contains("preview changed"));
        assert!(wallet.reserved_outpoints().is_empty());
        assert!(plan(true).await.is_err());

        for (source, reason, held) in [
            (MockBroadcaster::ambiguous("node"), "uncertain", 1),
            (MockBroadcaster::unreachable("node"), "not delivered", 2),
            (MockBroadcaster::failing("node", "denied"), "rejected", 2),
            (
                MockBroadcaster::landing_commit_then("node", FailureKind::Rejected, "denied"),
                "Commit accepted",
                2,
            ),
        ] {
            let preview = plan(false).await.unwrap().preview;
            let json = serde_json::to_value(&preview).unwrap();
            assert_eq!(json["feeRateSatPerKvb"], 2530);
            let confirmed = serde_json::from_value(json).unwrap();
            let send = plan(true).await.unwrap();
            let address = send.reveal.commit_address.clone();
            let failure = application
                .submit(COUNCIL, confirmed, send, &[Arc::new(source)])
                .await
                .unwrap_err();
            let failure: Value = serde_json::from_str(&failure).unwrap();
            assert_eq!(failure["code"], "broadcast_failed");
            assert!(failure["message"].as_str().unwrap().contains(reason));
            let decode = |field: &str| -> Transaction {
                bitcoin::consensus::deserialize(
                    &hex::decode(failure[field].as_str().unwrap()).unwrap(),
                )
                .unwrap()
            };
            let commit = decode("commitTxHex");
            let reveal = decode("revealTxHex");
            let overview = application.overview(COUNCIL).await.unwrap();
            let entry = overview.bundles[0].own_sends.last().unwrap();
            assert_eq!(entry.commit_txid, commit.compute_txid().to_string());
            assert_eq!(entry.reveal_txid, reveal.compute_txid().to_string());
            assert_eq!(serde_json::to_value(entry).unwrap()["failure"], failure);
            let exported = application.export_bundle(COUNCIL, &id).await.unwrap();

            for field in ["message", "commitTxHex", "revealTxHex"] {
                assert!(!exported.contains(failure[field].as_str().unwrap()));
            }

            let actual = &commit.output[reveal.input[0].previous_output.vout as usize];
            assert_eq!(actual.script_pubkey, address.script_pubkey());
            assert_eq!(actual.value.to_sat(), preview.pair.commit_amount_sats);
            assert_eq!(preview.commit_vbytes, commit.vsize() as u64);
            assert_eq!(preview.reveal_vbytes, reveal.vsize() as u64);
            assert_eq!(
                preview.pair.commit_fee_sats,
                rate.fee_sats(preview.commit_vbytes).unwrap()
            );
            assert_eq!(
                preview.pair.reveal_fee_sats,
                rate.fee_sats(preview.reveal_vbytes).unwrap()
            );
            assert!(commit.input.iter().all(|input| !input.sequence.is_rbf()));
            assert!(wallet.has_unsettled());
            assert_eq!(wallet.reserved_outpoints().len(), held);
        }

        let preview = plan(false).await.unwrap().preview;
        let send = plan(true).await.unwrap();
        let sent = during_download(&application, async {
            tokio::time::timeout(
                LOCAL_LIMIT,
                application.submit(
                    COUNCIL,
                    preview,
                    send,
                    &[Arc::new(MockBroadcaster::ok("node"))],
                ),
            )
            .await
            .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(wallet.reserved_outpoints().len(), 2);
        let view = application.overview(COUNCIL).await.unwrap();
        let history = &view.bundles[0].own_sends;
        assert_eq!(history.len(), 5);
        assert!(history[..4].iter().all(|entry| entry.failure.is_some()));
        assert!(history[4].failure.is_none());
        assert_eq!(history[4].commit_txid, sent.commit_txid);
        assert_eq!(history[4].reveal_txid, sent.reveal_txid);
        let text = application.export_bundle(COUNCIL, &id).await.unwrap();
        let reopened = app(&url, 1).await;
        reopened.import_bundle(COUNCIL, &text).await.unwrap();
        assert!(reopened.overview(COUNCIL).await.unwrap().bundles[0]
            .own_sends
            .is_empty());
    }
}
