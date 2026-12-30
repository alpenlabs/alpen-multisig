//! The lookup of past outcomes against a small ASM node and Electrum server.
use std::{
    ops::Range,
    sync::{atomic::AtomicBool, Mutex as StdMutex},
};

use asm_admin_core::{status::Outcome, wire::OUTCOMES};
use bitcoin::{
    block::{Header, Version},
    consensus::encode::serialize_hex,
    hashes::Hash,
    BlockHash, CompactTarget, TxMerkleNode,
};
use ssz::{Decode, Encode};
use strata_asm_common::{SectionState, SectionStateExt, Subprotocol};
use strata_asm_proto_administration::AdministrationSubprotocol;
use strata_asm_txs_admin::actions::{CancelAction, MultisigAction};
use strata_identifiers::{Buf32, L1BlockCommitment};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Notify, Semaphore},
};

use super::*;

/// By default the update with number one is in the queue of one block only.
const NUMBER: u64 = 1;
const OLDEST: u32 = 101;
const QUEUED_AT: u32 = 103;
const ACTIVATION: u32 = 110;
const NEWEST: u32 = 120;
const UPDATE_ID: u32 = 7;

fn header(height: u32) -> Header {
    Header {
        version: Version::TWO,
        prev_blockhash: BlockHash::all_zeros(),
        merkle_root: TxMerkleNode::all_zeros(),
        time: height,
        bits: CompactTarget::from_consensus(0),
        nonce: 0,
    }
}

/// The block that replaces the one at `height` in a reorganization.
fn replacement(height: u32) -> Header {
    Header {
        nonce: 1,
        ..header(height)
    }
}

fn move_to(anchor: &mut AnchorState, height: u32, header: Header) {
    let block = Buf32(header.block_hash().to_byte_array());
    anchor.chain_view.pow_state.last_verified_block = L1BlockCommitment::new(height, block.into());
}

fn anchor(height: u32, queued: bool) -> AnchorState {
    let mut anchor = genesis();
    move_to(&mut anchor, height, header(height));
    let mut admin = asm_admin_core::state::decode_admin(&anchor).unwrap();

    if queued {
        admin.enqueue(QueuedUpdate::new(
            UPDATE_ID,
            UpdateAction::Defcon3(Defcon3Update),
            ACTIVATION,
        ));
    }

    if QUEUED_AT <= height {
        // Only the ASM can set the last used number. In SSZ it follows the role's byte and the
        // four bytes that locate the signer list.
        let council = admin.authority_mut(ROLE).unwrap();
        let mut bytes = council.as_ssz_bytes();
        bytes[5..13].copy_from_slice(&NUMBER.to_le_bytes());
        *council = Decode::from_ssz_bytes(&bytes).unwrap();
        assert_eq!(council.last_seqno(), NUMBER);
    }

    let section = anchor
        .sections
        .iter_mut()
        .find(|section| section.id == AdministrationSubprotocol::ID)
        .unwrap();
    *section = SectionState::from_state::<AdministrationSubprotocol>(&admin).unwrap();

    anchor
}

#[derive(Clone, Copy)]
enum Answer {
    State,
    Missing,
    Undecodable,
    Failure,
    OtherBlock,
}

/// Both servers of one test. Old states wait for a permit of `gate`.
struct Servers {
    newest: StdMutex<AnchorState>,
    /// The blocks with the update in their queue.
    queued: StdMutex<Range<u32>>,
    answer: StdMutex<Answer>,
    calls: AtomicUsize,
    asked: Notify,
    gate: Semaphore,
    other_chain: AtomicBool,
    electrum_connections: AtomicUsize,
    /// Counts down to the call of either server that never gets an answer. Zero is off.
    calls_until_silence: AtomicUsize,
}

impl Servers {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    async fn hang_if_due(&self) {
        let left =
            self.calls_until_silence
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                });

        if left == Ok(1) {
            self.asked.notify_one();
            std::future::pending::<()>().await;
        }
    }

    async fn asm(&self, request: Value) -> Value {
        self.hang_if_due().await;

        if request["method"] == "strata_asm_getStatus" {
            return json!({"result":{"cur_state":*self.newest.lock().unwrap()}});
        }

        assert_eq!(request["method"], "strata_asm_getAnchorState");
        self.calls.fetch_add(1, Ordering::SeqCst);

        if self.gate.available_permits() == 0 {
            self.asked.notify_one();
        }

        self.gate.acquire().await.unwrap().forget();
        self.gate.add_permits(1);
        let block: BlockHash = serde_json::from_value(request["params"][0].clone()).unwrap();
        let answer = *self.answer.lock().unwrap();

        match answer {
            Answer::State => {
                let state = (OLDEST..=NEWEST)
                    .find(|height| header(*height).block_hash() == block)
                    .map(|height| anchor(height, self.queued.lock().unwrap().contains(&height)));

                json!({"result":state})
            }
            Answer::Missing => json!({"result":null}),
            Answer::OtherBlock => json!({"result":anchor(OLDEST - 1, false)}),
            Answer::Undecodable => json!({"result":[1, 2, 3]}),
            Answer::Failure => json!({"error":{"code":-32000, "message":"offline"}}),
        }
    }

    async fn electrum(&self, request: &Value) -> Value {
        self.hang_if_due().await;

        match request["method"].as_str().unwrap() {
            "server.version" => json!(["regtest", "1.4"]),
            "blockchain.block.header" => {
                let height = request["params"][0].as_u64().unwrap() as u32;

                json!(serialize_hex(&if self.other_chain.load(Ordering::SeqCst) {
                    replacement(height)
                } else {
                    header(height)
                }))
            }
            method => panic!("unexpected {method}"),
        }
    }
}

/// An app that restarted long after the update left the queue, with nodes that answer.
async fn restarted() -> (Arc<AsmAdminState>, Arc<Servers>) {
    let servers = Arc::new(Servers {
        newest: StdMutex::new(anchor(NEWEST, false)),
        queued: StdMutex::new(QUEUED_AT..QUEUED_AT + 1),
        answer: StdMutex::new(Answer::State),
        calls: Default::default(),
        asked: Notify::new(),
        gate: Semaphore::new(1),
        other_chain: Default::default(),
        electrum_connections: Default::default(),
        calls_until_silence: Default::default(),
    });
    let node = servers.clone();
    let url = serve(Router::new().route(
        "/",
        post(move |Json(request): Json<Value>| async move { Json(node.asm(request).await) }),
    ))
    .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let electrum = format!("tcp://{}", listener.local_addr().unwrap());
    let node = servers.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            node.electrum_connections.fetch_add(1, Ordering::SeqCst);
            let node = node.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = socket.split();
                let mut lines = BufReader::new(reader).lines();

                while let Ok(Some(line)) = lines.next_line().await {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let result = node.electrum(&request).await;
                    let response = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
                    writer
                        .write_all(format!("{response}\n").as_bytes())
                        .await
                        .unwrap();
                }
            });
        }
    });
    let application = app(&url, 1).await;
    application.config.write().unwrap().custom_electrum_url = Some(electrum);
    application
        .import_bundle(COUNCIL, &file(NUMBER, &[1, 2]).to_json())
        .await
        .unwrap();
    assert_eq!(status(&application).await, Status::OutcomeUnknown);

    (Arc::new(application), servers)
}

async fn status(application: &AsmAdminState) -> Status {
    application.overview(COUNCIL).await.unwrap().bundles[0].status
}

#[tokio::test]
async fn old_states_of_the_own_node_replace_outcome_unknown() {
    let (application, servers) = restarted().await;
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
    let view = application.overview(COUNCIL).await.unwrap();
    assert_eq!(view.bundles[0].status, Status::Canceled);
    assert_eq!(view.bundles[0].activation_height, Some(ACTIVATION));
    assert_eq!(view.bundles[0].final_in, None);
    assert_eq!(servers.electrum_connections.load(Ordering::SeqCst), 1);

    let calls = servers.calls();
    assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(servers.calls(), calls);
}

#[tokio::test]
async fn a_failed_call_is_retried() {
    for answer in [Answer::Failure, Answer::OtherBlock] {
        let (application, servers) = restarted().await;
        *servers.answer.lock().unwrap() = answer;

        for calls in [1, 2] {
            assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
            assert_eq!(servers.calls(), calls);
            assert_eq!(status(&application).await, Status::OutcomeUnknown);
        }

        *servers.answer.lock().unwrap() = Answer::State;
        assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
        assert_eq!(status(&application).await, Status::Canceled);
    }
}

#[tokio::test]
async fn a_lookup_that_ends_with_a_queued_update_is_repeated() {
    let (application, servers) = restarted().await;
    *servers.newest.lock().unwrap() = anchor(NEWEST + 1, true);
    assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(status(&application).await, Status::OutcomeUnknown);

    *servers.newest.lock().unwrap() = anchor(NEWEST + 2, false);
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(status(&application).await, Status::Canceled);
}

#[tokio::test]
async fn a_missing_state_is_asked_for_again_only_after_a_new_block_or_from_another_node() {
    for answer in [Answer::Missing, Answer::Undecodable] {
        let (application, servers) = restarted().await;
        *servers.answer.lock().unwrap() = answer;
        assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
        let calls = servers.calls();
        assert_ne!(calls, 0);
        *servers.answer.lock().unwrap() = Answer::State;
        assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
        assert_eq!(servers.calls(), calls);
        assert_eq!(status(&application).await, Status::OutcomeUnknown);

        if let Answer::Missing = answer {
            *servers.newest.lock().unwrap() = anchor(NEWEST + 1, false);
        } else {
            application
                .config
                .write()
                .unwrap()
                .custom_strata_rpc_url
                .as_mut()
                .unwrap()
                .push('/');
        }

        assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
        assert_eq!(status(&application).await, Status::Canceled);
    }
}

#[tokio::test]
async fn a_different_block_at_the_newest_height_stops_the_lookup() {
    let (application, servers) = restarted().await;
    servers.other_chain.store(true, Ordering::SeqCst);
    let error = application.look_up_outcomes(COUNCIL).await.unwrap_err();
    assert!(error.contains("different blocks"));
    assert_eq!(servers.calls(), 0);
    assert_eq!(status(&application).await, Status::OutcomeUnknown);

    servers.other_chain.store(false, Ordering::SeqCst);
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
}

#[tokio::test]
async fn a_hanging_call_of_the_pass_blocks_neither_the_list_nor_local_actions() {
    for call in 1.. {
        let (application, servers) = restarted().await;
        servers.calls_until_silence.store(call, Ordering::SeqCst);

        let work = async {
            servers.asked.notified().await;

            let id = application
                .create(COUNCIL, 2, ACTION.into(), signature(1, 2, ACTION))
                .await
                .unwrap();
            application
                .import_bundle(COUNCIL, &current(2, &[2]).to_json())
                .await
                .unwrap();
            application.export_bundle(COUNCIL, &id).await.unwrap();
            let view = application.overview(COUNCIL).await.unwrap();
            assert_eq!(view.bundles.len(), 2);
            // Only one pass runs at a time and nobody waits for it.
            assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
        };

        let finished = tokio::select! {
            result = application.look_up_outcomes(COUNCIL) => Some(result.unwrap()),
            result = timeout(LOCAL_LIMIT, work) => {
                result.unwrap();

                None
            }
        };

        // The pass makes fewer calls than `call`, so every one of them was silent once.
        if let Some(changed) = finished {
            assert!(changed);
            assert!(20 < call, "only {call} calls");

            return;
        }
    }
}

#[tokio::test]
async fn late_results_are_discarded_after_a_change() {
    enum Change {
        Nothing,
        Signer,
        Nodes,
        ElectrumChain,
        AsmChain,
        QueuedAgain,
    }

    for change in [
        Change::Nothing,
        Change::Signer,
        Change::Nodes,
        Change::ElectrumChain,
        Change::AsmChain,
        Change::QueuedAgain,
    ] {
        let (application, servers) = restarted().await;
        servers.gate.forget_permits(1);
        let pass = tokio::spawn({
            let application = application.clone();

            async move { application.look_up_outcomes(COUNCIL).await }
        });
        servers.asked.notified().await;

        match change {
            Change::Nothing => {}
            Change::Signer => application
                .select_signer(&key(2).to_string())
                .await
                .unwrap(),
            Change::Nodes => {
                application.config.write().unwrap().custom_electrum_url =
                    Some("tcp://127.0.0.1:1".into())
            }
            Change::ElectrumChain => servers.other_chain.store(true, Ordering::SeqCst),
            Change::AsmChain => move_to(
                &mut servers.newest.lock().unwrap(),
                NEWEST + 1,
                replacement(NEWEST + 1),
            ),
            // The newest state wins over the old ones.
            Change::QueuedAgain => *servers.newest.lock().unwrap() = anchor(NEWEST + 1, true),
        }

        servers.gate.add_permits(1);
        let result = timeout(LOCAL_LIMIT, pass).await.unwrap().unwrap();

        let expected = match change {
            Change::Nothing => Status::Canceled,
            Change::QueuedAgain => Status::AwaitingEnactment,
            _ => Status::OutcomeUnknown,
        };
        assert_eq!(result == Ok(true), expected != Status::OutcomeUnknown);
        assert_eq!(status(&application).await, expected);
    }
}

#[tokio::test]
async fn an_outcome_follows_the_chain_until_it_is_final() {
    let (application, servers) = restarted().await;
    let shown = async || {
        let view = application.overview(COUNCIL).await.unwrap();

        (view.bundles[0].status, view.bundles[0].final_in)
    };
    let mine = |height, queued: Range<u32>| {
        let is_queued = queued.contains(&height);
        *servers.queued.lock().unwrap() = queued;
        *servers.newest.lock().unwrap() = anchor(height, is_queued);
    };

    mine(QUEUED_AT + 1, QUEUED_AT..QUEUED_AT + 1);
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(shown().await, (Status::Canceled, Some(5)));

    // The number counts down with the newest state, also without a lookup.
    mine(107, QUEUED_AT..QUEUED_AT + 1);
    assert_eq!(shown().await, (Status::Canceled, Some(2)));
    assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());

    // A reorganization cancels the update later or not at all.
    mine(108, QUEUED_AT..107);
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(shown().await, (Status::Canceled, Some(4)));

    // It also counts if it comes together with the last confirmations.
    mine(114, QUEUED_AT..ACTIVATION);
    assert_eq!(shown().await, (Status::Canceled, None));
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(shown().await, (Status::Superseded, Some(1)));

    mine(115, QUEUED_AT..ACTIVATION);
    application.look_up_outcomes(COUNCIL).await.unwrap();
    assert_eq!(shown().await, (Status::Superseded, None));
    let calls = servers.calls();
    mine(116, QUEUED_AT..ACTIVATION);
    assert!(!application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(servers.calls(), calls);
}

#[tokio::test]
async fn a_reorganization_can_take_an_outcome_back_and_missing_states_cannot() {
    let (application, servers) = restarted().await;
    let action = CancelAction::new(UPDATE_ID, UpdateAction::Defcon3(Defcon3Update));
    let cancel = BundleFile {
        action_hex: hex::encode(MultisigAction::Cancel(action).as_ssz_bytes()),
        ..file(NUMBER, &[])
    };
    let id = application
        .import_bundle(COUNCIL, &cancel.to_json())
        .await
        .unwrap()
        .bundle_id;
    let shown = async || {
        let bundles = application.overview(COUNCIL).await.unwrap().bundles;
        let found = bundles.into_iter().find(|bundle| bundle.bundle_id == id);

        found.unwrap().status
    };

    // The cancel in block 103 takes update 7 out of the queue.
    *servers.queued.lock().unwrap() = OLDEST..QUEUED_AT;
    *servers.newest.lock().unwrap() = anchor(104, false);
    application.look_up_outcomes(COUNCIL).await.unwrap();
    assert_eq!(shown().await, Status::Enacted);

    *servers.newest.lock().unwrap() = anchor(105, false);
    *servers.answer.lock().unwrap() = Answer::Missing;
    application.look_up_outcomes(COUNCIL).await.unwrap();
    assert_eq!(shown().await, Status::Enacted);

    // In the new blocks the update was never in the queue.
    *servers.queued.lock().unwrap() = 0..0;
    *servers.newest.lock().unwrap() = anchor(106, false);
    *servers.answer.lock().unwrap() = Answer::State;
    application.look_up_outcomes(COUNCIL).await.unwrap();
    assert_eq!(shown().await, Status::OutcomeUnknown);
}

#[tokio::test]
async fn an_outcome_from_the_coordinator_is_only_shown() {
    let (application, servers) = restarted().await;
    let answer = Arc::new(StdMutex::new((StatusCode::OK, json!({}))));
    let current = answer.clone();
    let url = serve(
        Router::new()
            .route(
                BUNDLES,
                // A bundle that the coordinator cannot store does not hold up the outcomes.
                get(|| async { "[]" }).post(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
            )
            .route(
                OUTCOMES,
                get(move || async move {
                    let (status, outcomes) = current.lock().unwrap().clone();

                    (status, Json(outcomes))
                }),
            ),
    )
    .await;
    let id = application.overview(COUNCIL).await.unwrap().bundles[0]
        .bundle_id
        .clone();
    let shown = async || {
        let view = application.overview(COUNCIL).await.unwrap().bundles;
        let bundle = &view[0];
        assert!(!bundle.can_send && !bundle.is_cancelable && bundle.own_sends.is_empty());

        (bundle.status, bundle.unverified, bundle.final_in)
    };
    let claim = async |code, status, height| {
        let outcome = Outcome {
            status,
            height,
            is_final: true,
        };
        *answer.lock().unwrap() = (code, json!({&id: outcome}));
        assert!(sync_with(&application, &url).await.sync_error.is_some());
    };
    let unknown = (Status::OutcomeUnknown, false, None);
    let next_number = application.next_seq_no(COUNCIL).await.unwrap();

    // Only an outcome is accepted.
    claim(StatusCode::OK, Status::Approved, ACTIVATION).await;
    assert_eq!(shown().await, unknown);

    claim(StatusCode::OK, Status::Superseded, NEWEST - 2).await;
    let claimed = (Status::Superseded, true, Some(3));
    assert_eq!(shown().await, claimed);
    let sign = application.sign(COUNCIL, &id, signature(1, NUMBER, ACTION));
    assert!(sign.await.is_err());
    assert!(application.prepare_cancel(COUNCIL, &id).await.is_err());
    assert_eq!(application.next_seq_no(COUNCIL).await.unwrap(), next_number);

    // A failed call says nothing. An older coordinator has no outcomes.
    claim(StatusCode::BAD_GATEWAY, Status::Canceled, NEWEST).await;
    assert_eq!(shown().await, claimed);
    claim(StatusCode::NOT_FOUND, Status::Canceled, NEWEST).await;
    assert_eq!(shown().await, unknown);
    claim(StatusCode::OK, Status::Superseded, ACTIVATION).await;
    assert_eq!(shown().await, (Status::Superseded, true, None));

    // The newest state of the own ASM node wins, and so does an own outcome.
    *servers.newest.lock().unwrap() = anchor(OLDEST, false);
    assert_eq!(shown().await, (Status::Expired, false, None));
    *servers.newest.lock().unwrap() = anchor(NEWEST, false);
    assert_eq!(shown().await, (Status::Superseded, true, None));
    assert!(application.look_up_outcomes(COUNCIL).await.unwrap());
    assert_eq!(shown().await, (Status::Canceled, false, None));
}
