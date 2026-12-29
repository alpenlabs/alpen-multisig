//! Raise amounts, and sends that an app finds again after a restart or a dropped transaction.
use super::*;
use std::{
    collections::BTreeSet,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{routing::post, Json, Router};
use bitcoin::consensus::encode::serialize_hex;
use desktop_app::{
    application::tx_broadcaster::TxBroadcaster,
    infrastructure::electrum_broadcaster::ElectrumBroadcaster,
};
use tokio::net::TcpListener;

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

impl Flow {
    fn assert_pool(&self, expected: &[&str]) {
        let pool = self.pool();
        let pool: BTreeSet<_> = pool.iter().map(String::as_str).collect();
        assert_eq!(pool, expected.iter().copied().collect());
    }

    fn take_broadcasts(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.broadcasts.try_recv().ok())
            .map(|attempt| attempt.txid)
            .collect()
    }

    // If the ASM acted once, then the number is used once and one update is queued.
    fn assert_one_action(&self) {
        self.check_signers(1, false);
        assert_eq!(self.queued(), 1);
    }

    fn queued(&self) -> usize {
        let (_, anchor) = self.harness.get_latest_asm_state().unwrap().unwrap();

        decode_administration_subproto(&anchor)
            .unwrap()
            .queued()
            .len()
    }

    // Mine the send in one block and let the ASM process it.
    async fn mine_send(&self, sent: &OwnSend) {
        let hash = self.harness.mine_block(None).await.unwrap();
        let block = self.harness.get_block(hash).await.unwrap();

        for expected in [&sent.reveal_txid, sent.child_txid.as_ref().unwrap()] {
            assert!(block
                .txdata
                .iter()
                .any(|transaction| transaction.compute_txid().to_string() == *expected));
        }

        self.assert_one_action();
    }

    async fn resubmit(&self, transaction: &Transaction) {
        self.harness.submit_transaction(transaction).await.unwrap();
    }

    async fn pay(&self, app: &App, amount_sats: u64) -> Result<String, SendError> {
        let electrum = self.config.read().unwrap().custom_electrum_url.clone();
        let broadcaster: Arc<dyn TxBroadcaster> =
            Arc::new(ElectrumBroadcaster::new(electrum.unwrap()));
        let payment = SendInput {
            address: self
                .harness
                .client
                .get_new_address()
                .await
                .unwrap()
                .to_string(),
            amount_sats,
            fee_rate_sat_per_kvb: 5_000,
            drain_wallet: false,
        };

        app.wallet
            .current()
            .unwrap()
            .send_to_address(
                &payment,
                FeeRate::new(5_000, 1_000).unwrap(),
                &[broadcaster],
            )
            .await
            .map(|paid| paid.txid)
    }
}

impl App {
    async fn recover(&self, id: &str) -> OwnSend {
        self.state.rebroadcast().await;
        let view = self.refresh(None).await;
        let held = bundle(&view, id, Approved);
        assert!(!held.can_send);
        let [sent] = held.own_sends.as_slice() else {
            panic!("expected one send: {held:?}")
        };
        assert!(sent.can_raise, "{sent:?}");

        sent.clone()
    }

    // If no send is found, then the app offers Send and no raise.
    async fn assert_no_send(&self, id: &str, reveal_id: &str) {
        self.state.rebroadcast().await;
        let view = self.refresh(None).await;
        let held = bundle(&view, id, Approved);
        assert!(held.own_sends.is_empty());
        assert!(held.can_send);
        self.assert_no_raise(id, reveal_id).await;
    }

    async fn assert_no_raise(&self, id: &str, reveal_id: &str) {
        assert!(self
            .state
            .prepare_raise_fee(ROLE, id, reveal_id, 20_000)
            .await
            .is_err());
    }

    async fn balance(&self) -> u64 {
        let wallet = self.wallet.current().unwrap();

        wallet.get_balance().await.unwrap().total_sats
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn raise_pays_the_exact_fee_before_and_after_the_commit_is_mined() {
    // A signer update has a reveal of 192 vB. signed_send_and_replacements_match_preview_and_lock_coins
    // checks the amounts for a Defcon 3 update with 184 vB.
    for (mined, child_fee) in [(false, 9_338), (true, 7_028)] {
        let flow = Flow::start(None).await;
        flow.deposit(&flow.cosigner, 50_000).await;
        flow.harness.mine_block(None).await.unwrap();
        let id = flow.approved().await;
        let app = &flow.cosigner;
        let sent = app.send(&id, 5_000).await;
        let commit = flow.transaction(&sent.commit_txid).await;
        let reveal = flow.transaction(&sent.reveal_txid).await;
        let child = flow.transaction(sent.child_txid.as_ref().unwrap()).await;

        for (transaction, size, fee) in [
            (&commit, 154, 770),
            (&reveal, 192, 192),
            (&child, 169, 1_613),
        ] {
            assert_eq!(transaction.vsize(), size);
            assert_eq!(flow.mined_fee(transaction).await, fee);
        }

        let amounts: Vec<_> = commit
            .output
            .iter()
            .map(|output| output.value.to_sat())
            .collect();
        assert_eq!(amounts, [522, 48_708]);

        if mined {
            flow.mine_only(&[&sent.commit_txid]).await;
        }

        // raise() also checks the combined rate of the unmined transactions.
        let first = flow.raise(app, &id, &sent, 20_000, mined, 2).await;
        let raised = flow.transaction(first.child_txid.as_ref().unwrap()).await;
        assert_eq!(flow.mined_fee(&raised).await, child_fee);
        // This rate does not divide evenly: the fee is rounded up.
        let second = flow.raise(app, &id, &first, 40_100, mined, 2).await;
        flow.mine_send(&second).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn raise_at_the_minimum_fee_replaces_the_child() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let state = &flow.proposer.state;
    let sent = flow.proposer.send(&id, 5_000).await;
    let old = sent.child_txid.as_ref().unwrap();
    let previous_fee = flow.mined_fee(&flow.transaction(old).await).await;
    let preview = state
        .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, 1_000)
        .await
        .unwrap();
    assert_eq!(preview.fee_rate_sat_per_kvb, 1_000);
    assert_eq!(preview.previous_fee_sats, previous_fee);
    assert_eq!(preview.minimum_fee_sats, previous_fee + 169);
    assert_eq!(preview.child_fee_sats, preview.minimum_fee_sats);
    let raised = state.raise_fee(ROLE, preview.clone()).await.unwrap();
    let child_id = raised.child_txid.as_ref().unwrap();
    assert_ne!(child_id, old);
    flow.assert_pool(&[&sent.commit_txid, &sent.reveal_txid, child_id]);
    let child = flow.transaction(child_id).await;
    assert_eq!(flow.mined_fee(&child).await, preview.minimum_fee_sats);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn running_app_rebroadcasts_the_latest_child_and_never_raises_by_itself() {
    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, RATE).await;
    let raised = flow
        .raise(&flow.proposer, &id, &sent, 5_000, false, 2)
        .await;
    let waiting = [
        raised.commit_txid.as_str(),
        &raised.reveal_txid,
        raised.child_txid.as_ref().unwrap(),
    ];
    flow.take_broadcasts();

    for _ in 0..3 {
        flow.mine_only(&[]).await;
        flow.proposer.state.rebroadcast().await;
        flow.assert_pool(&waiting);
    }

    assert!(flow.take_broadcasts().is_empty());
    flow.expire_mempool().await;
    flow.proposer.state.rebroadcast().await;
    flow.assert_pool(&waiting);
    assert_eq!(flow.take_broadcasts(), waiting);
    flow.mine_send(&raised).await;
}

async fn replace_the_waiting_child_after_restart(online: bool) {
    for mined in [false, true] {
        for raises in [0, 2] {
            let mut flow = Flow::start(None).await;
            let id = flow.approved().await;
            let mut sent = flow.proposer.send(&id, RATE).await;

            if mined {
                flow.mine_only(&[&sent.commit_txid]).await;
            }

            for x in 0..raises {
                let rate = 5_000 + x * 5_000;
                sent = flow.raise(&flow.proposer, &id, &sent, rate, mined, 2).await;
            }

            let restarted = if online {
                let server = Coordinator::start(&flow.config, "").await;
                flow.proposer.refresh(Some(&server)).await;
                let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
                assert!(restarted.refresh(None).await.bundles.is_empty());
                restarted.refresh(Some(&server)).await;

                restarted
            } else {
                flow.restart(&id).await
            };
            flow.take_broadcasts();
            let found = restarted.recover(&id).await;
            assert_eq!(found.child_txid, sent.child_txid);
            assert_eq!(found.child, Delivery::Mempool);
            assert!(flow.take_broadcasts().is_empty());
            let first = flow.raise(&restarted, &id, &found, 20_000, mined, 2).await;
            let second = flow.raise(&restarted, &id, &first, 40_000, mined, 2).await;
            flow.mine_send(&second).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn restarted_app_replaces_the_latest_child_with_the_bundle_from_a_file() {
    replace_the_waiting_child_after_restart(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn restarted_app_replaces_the_latest_child_with_the_bundle_from_the_coordinator() {
    replace_the_waiting_child_after_restart(true).await;
}

// The case with a mined commit and a missing reveal is
// lost_reveal_rebroadcast_and_offline_raise_without_old_child.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn restarted_app_builds_a_new_child_from_the_reveal_and_the_change() {
    for (mined, reveal_waiting) in [(false, true), (false, false), (true, true)] {
        let mut flow = Flow::start(None).await;
        let id = flow.approved().await;
        let sent = flow.proposer.send(&id, RATE).await;
        let commit = flow.transaction(&sent.commit_txid).await;
        let reveal = flow.transaction(&sent.reveal_txid).await;

        if mined {
            flow.mine_only(&[&sent.commit_txid]).await;
        }

        flow.expire_mempool().await;

        if !mined {
            flow.resubmit(&commit).await;
        }

        if reveal_waiting {
            flow.resubmit(&reveal).await;
        }

        let restarted = flow.restart(&id).await;
        flow.take_broadcasts();
        let found = restarted.recover(&id).await;
        let expected: &[&str] = if reveal_waiting {
            &[]
        } else {
            &[&sent.reveal_txid]
        };
        assert_eq!(flow.take_broadcasts(), expected);
        assert_eq!(found.reveal, Delivery::Mempool);
        assert_eq!(found.child, Delivery::Missing);
        assert!(found.child_txid.is_none());

        if mined {
            assert!(matches!(found.commit, Delivery::Mined { .. }));
            flow.assert_pool(&[&sent.reveal_txid]);
        } else {
            assert_eq!(found.commit, Delivery::Mempool);
            flow.assert_pool(&[&sent.commit_txid, &sent.reveal_txid]);
        }

        // The app keeps the reveal waiting at 1 sat/vB until the admin raises the fee.
        restarted.state.rebroadcast().await;
        assert!(flow.take_broadcasts().is_empty());
        // Without an old child the minimum is 1 sat/vB of the new child alone.
        let cheapest = restarted
            .state
            .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, 1_000)
            .await
            .unwrap();
        assert_eq!(cheapest.minimum_fee_sats, 169);
        assert_eq!(cheapest.child_fee_sats, 169);
        let raised = flow.raise(&restarted, &id, &found, 5_000, mined, 2).await;
        flow.mine_send(&raised).await;
    }
}

// Send, drop the reveal and child, fill the mempool and restart.
async fn restart_with_a_full_mempool(mined: bool) -> (Flow, App, String, OwnSend) {
    let mut flow = Flow::with_harness(small_mempool().await, None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, 10_000).await;
    let commit = flow.transaction(&sent.commit_txid).await;

    if mined {
        flow.mine_only(&[&sent.commit_txid]).await;
    }

    flow.expire_mempool().await;
    fill_mempool(&flow.harness);
    // The test server leaves out transactions already in the mempool when it starts.
    let (electrum, broadcasts) =
        asm_admin::electrum::start(flow.harness.client.clone(), flow.harness.genesis_height).await;
    flow.config.write().unwrap().custom_electrum_url = Some(electrum);
    flow.broadcasts = broadcasts;

    if !mined {
        flow.resubmit(&commit).await;
    }

    let restarted = flow.restart(&id).await;

    (flow, restarted, id, sent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind 30.2"]
async fn restarted_app_raises_through_a_full_mempool_without_the_old_child() {
    for mined in [false, true] {
        let (mut flow, restarted, id, sent) = restart_with_a_full_mempool(mined).await;
        let found = restarted.recover(&id).await;
        let alone = flow.broadcasts.try_recv().unwrap();
        assert_eq!(alone.txid, sent.reveal_txid);
        assert!(alone.error.unwrap().contains("fee"));
        assert!(flow.broadcasts.is_empty());
        assert!(
            matches!(&found.reveal, Delivery::Refused { reason } if reason.contains("fee")),
            "{found:?}"
        );
        assert!(found.child_txid.is_none());
        assert!(!flow.pool().contains(&sent.reveal_txid));
        let raised = flow.raise(&restarted, &id, &found, 20_000, mined, 2).await;
        // The package went to the node, not through Electrum.
        assert!(flow.broadcasts.is_empty());
        flow.mine_send(&raised).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind 30.2"]
async fn refused_package_without_an_old_child_allows_send_and_raise() {
    let (flow, restarted, id, sent) = restart_with_a_full_mempool(false).await;
    let found = restarted.recover(&id).await;
    let state = &restarted.state;
    let preview = state
        .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, 1_000)
        .await
        .unwrap();
    let refused = state.raise_fee(ROLE, preview).await.unwrap();
    assert!(json!(refused)["failure"]["message"]
        .as_str()
        .unwrap()
        .contains("fee"));
    assert!(!flow.pool().contains(&sent.reveal_txid));
    let view = restarted.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(held.own_sends[0].can_raise);
    assert!(held.can_send);
    // The refusal survives the next check.
    restarted.state.rebroadcast().await;
    let view = restarted.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(held.can_send);
    assert!(held.own_sends[0].can_raise);
    // A higher rate still finishes the send.
    let raised = flow.raise(&restarted, &id, &found, 20_000, false, 2).await;
    flow.mine_send(&raised).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn restarted_app_offers_send_when_the_commit_is_gone() {
    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let lost = flow.proposer.send(&id, RATE).await;
    flow.expire_mempool().await;
    let restarted = flow.restart(&id).await;
    flow.take_broadcasts();
    restarted.assert_no_send(&id, &lost.reveal_txid).await;
    assert!(flow.take_broadcasts().is_empty());
    let sent = restarted.send(&id, RATE).await;
    let file = restarted.state.export_bundle(ROLE, &id).await.unwrap();
    assert_eq!(BundleFile::from_json(&file).unwrap().sent_reveals.len(), 2);
    let child = sent.child_txid.as_ref().unwrap();
    flow.assert_pool(&[&sent.commit_txid, &sent.reveal_txid, child]);
    assert_eq!(restarted.recover(&id).await.reveal_txid, sent.reveal_txid);
    flow.mine_send(&sent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn raise_finishes_a_send_that_stopped_after_the_commit() {
    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let server = Coordinator::start(&flow.config, "").await;
    let preview = flow
        .proposer
        .state
        .prepare_send(ROLE, &id, RATE)
        .await
        .unwrap();

    // Stop the send as soon as the node has the commit, before the app reads the reply.
    let commit = {
        let _session = SESSION.lock().await;
        flow.proposer.sign_in(&server.url).await;
        let state = &flow.proposer.state;

        tokio::select! {
            biased;
            commit = flow.broadcasts.recv() => commit.unwrap(),
            sent = state.send_with_coordinator(ROLE, preview, Some(&server.url)) => {
                panic!("the send finished: {sent:?}")
            }
        }
    };
    assert!(commit.error.is_none());
    flow.assert_pool(&[&commit.txid]);
    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    restarted.refresh(Some(&server)).await;
    let found = restarted.recover(&id).await;
    assert_eq!(found.commit_txid, commit.txid);
    assert!(found.child_txid.is_none());
    assert_eq!(flow.take_broadcasts(), [found.reveal_txid.as_str()]);
    flow.assert_pool(&[&commit.txid, &found.reveal_txid]);
    let raised = flow.raise(&restarted, &id, &found, 5_000, false, 2).await;
    flow.mine_send(&raised).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn restarted_app_finds_no_send_without_the_bundle_saved_after_it() {
    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let before_send = flow.proposer.state.export_bundle(ROLE, &id).await.unwrap();
    let sent = flow.proposer.send(&id, RATE).await;
    flow.take_broadcasts();
    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    restarted.state.rebroadcast().await;
    assert!(restarted.refresh(None).await.bundles.is_empty());
    restarted.assert_no_raise(&id, &sent.reveal_txid).await;
    restarted
        .state
        .import_bundle(ROLE, &before_send)
        .await
        .unwrap();
    restarted.assert_no_send(&id, &sent.reveal_txid).await;
    assert!(flow.take_broadcasts().is_empty());
    flow.proposer.exchange(&restarted, &id).await;
    let found = restarted.recover(&id).await;
    assert_eq!(found.child_txid, sent.child_txid);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn raise_keeps_a_payment_made_before_the_bundle_was_loaded() {
    let flow = Flow::start(None).await;
    flow.deposit(&flow.proposer, 50_000).await;
    flow.harness.mine_block(None).await.unwrap();
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, RATE).await;
    let old = sent.child_txid.as_ref().unwrap();
    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    restarted.wallet.current().unwrap().sync().await.unwrap();
    // Without the bundle, nothing locks the child's output. It is unconfirmed, so no payment
    // may spend it.
    assert!(matches!(
        flow.pay(&restarted, 60_000).await,
        Err(SendError::FundsUnconfirmed)
    ));
    let paid = flow.pay(&restarted, 10_000).await.unwrap();
    let waiting = [&sent.commit_txid, &sent.reveal_txid, old, &paid];
    flow.assert_pool(&waiting.map(String::as_str));
    flow.proposer.exchange(&restarted, &id).await;
    let found = restarted.recover(&id).await;
    let raised = flow.raise(&restarted, &id, &found, 20_000, false, 2).await;
    let child = raised.child_txid.as_ref().unwrap();
    flow.assert_pool(&[&sent.commit_txid, &sent.reveal_txid, child, &paid]);
    flow.mine_send(&raised).await;
    restarted.state.rebroadcast().await;
    assert!(flow.pay(&restarted, 60_000).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn commit_accepted_without_an_answer_keeps_its_coins_and_finishes() {
    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let working = flow.config.read().unwrap().clone();
    let electrum = working.custom_electrum_url.clone().unwrap();
    let node = Router::new().route(
        "/",
        post(|| async {
            Json(json!({"result":null, "error":{"code":-26, "message":"min relay fee not met"}}))
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, node).await.unwrap() });
    let proxy = asm_admin::electrum::without_broadcast_answers(electrum).await;

    {
        let mut config = flow.config.write().unwrap();
        config.custom_electrum_url = Some(proxy);
        config.custom_btc_rpc_url = Some(format!("http://{address}"));
    }

    let sent = flow.proposer.send(&id, RATE).await;
    assert!(matches!(sent.commit, Delivery::Refused { .. }), "{sent:?}");
    flow.assert_pool(&[&sent.commit_txid]);
    assert!(bundle(&flow.proposer.refresh(None).await, &id, Approved).can_send);
    *flow.config.write().unwrap() = working;
    flow.take_broadcasts();
    assert!(flow.pay(&flow.proposer, 10_000).await.is_err());
    assert!(flow.take_broadcasts().is_empty());

    let found = flow.proposer.recover(&id).await;
    assert_eq!(found.commit_txid, sent.commit_txid);
    assert_eq!(found.child, Delivery::Mempool);
    flow.mine_send(&sent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn refused_child_with_an_added_coin_never_cancels_a_payment() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, 10_000).await;
    let deposit = flow.deposit(&flow.proposer, 100_000).await;
    flow.mine_only(&[&sent.commit_txid, &deposit]).await;
    let raised = flow
        .raise(&flow.proposer, &id, &sent, 300_000, true, 3)
        .await;
    let child = raised.child_txid.as_ref().unwrap();
    let prioritise = |delta_sats: i64| {
        flow.harness
            .bitcoind
            .client
            .call::<Value>(
                "prioritisetransaction",
                &[json!(child), json!(0), json!(delta_sats)],
            )
            .unwrap();
    };
    let state = &flow.proposer.state;
    flow.expire_mempool().await;
    prioritise(-1_000_000);
    state.rebroadcast().await;
    flow.assert_pool(&[&sent.reveal_txid]);
    assert_eq!(flow.proposer.balance().await, 0);

    // The check that frees the coin also ends the retries of the child.
    state.rebroadcast().await;
    assert_eq!(flow.proposer.balance().await, 100_000);
    let paid = flow.pay(&flow.proposer, 10_000).await.unwrap();
    prioritise(1_000_000);
    state.rebroadcast().await;
    flow.assert_pool(&[&sent.reveal_txid, &paid]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn refused_commit_never_cancels_a_payment_after_a_signer_change() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, RATE).await;
    let prioritise = |delta_sats: i64| {
        flow.harness
            .bitcoind
            .client
            .call::<Value>(
                "prioritisetransaction",
                &[json!(sent.commit_txid), json!(0), json!(delta_sats)],
            )
            .unwrap();
    };
    let state = &flow.proposer.state;
    flow.expire_mempool().await;
    prioritise(-1_000_000);

    // The first check retries the commit. The second one frees its coin.
    for balance in [0, 100_000] {
        state.rebroadcast().await;
        flow.assert_pool(&[]);
        assert_eq!(flow.proposer.balance().await, balance);
    }

    let paid = flow.pay(&flow.proposer, 10_000).await.unwrap();
    // The commit now outbids the payment.
    prioritise(2_000_000);

    for mnemonic in [DEMO_COSIGN_MNEMONIC, FAST_ENACTMENT.mnemonic] {
        let keys = signing::list_mnemonic_addresses(mnemonic, "", 1).unwrap();
        state.select_signer(&keys[0].public_key_hex).await.unwrap();
    }

    state.rebroadcast().await;
    flow.assert_pool(&[&paid]);
    let view = flow.proposer.refresh(None).await;
    assert!(bundle(&view, &id, Approved).can_send);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn refused_raise_locks_its_added_coin_until_the_next_check() {
    let flow = Flow::start(None).await;
    let id = flow.approved().await;
    let sent = flow.proposer.send(&id, 10_000).await;
    let old = sent.child_txid.as_ref().unwrap();
    let deposit = flow.deposit(&flow.proposer, 100_000).await;
    flow.mine_only(&[&sent.commit_txid, &deposit]).await;
    flow.proposer.state.rebroadcast().await;
    assert_eq!(flow.proposer.balance().await, 100_000);
    flow.harness
        .bitcoind
        .client
        .call::<Value>(
            "prioritisetransaction",
            &[json!(old), json!(0), json!(1_000_000)],
        )
        .unwrap();
    let state = &flow.proposer.state;
    let preview = state
        .prepare_raise_fee(ROLE, &id, &sent.reveal_txid, 300_000)
        .await
        .unwrap();
    assert_eq!(preview.input_count, 3);
    let refused = state.raise_fee(ROLE, preview).await.unwrap();
    assert!(json!(refused)["failure"]["message"].is_string());
    assert_eq!(refused.child_txid.as_ref(), Some(old));
    assert_eq!(flow.proposer.balance().await, 0);
    state.rebroadcast().await;
    assert_eq!(flow.proposer.balance().await, 100_000);
    assert!(flow.pool().contains(old));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn another_admin_sees_no_send_and_a_second_send_acts_once() {
    let mut flow = Flow::start(None).await;
    flow.deposit(&flow.cosigner, 100_000).await;
    flow.harness.mine_block(None).await.unwrap();
    let id = flow.approved().await;
    let first = flow.proposer.send(&id, RATE).await;
    flow.proposer.exchange(&flow.cosigner, &id).await;
    flow.take_broadcasts();
    flow.cosigner.assert_no_send(&id, &first.reveal_txid).await;
    assert!(flow.take_broadcasts().is_empty());
    let second = flow.cosigner.send(&id, RATE).await;
    let pool = flow.pool();
    assert_eq!(pool.len(), 6);
    assert!(pool.contains(&first.reveal_txid));
    flow.mine_send(&second).await;
    assert!(flow.pool().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind 30.2"]
async fn dropped_commit_needs_a_new_send_and_a_late_one_acts_once() {
    let mut flow = Flow::with_harness(small_mempool().await, None).await;
    let id = flow.approved().await;
    let dropped = flow.proposer.send(&id, RATE).await;
    let mut package = Vec::new();

    for transaction in [
        &dropped.commit_txid,
        &dropped.reveal_txid,
        dropped.child_txid.as_ref().unwrap(),
    ] {
        package.push(serialize_hex(&flow.transaction(transaction).await));
    }

    // The new send takes the larger coin. The dropped commit stays valid.
    let deposit = flow.deposit(&flow.proposer, 200_000).await;
    flow.mine_only(&[&deposit]).await;
    fill_mempool(&flow.harness);
    let full = flow.pool();
    assert!(!full.contains(&dropped.commit_txid));
    let result: Value = flow
        .harness
        .bitcoind
        .client
        .call("submitpackage", &[json!(package)])
        .unwrap_or_else(|error| json!({"package_msg":error.to_string()}));
    assert_ne!(result["package_msg"], "success");
    assert_eq!(flow.pool().len(), full.len());

    let (electrum, broadcasts) =
        asm_admin::electrum::start(flow.harness.client.clone(), flow.harness.genesis_height).await;
    flow.config.write().unwrap().custom_electrum_url = Some(electrum);
    flow.broadcasts = broadcasts;
    flow.proposer.state.rebroadcast().await;
    assert_eq!(flow.take_broadcasts(), [dropped.commit_txid.as_str()]);
    let view = flow.proposer.refresh(None).await;
    let held = bundle(&view, &id, Approved);
    assert!(held.can_send);
    assert!(held.own_sends[0].commit != Delivery::Missing);
    assert!(!held.own_sends[0].can_raise);
    flow.proposer
        .assert_no_raise(&id, &dropped.reveal_txid)
        .await;
    let sent = flow.proposer.send(&id, 10_000).await;
    assert_eq!(sent.child, Delivery::Mempool, "{sent:?}");

    // A miner includes the dropped transactions after all, before the new send.
    let late: Vec<_> = package.iter().map(String::as_str).collect();
    flow.mine_only(&late).await;
    flow.assert_one_action();
    flow.mine_send(&sent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn send_that_expires_while_waiting_is_left_alone_but_still_acts() {
    const REMAINING: u64 = 8;

    let mut flow = Flow::start(None).await;
    let id = flow.approved().await;
    let text = flow.proposer.state.export_bundle(ROLE, &id).await.unwrap();
    let mut file = BundleFile::from_json(&text).unwrap();
    file.created_at_unix_seconds =
        unix_seconds() + REMAINING - asm_admin_core::bundle::LIFETIME_SECONDS;
    let app = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    app.state
        .import_bundle(ROLE, &file.to_json())
        .await
        .unwrap();
    let sent = app.send(&id, RATE).await;
    let waiting = [
        sent.commit_txid.as_str(),
        &sent.reveal_txid,
        sent.child_txid.as_ref().unwrap(),
    ];
    flow.assert_pool(&waiting);
    flow.take_broadcasts();

    tokio::time::timeout(Duration::from_secs(2 * REMAINING), async {
        while app.refresh(None).await.bundles[0].status != Expired {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    app.state.rebroadcast().await;
    let view = app.refresh(None).await;
    let held = bundle(&view, &id, Expired);
    assert!(!held.can_send);
    assert!(!held.own_sends[0].can_raise);
    app.assert_no_raise(&id, &sent.reveal_txid).await;
    assert!(app.state.prepare_send(ROLE, &id, RATE).await.is_err());
    // The waiting child ties up the commit's change.
    assert_eq!(app.balance().await, 0);
    assert!(matches!(
        flow.pay(&app, 10_000).await,
        Err(SendError::FundsUnconfirmed)
    ));
    assert!(flow.take_broadcasts().is_empty());
    flow.assert_pool(&waiting);
    let reveal = flow.transaction(&sent.reveal_txid).await;
    let child = flow.transaction(waiting[2]).await;
    let change = flow.transaction(&sent.commit_txid).await.output[1].value;

    // The app still knows both transactions but does not send them again.
    flow.mine_only(&[&sent.commit_txid]).await;
    flow.expire_mempool().await;
    app.state.rebroadcast().await;
    let view = app.refresh(None).await;
    assert!(!bundle(&view, &id, Expired).own_sends[0].can_raise);
    assert!(flow.take_broadcasts().is_empty());
    flow.assert_pool(&[]);
    assert_eq!(app.balance().await, change.to_sat());

    // Another node still had them.
    flow.resubmit(&reveal).await;
    flow.resubmit(&child).await;
    flow.mine_send(&sent).await;
    app.state.rebroadcast().await;
    bundle(&app.refresh(None).await, &id, AwaitingEnactment);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind"]
async fn signer_change_leaves_a_send_alone_and_frees_its_change_with_the_child() {
    let (mut flow, _) = three_signers().await;
    let keys = signing::list_mnemonic_addresses(DEMO_COSIGN_MNEMONIC, "", 1).unwrap();
    let cosigner = SignerId::from_pubkey_hex(&keys[0].public_key_hex).unwrap();
    let rotation = flow.update(1, vec![], vec![cosigner]).await;
    flow.approve(&rotation).await;
    flow.send_and_mine(&rotation).await;
    flow.proposer.state.rebroadcast().await;
    let id = flow.update(2, vec![flow.added], vec![]).await;
    flow.approve(&id).await;
    let sent = flow.proposer.send(&id, RATE).await;
    let child = sent.child_txid.as_deref().unwrap();
    let reveal = flow.transaction(&sent.reveal_txid).await;
    let change = flow.transaction(&sent.commit_txid).await.output[1].value;
    flow.mine_only(&[&sent.commit_txid]).await;

    while flow.queued() != 0 {
        flow.mine_only(&[]).await;
    }

    flow.take_broadcasts();

    let both = [sent.reveal_txid.as_str(), child];

    for (waiting, balance) in [
        (&both[..], 0),
        (&[], change.to_sat()),
        (&both[..1], change.to_sat()),
    ] {
        if waiting.is_empty() {
            flow.expire_mempool().await;
        } else if waiting.len() == 1 {
            // The wallet ignores a transaction seen again in the second in which it was dropped.
            let dropped = unix_seconds();

            while unix_seconds() == dropped {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            flow.resubmit(&reveal).await;
        }

        flow.proposer.state.rebroadcast().await;
        let view = flow.proposer.refresh(None).await;
        let held = bundle(&view, &id, Pending);
        assert_eq!(held.signed_by.len(), 1);
        assert!(!held.can_send);
        assert!(!held.own_sends[0].can_raise);
        flow.proposer.assert_no_raise(&id, &sent.reveal_txid).await;
        assert!(flow.take_broadcasts().is_empty());
        flow.assert_pool(waiting);
        assert_eq!(flow.proposer.balance().await, balance);

        if balance == 0 {
            assert!(flow.pay(&flow.proposer, 10_000).await.is_err());
        }
    }

    // The change is free although the reveal still waits.
    assert!(flow.pay(&flow.proposer, 10_000).await.is_ok());
}
