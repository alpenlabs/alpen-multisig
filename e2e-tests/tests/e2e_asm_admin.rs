//! Two independent app databases and wallets, one regtest node and ASM worker per flow.
mod asm_admin;
#[path = "asm_admin/fee_raise.rs"]
mod fee_raise;

use std::{
    num::NonZeroU8,
    sync::{Arc, RwLock},
    time::Duration,
};

use alpen_multisig_e2e_tests::{
    fixtures::{
        administration_init_config, decode_administration_subproto, parse_admin_section,
        strata_admin_admin_ids, strata_admin_confirmation_depth, DEMO_COSIGN_MNEMONIC,
        FAST_ENACTMENT,
    },
    test_harness::{AsmTestHarness, AsmTestHarnessBuilder},
};
use asm_admin::Coordinator;
use asm_admin_core::{
    bundle::BundleFile,
    status::Status::{self, *},
};
use bitcoin::{Address, Amount, Network, Transaction};
use bitcoind_async_client::traits::Reader;
use desktop_app::{
    application::{
        asm_admin::{AsmAdminState, BundleView, Overview, SignatureFile},
        orchestrator_auth,
        orchestrator_client::{CompleteOrchestratorAuthRequest, OrchestratorClient},
        wallet_session::WalletSession,
    },
    domain::{
        action::{Action, MultisigUpdate},
        authority::Authority,
        signer_id::SignerId,
    },
    infrastructure::{action_codec, node_config_store::NodeConfig, signing},
};
use strata_asm_admin_types::Role;

const ROLE: Authority = Authority::StrataAdmin;
const NETWORK: Network = Network::Regtest;
const RATE: u64 = 2_000;

struct App {
    state: AsmAdminState,
    mnemonic: &'static str,
    wallet: WalletSession,
}

impl App {
    async fn open(config: Arc<RwLock<NodeConfig>>, mnemonic: &'static str) -> Self {
        let wallet = WalletSession::with_node_config(config.clone());
        wallet
            .init_from_mnemonic(mnemonic, None, NETWORK)
            .await
            .unwrap();
        let state = AsmAdminState::new(NETWORK, config, wallet.clone());
        let keys = signing::list_mnemonic_addresses(mnemonic, "", 1).unwrap();
        state.select_signer(&keys[0].public_key_hex).await.unwrap();

        Self {
            state,
            mnemonic,
            wallet,
        }
    }

    fn signature(&self, number: u64, action: &str) -> SignatureFile {
        self.signature_at(number, action, 0)
    }

    fn signature_at(&self, number: u64, action: &str, index: u32) -> SignatureFile {
        let digest = signing::compute_sighash(number, action, NETWORK).unwrap();
        let signature = signing::sign_with_mnemonic_path(
            self.mnemonic,
            "",
            &format!("{}/{index}", FAST_ENACTMENT.derivation_path_prefix),
            &digest.sighash_hex,
        )
        .unwrap();

        SignatureFile {
            signer_pubkey: signature.public_key_hex,
            signature_hex: signature.signature_hex,
        }
    }

    async fn sign_in(&self, url: &str) {
        let challenge = orchestrator_auth::start_challenge(url, ROLE.as_str())
            .await
            .unwrap();
        let signature = signing::sign_message_with_mnemonic_path(
            self.mnemonic,
            "",
            &format!("{}/0", FAST_ENACTMENT.derivation_path_prefix),
            &challenge.challenge_message,
        )
        .unwrap();
        let request = CompleteOrchestratorAuthRequest {
            challenge_id: challenge.challenge_id,
            signer_pubkey: signature.public_key_hex,
            signature_hex: signature.signature_hex,
            signature_format: "bitcoin-message".into(),
        };
        orchestrator_auth::complete_auth(url, request)
            .await
            .unwrap();
        self.state.signed_in(ROLE).await;
    }

    async fn refresh(&self, coordinator: Option<&Coordinator>) -> Overview {
        // Native credentials are process-wide. Switch sessions only while syncing,
        // keeping each app's database and wallet open across all the blocks.
        if let Some(server) = coordinator {
            let _session = SESSION.lock().await;
            self.sign_in(&server.url).await;
            let sync = self.state.synchronize(ROLE, &server.url).await;
            assert!(
                sync.sync_error.is_none() && sync.refused.is_empty(),
                "{sync:?}"
            );
        }

        self.state.overview(ROLE).await.unwrap()
    }

    async fn exchange(&self, recipient: &App, id: &str) {
        let text = self.state.export_bundle(ROLE, id).await.unwrap();
        let imported = recipient.state.import_bundle(ROLE, &text).await.unwrap();
        assert_eq!(imported.bundle_id, id);
        assert!(imported.left_out.is_empty());
    }
}

static SESSION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Flow {
    harness: AsmTestHarness,
    broadcasts: tokio::sync::mpsc::UnboundedReceiver<asm_admin::Broadcast>,
    config: Arc<RwLock<NodeConfig>>,
    proposer: App,
    cosigner: App,
    coordinator: Option<Coordinator>,
    added: SignerId,
    depth: u32,
}

impl Flow {
    async fn start(database: Option<&str>) -> Self {
        let section = parse_admin_section(FAST_ENACTMENT.admin_section_json);
        let harness = AsmTestHarnessBuilder::default()
            .with_admin_config(administration_init_config(&section))
            .with_txindex()
            .build()
            .await
            .unwrap();

        Self::with_harness(harness, database).await
    }

    async fn with_harness(harness: AsmTestHarness, database: Option<&str>) -> Self {
        let section = parse_admin_section(FAST_ENACTMENT.admin_section_json);
        let (config, broadcasts) = asm_admin::nodes(&harness).await;
        let proposer = App::open(config.clone(), FAST_ENACTMENT.mnemonic).await;
        let cosigner = App::open(config.clone(), DEMO_COSIGN_MNEMONIC).await;
        let keys = signing::list_mnemonic_addresses(FAST_ENACTMENT.mnemonic, "", 3).unwrap();
        let added = SignerId::from_pubkey_hex(&keys[2].public_key_hex).unwrap();
        let coordinator = match database {
            Some(url) => Some(Coordinator::start(&config, url).await),
            None => None,
        };

        let flow = Self {
            harness,
            broadcasts,
            config,
            proposer,
            cosigner,
            coordinator,
            added,
            depth: strata_admin_confirmation_depth(&section).into(),
        };
        let deposit = flow.deposit(&flow.proposer, 100_000).await;
        flow.mine_only(&[&deposit]).await;

        flow
    }

    async fn deposit(&self, recipient: &App, sats: u64) -> String {
        let wallet = recipient.wallet.current().unwrap();
        let address = wallet.next_receive_address().await.unwrap().address;
        let destination = address
            .parse::<Address<_>>()
            .unwrap()
            .require_network(NETWORK)
            .unwrap();

        self.harness
            .bitcoind
            .client
            .send_to_address(&destination, Amount::from_sat(sats))
            .unwrap()
            .0
    }

    async fn mine_only(&self, transactions: &[&str]) {
        use bitcoind_async_client::traits::Wallet;
        use serde_json::{json, Value};

        let address = self.harness.client.get_new_address().await.unwrap();
        let result: Value = self
            .harness
            .bitcoind
            .client
            .call("generateblock", &[json!(address), json!(transactions)])
            .unwrap();
        let hash = result["hash"].as_str().unwrap().parse().unwrap();
        tokio::task::block_in_place(|| self.harness.asm_handle.submit_block(hash)).unwrap();
    }

    async fn propose(&self) -> String {
        let number = self.proposer.state.next_seq_no(ROLE).await.unwrap();
        assert_eq!(number, 1);

        self.update(number, vec![self.added], vec![]).await
    }

    async fn update(
        &self,
        number: u64,
        add_signers: Vec<SignerId>,
        remove_signers: Vec<SignerId>,
    ) -> String {
        let action = action_codec::encode_hex(&Action::MultisigUpdate(MultisigUpdate {
            role: ROLE,
            add_signers,
            remove_signers,
            new_threshold: NonZeroU8::new(2).unwrap(),
        }))
        .unwrap();
        let signature = self.proposer.signature(number, &action);

        self.proposer
            .state
            .create(ROLE, number, action, signature)
            .await
            .unwrap()
    }

    async fn approve(&self, id: &str) {
        let server = self.coordinator.as_ref();
        let first = self.proposer.refresh(server).await;
        assert_eq!(bundle(&first, id, Pending).signed_by.len(), 1);

        if server.is_none() {
            assert!(self
                .cosigner
                .refresh(None)
                .await
                .bundles
                .iter()
                .all(|held| held.bundle_id != id));
            self.proposer.exchange(&self.cosigner, id).await;
        }

        let second = self.cosigner.refresh(server).await;
        let pending = bundle(&second, id, Pending);
        assert_eq!(pending.signed_by, bundle(&first, id, Pending).signed_by);
        let signature = self
            .cosigner
            .signature(pending.seq_no.parse().unwrap(), &pending.action_hex);
        assert_eq!(
            self.cosigner.state.sign(ROLE, id, signature).await.unwrap(),
            id
        );
        let signed = self.cosigner.refresh(server).await;
        let approved = bundle(&signed, id, Approved);
        assert_eq!(approved.signed_by.len(), 2);

        if server.is_none() {
            self.cosigner.exchange(&self.proposer, id).await;
        }

        let merged = self.proposer.refresh(server).await;
        assert_eq!(bundle(&merged, id, Approved).signed_by, approved.signed_by);
    }

    async fn both(&self) -> [Overview; 2] {
        let server = self.coordinator.as_ref();
        let views = [
            self.proposer.refresh(server).await,
            self.cosigner.refresh(server).await,
        ];

        for view in &views {
            assert_eq!(
                u64::from(view.asm_height),
                self.harness.get_processed_height().unwrap()
            );
        }

        views
    }

    async fn send_and_mine(&self, id: &str) {
        let preview = self
            .proposer
            .state
            .prepare_send(ROLE, id, RATE)
            .await
            .unwrap();
        let sent = self
            .proposer
            .state
            .send_with_coordinator(ROLE, preview.clone(), None)
            .await
            .unwrap();
        let [sender, other] = self.both().await;
        let own = &bundle(&sender, id, Approved).own_sends;
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].commit_txid, sent.commit_txid);
        assert_eq!(own[0].reveal_txid, sent.reveal_txid);
        assert!(bundle(&other, id, Approved).own_sends.is_empty());

        let hash = self.harness.mine_block(None).await.unwrap();
        let block = self.harness.get_block(hash).await.unwrap();
        let mined = |id: &str| {
            block
                .txdata
                .iter()
                .find(|transaction| transaction.compute_txid().to_string() == id)
                .expect("sent transaction in block")
        };
        let commit = mined(&sent.commit_txid);
        let reveal = mined(&sent.reveal_txid);
        let child = mined(sent.child_txid.as_ref().unwrap());
        assert_eq!(child.vsize() as u64, preview.child_vbytes);
        assert_eq!(self.mined_fee(child).await, preview.child_fee_sats);
        let size = (commit.vsize() + reveal.vsize() + child.vsize()) as u64;
        assert_eq!(preview.total_fee_sats, size * RATE / 1_000);
        assert_eq!(
            preview.total_fee_sats,
            preview.pair.commit_fee_sats + preview.pair.reveal_fee_sats + preview.child_fee_sats
        );
        assert!(!commit.is_explicitly_rbf());
        assert_eq!(reveal.input.len(), 1);
        let previous = reveal.input[0].previous_output;
        assert_eq!(previous.txid, commit.compute_txid());
        let funded = &commit.output[previous.vout as usize];
        let pair = preview.pair;
        assert_eq!(pair.fee_rate_sat_per_kvb, RATE);
        // The mnemonic preview renders regtest outputs with the testnet prefix.
        assert_eq!(
            Address::from_script(&funded.script_pubkey, Network::Testnet)
                .unwrap()
                .to_string(),
            pair.commit_address
        );
        assert_eq!(funded.value.to_sat(), pair.commit_amount_sats);
        assert_eq!(pair.commit_amount_sats, 330 + pair.reveal_fee_sats);

        for (transaction, size, fee) in [
            (commit, preview.commit_vbytes, pair.commit_fee_sats),
            (reveal, preview.reveal_vbytes, pair.reveal_fee_sats),
        ] {
            assert_eq!(size, transaction.vsize() as u64);
            assert_eq!(
                fee,
                if transaction == commit {
                    size * RATE / 1_000
                } else {
                    size
                }
            );
            assert_eq!(fee, self.mined_fee(transaction).await);
        }
    }

    async fn mined_fee(&self, transaction: &Transaction) -> u64 {
        let mut inputs = Amount::ZERO;

        for input in &transaction.input {
            let previous = input.previous_output;
            let source = self
                .harness
                .client
                .get_raw_transaction_verbosity_zero(&previous.txid)
                .await
                .unwrap()
                .0;
            inputs += source.output[previous.vout as usize].value;
        }

        (inputs
            - transaction
                .output
                .iter()
                .map(|output| output.value)
                .sum::<Amount>())
        .to_sat()
    }

    async fn queue_update(&self) -> (String, u32) {
        for view in self.both().await {
            assert!(view.bundles.is_empty());
        }

        let id = self.propose().await;
        self.approve(&id).await;
        self.send_and_mine(&id).await;
        let views = self.both().await;
        let activation = views[0].asm_height + self.depth;

        for view in &views {
            let queued = bundle(view, &id, AwaitingEnactment);
            assert!(queued.is_cancelable);
            assert_eq!(queued.activation_height, Some(activation));
            assert_eq!(queued.update_id_in_queue, Some(0));
        }

        self.check_signers(1, false);

        (id, activation)
    }

    async fn cancel_update(&self, update: &str) -> String {
        let proposer = &self.proposer;
        let prepared = proposer.state.prepare_cancel(ROLE, update).await.unwrap();
        let number = prepared.seq_no.parse().unwrap();
        let signature = proposer.signature(number, &prepared.action_hex);
        let cancel = proposer
            .state
            .cancel(ROLE, update, number, prepared.action_hex, signature)
            .await
            .unwrap();
        self.approve(&cancel).await;
        self.send_and_mine(&cancel).await;

        cancel
    }

    fn check_signers(&self, sequence: u64, enacted: bool) {
        let (_, anchor) = self.harness.get_latest_asm_state().unwrap().unwrap();
        let admin = decode_administration_subproto(&anchor).unwrap();
        let authority = admin.authority(Role::StrataAdministrator).unwrap();
        assert_eq!(authority.last_seqno(), sequence);
        assert_eq!(authority.config().threshold(), 2);
        let section = parse_admin_section(FAST_ENACTMENT.admin_section_json);
        let mut expected = strata_admin_admin_ids(&section);

        if enacted {
            expected.push(self.added.admin_id(NETWORK));
        }

        let actual: Vec<_> = authority
            .config()
            .signers()
            .iter()
            .map(|key| SignerId::from_program(key.to_byte_array()).admin_id(NETWORK))
            .collect();
        assert_eq!(actual, expected);
    }

    async fn enact(&self) -> String {
        let (id, activation) = self.queue_update().await;
        // A third observer misses exactly one refresh across activation.
        let observer = App::open(self.config.clone(), DEMO_COSIGN_MNEMONIC).await;

        for remaining in (0..self.depth).rev() {
            self.harness.mine_block(None).await.unwrap();
            let status = if remaining == 0 {
                Enacted
            } else {
                AwaitingEnactment
            };

            for view in self.both().await {
                assert_eq!(view.asm_height, activation - remaining);
                bundle(&view, &id, status);
            }

            if remaining == 2 {
                self.proposer.exchange(&observer, &id).await;
                let view = observer.refresh(None).await;
                assert_eq!(view.asm_height, activation - 2);
                bundle(&view, &id, AwaitingEnactment);
            }
        }

        let missed = observer.refresh(None).await;
        assert_eq!(missed.asm_height, activation);
        bundle(&missed, &id, OutcomeUnknown);
        assert!(observer.state.look_up_outcomes(ROLE).await.unwrap());
        bundle(&observer.refresh(None).await, &id, Enacted);
        self.check_signers(1, true);

        id
    }
}

fn bundle<'a>(view: &'a Overview, id: &str, status: Status) -> &'a BundleView {
    let found = view
        .bundles
        .iter()
        .find(|bundle| bundle.bundle_id == id)
        .unwrap_or_else(|| panic!("missing {id} in {view:?}"));
    assert_eq!(found.status, status, "{view:?}");

    found
}

/// The coordinator can be faster than the app's first lookup.
fn check_no_own_outcome(view: &Overview, id: &str) {
    let found = view.bundles.iter().find(|bundle| bundle.bundle_id == id);
    let found = found.unwrap_or_else(|| panic!("missing {id} in {view:?}"));
    assert!(
        found.unverified || found.status == OutcomeUnknown,
        "{view:?}"
    );
}

async fn propose_to_enacted(database: &str) {
    let flow = Flow::start(Some(database)).await;
    let id = flow.enact().await;
    let complete_node = flow.config.read().unwrap().custom_strata_rpc_url.clone();
    let node_without_old_states = asm_admin::asm_node(&flow.harness, false).await;
    flow.config.write().unwrap().custom_strata_rpc_url = Some(node_without_old_states);
    drop(flow.proposer);
    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    assert!(restarted.refresh(None).await.bundles.is_empty());
    restarted.refresh(flow.coordinator.as_ref()).await;
    restarted.state.rebroadcast().await;
    assert!(!restarted.state.look_up_outcomes(ROLE).await.unwrap());
    check_no_own_outcome(&restarted.refresh(None).await, &id);

    flow.config.write().unwrap().custom_strata_rpc_url = complete_node;
    assert!(restarted.state.look_up_outcomes(ROLE).await.unwrap());
    let recovered = restarted.refresh(None).await;
    let finished = bundle(&recovered, &id, Enacted);
    assert!(!finished.unverified);
    assert_eq!(finished.own_sends.len(), 1);
    assert!(matches!(
        finished.own_sends[0].reveal,
        desktop_app::application::asm_admin::Delivery::Mined { .. }
    ));
    assert!(!finished.own_sends[0].can_raise);
    assert_eq!(finished.signed_by.len(), 2);
}

async fn cancel(database: &str) {
    let flow = Flow::start(Some(database)).await;
    let (update, activation) = flow.queue_update().await;
    let cancel = flow.cancel_update(&update).await;
    assert!(flow.harness.get_processed_height().unwrap() < u64::from(activation));

    loop {
        let views = flow.both().await;

        for view in &views {
            let original = bundle(view, &update, Canceled);
            assert_eq!(original.cancel_bundle_id.as_ref(), Some(&cancel));
            let target = bundle(view, &cancel, Enacted).target.as_ref().unwrap();
            assert!(!target.queued);
            assert_eq!(target.action_hex, original.action_hex);
            assert_eq!(Some(target.update_id), original.update_id_in_queue);
        }

        if activation < views[0].asm_height {
            break;
        }

        flow.harness.mine_block(None).await.unwrap();
    }

    flow.check_signers(2, false);

    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    let view = restarted.refresh(flow.coordinator.as_ref()).await;

    for id in [&update, &cancel] {
        check_no_own_outcome(&view, id);
    }

    assert!(restarted.state.look_up_outcomes(ROLE).await.unwrap());
    let view = restarted.refresh(None).await;
    let original = bundle(&view, &update, Canceled);
    assert_eq!(original.cancel_bundle_id.as_ref(), Some(&cancel));
    assert!(!original.unverified && !bundle(&view, &cancel, Enacted).unverified);
}

/// The app saw nothing and its own ASM node has no old states.
async fn outcomes_from_the_coordinator(database: &str) {
    let flow = Flow::start(Some(database)).await;
    let enacted = flow.enact().await;
    let canceled = flow.update(2, vec![], vec![flow.added]).await;
    flow.approve(&canceled).await;
    flow.send_and_mine(&canceled).await;
    let cancel = flow.cancel_update(&canceled).await;
    let coordinator = flow.coordinator.as_ref().unwrap();

    let complete_node = flow.config.read().unwrap().custom_strata_rpc_url.clone();
    let node_without_old_states = asm_admin::asm_node(&flow.harness, false).await;
    flow.config.write().unwrap().custom_strata_rpc_url = Some(node_without_old_states);
    let restarted = App::open(flow.config.clone(), FAST_ENACTMENT.mnemonic).await;
    let expected = [
        (&enacted, Enacted),
        (&canceled, Canceled),
        (&cancel, Enacted),
    ];

    // The coordinator pauses 30 seconds between two passes.
    let claimed = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let view = restarted.refresh(Some(coordinator)).await;
            assert!(!restarted.state.look_up_outcomes(ROLE).await.unwrap());

            // The two newer outcomes are from the newest block.
            if view.bundles.iter().filter(|shown| shown.unverified).count() == expected.len() {
                return view;
            }

            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the coordinator finds every outcome");

    for (id, status) in expected {
        let shown = bundle(&claimed, id, status);
        assert!(!shown.can_send && !shown.is_cancelable);
        assert_eq!(shown.final_in == Some(5), id != &enacted);
    }

    // The app's own ASM node has the old states after all.
    flow.config.write().unwrap().custom_strata_rpc_url = complete_node;
    assert!(restarted.state.look_up_outcomes(ROLE).await.unwrap());
    let checked = restarted.refresh(None).await;

    for (id, status) in expected {
        let shown = bundle(&checked, id, status);
        assert!(!shown.unverified);
        assert_eq!(shown.final_in, bundle(&claimed, id, status).final_in);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn memory_outcomes_from_the_coordinator() {
    outcomes_from_the_coordinator("").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn memory_propose_to_enacted() {
    propose_to_enacted("").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn memory_cancel() {
    cancel("").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires bitcoind and the coordinator binary"]
async fn memory_offline_then_sign_in() {
    offline_then_sign_in("").await;
}

async fn offline_then_sign_in(database: &str) {
    let flow = Flow::start(None).await;
    let id = flow.enact().await;
    let text = flow.proposer.state.export_bundle(ROLE, &id).await.unwrap();
    let expected = BundleFile::from_json(&text).unwrap();
    assert_eq!(expected.signatures.len(), 2);
    let coordinator = Coordinator::start(&flow.config, database).await;
    let _session = SESSION.lock().await;
    flow.proposer.sign_in(&coordinator.url).await;
    let client =
        orchestrator_auth::authenticated_client_for(&coordinator.url, ROLE.as_str()).unwrap();
    assert!(client.bundles().await.unwrap().is_empty());
    let sync = flow
        .proposer
        .state
        .synchronize(ROLE, &coordinator.url)
        .await;
    assert!(sync.sync_error.is_none() && sync.refused.is_empty());
    let synced = flow.proposer.state.overview(ROLE).await.unwrap();
    bundle(&synced, &id, Enacted);
    let stored = client.bundles().await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(BundleFile::from_json(stored[0].get()).unwrap(), expected);
}

// SQLx creates an isolated database per test. The ASM worker needs a multithreaded runtime.
async fn postgres(pool: sqlx::PgPool, flow: impl AsyncFn(&str) + Send + 'static) {
    use sqlx::ConnectOptions;
    let url = pool.connect_options().to_url_lossy();

    tokio::task::spawn_blocking(move || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(flow(url.as_str()))
    })
    .await
    .unwrap();
}

#[sqlx::test(migrations = false)]
#[ignore = "requires bitcoind, the coordinator binary and DATABASE_URL"]
async fn postgres_propose_to_enacted(pool: sqlx::PgPool) {
    postgres(pool, propose_to_enacted).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires bitcoind, the coordinator binary and DATABASE_URL"]
async fn postgres_cancel(pool: sqlx::PgPool) {
    postgres(pool, cancel).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires bitcoind, the coordinator binary and DATABASE_URL"]
async fn postgres_offline_then_sign_in(pool: sqlx::PgPool) {
    postgres(pool, offline_then_sign_in).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires bitcoind, the coordinator binary and DATABASE_URL"]
async fn postgres_outcomes_from_the_coordinator(pool: sqlx::PgPool) {
    postgres(pool, outcomes_from_the_coordinator).await;
}
