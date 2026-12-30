use std::sync::Arc;

use bitcoin::key::UntweakedKeypair;
use serde::{Deserialize, Serialize};

use super::{
    child::{child_vbytes, initial_fee, Parents},
    pairs::Sources,
    AsmAdminState, OwnSend,
};
use crate::application::{orchestrator_auth, orchestrator_client::OrchestratorClient};
use crate::{
    application::{
        commit_funding::{
            build_pair, check_pair, AdminWalletCommitFunding, CommitFunding, PairPreview,
        },
        wallet_service::WalletService,
    },
    domain::{
        authority::Authority,
        fee_rate::{FeeRate, FALLBACK_MIN_RELAY_SAT_PER_KVB},
    },
    infrastructure::{
        broadcast_env::{load_broadcast_env, BroadcastEnv},
        broadcast_tx::{self, Reveal},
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
    pub child_vbytes: u64,
    pub child_fee_sats: u64,
    pub total_fee_sats: u64,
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

        self.check_pairs(Some((authority, id))).await?;

        if !self
            .wallet
            .current()
            .is_some_and(|active| Arc::ptr_eq(&active, &wallet))
        {
            return Err("The Admin Wallet changed".into());
        }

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
                let approved = database.sendable(read, id)?;

                if !database.get(id)?.can_send(read.state.height) {
                    return Err("Check the existing send before sending again".into());
                }

                Ok((approved, read.signers()))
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
                .wallet
                .lock()
                .await
                .next_unused_address(bdk_wallet::KeychainKind::Internal)
                .address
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
        let amount = reveal.commit_amount()?;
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
        let child_fee_sats = initial_fee(rate, reveal.vbytes())?;
        let preview = SendPreview {
            child_vbytes: child_vbytes(2),
            child_fee_sats,
            total_fee_sats: fee + reveal.vbytes() + child_fee_sats,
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
        let _guard = self.delivery.lock().await;

        Ok(self.plan(authority, id, fee_rate, false).await?.preview)
    }

    pub async fn send_with_coordinator(
        &self,
        authority: Authority,
        preview: SendPreview,
        base_url: Option<&str>,
    ) -> Result<OwnSend, String> {
        let _guard = self.delivery.lock().await;
        let plan = self
            .plan(
                authority,
                &preview.bundle_id,
                preview.pair.fee_rate_sat_per_kvb,
                true,
            )
            .await?;
        let sources = Sources::new(&self.config()?);

        self.submit(authority, preview, plan, &sources, base_url)
            .await
    }

    async fn submit(
        &self,
        authority: Authority,
        preview: SendPreview,
        mut plan: Plan,
        sources: &Sources,
        base_url: Option<&str>,
    ) -> Result<OwnSend, String> {
        if plan.preview != preview {
            return Err("The preview changed. Review the new amounts before sending.".into());
        }

        let id = &preview.bundle_id;
        let wallet = &plan.wallet;
        let funding = AdminWalletCommitFunding {
            wallet_service: wallet.clone(),
            preview: preview.pair,
            device: plan.environment.hw_device,
        };
        let (commit, reveal, paid) =
            build_pair(&funding, plan.reveal, &plan.keypair, plan.rate).await?;
        plan.keypair.non_secure_erase();
        let commit_id = commit.compute_txid();
        let signed = async {
            check_pair(&commit, paid, &reveal, plan.rate)?;
            let child = {
                let locked = wallet.wallet.lock().await;
                Parents {
                    commit: &commit,
                    reveal: &reveal,
                    commit_mined: false,
                    old_child: None,
                }
                .plan(&locked, vec![], id, plan.rate, true)?
            };

            if child.preview.child_fee_sats != preview.child_fee_sats {
                return Err("Child fee changed".into());
            }

            child.sign(wallet).await
        }
        .await
        .inspect_err(|_| funding.release(commit_id))?;

        // If either device signature fails, then nothing is stored or broadcast.
        let child_id = signed.compute_txid();
        let mut send = OwnSend::new(Arc::new(commit), &reveal, Some(Arc::new(signed)));
        let file = self
            .local(authority, |database, read| {
                database.sendable(read, id)?;

                if !self
                    .wallet
                    .current()
                    .is_some_and(|active| Arc::ptr_eq(&active, wallet))
                    || !database.get(id)?.can_send(read.state.height)
                {
                    return Err("Wallet or send changed. Review again.".into());
                }

                let held = database.held.get_mut(id).ok_or("Bundle not found")?;

                if !held.bundle.add_reveal(reveal.clone()) {
                    return Err("Invalid or duplicate reveal".into());
                }

                held.queued = true;
                held.remember(send.clone());

                Ok(read.current_file(&held.bundle))
            })
            .await
            .inspect_err(|_| {
                funding.release(commit_id);
                wallet.release_reservation(child_id);
            })?;

        if let Some(url) = base_url {
            let upload = async {
                let client = orchestrator_auth::authenticated_client_for(url, authority.as_str())?;
                let answer = client
                    .upload(&file)
                    .await
                    .map_err(|error| error.to_string())?;

                self.local(authority, |database, read| {
                    let sent = read.check(file)?.bundle;

                    database.reply(read, &sent, answer.get())
                })
                .await
            };
            send.save_bundle = !matches!(
                tokio::time::timeout(std::time::Duration::from_secs(5), upload).await,
                Ok(Ok(()))
            );
        }

        // If the signer or approval changed during upload, then skip the broadcast.
        let approved = self
            .store
            .lock()
            .await
            .roles
            .get(&authority)
            .and_then(|database| database.held.get(id))
            .is_some_and(|held| {
                held.own_send(&reveal).is_some()
                    && held.observation.status() == asm_admin_core::status::Status::Approved
                    && !held.bundle.is_expired(super::pairs::now())
            });

        if approved {
            send.deliver(wallet, sources, false).await;
        }

        let result = self.remember(authority, id, send).await;
        funding.release(commit_id);
        wallet.release_reservation(child_id);

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{asm_admin::Delivery, psbt_signer::PsbtSigner};
    use crate::{
        application::{
            asm_admin::tests::{
                app, during_download, file, genesis, queued, serve, serve_asm, LOCAL_LIMIT,
            },
            psbt_signer::MnemonicPsbtSigner,
            tx_broadcaster::tests::MockBroadcaster,
        },
        infrastructure::admin_wallet::load_admin_wallet,
    };
    use axum::{routing::post, Json, Router};
    use bdk_wallet::{
        chain::BlockId,
        test_utils::{insert_anchor, insert_checkpoint, receive_output_in_latest_block},
    };
    use bitcoin::{hashes::Hash, Amount, BlockHash, Network};
    use bitcoin::{OutPoint, Psbt, Sequence, Transaction};
    use serde_json::json;
    use strata_l1_txfmt::MagicBytes;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const COUNCIL: Authority = Authority::SecurityCouncil;

    struct RejectSignature {
        outputs: usize,
        reject: std::sync::atomic::AtomicBool,
        asked: std::sync::atomic::AtomicUsize,
    }

    impl PsbtSigner for RejectSignature {
        fn sign_psbt(
            &self,
            wallet: &mut bdk_wallet::Wallet,
            psbt: &mut Psbt,
        ) -> Result<(), String> {
            self.asked
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);

            if self.reject.load(std::sync::atomic::Ordering::Relaxed)
                && psbt.unsigned_tx.output.len() == self.outputs
            {
                return Err("Signature rejected".into());
            }

            MnemonicPsbtSigner.sign_psbt(wallet, psbt)
        }

        fn allowed_on(&self, network: Network) -> bool {
            network == Network::Regtest
        }

        fn kind(&self) -> &str {
            "test"
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    async fn setup(signer: Arc<dyn PsbtSigner>) -> (AsmAdminState, Arc<WalletService>, String) {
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

        for value in [50_000, 40_000] {
            receive_output_in_latest_block(&mut wallet, Amount::from_sat(value));
        }

        let wallet = Arc::new(
            WalletService::with_signer(wallet, signer, application.config.clone())
                .with_pairs(application.wallet.pairs.clone()),
        );

        *application.wallet.inner.write().unwrap() =
            Some(crate::application::wallet_session::SessionState {
                wallet: wallet.clone(),
            });

        (application, wallet, id)
    }

    async fn plan(
        application: &AsmAdminState,
        wallet: &Arc<WalletService>,
        id: &str,
        sending: bool,
    ) -> Result<Plan, String> {
        let rate = FeeRate::new(5000, 1000).unwrap();

        application
            .plan_with_wallet(
                COUNCIL,
                id,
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
            .await
    }

    async fn submit(
        application: &AsmAdminState,
        wallet: &Arc<WalletService>,
        id: &str,
        sources: &Sources,
    ) -> OwnSend {
        let preview = plan(application, wallet, id, false).await.unwrap().preview;
        let send = plan(application, wallet, id, true).await.unwrap();

        application
            .submit(COUNCIL, preview, send, sources, None)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn rejected_child_stores_and_broadcasts_nothing() {
        let (application, wallet, id) = setup(Arc::new(RejectSignature {
            outputs: 1,
            reject: true.into(),
            asked: 0.into(),
        }))
        .await;
        let before = application.export_bundle(COUNCIL, &id).await.unwrap();
        let preview = plan(&application, &wallet, &id, false)
            .await
            .unwrap()
            .preview;
        let source = Arc::new(MockBroadcaster::ok("node"));
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![source.clone()];
        let send = plan(&application, &wallet, &id, true).await.unwrap();
        let error = application
            .submit(COUNCIL, preview, send, &sources, None)
            .await
            .unwrap_err();
        assert!(error.contains("Signature rejected"), "{error}");
        assert_eq!(
            application.export_bundle(COUNCIL, &id).await.unwrap(),
            before
        );
        assert!(source.sent_single().is_empty());
        assert_eq!(wallet.get_balance().await.unwrap().reserved_sats, 0);
        assert!(application.overview(COUNCIL).await.unwrap().bundles[0]
            .own_sends
            .is_empty());
    }

    #[tokio::test]
    async fn rejected_raise_keeps_the_old_child_and_the_next_raise_works() {
        use std::sync::atomic::Ordering::Relaxed;

        let signer = Arc::new(RejectSignature {
            outputs: 1,
            reject: false.into(),
            asked: 0.into(),
        });
        let (application, wallet, id) = setup(signer.clone()).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let sent = submit(&application, &wallet, &id, &sources).await;
        assert_eq!(signer.asked.load(Relaxed), 2);
        let (url, mut broadcasts) = electrum(&wallet).await;
        application.config.write().unwrap().custom_electrum_url = Some(url);
        let bundle = application.export_bundle(COUNCIL, &id).await.unwrap();
        let before = wallet.get_balance().await.unwrap();

        for rejected in [true, false] {
            signer.reject.store(rejected, Relaxed);
            let asked = signer.asked.load(Relaxed);
            // This rate needs the wallet's other coin. A rejection must release it.
            let preview = application
                .prepare_raise_fee(COUNCIL, &id, &sent.reveal_txid, 110_000)
                .await
                .unwrap();
            assert_eq!(preview.input_count, 3);
            assert_eq!(preview.previous_child_txid, sent.child_txid);
            assert_eq!(signer.asked.load(Relaxed), asked);
            let result = application.raise_fee(COUNCIL, preview).await;
            assert_eq!(signer.asked.load(Relaxed), asked + 1);
            let view = application.overview(COUNCIL).await.unwrap();
            let [shown] = view.bundles[0].own_sends.as_slice() else {
                panic!("expected one send")
            };
            assert!(shown.can_raise);
            assert!(!view.bundles[0].can_send);
            assert_eq!(shown.child, Delivery::Mempool);
            assert_eq!(
                application.export_bundle(COUNCIL, &id).await.unwrap(),
                bundle
            );

            if rejected {
                assert!(result.unwrap_err().contains("Signature rejected"));
                assert_eq!(shown.child_txid, sent.child_txid);
                let after = wallet.get_balance().await.unwrap();
                assert_eq!(after.reserved_sats, before.reserved_sats);
                assert!(broadcasts.try_recv().is_err());
            } else {
                let raised = result.unwrap();
                assert_eq!(shown.child_txid, raised.child_txid);
                assert_ne!(raised.child_txid, sent.child_txid);
                let child = broadcasts.try_recv().unwrap();
                assert_eq!(Some(child.compute_txid().to_string()), raised.child_txid);
                assert!(broadcasts.try_recv().is_err());
            }
        }
    }

    #[tokio::test]
    async fn signed_send_and_replacements_match_preview_and_lock_coins() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let prepare = |sending| plan(&application, &wallet, &id, sending);
        let source = Arc::new(MockBroadcaster::ok("node"));
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![source.clone()];
        let mut changed = prepare(false).await.unwrap().preview;
        changed.commit_vbytes += 1;
        assert!(application
            .submit(
                COUNCIL,
                changed,
                prepare(true).await.unwrap(),
                &sources,
                None
            )
            .await
            .unwrap_err()
            .contains("preview changed"));
        let preview = prepare(false).await.unwrap().preview;
        let plan = prepare(true).await.unwrap();
        assert!(prepare(true).await.is_err());
        let sent = during_download(&application, async {
            tokio::time::timeout(
                LOCAL_LIMIT,
                application.submit(
                    COUNCIL,
                    preview.clone(),
                    plan,
                    &sources,
                    Some("http://localhost"),
                ),
            )
            .await
            .unwrap()
        })
        .await
        .unwrap();
        assert!(sent.save_bundle);
        assert!(sent.can_raise);
        assert_eq!(sent.child, Delivery::Mempool);
        let transactions = source
            .sent_single()
            .iter()
            .map(|text| {
                bitcoin::consensus::deserialize::<Transaction>(&hex::decode(text).unwrap()).unwrap()
            })
            .collect::<Vec<_>>();
        let [commit, reveal, child] = transactions.as_slice() else {
            panic!("expected three transactions")
        };
        assert_eq!(commit.vsize(), 154);
        assert_eq!(reveal.vsize(), 184);
        assert_eq!(child.vsize(), 169);
        assert_eq!(preview.child_fee_sats, 1_581);
        assert_eq!(commit.output[0].value.to_sat(), 330 + reveal.vsize() as u64);
        assert_eq!(
            commit.output[1].value.to_sat(),
            50_000 - 770 - commit.output[0].value.to_sat()
        );
        assert_eq!(reveal.output[1].value.to_sat(), 330);
        assert_eq!(
            reveal.input[0].previous_output,
            OutPoint::new(commit.compute_txid(), 0)
        );
        assert_eq!(
            child.input[0].previous_output,
            OutPoint::new(reveal.compute_txid(), 1)
        );
        assert_eq!(
            child.input[1].previous_output,
            OutPoint::new(commit.compute_txid(), 1)
        );
        assert_eq!(child.output.len(), 1);
        assert!(child.output[0].script_pubkey.is_p2tr());
        assert_eq!(
            child.output[0].value.to_sat(),
            50_000 - preview.total_fee_sats
        );
        assert_eq!(
            preview.child_fee_sats,
            5 * (169 + preview.reveal_vbytes) - preview.reveal_vbytes
        );
        assert_eq!(
            preview.total_fee_sats,
            5 * (154 + 169 + preview.reveal_vbytes)
        );

        for transaction in &transactions {
            assert_eq!(transaction.version, bitcoin::transaction::Version::TWO);
            assert_eq!(transaction.lock_time, bitcoin::absolute::LockTime::ZERO);
            let sequence = if transaction == child {
                Sequence::ENABLE_RBF_NO_LOCKTIME
            } else {
                Sequence::MAX
            };
            assert!(transaction
                .input
                .iter()
                .all(|input| input.sequence == sequence));
            assert!(matches!(
                wallet
                    .bump_fee(
                        &transaction.compute_txid().to_string(),
                        FeeRate::new(6000, 1000).unwrap(),
                        &[]
                    )
                    .await,
                Err(crate::application::wallet_transactions::BumpFeeError::TxNotReplaceable { .. })
            ));
        }

        assert_eq!(wallet.get_balance().await.unwrap().total_sats, 40_000);
        let exported = application.export_bundle(COUNCIL, &id).await.unwrap();
        let file = asm_admin_core::bundle::BundleFile::from_json(&exported).unwrap();
        assert_eq!(file.sent_reveals, [source.sent_single()[1].clone()]);
        application
            .local(COUNCIL, |database, read| {
                let sent = database.get(&id)?.bundle.clone();
                let mut answer = file.clone();
                answer.sent_reveals.clear();
                assert!(database.reply(read, &sent, &answer.to_json()).is_err());
                assert!(database.get(&id)?.queued);
                database.reply(read, &sent, &file.to_json())?;
                assert!(!database.get(&id)?.queued);

                Ok(())
            })
            .await
            .unwrap();
        let view = application.overview(COUNCIL).await.unwrap();
        assert!(!view.bundles[0].can_send);
        let replacement = {
            let locked = wallet.wallet.lock().await;
            let reserved = wallet.reserved_outpoints(&locked);

            // A different control block changes neither the TXID nor the signed message.
            let mut altered = reveal.clone();
            let witness = &reveal.input[0].witness;
            let mut control_block = witness[2].to_vec();
            control_block[0] ^= 1;
            altered.input[0].witness =
                bitcoin::Witness::from_slice(&[&witness[0], &witness[1], &control_block]);
            assert!(super::super::locks::own_commit(&locked, &altered, None).is_none());
            assert!(super::super::locks::own_commit(&locked, reveal, None).is_some());

            for coin in [
                OutPoint::new(commit.compute_txid(), 1),
                OutPoint::new(reveal.compute_txid(), 1),
                OutPoint::new(child.compute_txid(), 0),
                commit.input[0].previous_output,
            ] {
                assert!(reserved.contains(&coin));
            }

            let raise = |commit_mined, rate| {
                Parents {
                    commit,
                    reveal,
                    commit_mined,
                    old_child: Some(child),
                }
                .plan(
                    &locked,
                    reserved.clone(),
                    &id,
                    FeeRate::new(rate, 1000).unwrap(),
                    false,
                )
                .unwrap()
            };
            let minimum = raise(false, 1000).preview;
            assert_eq!(minimum.minimum_fee_sats, preview.child_fee_sats + 169);
            assert_eq!(minimum.child_fee_sats, minimum.minimum_fee_sats);
            assert_eq!(
                raise(false, 10000).preview.child_fee_sats,
                10 * (154 + preview.reveal_vbytes + 169) - 770 - preview.reveal_vbytes
            );
            assert_eq!(
                raise(true, 10000).preview.child_fee_sats,
                10 * (preview.reveal_vbytes + 169) - preview.reveal_vbytes
            );
            assert_eq!(raise(false, 20_000).preview.child_fee_sats, 9_186);
            assert_eq!(raise(true, 20_000).preview.child_fee_sats, 6_876);

            raise(false, 110_000)
        };
        assert_eq!(replacement.preview.input_count, 3);
        assert_eq!(json!(replacement.preview)["addsCoins"], true);
        let signed = replacement.sign(&wallet).await.unwrap();
        assert_eq!(
            signed.input[0].previous_output,
            child.input[0].previous_output
        );
        assert_eq!(
            signed.input[1].previous_output,
            child.input[1].previous_output
        );
        assert_eq!(signed.output.len(), 1);
    }

    #[tokio::test]
    async fn only_approved_bundles_allow_send_retry_or_raise() {
        use asm_admin_core::status::Status;

        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let mut delivered = submit(&application, &wallet, &id, &sources).await;

        for (mut file, status) in [
            (file(2, &[1]), Status::Pending),
            (file(3, &[1, 2]), Status::Expired),
            (file(0, &[1, 2]), Status::OutcomeUnknown),
        ] {
            if status != Status::Expired {
                file.created_at_unix_seconds = u64::MAX;
            }

            let other = application
                .import_bundle(COUNCIL, &file.to_json())
                .await
                .unwrap()
                .bundle_id;
            assert!(plan(&application, &wallet, &other, false).await.is_err());
            application
                .local(COUNCIL, |database, read| {
                    let held = database.get(&other)?;
                    assert_eq!(held.observation.status(), status);
                    let approved = database.approved(read, &other).is_ok();
                    delivered.actions(approved);
                    assert!(!held.can_send(read.state.height));
                    assert!(!delivered.can_raise);
                    assert!(!delivered.may_retry(approved));

                    Ok(())
                })
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_new_send_waits_until_the_same_change_leaves_the_queue() {
        let signer = Arc::new(RejectSignature {
            outputs: 1,
            reject: false.into(),
            asked: 0.into(),
        });
        let (application, wallet, id) = setup(signer.clone()).await;
        let empty = application.config().unwrap().custom_strata_rpc_url;
        let occupied = Some(serve_asm(queued()).await);
        let node = Arc::new(MockBroadcaster::ok("node"));
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![node.clone()];
        let bundle = application.export_bundle(COUNCIL, &id).await.unwrap();
        let preview = plan(&application, &wallet, &id, false)
            .await
            .unwrap()
            .preview;
        let send = plan(&application, &wallet, &id, true).await.unwrap();

        // The change enters the queue after the preview. Only the check after both
        // device approvals can see it.
        application.config.write().unwrap().custom_strata_rpc_url = occupied;
        let error = application
            .submit(COUNCIL, preview, send, &sources, None)
            .await
            .unwrap_err();
        assert!(error.contains("already queued"), "{error}");
        assert_eq!(signer.asked.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert!(node.sent_single().is_empty());
        assert_eq!(
            application.export_bundle(COUNCIL, &id).await.unwrap(),
            bundle
        );
        assert_eq!(wallet.get_balance().await.unwrap().reserved_sats, 0);

        for sending in [false, true] {
            let error = plan(&application, &wallet, &id, sending)
                .await
                .err()
                .unwrap();
            assert!(error.contains("already queued"), "{error}");
        }

        let view = application.overview(COUNCIL).await.unwrap();
        assert!(!view.bundles[0].can_send);
        assert_eq!(view.bundles[0].send_unavailable, Some(error));

        application.config.write().unwrap().custom_strata_rpc_url = empty;
        let view = application.overview(COUNCIL).await.unwrap();
        assert!(view.bundles[0].can_send);
        assert_eq!(view.bundles[0].send_unavailable, None);
        submit(&application, &wallet, &id, &sources).await;
        assert!(!node.sent_single().is_empty());
    }

    #[tokio::test]
    async fn an_existing_send_can_raise_its_fee_while_the_same_change_is_queued() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let sent = submit(&application, &wallet, &id, &sources).await;
        let (url, _broadcasts) = electrum(&wallet).await;
        let occupied = serve_asm(queued()).await;
        {
            let mut config = application.config.write().unwrap();
            config.custom_electrum_url = Some(url);
            config.custom_strata_rpc_url = Some(occupied);
        }

        let view = application.overview(COUNCIL).await.unwrap();
        assert!(view.bundles[0].own_sends[0].can_raise);
        assert_eq!(view.bundles[0].send_unavailable, None);
        let preview = application
            .prepare_raise_fee(COUNCIL, &id, &sent.reveal_txid, 110_000)
            .await
            .unwrap();
        let raised = application.raise_fee(COUNCIL, preview).await.unwrap();
        assert_ne!(raised.child_txid, sent.child_txid);
        assert_eq!(raised.child, Delivery::Mempool);
    }

    #[tokio::test]
    async fn refused_commit_locks_inputs_until_a_check_and_stops_before_reveal() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let node = Arc::new(MockBroadcaster::failing(
            "node",
            "bad-txns-inputs-missingorspent",
        ));
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![
            Arc::new(MockBroadcaster::ambiguous("Electrum")),
            node.clone(),
        ];
        let sent = submit(&application, &wallet, &id, &sources).await;
        assert_eq!(node.sent_single().len(), 1);
        assert!(sent.commit.refused());
        let result = json!(sent);
        assert_eq!(result["failure"]["commitTxHex"], node.sent_single()[0]);
        assert_eq!(
            result["failure"]["revealTxHex"],
            bitcoin::consensus::encode::serialize_hex(&sent.reveal_tx)
        );
        assert_eq!(
            result["failure"]["childTxHex"],
            bitcoin::consensus::encode::serialize_hex(sent.child_tx.as_ref().unwrap())
        );
        assert!(!sent.can_raise);
        assert!(!sent.may_retry(true));
        assert!(!sent.save_bundle);
        assert!(application.overview(COUNCIL).await.unwrap().bundles[0].can_send);
        let balance = async || wallet.get_balance().await.unwrap().total_sats;
        assert_eq!(balance().await, 40_000);

        // A failed check finds out nothing, so the coin stays locked.
        application.config.write().unwrap().custom_electrum_url = Some("tcp://127.0.0.1:1".into());
        application.rebroadcast().await;
        assert_eq!(balance().await, 40_000);

        let (url, _broadcasts) = electrum(&wallet).await;
        application.config.write().unwrap().custom_electrum_url = Some(url);
        application.rebroadcast().await;
        assert_eq!(balance().await, 90_000);
        let view = application.overview(COUNCIL).await.unwrap();
        assert!(view.bundles[0].own_sends[0].commit.refused());
        assert!(view.bundles[0].can_send);
    }

    #[tokio::test]
    async fn refused_reveal_uses_only_reveal_and_child_in_package() {
        use crate::infrastructure::bitcoin_rpc::HttpBitcoinRpcClient;

        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        let source = Arc::new(MockBroadcaster::ok("node"));
        sources.singles = vec![source.clone()];
        let mut sent = submit(&application, &wallet, &id, &sources).await;
        let transactions = source.sent_single();
        let expected = json!([[transactions[1], transactions[2]]]);
        let url = serve(Router::new().route(
            "/",
            post(move |Json(body): Json<serde_json::Value>| async move {
                assert_eq!(body["method"], "submitpackage");
                assert_eq!(body["params"], expected);

                Json(json!({"result":{"package_msg":"transaction failed"},"error":null}))
            }),
        ))
        .await;
        sources.singles = vec![
            Arc::new(MockBroadcaster::ambiguous("Electrum")),
            Arc::new(MockBroadcaster::failing("node", "min relay fee not met")),
        ];
        sources.node = Arc::new(HttpBitcoinRpcClient::new(&url, "user", "pass"));
        sent.reveal = Delivery::Missing;
        sent.child = Delivery::Missing;
        sent.deliver(&wallet, &sources, false).await;
        assert!(sent.package_refused);
        let result = json!(application.remember(COUNCIL, &id, sent).await.unwrap());
        assert_eq!(result["failure"]["commitTxHex"], transactions[0]);
        assert_eq!(result["failure"]["revealTxHex"], transactions[1]);
        assert_eq!(result["failure"]["childTxHex"], transactions[2]);
        let view = application.overview(COUNCIL).await.unwrap();
        assert!(view.bundles[0].can_send);
        assert!(view.bundles[0].own_sends[0].can_raise);

        application.config.write().unwrap().custom_electrum_url = Some("tcp://127.0.0.1:1".into());
        application.rebroadcast().await;
        let view = application.overview(COUNCIL).await.unwrap();
        assert!(view.bundles[0].send_unavailable.is_some());
        let previous = &view.bundles[0].own_sends[0];
        assert!(previous.child.refused());
        assert_eq!(json!(previous)["failure"], result["failure"]);
    }

    async fn crafted(
        application: &AsmAdminState,
        wallet: &Arc<WalletService>,
        id: &str,
        coin: OutPoint,
    ) -> asm_admin_core::bundle::BundleFile {
        let made = plan(application, wallet, id, false).await.unwrap();
        let fake = Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: vec![],
            output: vec![bitcoin::TxOut {
                value: Amount::from_sat(9_000),
                script_pubkey: made.reveal.commit_address.script_pubkey(),
            }],
        };
        let mut reveal = made.reveal.sign(&made.keypair, &fake).unwrap();
        reveal.input[0].previous_output = coin;
        let text = application.export_bundle(COUNCIL, id).await.unwrap();
        let mut file = asm_admin_core::bundle::BundleFile::from_json(&text).unwrap();
        file.sent_reveals = vec![bitcoin::consensus::encode::serialize_hex(&reveal)];

        file
    }

    async fn payment(wallet: &Arc<WalletService>) -> Transaction {
        let outside = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080"
            .parse::<bitcoin::Address<_>>()
            .unwrap()
            .assume_checked();
        let transaction = {
            let mut locked = wallet.wallet.lock().await;
            let mut builder = locked.build_tx();
            builder
                .ordering(bdk_wallet::TxOrdering::Untouched)
                .add_recipient(outside.script_pubkey(), Amount::from_sat(10_000));
            let mut psbt = builder.finish().unwrap();
            MnemonicPsbtSigner
                .sign_psbt(&mut locked, &mut psbt)
                .unwrap();
            locked.finalize_psbt(&mut psbt, Default::default()).unwrap();

            psbt.extract_tx().unwrap()
        };
        wallet.record_broadcast(&transaction).await;

        transaction
    }

    #[tokio::test]
    async fn crafted_reveal_cannot_lock_ordinary_payment() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let paid = payment(&wallet).await;
        let before = wallet.get_balance().await.unwrap();
        let file = crafted(
            &application,
            &wallet,
            &id,
            OutPoint::new(paid.compute_txid(), 0),
        )
        .await;
        application
            .import_bundle(COUNCIL, &file.to_json())
            .await
            .unwrap();
        let after = wallet.get_balance().await.unwrap();
        assert_eq!(before.reserved_sats, after.reserved_sats);
        assert!(wallet
            .list_unconfirmed_sent_txs()
            .await
            .unwrap()
            .iter()
            .any(|entry| entry.txid == paid.compute_txid().to_string() && entry.is_rbf_signaling));
    }

    #[tokio::test]
    async fn silent_electrum_cannot_block_overview_or_signer_selection() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let file = crafted(&application, &wallet, &id, OutPoint::null()).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        application.config.write().unwrap().custom_electrum_url =
            Some(format!("tcp://{}", listener.local_addr().unwrap()));
        application
            .import_bundle(COUNCIL, &file.to_json())
            .await
            .unwrap();
        let key = application.store.lock().await.signer.unwrap().to_string();
        let view = tokio::time::timeout(LOCAL_LIMIT, application.overview(COUNCIL))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(view.bundles.len(), 1);
        assert!(view.bundles[0].can_send);
        tokio::join!(application.rebroadcast(), async {
            let (_socket, _) = tokio::time::timeout(LOCAL_LIMIT, listener.accept())
                .await
                .unwrap()
                .unwrap();
            tokio::time::timeout(LOCAL_LIMIT, application.select_signer(&key))
                .await
                .unwrap()
                .unwrap();
        });
    }

    #[tokio::test]
    async fn evicted_commit_inputs_stay_locked_until_refusal() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ambiguous("Electrum"))];
        let mut sent = submit(&application, &wallet, &id, &sources).await;
        let coin = sent.commit_tx.input[0].previous_output;

        for delivery in [
            Delivery::Missing,
            Delivery::Refused {
                reason: "fee".into(),
            },
        ] {
            sent.commit = delivery;
            application
                .remember(COUNCIL, &id, sent.clone())
                .await
                .unwrap();
            let locked = wallet.wallet.lock().await;
            assert_eq!(
                wallet.reserved_outpoints(&locked).contains(&coin),
                !sent.commit.refused()
            );
        }
    }

    #[tokio::test]
    async fn mined_reveal_after_expiration_needs_no_more_lookups() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let mut sent = submit(&application, &wallet, &id, &sources).await;
        sent.reveal = Delivery::Mined { height: 1 };
        let restarted = app(application.config().unwrap().strata_rpc_url(), 1).await;
        let mut expired = file(1, &[1, 2]);
        expired.sent_reveals = vec![bitcoin::consensus::encode::serialize_hex(&sent.reveal_tx)];
        restarted
            .import_bundle(COUNCIL, &expired.to_json())
            .await
            .unwrap();
        restarted
            .local(COUNCIL, |database, _| {
                let held = database.held.get_mut(&id).unwrap();
                held.check_error = None;
                held.remember(sent);

                Ok(())
            })
            .await
            .unwrap();
        let view = restarted.overview(COUNCIL).await.unwrap();
        assert_eq!(
            view.bundles[0].status,
            asm_admin_core::status::Status::Expired
        );
        restarted.check_pairs(None).await.unwrap();
    }

    #[tokio::test]
    async fn changing_signers_discards_the_previous_signers_late_result() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let mut sent = submit(&application, &wallet, &id, &sources).await;
        sent.unchecked_inputs = vec![OutPoint::null()];
        application
            .select_signer(&file(1, &[2]).signatures[0].signer_pubkey)
            .await
            .unwrap();
        assert!(application.remember(COUNCIL, &id, sent).await.is_err());
        // The coins of a late refusal still wait for a check.
        assert!(wallet
            .reserved_outpoints(&*wallet.wallet.lock().await)
            .contains(&OutPoint::null()));
        assert!(application.overview(COUNCIL).await.unwrap().bundles[0]
            .own_sends
            .is_empty());
    }

    #[tokio::test]
    async fn check_forgets_a_child_with_added_coins_after_a_refused_commit() {
        for adds_coin in [false, true] {
            let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
            let mut sources = Sources::new(&application.config().unwrap());
            sources.singles = vec![Arc::new(MockBroadcaster::failing("node", "refused"))];
            let mut sent = submit(&application, &wallet, &id, &sources).await;
            let mut child = sent.child_tx.as_deref().unwrap().clone();

            if adds_coin {
                child.input.push(sent.commit_tx.input[0].clone());
            }

            sent.child_tx = Some(Arc::new(child));
            application.remember(COUNCIL, &id, sent).await.unwrap();
            let (url, _broadcasts) = electrum(&wallet).await;
            application.config.write().unwrap().custom_electrum_url = Some(url);
            application.rebroadcast().await;
            let view = application.overview(COUNCIL).await.unwrap();
            let send = &view.bundles[0].own_sends[0];
            assert!(send.commit.refused());
            assert_eq!(send.child_tx.is_none(), adds_coin);
        }
    }

    #[tokio::test]
    async fn mined_reveal_keeps_the_coins_of_a_refused_child_until_a_check() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let mut sent = submit(&application, &wallet, &id, &sources).await;
        let reveal = sent.reveal_tx.compute_txid();
        sent.unchecked_inputs = vec![OutPoint::null()];
        application.remember(COUNCIL, &id, sent).await.unwrap();
        let mut locked = wallet.wallet.lock().await;
        let anchor = bdk_wallet::chain::ConfirmationBlockTime {
            block_id: locked.latest_checkpoint().block_id(),
            confirmation_time: 0,
        };
        insert_anchor(&mut locked, reveal, anchor);
        assert!(locked.get_tx(reveal).unwrap().chain_position.is_confirmed());
        assert!(wallet
            .reserved_outpoints(&locked)
            .contains(&OutPoint::null()));
    }

    #[tokio::test]
    async fn check_after_a_signer_change_frees_the_coins_of_a_lost_commit() {
        for broadcaster in [
            MockBroadcaster::failing("node", "refused"),
            MockBroadcaster::ambiguous("Electrum"),
        ] {
            let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
            let mut sources = Sources::new(&application.config().unwrap());
            sources.singles = vec![Arc::new(broadcaster)];
            submit(&application, &wallet, &id, &sources).await;

            for signer in [2, 1] {
                application
                    .select_signer(&file(1, &[signer]).signatures[0].signer_pubkey)
                    .await
                    .unwrap();
            }

            assert_eq!(wallet.get_balance().await.unwrap().total_sats, 40_000);
            let (url, _broadcasts) = electrum(&wallet).await;
            application.config.write().unwrap().custom_electrum_url = Some(url);
            application.rebroadcast().await;
            assert_eq!(wallet.get_balance().await.unwrap().total_sats, 90_000);
        }
    }

    #[tokio::test]
    async fn another_reveal_does_not_interrupt_an_approved_send() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let incoming = crafted(&application, &wallet, &id, OutPoint::null()).await;
        let preview = plan(&application, &wallet, &id, false)
            .await
            .unwrap()
            .preview;
        let send = plan(&application, &wallet, &id, true).await.unwrap();
        application
            .import_bundle(COUNCIL, &incoming.to_json())
            .await
            .unwrap();
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];
        let result = application
            .submit(COUNCIL, preview, send, &sources, None)
            .await
            .unwrap();
        assert_eq!(result.child, Delivery::Mempool);
    }

    #[tokio::test]
    async fn uncertain_broadcast_and_non_fee_refusal_include_raw_transactions() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ambiguous("Electrum"))];
        let mut sent = submit(&application, &wallet, &id, &sources).await;
        assert!(matches!(sent.commit, Delivery::Unknown { .. }));
        let first = json!(sent);
        assert!(first["failure"]["commitTxHex"].is_string());
        sources.singles = vec![Arc::new(MockBroadcaster::failing("node", "bad witness"))];
        sent.commit = Delivery::Mempool;
        sent.deliver(&wallet, &sources, false).await;
        let result = application.remember(COUNCIL, &id, sent).await.unwrap();
        assert!(result.reveal.refused());
        let locked = wallet.wallet.lock().await;
        let replacement = Parents {
            commit: &result.commit_tx,
            reveal: &result.reveal_tx,
            commit_mined: false,
            old_child: result.child_tx.as_deref(),
        }
        .plan(
            &locked,
            vec![],
            &id,
            FeeRate::new(1_000, 1_000).unwrap(),
            false,
        )
        .unwrap();
        assert_eq!(replacement.preview.previous_child_txid, result.child_txid);
        let failed = json!(result);
        assert!(failed["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("bad witness"));

        for field in ["commitTxHex", "revealTxHex", "childTxHex"] {
            assert_eq!(failed["failure"][field], first["failure"][field]);
        }
    }

    #[tokio::test]
    async fn finished_bundle_skips_foreign_reveals_and_refused_commits_after_first_check() {
        let (application, wallet, id) = setup(Arc::new(MnemonicPsbtSigner)).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::failing("node", "refused"))];
        let mut refused = submit(&application, &wallet, &id, &sources).await;
        let coin = refused.commit_tx.input[0].previous_output;
        let inputs = refused.unchecked_inputs.clone();
        let restarted = app(application.config().unwrap().strata_rpc_url(), 1).await;
        let mut expired = file(1, &[1, 2]);
        expired.sent_reveals = vec![bitcoin::consensus::encode::serialize_hex(
            &refused.reveal_tx,
        )];
        restarted
            .import_bundle(COUNCIL, &expired.to_json())
            .await
            .unwrap();

        for (own, checked) in [(false, true), (true, false), (true, true)] {
            refused.unchecked_inputs = if checked { vec![] } else { inputs.clone() };

            let needs_check = restarted
                .local(COUNCIL, |database, _| {
                    let held = database.held.get_mut(&id).unwrap();
                    held.check_error = None;

                    if own {
                        held.remember(refused.clone());
                    }

                    Ok(held.needs_check())
                })
                .await
                .unwrap();
            // The bundle has expired, but the coins of an unchecked refusal stay locked.
            assert_eq!(needs_check, !checked);
            let mut reserved = Default::default();
            restarted
                .wallet
                .pairs
                .reserve(&*wallet.wallet.lock().await, &mut reserved);
            assert_eq!(reserved.contains(&coin), !checked);

            if checked {
                restarted.check_pairs(None).await.unwrap();
            }
        }
    }

    // Serve the wallet's transactions as unconfirmed history. Accept and report every broadcast.
    async fn electrum(
        wallet: &WalletService,
    ) -> (String, tokio::sync::mpsc::UnboundedReceiver<Transaction>) {
        use bitcoin::{consensus::encode::serialize_hex, hashes::sha256};
        use std::collections::HashMap;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let mut history = HashMap::<String, Vec<serde_json::Value>>::new();
        let mut transactions = HashMap::new();

        let locked = wallet.wallet.lock().await;

        for entry in locked.transactions() {
            let transaction = entry.tx_node.tx;
            let txid = transaction.compute_txid();
            transactions.insert(txid.to_string(), serialize_hex(&transaction));

            let spent = transaction
                .input
                .iter()
                .filter_map(|input| locked.tx_graph().get_txout(input.previous_output));

            for output in transaction.output.iter().chain(spent) {
                let mut hash = sha256::Hash::hash(output.script_pubkey.as_bytes()).to_byte_array();
                hash.reverse();
                history
                    .entry(hex::encode(hash))
                    .or_default()
                    .push(json!({"tx_hash":txid,"height":0}));
            }
        }

        drop(locked);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("tcp://{}", listener.local_addr().unwrap());
        let (sender, broadcasts) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let header = serialize_hex(
                &bitcoin::blockdata::constants::genesis_block(Network::Regtest).header,
            );

            while let Ok((mut socket, _)) = listener.accept().await {
                let (reader, mut writer) = socket.split();
                let mut lines = BufReader::new(reader).lines();

                while let Some(line) = lines.next_line().await.unwrap() {
                    let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let first = request["params"][0].as_str().unwrap_or_default();
                    let result = match request["method"].as_str().unwrap() {
                        "server.version" => json!(["regtest", "1.4"]),
                        "blockchain.headers.subscribe" => json!({"height":0,"hex":header}),
                        "blockchain.block.headers" => json!({"count":1,"hex":header,"max":2016}),
                        "blockchain.scripthash.get_history" => {
                            json!(history.get(first).cloned().unwrap_or_default())
                        }
                        "blockchain.transaction.get" => json!(transactions[first]),
                        "blockchain.transaction.broadcast" => {
                            let transaction: Transaction =
                                bitcoin::consensus::encode::deserialize_hex(first).unwrap();
                            let txid = transaction.compute_txid();
                            sender.send(transaction).unwrap();
                            json!(txid)
                        }
                        method => panic!("unexpected {method}"),
                    };
                    let response = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
                    writer
                        .write_all(format!("{response}\n").as_bytes())
                        .await
                        .unwrap();
                }
            }
        });

        (url, broadcasts)
    }

    async fn scan_balance(wallet: &WalletService) -> u64 {
        let (url, _broadcasts) = electrum(wallet).await;
        let config = crate::infrastructure::node_config_store::NodeConfig {
            mode: crate::infrastructure::node_config_store::ConnectionMode::Custom,
            custom_electrum_url: Some(url),
            ..Default::default()
        };
        let fresh = WalletService::with_signer(
            load_admin_wallet(MNEMONIC, Network::Regtest).unwrap(),
            Arc::new(MnemonicPsbtSigner),
            Arc::new(std::sync::RwLock::new(config)),
        );
        fresh.sync().await.unwrap();

        fresh.get_balance().await.unwrap().total_sats
    }

    async fn scan_after_rejections(outputs: usize) {
        let signer = Arc::new(RejectSignature {
            outputs,
            reject: true.into(),
            asked: 0.into(),
        });
        let (application, wallet, id) = setup(signer.clone()).await;
        let mut sources = Sources::new(&application.config().unwrap());
        sources.singles = vec![Arc::new(MockBroadcaster::ok("node"))];

        for _ in 0..30 {
            let preview = plan(&application, &wallet, &id, false)
                .await
                .unwrap()
                .preview;
            let send = plan(&application, &wallet, &id, true).await.unwrap();
            let error = application
                .submit(COUNCIL, preview, send, &sources, None)
                .await
                .unwrap_err();
            assert!(error.contains("Signature rejected"));
        }

        signer
            .reject
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let sent = submit(&application, &wallet, &id, &sources).await;
        let change = sent.child_tx.unwrap().output[0].value.to_sat();
        assert_eq!(scan_balance(&wallet).await, 40_000 + change);
    }

    #[tokio::test]
    async fn fresh_scan_after_thirty_rejected_commits() {
        scan_after_rejections(2).await;
    }

    #[tokio::test]
    async fn fresh_scan_after_thirty_rejected_children() {
        scan_after_rejections(1).await;
    }
}
