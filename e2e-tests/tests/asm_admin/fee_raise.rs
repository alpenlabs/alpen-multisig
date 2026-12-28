//! Run with cargo build -p orchestrator-be, then cargo test --test e2e_asm_admin fee_raise -- --ignored.
mod recovery;

use super::*;
use bitcoin::OutPoint;
use bitcoind_async_client::traits::Wallet;
use desktop_app::{
    application::{
        asm_admin::{Delivery, OwnSend},
        wallet_send::{SendError, SendInput},
        wallet_transactions::BumpFeeError,
    },
    domain::fee_rate::FeeRate,
};
use serde_json::{json, Value};

impl Flow {
    async fn approved(&self) -> String {
        let id = self.propose().await;
        self.approve(&id).await;

        id
    }

    async fn transaction(&self, id: &str) -> Transaction {
        self.harness
            .client
            .get_raw_transaction_verbosity_zero(&id.parse().unwrap())
            .await
            .unwrap()
            .0
    }

    fn pool(&self) -> Vec<String> {
        self.harness.bitcoind.client.get_raw_mempool().unwrap().0
    }

    // Advance Core's clock beyond its default 14-day expiry. A new transaction
    // triggers trimming. Restore real time before mining another block.
    async fn expire_mempool(&self) {
        use std::time::{SystemTime, UNIX_EPOCH};

        let client = &self.harness.bitcoind.client;
        let address = self.harness.client.get_new_address().await.unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        client
            .call::<Value>("setmocktime", &[json!(now + 15 * 86400)])
            .unwrap();
        let trigger = client
            .send_to_address(&address, Amount::from_sat(50_000))
            .unwrap();
        client.call::<Value>("setmocktime", &[json!(0)]).unwrap();
        assert_eq!(self.pool(), [trigger.0]);
        self.harness.mine_block(None).await.unwrap();
    }

    async fn restart(&self, id: &str) -> App {
        let restarted = App::open(self.config.clone(), FAST_ENACTMENT.mnemonic).await;
        self.proposer.exchange(&restarted, id).await;

        restarted
    }

    async fn raise(
        &self,
        app: &App,
        id: &str,
        previous: &OwnSend,
        rate: u64,
        mined: bool,
        inputs: usize,
    ) -> OwnSend {
        let before = app.state.export_bundle(ROLE, id).await.unwrap();
        let preview = app
            .state
            .prepare_raise_fee(ROLE, id, &previous.reveal_txid, rate)
            .await
            .unwrap();
        assert_eq!(preview.previous_child_txid, previous.child_txid);
        assert_eq!(preview.commit_mined, mined);
        assert_eq!(preview.input_count, inputs);
        let raised = app.state.raise_fee(ROLE, preview).await.unwrap();
        assert_eq!(raised.child, Delivery::Mempool, "{raised:?}");
        assert_eq!(raised.commit_txid, previous.commit_txid);
        assert_eq!(raised.reveal_txid, previous.reveal_txid);
        assert_eq!(app.state.export_bundle(ROLE, id).await.unwrap(), before);
        let pool = self.pool();
        assert_eq!(pool.contains(&raised.commit_txid), !mined);
        assert!(pool.contains(&raised.reveal_txid));
        let child_id = raised.child_txid.as_ref().unwrap();
        assert!(pool.contains(child_id));

        if let Some(old) = &previous.child_txid {
            assert!(!pool.contains(old));
        }

        let child = self.transaction(child_id).await;
        let reveal = self.transaction(&raised.reveal_txid).await;
        let commit = self.transaction(&raised.commit_txid).await;
        assert_eq!(child.input.len(), inputs);
        assert_eq!(
            child.input[0].previous_output,
            OutPoint::new(reveal.compute_txid(), 1)
        );
        assert_eq!(
            child.input[1].previous_output,
            OutPoint::new(commit.compute_txid(), 1)
        );
        let mut size = child.vsize() + reveal.vsize();
        let mut fees = self.mined_fee(&child).await + self.mined_fee(&reveal).await;

        if !mined {
            size += commit.vsize();
            fees += self.mined_fee(&commit).await;
        }

        assert_eq!(fees, (size as u64 * rate).div_ceil(1_000));

        raised
    }
}

impl App {
    async fn send(&self, id: &str, rate: u64) -> OwnSend {
        let preview = self.state.prepare_send(ROLE, id, rate).await.unwrap();

        self.state
            .send_with_coordinator(ROLE, preview, None)
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn offline_replacements_before_and_after_commit_confirmation() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let preview = flow
        .proposer
        .state
        .prepare_send(ROLE, &id, RATE)
        .await
        .unwrap();
    let sent = flow
        .proposer
        .state
        .send_with_coordinator(ROLE, preview.clone(), None)
        .await
        .unwrap();
    assert_eq!(sent.child, Delivery::Mempool, "{sent:?}");
    assert!(flow
        .proposer
        .state
        .send_with_coordinator(ROLE, preview, None)
        .await
        .is_err());
    assert_eq!(flow.pool().len(), 3);

    let restarted = flow.restart(&id).await;
    restarted.state.rebroadcast().await;
    let view = restarted.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(!held.can_send);
    assert!(held.own_sends[0].can_raise);
    let wallet = restarted.wallet.current().unwrap();
    let rate = FeeRate::new(5_000, 1_000).unwrap();
    let payment = SendInput {
        address: flow
            .harness
            .client
            .get_new_address()
            .await
            .unwrap()
            .to_string(),
        amount_sats: 10_000,
        fee_rate_sat_per_kvb: 5_000,
        drain_wallet: false,
    };
    assert!(matches!(
        wallet.send_to_address(&payment, rate, &[]).await,
        Err(SendError::InsufficientFunds { .. })
    ));

    for transaction in [
        &sent.commit_txid,
        &sent.reveal_txid,
        sent.child_txid.as_ref().unwrap(),
    ] {
        assert!(matches!(
            wallet.bump_fee(transaction, rate, &[]).await,
            Err(BumpFeeError::TxNotReplaceable { .. })
        ));
    }

    let first = flow.raise(&restarted, &id, &sent, 5_000, false, 2).await;
    flow.mine_only(&[&sent.commit_txid]).await;
    let deposit = flow.deposit(&restarted, 100_000).await;
    let before = flow.pool();
    assert!(restarted
        .state
        .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, 300_000)
        .await
        .unwrap_err()
        .contains("confirmed funds"));
    assert_eq!(flow.pool(), before);
    flow.mine_only(&[&deposit]).await;
    let second = flow.raise(&restarted, &id, &first, 300_000, true, 3).await;
    let child = flow.transaction(second.child_txid.as_ref().unwrap()).await;
    assert_eq!(child.input[2].previous_output.txid.to_string(), deposit);
    flow.harness.mine_block(None).await.unwrap();
    flow.check_signers(1, false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn lost_reveal_rebroadcast_and_offline_raise_without_old_child() {
    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, RATE).await;
    flow.mine_only(&[&sent.commit_txid]).await;
    flow.expire_mempool().await;
    flow.proposer.state.rebroadcast().await;
    assert!(flow.pool().contains(&sent.reveal_txid));
    assert!(flow.pool().contains(sent.child_txid.as_ref().unwrap()));
    flow.expire_mempool().await;

    for expected in [
        &sent.commit_txid,
        &sent.reveal_txid,
        sent.child_txid.as_ref().unwrap(),
        &sent.reveal_txid,
        sent.child_txid.as_ref().unwrap(),
    ] {
        assert_eq!(&flow.broadcasts.try_recv().unwrap().txid, expected);
    }

    flow.proposer.exchange(&flow.cosigner, &id).await;
    flow.cosigner.state.rebroadcast().await;
    assert!(flow.broadcasts.is_empty());
    let other = flow.cosigner.refresh(None).await;
    assert!(bundle(&other, &id, Approved).own_sends.is_empty());
    assert!(flow.pool().is_empty());

    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    let original = flow.proposer.state.export_bundle(ROLE, &id).await.unwrap();
    let mut file = BundleFile::from_json(&original).unwrap();
    let mut forged: Transaction =
        bitcoin::consensus::encode::deserialize_hex(&file.sent_reveals[0]).unwrap();
    let witness = &forged.input[0].witness;
    forged.input[0].witness =
        bitcoin::Witness::from_slice(&[&[0; 64][..], &witness[1], &witness[2]]);
    assert_eq!(forged.compute_txid().to_string(), sent.reveal_txid);
    file.sent_reveals = vec![bitcoin::consensus::encode::serialize_hex(&forged)];
    restarted
        .state
        .import_bundle(ROLE, &file.to_json())
        .await
        .unwrap();
    restarted.state.rebroadcast().await;
    assert!(flow.broadcasts.is_empty());
    assert!(bundle(&restarted.refresh(None).await, &id, Approved).can_send);
    flow.proposer.exchange(&restarted, &id).await;
    restarted.state.rebroadcast().await;
    assert_eq!(flow.pool(), [sent.reveal_txid]);
    let view = restarted.refresh(None).await;
    let recovered = &bundle(&view, &id, Approved).own_sends[0];
    assert!(recovered.child_txid.is_none());
    assert_eq!(recovered.child, Delivery::Missing);
    let wallet = restarted.wallet.current().unwrap();
    assert_eq!(wallet.get_balance().await.unwrap().total_sats, 0);
    // With the reveal missing again, the package must use the verified witness.
    flow.expire_mempool().await;
    flow.raise(&restarted, &id, recovered, 5_000, true, 2).await;
}

// Core drops transactions above 5 MB and then demands more than the dropped rate.
async fn small_mempool() -> AsmTestHarness {
    use bitcoind_async_client::{Auth, Client};
    use corepc_node::{Conf, Node};

    let mut config = Conf::default();
    config.args.extend([
        "-txindex",
        "-maxmempool=5",
        "-datacarriersize=100000",
        "-acceptnonstdtxn=0",
    ]);
    let node = Node::with_conf("bitcoind", &config).unwrap();
    let cookie = node.params.get_cookie_values().unwrap().unwrap();
    let auth = Auth::UserPass(cookie.user, cookie.password);
    let client = Client::new(node.rpc_url(), auth, None, None, None).unwrap();
    let section = parse_admin_section(FAST_ENACTMENT.admin_section_json);

    AsmTestHarnessBuilder::default()
        .with_admin_config(administration_init_config(&section))
        .with_genesis_height(170)
        .build_with_node(node, client)
        .await
        .unwrap()
}

// The miner has 70 mature coinbases. Fill 5 MB with independent 5 sat/vB spends.
fn fill_mempool(harness: &AsmTestHarness) {
    let client = &harness.bitcoind.client;
    let filler = json!([{"data":"00".repeat(90_000)}]);

    for _ in 0..65 {
        let result = client.call::<Value>(
            "send",
            &[filler.clone(), json!(null), json!("unset"), json!(5)],
        );
        let info: Value = client.call("getmempoolinfo", &[]).unwrap();

        if 0.00004 < info["mempoolminfee"].as_f64().unwrap() {
            break;
        }

        result.unwrap();
    }

    let info: Value = client.call("getmempoolinfo", &[]).unwrap();
    assert!(0.00004 < info["mempoolminfee"].as_f64().unwrap(), "{info}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind 30.2"]
async fn full_mempool_refuses_low_commit_but_accepts_package_and_raise() {
    let harness = small_mempool().await;
    fill_mempool(&harness);
    let mut flow = Flow::with_harness(harness, None).await;
    let id = flow.approved().await;
    let before = flow.pool();
    let refused = flow.proposer.send(&id, RATE).await;
    assert!(
        matches!(&refused.commit, Delivery::Refused {reason} if reason.contains("fee")),
        "{refused:?}"
    );
    assert_eq!(refused.reveal, Delivery::Missing);
    assert_eq!(refused.child, Delivery::Missing);
    assert_eq!(flow.pool(), before);
    let attempt = flow.broadcasts.try_recv().unwrap();
    assert_eq!(attempt.txid, refused.commit_txid);
    assert!(attempt.error.unwrap().contains("fee"));
    assert!(flow.broadcasts.is_empty());
    let view = flow.proposer.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(held.can_send);
    assert!(!held.own_sends[0].can_raise);

    let electrum = flow.config.read().unwrap().custom_electrum_url.clone();
    flow.config.write().unwrap().custom_electrum_url = Some("tcp://127.0.0.1:1".into());
    flow.proposer.state.rebroadcast().await;
    flow.config.write().unwrap().custom_electrum_url = electrum;
    flow.proposer.state.rebroadcast().await;
    assert!(flow.broadcasts.is_empty());
    assert!(bundle(&flow.proposer.refresh(None).await, &id, Approved).can_send);

    let sent = flow.proposer.send(&id, 10_000).await;
    assert_eq!(sent.child, Delivery::Mempool, "{sent:?}");
    assert_eq!(flow.broadcasts.try_recv().unwrap().txid, sent.commit_txid);
    let alone = flow.broadcasts.try_recv().unwrap();
    assert_eq!(alone.txid, sent.reveal_txid);
    assert!(alone.error.unwrap().contains("fee"));
    assert!(flow.broadcasts.is_empty());
    let reveal = flow.transaction(&sent.reveal_txid).await;
    assert_eq!(flow.mined_fee(&reveal).await, reveal.vsize() as u64);
    let raised = flow
        .raise(&flow.proposer, &id, &sent, 20_000, false, 2)
        .await;
    let hash = flow.harness.mine_block(None).await.unwrap();
    let block = flow.harness.get_block(hash).await.unwrap();

    for transaction in [
        sent.commit_txid,
        sent.reveal_txid,
        raised.child_txid.unwrap(),
    ] {
        assert!(block
            .txdata
            .iter()
            .any(|entry| entry.compute_txid().to_string() == transaction));
    }

    flow.check_signers(1, false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn two_senders_recover_only_their_own_pair_and_late_commit_acts_once() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let preview = flow
        .proposer
        .state
        .prepare_send(ROLE, &id, RATE)
        .await
        .unwrap();

    // A one-input Taproot commit without change takes 111 vB. The next
    // deposit would leave standard change but too little to pay the child.
    let exact = preview.pair.commit_amount_sats + 111 * RATE / 1_000;
    let change = 550 + 111 * RATE / 1_000 - 211 * RATE / 1_000;
    assert!((330..preview.child_fee_sats).contains(&change));

    for amount in [exact, 550] {
        flow.deposit(&flow.cosigner, amount).await;
        flow.harness.mine_block(None).await.unwrap();
        assert_eq!(
            flow.cosigner
                .state
                .prepare_send(ROLE, &id, RATE)
                .await
                .unwrap_err(),
            "Insufficient funds"
        );
    }

    flow.deposit(&flow.cosigner, 100_000).await;
    flow.harness.mine_block(None).await.unwrap();
    let first = flow.proposer.send(&id, RATE).await;
    let old = flow.transaction(&first.commit_txid).await;
    flow.expire_mempool().await;
    let second = flow.cosigner.send(&id, RATE).await;
    assert_eq!(second.child, Delivery::Mempool);
    flow.harness.submit_transaction(&old).await.unwrap();
    flow.proposer.exchange(&flow.cosigner, &id).await;
    flow.cosigner.exchange(&flow.proposer, &id).await;

    for (app, expected) in [(&flow.cosigner, &second), (&flow.proposer, &first)] {
        let file = app.state.export_bundle(ROLE, &id).await.unwrap();
        assert_eq!(BundleFile::from_json(&file).unwrap().sent_reveals.len(), 2);
        app.state.rebroadcast().await;
        let view = app.refresh(None).await;
        let held = bundle(&view, &id, Approved);
        assert_eq!(held.own_sends.len(), 1);
        assert_eq!(held.own_sends[0].reveal_txid, expected.reveal_txid);
        assert!(held.own_sends[0].can_raise);

        if expected.commit_txid == second.commit_txid {
            assert!(!flow.pool().contains(&first.reveal_txid));
        }
    }

    let hash = flow.harness.mine_block(None).await.unwrap();
    let block = flow.harness.get_block(hash).await.unwrap();

    for sent in [first, second] {
        for transaction in [sent.commit_txid, sent.reveal_txid] {
            assert!(block
                .txdata
                .iter()
                .any(|entry| entry.compute_txid().to_string() == transaction));
        }
    }

    flow.check_signers(1, false);
    let (_, anchor) = flow.harness.get_latest_asm_state().unwrap().unwrap();
    assert_eq!(
        decode_administration_subproto(&anchor)
            .unwrap()
            .queued()
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn expired_and_finished_bundles_leave_missing_reveal_alone() {
    let flow = Flow::start(None).await;
    flow.deposit(&flow.cosigner, 100_000).await;
    flow.harness.mine_block(None).await.unwrap();
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, RATE).await;
    flow.mine_only(&[&sent.commit_txid]).await;
    flow.expire_mempool().await;
    let original = flow.proposer.state.export_bundle(ROLE, &id).await.unwrap();
    let mut file = BundleFile::from_json(&original).unwrap();
    file.created_at_unix_seconds = 1;
    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    restarted
        .state
        .import_bundle(ROLE, &file.to_json())
        .await
        .unwrap();

    for (app, status) in [(&restarted, Expired), (&flow.proposer, AwaitingEnactment)] {
        if status == AwaitingEnactment {
            flow.cosigner.send(&id, RATE).await;
            flow.harness.mine_block(None).await.unwrap();
            flow.check_signers(1, false);
        }

        app.state.rebroadcast().await;
        let view = app.refresh(None).await;
        let held = bundle(&view, &id, status);
        assert!(!held.can_send);
        assert!(!held.own_sends[0].can_raise);
        assert_eq!(held.own_sends[0].reveal, Delivery::Missing);
        let change = flow.transaction(&sent.commit_txid).await.output[1]
            .value
            .to_sat();
        assert_eq!(
            app.wallet
                .current()
                .unwrap()
                .get_balance()
                .await
                .unwrap()
                .total_sats,
            change
        );
        assert!(app.state.prepare_send(ROLE, &id, RATE).await.is_err());
        assert!(app
            .state
            .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, 5_000)
            .await
            .is_err());
        assert!(flow.pool().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn unreachable_electrum_leaves_delivery_unknown_and_send_disabled() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    flow.proposer.send(&id, RATE).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    flow.config.write().unwrap().custom_electrum_url =
        Some(format!("tcp://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            drop(socket);
        }
    });
    flow.proposer.state.rebroadcast().await;
    let view = flow.proposer.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(!held.can_send);
    let sent = &held.own_sends[0];
    assert!(!sent.can_raise);

    for delivery in [&sent.commit, &sent.reveal, &sent.child] {
        assert!(matches!(delivery, Delivery::Unknown { .. }), "{delivery:?}");
    }

    let restarted = flow.restart(&id).await;
    restarted.state.rebroadcast().await;
    let view = restarted.refresh(None).await;
    assert!(!bundle(&view, &id, Approved).can_send);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn unanswered_commit_lookup_after_a_wallet_sync_disables_send() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, RATE).await;
    let commit = flow.transaction(&sent.commit_txid).await;
    let electrum = flow.config.read().unwrap().custom_electrum_url.clone();
    // The wallet does not own the commit address, so its sync never asks for it.
    let unanswered =
        asm_admin::electrum::without_history(electrum.unwrap(), &commit.output[0].script_pubkey)
            .await;
    flow.config.write().unwrap().custom_electrum_url = Some(unanswered);
    let restarted = flow.restart(&id).await;

    // The running app keeps the send it knows. The restarted app has not found it yet.
    for (app, known) in [(&flow.proposer, 1), (&restarted, 0)] {
        app.state.rebroadcast().await;
        let wallet = app.wallet.current().unwrap();
        assert!(wallet.sync_status().last_error.is_none());
        let view = app.refresh(None).await;
        let held = bundle(&view, &id, Approved);
        assert!(!held.can_send);

        assert_eq!(held.own_sends.len(), known);

        for shown in &held.own_sends {
            assert!(!shown.can_raise);

            for delivery in [&shown.commit, &shown.reveal, &shown.child] {
                assert!(matches!(delivery, Delivery::Unknown { .. }), "{delivery:?}");
            }
        }
    }
}

async fn three_signers() -> (Flow, SignerId) {
    let keys = signing::list_mnemonic_addresses(FAST_ENACTMENT.mnemonic, "", 2).unwrap();
    let extra = SignerId::from_pubkey_hex(&keys[1].public_key_hex).unwrap();
    let mut section = parse_admin_section(FAST_ENACTMENT.admin_section_json);
    section["strata_administrator"]["signers"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!(extra.admin_id(NETWORK)));
    let harness = AsmTestHarnessBuilder::default()
        .with_admin_config(administration_init_config(&section))
        .with_txindex()
        .build()
        .await
        .unwrap();

    (Flow::with_harness(harness, None).await, extra)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn shifted_signer_positions_allow_resend_after_ignored_reveal() {
    let (flow, extra) = three_signers().await;
    let rotation = flow.update(1, vec![], vec![extra]).await;
    flow.approve(&rotation).await;
    flow.send_and_mine(&rotation).await;
    flow.proposer.state.rebroadcast().await;

    // The same two signers remain authorized, but their indices shift from
    // [1, 2] to [0, 1] between signing the reveal and mining it.
    let id = flow.update(2, vec![flow.added], vec![]).await;
    flow.approve(&id).await;
    let sent = flow.proposer.send(&id, RATE).await;

    for _ in 0..flow.depth {
        flow.mine_only(&[]).await;
    }

    flow.check_signers(1, false);
    assert!(flow.pool().contains(&sent.reveal_txid));
    flow.harness.mine_block(None).await.unwrap();
    flow.check_signers(1, false);
    flow.proposer.state.rebroadcast().await;
    let view = flow.proposer.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(matches!(held.own_sends[0].reveal, Delivery::Mined { .. }));
    assert!(!held.own_sends[0].can_raise);
    assert!(held.can_send);
    flow.proposer.send(&id, RATE).await;
    flow.harness.mine_block(None).await.unwrap();
    flow.check_signers(2, false);
}

// Forward sign-in and uploads to the real coordinator. Observe the stored file
// before returning its receipt, or hold the upload open until the app gives up.
async fn online_send(flow: &mut Flow, server: &Coordinator, id: &str, stall: bool) -> OwnSend {
    use asm_admin_core::wire::BUNDLES;
    use axum::{
        http::{HeaderMap, Uri},
        Json, Router,
    };
    use std::time::{Duration, Instant};

    let origin = server.url.strip_suffix("/api/v1").unwrap().to_owned();
    let (observed, mut events) = tokio::sync::mpsc::unbounded_channel();
    let proxy = Router::new().fallback(
        move |uri: Uri, headers: HeaderMap, Json(body): Json<Value>| {
            let url = format!("{origin}{}", uri.path());
            let observed = observed.clone();

            async move {
                let client = reqwest::Client::new();
                let mut request = client.post(&url).json(&body);

                if uri.path() == BUNDLES {
                    if stall {
                        observed.send(Instant::now()).unwrap();
                        std::future::pending::<()>().await;
                    }

                    request = request.header("authorization", &headers["authorization"]);
                }

                let reply: Value = request
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();

                if uri.path() == BUNDLES {
                    let stored: Vec<Value> = client
                        .get(&url)
                        .header("authorization", &headers["authorization"])
                        .send()
                        .await
                        .unwrap()
                        .json()
                        .await
                        .unwrap();
                    assert_eq!(stored, std::slice::from_ref(&reply));
                    assert_eq!(stored[0]["sentReveals"], body["sentReveals"]);
                    assert_eq!(stored[0]["sentReveals"].as_array().unwrap().len(), 1);
                    observed.send(Instant::now()).unwrap();
                }

                Json(reply)
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, proxy).await.unwrap() });
    let sender = if stall {
        &flow.cosigner
    } else {
        &flow.proposer
    };
    let preview = sender.state.prepare_send(ROLE, id, RATE).await.unwrap();
    let _session = SESSION.lock().await;
    sender.sign_in(&url).await;
    let sent = sender
        .state
        .send_with_coordinator(ROLE, preview, Some(&url))
        .await
        .unwrap();
    task.abort();
    assert_eq!(sent.save_bundle, stall);
    assert_eq!(sent.child, Delivery::Mempool);
    let observed = events.try_recv().unwrap();
    let first = flow.broadcasts.try_recv().unwrap();
    assert_eq!(first.txid, sent.commit_txid);
    assert!(observed <= first.started);
    assert_eq!(flow.broadcasts.try_recv().unwrap().txid, sent.reveal_txid);
    assert_eq!(
        flow.broadcasts.try_recv().unwrap().txid,
        *sent.child_txid.as_ref().unwrap()
    );
    assert!(flow.broadcasts.is_empty());

    if stall {
        // Allow for scheduling and the Electrum connection outside the upload deadline.
        let delay = first.started.duration_since(observed);
        assert!(
            (Duration::from_millis(4900)..=Duration::from_millis(5250)).contains(&delay),
            "{delay:?}"
        );
    }

    sent
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn coordinator_upload_order_timeout_and_recovery_after_another_signature() {
    let (mut flow, _) = three_signers().await;
    let id = flow.approved().await;
    let server = Coordinator::start(&flow.config, "").await;
    let sent = online_send(&mut flow, &server, &id, false).await;
    let original = flow.proposer.state.export_bundle(ROLE, &id).await.unwrap();
    let mut file = BundleFile::from_json(&original).unwrap();
    file.signatures
        .push(flow.proposer.signature_at(file.seq_no, &file.action_hex, 1));
    flow.proposer
        .state
        .import_bundle(ROLE, &file.to_json())
        .await
        .unwrap();
    flow.proposer.refresh(Some(&server)).await;

    let from_file = flow.restart(&id).await;
    let online = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;

    online.refresh(Some(&server)).await;

    for app in [&from_file, &online] {
        app.state.rebroadcast().await;
        let view = app.refresh(None).await;
        let held = bundle(&view, &id, Approved);
        assert_eq!(held.signed_by.len(), 3);
        assert_eq!(held.own_sends.len(), 1);
        assert_eq!(held.own_sends[0].reveal_txid, sent.reveal_txid);
        assert!(held.own_sends[0].can_raise);
        assert!(!held.can_send);
    }

    // The second sender uses the same coordinator, but never gets an upload receipt.
    let deposit = flow.deposit(&flow.cosigner, 100_000).await;
    flow.mine_only(&[&deposit]).await;
    online_send(&mut flow, &server, &id, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn raise_with_added_coin_exceeds_old_child_rate() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let probe = flow
        .proposer
        .state
        .prepare_send(ROLE, &id, 1_000)
        .await
        .unwrap();
    let size = probe.total_fee_sats;
    let rate = (100_000 - 400) / size * 1_000;
    let sent = flow.proposer.send(&id, rate).await;
    let old_child = flow.transaction(sent.child_txid.as_ref().unwrap()).await;
    let deposit = flow.deposit(&flow.proposer, 200_000).await;
    flow.mine_only(&[&deposit]).await;
    let preview = flow
        .proposer
        .state
        .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, rate + 3_000)
        .await
        .unwrap();
    assert_eq!(preview.input_count, 3);
    let minimum = preview.previous_fee_sats * preview.child_vbytes / old_child.vsize() as u64 + 1;
    assert_eq!(preview.minimum_fee_sats, minimum);
    assert_eq!(preview.child_fee_sats, minimum);
    let raised = flow.proposer.state.raise_fee(ROLE, preview).await.unwrap();
    assert_eq!(raised.child, Delivery::Mempool);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn raise_preview_only_checks_the_selected_bundle() {
    let flow = Flow::start(None).await;
    flow.deposit(&flow.proposer, 100_000).await;
    flow.harness.mine_block(None).await.unwrap();
    let first = flow.approved().await;
    let second = flow.update(2, vec![flow.added], vec![]).await;
    flow.approve(&second).await;
    let sent = flow.proposer.send(&first, RATE).await;
    flow.proposer.send(&second, RATE).await;
    let restarted = flow.restart(&first).await;
    flow.proposer.exchange(&restarted, &second).await;
    restarted
        .state
        .prepare_raise_fee(ROLE, &first, &sent.reveal_txid, 5_000)
        .await
        .unwrap();
    let view = restarted.refresh(None).await;
    assert_eq!(bundle(&view, &first, Approved).own_sends.len(), 1);
    assert!(bundle(&view, &second, Approved).own_sends.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn failed_wallet_sync_recovers_without_a_previous_send() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let electrum = flow.config.read().unwrap().custom_electrum_url.clone();
    flow.config.write().unwrap().custom_electrum_url = Some("tcp://127.0.0.1:1".into());
    assert!(flow
        .proposer
        .wallet
        .current()
        .unwrap()
        .sync()
        .await
        .is_err());
    assert!(!bundle(&flow.proposer.refresh(None).await, &id, Approved).can_send);
    flow.config.write().unwrap().custom_electrum_url = electrum;
    flow.proposer.state.rebroadcast().await;
    assert!(bundle(&flow.proposer.refresh(None).await, &id, Approved).can_send);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn missing_child_still_sets_the_minimum_and_survives_a_refused_raise() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let first = flow.proposer.send(&id, 10_000).await;
    let deposit = flow.deposit(&flow.proposer, 100_000).await;
    flow.mine_only(&[&first.commit_txid, &deposit]).await;
    let sent = flow
        .raise(&flow.proposer, &id, &first, 300_000, true, 3)
        .await;
    let old = sent.child_txid.as_ref().unwrap();
    let child = flow.transaction(old).await;
    let fee = flow.mined_fee(&child).await;
    // The test server omits transactions already in the mempool when it starts.
    let (electrum, _) =
        asm_admin::electrum::start(flow.harness.client.clone(), flow.harness.genesis_height).await;
    flow.config.write().unwrap().custom_electrum_url = Some(electrum);
    let state = &flow.proposer.state;
    let preview = state
        .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, RATE)
        .await
        .unwrap();
    assert_eq!(preview.previous_child_txid.as_ref(), Some(old));
    assert_eq!(preview.input_count, 3);
    let wallet = flow.proposer.wallet.current().unwrap();
    assert_eq!(wallet.get_balance().await.unwrap().total_sats, 0);
    assert_eq!(preview.minimum_fee_sats, fee + preview.child_vbytes);
    flow.harness
        .bitcoind
        .client
        .call::<Value>(
            "prioritisetransaction",
            &[json!(old), json!(0), json!(100_000)],
        )
        .unwrap();
    let result = state.raise_fee(ROLE, preview).await.unwrap();
    assert!(flow.pool().contains(old));
    assert_eq!(result.child_txid.as_ref(), Some(old));
    assert_eq!(result.child, Delivery::Missing);
    assert!(!result.package_refused);
    let failure = &json!(result)["failure"];
    assert!(failure["message"].is_string());
    let refused: Transaction =
        bitcoin::consensus::encode::deserialize_hex(failure["childTxHex"].as_str().unwrap())
            .unwrap();
    assert_ne!(refused.compute_txid(), child.compute_txid());
    let view = flow.proposer.refresh(None).await;
    let waiting = bundle(&view, &id, Approved);
    assert!(!waiting.can_send);
    assert!(waiting.own_sends[0].failure.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn fresh_scan_finds_all_change_after_thirty_raises_and_another_send() {
    let flow = Flow::start(None).await;
    flow.deposit(&flow.proposer, 80_000).await;
    flow.harness.mine_block(None).await.unwrap();
    let first = flow.approved().await;
    let second = flow.update(2, vec![flow.added], vec![]).await;
    flow.approve(&second).await;
    let mut sent = flow.proposer.send(&first, RATE).await;
    let original = flow.transaction(sent.child_txid.as_ref().unwrap()).await;

    for rate in 3..=32 {
        sent = flow
            .raise(&flow.proposer, &first, &sent, rate * 1_000, false, 2)
            .await;
    }

    let next = flow.proposer.send(&second, RATE).await;
    let raised = flow.transaction(sent.child_txid.as_ref().unwrap()).await;
    let other = flow.transaction(next.child_txid.as_ref().unwrap()).await;
    flow.harness.mine_block(None).await.unwrap();
    let fresh = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    let wallet = fresh.wallet.current().unwrap();
    wallet.sync().await.unwrap();
    assert_eq!(
        wallet.get_balance().await.unwrap().total_sats,
        (raised.output[0].value + other.output[0].value).to_sat()
    );
    assert_eq!(
        raised.output[0].script_pubkey,
        original.output[0].script_pubkey
    );
}
