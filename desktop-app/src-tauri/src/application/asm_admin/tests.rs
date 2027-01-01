use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use asm_admin_core::{
    bundle::{BundleFile, BUNDLE_TYPE, BUNDLE_VERSION},
    status::Status,
    wire::BUNDLES,
};
use axum::{
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use bitcoin::secp256k1::{SecretKey, SECP256K1};
use serde_json::{json, Value};
use strata_asm_admin_types::Role;
use strata_asm_common::{AnchorState, AsmSpec};
use strata_asm_params::AsmParams;
use strata_asm_proto_administration::QueuedUpdate;
use strata_asm_spec::StrataAsmSpec;
use strata_asm_txs_admin::actions::{
    updates::{Defcon1Update, Defcon3Update, SequencerUpdate},
    UpdateAction,
};

use tokio::time::timeout;

use super::*;
use crate::{
    application::orchestrator_auth,
    domain::signer_id::SignerId,
    infrastructure::{
        node_config_store::ConnectionMode, orchestrator_client::HttpOrchestratorClient, signing,
    },
};

const NETWORK: Network = Network::Regtest;
const COUNCIL: Authority = Authority::SecurityCouncil;
const ROLE: Role = Role::StrataSecurityCouncil;
const ACTION: &str = "010a";
const NOW: u64 = 1_766_300_000;
pub(super) const LOCAL_LIMIT: Duration = Duration::from_secs(2);

fn key(seed: u8) -> PublicKey {
    SecretKey::from_slice(&[seed; 32])
        .unwrap()
        .public_key(SECP256K1)
}

fn signature(seed: u8, number: u64, action: &str) -> SignatureFile {
    let digest = signing::compute_sighash(number, action, NETWORK).unwrap();
    let signed = signing::sign_sighash(&hex::encode([seed; 32]), &digest.sighash_hex).unwrap();

    SignatureFile {
        signer_pubkey: signed.public_key_hex,
        signature_hex: signed.signature_hex,
    }
}

pub(super) fn file(number: u64, seeds: &[u8]) -> BundleFile {
    BundleFile {
        bundle_type: BUNDLE_TYPE.to_string(),
        version: BUNDLE_VERSION,
        network: NETWORK,
        created_at_unix_seconds: NOW,
        seq_no: number,
        action_hex: ACTION.into(),
        sent_reveals: vec![],
        signatures: seeds
            .iter()
            .map(|seed| signature(*seed, number, ACTION))
            .collect(),
    }
}

pub(super) fn genesis() -> AnchorState {
    council([1, 2])
}

fn council(seeds: [u8; 2]) -> AnchorState {
    let template = include_str!("../../../../../scripts/asm-params.example.json").replace(
        "REPLACE_WITH_64_HEX_CHARS_FROM_getblockhash_101",
        &"00".repeat(32),
    );
    let mut params: Value = serde_json::from_str(&template).unwrap();
    let signers = seeds.map(|seed| {
        SignerId::from_pubkey_hex(&key(seed).to_string())
            .unwrap()
            .admin_id(NETWORK)
    });
    params["genesis"]["subprotocols"][0]["Admin"]["strata_security_council"]["signers"] =
        json!(signers);
    let params: AsmParams = serde_json::from_value(params).unwrap();

    StrataAsmSpec.construct_genesis_state(&params.genesis)
}

fn refresh(state: &AsmState, seed: u8) -> Refresh<'_> {
    Refresh::new(NETWORK, COUNCIL, key(seed), state, NOW).unwrap()
}

pub(super) async fn serve(routes: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });

    format!("http://{address}")
}

pub(super) async fn app(url: &str, seed: u8) -> AsmAdminState {
    let config = NodeConfig {
        mode: ConnectionMode::Custom,
        custom_strata_rpc_url: Some(url.into()),
        ..Default::default()
    };
    let app = AsmAdminState::new(
        NETWORK,
        Arc::new(RwLock::new(config)),
        WalletSession::empty(),
    );
    app.select_signer(&key(seed).to_string()).await.unwrap();

    app
}

#[tokio::test]
async fn offline_exchange_reaches_quorum_and_only_the_file_crosses_processes() {
    let reads = Arc::new(AtomicUsize::new(0));
    let calls = reads.clone();
    let url = serve(Router::new().route(
        "/",
        post(move |Json(body): Json<Value>| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                assert_eq!(body["method"], "strata_asm_getStatus");
                Json(json!({"result":{"cur_state":genesis()}}))
            }
        }),
    ))
    .await;
    let first = app(&url, 1).await;
    let second = app(&url, 2).await;
    let mut signed = signature(1, 1, ACTION);
    signed.signature_hex.push_str("00");
    let id = first
        .create(COUNCIL, 1, ACTION.into(), signed)
        .await
        .unwrap();
    let text = first.export_bundle(COUNCIL, &id).await.unwrap();
    let parsed = BundleFile::from_json(&text).unwrap();
    assert_eq!(parsed.signatures, file(1, &[1]).signatures);
    assert_eq!(
        serde_json::from_str::<Value>(&text)
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        8
    );
    assert!(first
        .export_bundle(Authority::AlpenAdmin, &id)
        .await
        .is_err());
    let imported = second.import_bundle(COUNCIL, &text).await.unwrap();
    assert_eq!(imported.bundle_id, id);
    let pending = second.overview(COUNCIL).await.unwrap();
    assert_eq!(pending.bundles[0].status, Status::Pending);
    second
        .sign(COUNCIL, &id, signature(2, 1, ACTION))
        .await
        .unwrap();
    let signed = second.export_bundle(COUNCIL, &id).await.unwrap();
    first.import_bundle(COUNCIL, &signed).await.unwrap();
    let view = first.overview(COUNCIL).await.unwrap();
    assert_eq!(view.bundles[0].status, Status::Approved);
    assert_eq!(view.bundles[0].signed_by.len(), 2);
    assert_eq!(view.bundles[0].title, "Proposal #1 - Defcon 3");
    assert_eq!(
        serde_json::to_value(&view).unwrap()["bundles"][0]["seqNo"],
        "1"
    );
    assert_eq!(first.next_seq_no(COUNCIL).await.unwrap(), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 7);

    let signed_out = first.synchronize(COUNCIL, &url).await;
    assert_eq!(signed_out.sync_error.unwrap().code, "signed_out");
    assert_eq!(
        first.overview(COUNCIL).await.unwrap().bundles[0].status,
        Status::Approved
    );
    first.wallet.clear();
    first.select_signer(&key(2).to_string()).await.unwrap();
    assert_eq!(first.export_bundle(COUNCIL, &id).await.unwrap(), signed);
    let restarted = app(&url, 1).await;
    assert!(restarted
        .overview(COUNCIL)
        .await
        .unwrap()
        .bundles
        .is_empty());
    assert!(restarted.export_bundle(COUNCIL, &id).await.is_err());

    first.config.write().unwrap().custom_strata_rpc_url = Some("invalid".into());
    assert!(first
        .overview(COUNCIL)
        .await
        .unwrap_err()
        .contains("ASM unreachable"));
    assert_eq!(first.export_bundle(COUNCIL, &id).await.unwrap(), signed);
    first.config.write().unwrap().custom_strata_rpc_url = Some(url);
    assert_eq!(
        first.overview(COUNCIL).await.unwrap().bundles[0].status,
        Status::Approved
    );
}

#[test]
fn import_is_strict_but_names_bad_signatures_and_preserves_large_numbers() {
    let facts = AsmState::from_anchor(&genesis()).unwrap();
    let read = refresh(&facts, 1);
    let mut database = LocalDatabase::default();
    let mut incoming = file(u64::MAX, &[1, 3]);
    incoming.signatures.push(signature(2, 1, ACTION));
    let text = incoming.to_json();

    for bad in [
        text.replace("regtest", "signet"),
        text.replacen('{', r#"{"status":"approved","#, 1),
        text.replacen('{', r#"{"seqNo":1,"#, 1),
        text.replace(BUNDLE_TYPE, "other"),
    ] {
        assert!(database.import(&read, &bad).is_err());
    }

    let mut other = file(1, &[]);
    let update = strata_asm_txs_admin::actions::updates::SequencerUpdate::new(key(1).into());
    let action =
        strata_asm_txs_admin::actions::MultisigAction::Update(UpdateAction::Sequencer(update));
    other.action_hex = hex::encode(asm_admin_core::action_bytes::encode(&action));
    assert_eq!(
        database.import(&read, &other.to_json()).unwrap_err(),
        "Bundle belongs to another role"
    );
    assert!(database.held.is_empty());
    let result = database.import(&read, &text).unwrap();
    assert_eq!(result.left_out.len(), 2);
    assert_eq!(result.left_out[0].signer_pubkey, key(3).to_string());
    let view = database.overview(&read, COUNCIL);
    assert_eq!(view.bundles[0].seq_no, u64::MAX.to_string());
    assert_eq!(view.bundles[0].signed_by, vec![key(1).to_string()]);
    assert!(database.approved(&read, &result.bundle_id).is_err());
    assert!(database
        .create(&read, None, 1, ACTION.into(), signature(1, 2, ACTION))
        .is_err());
    assert!(database
        .create(&read, None, 1, ACTION.into(), signature(2, 1, ACTION))
        .is_err());
    assert!(Refresh::new(NETWORK, COUNCIL, key(3), &facts, NOW).is_err());
}

#[test]
fn an_expired_bundle_cannot_be_signed() {
    let facts = AsmState::from_anchor(&genesis()).unwrap();
    let read = refresh(&facts, 1);
    let mut database = LocalDatabase::default();
    let mut expired = file(1, &[]);
    expired.created_at_unix_seconds -= asm_admin_core::bundle::LIFETIME_SECONDS;
    let id = database
        .import(&read, &expired.to_json())
        .unwrap()
        .bundle_id;
    assert_eq!(
        database
            .sign(&read, &id, signature(1, 1, ACTION))
            .unwrap_err(),
        "Only Pending or Approved bundles can be signed"
    );
}

#[test]
fn unknown_updates_are_scoped_to_the_role_and_followed_by_id() {
    let mut facts = AsmState::from_anchor(&genesis()).unwrap();
    facts.authorities.get_mut(&ROLE).unwrap().last_seqno = 1;
    let action = UpdateAction::Defcon3(Defcon3Update);
    facts.queue = vec![
        QueuedUpdate::new(7, action.clone(), 110),
        QueuedUpdate::new(8, action, 111),
        QueuedUpdate::new(
            9,
            UpdateAction::Sequencer(SequencerUpdate::new(key(1).into())),
            112,
        ),
    ];
    let read = refresh(&facts, 1);
    let mut database = LocalDatabase::default();
    let view = database.overview(&read, COUNCIL);
    let [first, second] = view.unknown_updates.as_slice() else {
        panic!("{view:?}");
    };
    assert_eq!((first.update_id, second.update_id), (7, 8));
    assert_eq!(first.title, "Defcon 3");
    assert_eq!(first.action_hex, ACTION);
    assert_eq!(first.activation_height, 110);
    assert!(first.is_cancelable);
    let other_role = CancelTarget {
        update_id: 9,
        action_hex: local_database::update_hex(facts.queue[2].action()),
    };
    assert!(database.prepare_cancel(&read, &other_role).is_err());

    let id = database
        .import(&read, &file(1, &[1]).to_json())
        .unwrap()
        .bundle_id;
    let view = database.overview(&read, COUNCIL);
    assert_eq!(view.bundles[0].update_id_in_queue, Some(7));
    assert_eq!(view.unknown_updates.len(), 1);
    assert_eq!(view.unknown_updates[0].update_id, 8);

    // A reorganization can give the ID of a canceled update to another one.
    let mut without = facts.clone();
    without.height += 1;
    without.queue.clear();
    database.refresh(&refresh(&without, 1)).unwrap();
    let held = &database.get(&id).unwrap().observation;
    assert_eq!(held.status(), Status::Canceled);
    assert_eq!(held.update().unwrap().update_id, 7);
    facts.queue = vec![QueuedUpdate::new(
        7,
        UpdateAction::Defcon1(Defcon1Update),
        110,
    )];
    let read = refresh(&facts, 1);
    database.refresh(&read).unwrap();
    let view = database.overview(&read, COUNCIL);
    assert_eq!(view.unknown_updates.len(), 1);
    assert_eq!(view.unknown_updates[0].title, "Defcon 1");
}

#[test]
fn unknown_cancel_checks_the_displayed_action_and_refuses_a_second_cancel() {
    let mut facts = AsmState::from_anchor(&genesis()).unwrap();
    facts.max_seqno_gap = 1;
    facts.queue.push(QueuedUpdate::new(
        7,
        UpdateAction::Defcon3(Defcon3Update),
        110,
    ));
    let mut database = LocalDatabase::default();
    let read = refresh(&facts, 1);
    let target = CancelTarget {
        update_id: 7,
        action_hex: ACTION.into(),
    };
    let proposal = database.import(&read, &file(1, &[1, 2]).to_json()).unwrap();
    let prepared = database.prepare_cancel(&read, &target).unwrap();
    assert_eq!(prepared.seq_no, "1");
    let action = prepared.action_hex;
    let create = |database: &mut LocalDatabase, read: &Refresh<'_>, number| {
        database.create(
            read,
            Some(&target),
            number,
            action.clone(),
            signature(1, number, &action),
        )
    };
    let mut changed = facts.clone();
    changed.queue[0] = QueuedUpdate::new(7, UpdateAction::Defcon1(Defcon1Update), 110);
    let after = refresh(&changed, 1);
    assert!(database.prepare_cancel(&after, &target).is_err());
    assert!(create(&mut database, &after, 1).is_err());

    let mut gone = facts.clone();
    gone.queue.clear();
    gone.authorities.get_mut(&ROLE).unwrap().last_seqno = 1;
    assert_eq!(
        create(&mut database, &refresh(&gone, 1), 1).unwrap_err(),
        "Target is no longer queued"
    );

    let mut unsendable = file(2, &[]);
    unsendable.action_hex = action.clone();
    unsendable.signatures = vec![signature(1, 2, &action)];
    database.import(&read, &unsendable.to_json()).unwrap();
    let view = database.overview(&read, COUNCIL);
    assert!(view.unknown_updates[0].is_cancelable);
    assert_eq!(view.unknown_updates[0].cancel_bundle_id, None);

    let cancel = create(&mut database, &read, 1).unwrap();
    assert!(database
        .sign(&refresh(&changed, 2), &cancel, signature(2, 1, &action))
        .is_err());
    let view = database.overview(&read, COUNCIL);
    assert_eq!(
        view.unknown_updates[0].cancel_bundle_id.as_ref(),
        Some(&cancel)
    );
    assert!(!view.unknown_updates[0].is_cancelable);
    assert!(create(&mut database, &read, 1)
        .unwrap_err()
        .contains("Cancel #1"));

    database
        .sign(&refresh(&facts, 2), &cancel, signature(2, 1, &action))
        .unwrap();
    assert_ne!(proposal.bundle_id, cancel);
    assert_eq!(
        database
            .approved(&read, &proposal.bundle_id)
            .unwrap()
            .action_hex,
        ACTION
    );
    assert_eq!(
        database.approved(&read, &cancel).unwrap().action_hex,
        action
    );
}

#[test]
fn cancel_is_bound_to_the_observed_entry_and_only_one_active_cancel_can_be_created() {
    let mut facts = AsmState::from_anchor(&genesis()).unwrap();
    let mut database = LocalDatabase::default();
    let read = refresh(&facts, 1);
    let id = database
        .import(&read, &file(1, &[1, 2]).to_json())
        .unwrap()
        .bundle_id;
    let target = CancelTarget {
        update_id: 7,
        action_hex: ACTION.into(),
    };
    assert!(database.prepare_cancel(&read, &target).is_err());
    database.approved(&read, &id).unwrap();

    facts.authorities.get_mut(&ROLE).unwrap().last_seqno = 1;
    facts.queue.push(QueuedUpdate::new(
        7,
        UpdateAction::Defcon3(Defcon3Update),
        110,
    ));
    let read = refresh(&facts, 1);
    database.refresh(&read).unwrap();
    let view = database.overview(&read, COUNCIL);
    assert!(view.unknown_updates.is_empty());
    assert_eq!(view.bundles[0].status, Status::AwaitingEnactment);
    assert!(view.bundles[0].is_cancelable);
    assert!(database
        .approved(&read, &id)
        .unwrap_err()
        .contains("already used"));

    for number in [1, 12] {
        assert!(database
            .create(
                &read,
                None,
                number,
                ACTION.into(),
                signature(1, number, ACTION)
            )
            .is_err());
    }

    let prepared = database.prepare_cancel(&read, &target).unwrap();
    assert_eq!(prepared.seq_no, "2");
    let action = prepared.action_hex;
    let other = action.replacen("0007", "0008", 1);
    assert!(database
        .create(
            &read,
            Some(&target),
            2,
            other.clone(),
            signature(1, 2, &other)
        )
        .is_err());
    assert!(database
        .create(&read, None, 2, action.clone(), signature(1, 2, &action))
        .is_err());
    let cancel = database
        .create(
            &read,
            Some(&target),
            2,
            action.clone(),
            signature(1, 2, &action),
        )
        .unwrap();
    assert!(database
        .prepare_cancel(&read, &target)
        .unwrap_err()
        .contains("Cancel #2"));
    assert!(database
        .create(
            &read,
            Some(&target),
            3,
            action.clone(),
            signature(1, 3, &action)
        )
        .unwrap_err()
        .contains("Cancel #2"));
    database
        .sign(&refresh(&facts, 2), &cancel, signature(2, 2, &action))
        .unwrap();
    database.approved(&read, &cancel).unwrap();
    let view = database.overview(&read, COUNCIL);
    let target = view.bundles.iter().find(|row| row.bundle_id == id).unwrap();
    assert!(!target.is_cancelable);
    assert_eq!(target.cancel_bundle_id.as_deref(), Some(cancel.as_str()));

    facts.height += 1;
    facts.queue.clear();
    let read = refresh(&facts, 1);
    database.refresh(&read).unwrap();
    assert_eq!(
        database.get(&id).unwrap().observation.status(),
        Status::Canceled
    );
    assert_eq!(
        database
            .get(&id)
            .unwrap()
            .observation
            .update()
            .unwrap()
            .update_id,
        7
    );
    assert!(database
        .approved(&read, &cancel)
        .unwrap_err()
        .contains("no longer queued"));
}

async fn serve_asm(anchor: AnchorState) -> String {
    serve(Router::new().route(
        "/",
        post(move || async move { Json(json!({"result":{"cur_state":anchor}})) }),
    ))
    .await
}

async fn council_app(anchor: AnchorState) -> AsmAdminState {
    app(&serve_asm(anchor).await, 1).await
}

fn current(number: u64, seeds: &[u8]) -> BundleFile {
    // The receiver caps this at its clock.
    BundleFile {
        created_at_unix_seconds: u64::MAX,
        ..file(number, seeds)
    }
}

async fn first_bundle(application: &AsmAdminState) -> BundleFile {
    let store = application.store.lock().await;

    store.roles[&COUNCIL]
        .held
        .values()
        .next()
        .unwrap()
        .bundle
        .to_file()
}

fn client(url: &str) -> HttpOrchestratorClient {
    HttpOrchestratorClient::new(url.into()).with_bearer_token("token".into())
}

async fn sync_with(application: &AsmAdminState, url: &str) -> Sync {
    application
        .synchronize_with_limit(COUNCIL, sync::SYNC_TIMEOUT, || Ok(client(url)))
        .await
}

#[tokio::test]
async fn coordinator_list_checks_raw_elements_and_uploads_the_union() {
    let application = council_app(genesis()).await;
    let id = application
        .import_bundle(COUNCIL, &current(1, &[1]).to_json())
        .await
        .unwrap()
        .bundle_id;
    assert_eq!(
        application
            .local(COUNCIL, |database, read| database.approved(read, &id))
            .await
            .unwrap_err(),
        "Only Approved bundles can be sent"
    );
    let second = file(1, &[2, 3]).to_json();
    let duplicate = file(2, &[1]).to_json().replacen('{', r#"{"seqNo":2,"#, 1);
    let list = format!("[{duplicate},{second}]");
    let url = serve(Router::new().route(
        BUNDLES,
        get(move || async move { list }).post(
            |headers: axum::http::HeaderMap, Json(upload): Json<BundleFile>| async move {
                assert_eq!(headers["authorization"], "Bearer token");
                assert_eq!(upload.signatures.len(), 2);
                Json(upload)
            },
        ),
    ))
    .await;
    let sync = sync_with(&application, &format!("{url}/api/v1")).await;
    assert_eq!(sync.refused.len(), 1);
    assert!(sync.refused[0].reason.contains("duplicate"));
    assert!(sync.sync_error.is_none());
    let database = &application.store.lock().await.roles[&COUNCIL];
    assert_eq!(database.held.len(), 1);
    assert!(!database.get(&id).unwrap().queued);
    assert_eq!(
        database.get(&id).unwrap().observation.status(),
        Status::Approved
    );
    assert_eq!(
        database.get(&id).unwrap().bundle.to_file().signatures.len(),
        2
    );
}

#[tokio::test]
async fn no_response_to_download_or_first_upload_stops_sync_and_keeps_both_bundles() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let application = council_app(genesis()).await;

    for number in [1, 2] {
        application
            .import_bundle(COUNCIL, &file(number, &[1]).to_json())
            .await
            .unwrap();
    }

    for answer_download in [false, true] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut requests = Vec::new();
        // Close the connection without a response at the selected step.
        let server = async {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut stream).lines();
                let request = lines.next_line().await.unwrap().unwrap();
                let method = request.split_whitespace().next().unwrap();
                requests.push(method.to_owned());

                if answer_download && method == "GET" {
                    while !lines.next_line().await.unwrap().unwrap().is_empty() {}

                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\n[]",
                        )
                        .await
                        .unwrap();
                }
            }
        };
        let sync = tokio::select! {
            result = sync_with(&application, &url) => result,
            _ = server => unreachable!(),
        };

        assert_eq!(sync.sync_error.unwrap().code, "failed");
        let database = &application.store.lock().await.roles[&COUNCIL];
        assert_eq!(database.held.len(), 2);
        assert!(database.held.values().all(|held| held.queued));

        if answer_download {
            assert_eq!(requests, ["GET", "POST"]);
        } else {
            assert_eq!(requests, ["GET"]);
        }
    }
}

#[tokio::test]
async fn sync_deadline_keeps_downloads_and_completed_uploads() {
    let application = council_app(genesis()).await;

    for number in [1, 2, 3] {
        application
            .import_bundle(COUNCIL, &file(number, &[1]).to_json())
            .await
            .unwrap();
    }

    let first = first_bundle(&application).await;
    let url = serve(Router::new().route(
        BUNDLES,
        get(|| async { Json(vec![file(4, &[2])]) }).post(
            move |Json(upload): Json<BundleFile>| async move {
                if upload != first {
                    std::future::pending::<()>().await;
                }

                Json(upload)
            },
        ),
    ))
    .await;
    let sync = application
        .synchronize_with_limit(COUNCIL, Duration::from_secs(2), || Ok(client(&url)))
        .await;
    let error = sync.sync_error.unwrap();
    assert_eq!(error.code, "failed");
    assert!(error.message.contains("timed out"));
    let database = &application.store.lock().await.roles[&COUNCIL];
    assert_eq!(database.held.len(), 4);
    let queued: Vec<_> = database
        .held
        .values()
        .filter(|held| held.bundle.seq_no() != 4)
        .map(|held| held.queued)
        .collect();
    assert_eq!(queued, [false, true, true]);
}

#[tokio::test]
async fn a_server_error_on_one_upload_does_not_stop_the_next() {
    let application = council_app(genesis()).await;

    for number in [1, 2] {
        application
            .import_bundle(COUNCIL, &file(number, &[1]).to_json())
            .await
            .unwrap();
    }

    let first = first_bundle(&application).await;
    let url = serve(Router::new().route(
        BUNDLES,
        get(|| async { "[]" }).post(move |Json(upload): Json<BundleFile>| async move {
            if upload == first {
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(upload));
            }

            (StatusCode::OK, Json(upload))
        }),
    ))
    .await;
    let sync = sync_with(&application, &url).await;
    assert_eq!(sync.sync_error.unwrap().code, "failed");
    let database = &application.store.lock().await.roles[&COUNCIL];
    let queued: Vec<_> = database.held.values().map(|held| held.queued).collect();
    assert_eq!(queued, [true, false]);
}

#[tokio::test]
async fn only_acknowledgment_or_permanent_refusal_removes_an_upload() {
    let application = council_app(genesis()).await;
    let original = file(1, &[1]).to_json();
    let id = application
        .import_bundle(COUNCIL, &original)
        .await
        .unwrap()
        .bundle_id;

    for status in [401, 404, 500, 503, 400, 409, 413, 415, 422, 200] {
        let url = serve(Router::new().route(
            BUNDLES,
            get(|| async { "[]" }).post(move |text: String| async move {
                (StatusCode::from_u16(status).unwrap(), text)
            }),
        ))
        .await;
        let sync = sync_with(&application, &url).await;

        if matches!(status, 401 | 404 | 500 | 503) {
            assert!(application.store.lock().await.roles[&COUNCIL].held[&id].queued);
            assert_eq!(
                sync.sync_error.unwrap().code,
                if status == 401 {
                    "signed_out"
                } else {
                    "failed"
                }
            );
        } else {
            assert!(!application.store.lock().await.roles[&COUNCIL].held[&id].queued);
            assert_eq!(sync.refused.len(), usize::from(status != 200));
            application.import_bundle(COUNCIL, &original).await.unwrap();
        }
    }
}

#[test]
fn a_new_signature_during_upload_stays_queued_and_departed_signers_are_not_sent() {
    let mut facts = AsmState::from_anchor(&genesis()).unwrap();
    let read = refresh(&facts, 1);
    let mut database = LocalDatabase::default();
    let original = file(1, &[1]).to_json();
    let id = database.import(&read, &original).unwrap().bundle_id;
    let sent = database.get(&id).unwrap().bundle.clone();

    for bad in [
        "{}".to_string(),
        file(2, &[1]).to_json(),
        file(1, &[]).to_json(),
    ] {
        assert!(database.reply(&read, &sent, &bad).is_err());
        assert!(database.get(&id).unwrap().queued);
    }

    database
        .sign(&refresh(&facts, 2), &id, signature(2, 1, ACTION))
        .unwrap();
    database.reply(&read, &sent, &original).unwrap();
    assert!(database.get(&id).unwrap().queued);
    let merged = database.get(&id).unwrap().bundle.clone();
    assert_eq!(merged.to_file().signatures.len(), 2);
    facts.authorities.get_mut(&ROLE).unwrap().signers.pop();
    let read = refresh(&facts, 1);
    assert_eq!(
        read.current_file(&merged).signatures,
        file(1, &[1]).signatures
    );
    database.reply(&read, &merged, &original).unwrap();
    assert!(!database.get(&id).unwrap().queued);
}

#[tokio::test]
async fn a_new_signature_uploads_once_even_if_the_signer_later_leaves() {
    let application = council_app(genesis()).await;
    let uploads = Arc::new(AtomicUsize::new(0));
    let calls = uploads.clone();
    let stored = Arc::new(std::sync::Mutex::new(current(1, &[2])));
    let listed = stored.clone();
    let url = serve(Router::new().route(
        BUNDLES,
        get(move || async move { Json(vec![listed.lock().unwrap().clone()]) }).post(
            move |Json(upload): Json<BundleFile>| async move {
                calls.fetch_add(1, Ordering::SeqCst);
                *stored.lock().unwrap() = upload.clone();

                Json(upload)
            },
        ),
    ))
    .await;
    sync_with(&application, &url).await;
    let id = application
        .overview(COUNCIL)
        .await
        .unwrap()
        .bundles
        .remove(0)
        .bundle_id;
    assert_eq!(uploads.load(Ordering::SeqCst), 0);
    application
        .sign(COUNCIL, &id, signature(1, 1, ACTION))
        .await
        .unwrap();
    sync_with(&application, &url).await;
    assert_eq!(uploads.load(Ordering::SeqCst), 1);
    assert!(!application.store.lock().await.roles[&COUNCIL].held[&id].queued);
    sync_with(&application, &url).await;
    application
        .select_signer(&key(2).to_string())
        .await
        .unwrap();
    let rotated = serve_asm(council([2, 3])).await;
    application.config.write().unwrap().custom_strata_rpc_url = Some(rotated);

    for _ in 0..2 {
        let sync = sync_with(&application, &url).await;
        assert!(sync.sync_error.is_none() && sync.refused.is_empty());
        assert_eq!(uploads.load(Ordering::SeqCst), 1);
    }

    assert_eq!(first_bundle(&application).await.signatures.len(), 2);
}

#[test]
fn an_older_copy_with_every_signature_still_needs_an_upload() {
    let facts = AsmState::from_anchor(&genesis()).unwrap();
    let read = refresh(&facts, 1);
    let mut database = LocalDatabase::default();
    let mut copy = file(1, &[1]);
    let current = read.check(copy.clone()).unwrap().bundle;
    let id = database.merge(&read, current.clone(), false).unwrap();
    assert!(!database.get(&id).unwrap().queued);
    copy.created_at_unix_seconds -= 1;
    database
        .merge(&read, read.check(copy.clone()).unwrap().bundle, false)
        .unwrap();
    assert!(database.get(&id).unwrap().queued);
    database.reply(&read, &current, &copy.to_json()).unwrap();
    assert!(database.get(&id).unwrap().queued);
    database
        .reply(&read, &current, &current.to_file().to_json())
        .unwrap();
    assert!(!database.get(&id).unwrap().queued);
}

#[tokio::test]
async fn sign_in_uploads_only_missing_bundles_of_its_role() {
    use crate::application::orchestrator_client::CompleteOrchestratorAuthRequest;

    let uploads = Arc::new(AtomicUsize::new(0));
    let calls = uploads.clone();
    let history = vec![file(3, &[1]), file(4, &[2]), file(5, &[1, 2])];
    let url = serve(Router::new()
        .route("/", post(|| async { Json(json!({"result":{"cur_state":genesis()}})) }))
        .route("/api/v1/auth/verify", post(|| async {
            Json(json!({"token":"test","authority":"security_council","signer_pubkey":key(3).to_string(),"expires_at_unix_ms":u64::MAX}))
        }))
        .route("/api/v1/auth/logout", post(|| async { StatusCode::OK }))
        .route(BUNDLES, get(move || async move { Json(history) }).post(move |text: String| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move { text }
        }))).await;
    let application = app(&url, 1).await;
    orchestrator_auth::complete_auth(
        &url,
        CompleteOrchestratorAuthRequest {
            challenge_id: "challenge".into(),
            signer_pubkey: key(1).to_string(),
            signature_hex: "signature".into(),
            signature_format: "bitcoin-message".into(),
        },
    )
    .await
    .unwrap();
    assert!(orchestrator_auth::authenticated_client_for(&url, "strata_admin").is_err());
    let poll = || application.synchronize(COUNCIL, &url);

    for _ in 0..2 {
        application.signed_in(COUNCIL).await;
        let sync = poll().await;
        assert!(sync.sync_error.is_none() && sync.refused.is_empty());
        assert_eq!(
            application.overview(COUNCIL).await.unwrap().bundles.len(),
            3
        );
        assert_eq!(uploads.load(Ordering::SeqCst), 0);
    }

    application
        .create(COUNCIL, 1, ACTION.into(), signature(1, 1, ACTION))
        .await
        .unwrap();
    application
        .import_bundle(COUNCIL, &file(2, &[]).to_json())
        .await
        .unwrap();
    assert!(poll().await.sync_error.is_none());
    assert_eq!(uploads.load(Ordering::SeqCst), 2);
    application.signed_in(Authority::StrataAdmin).await;
    poll().await;
    assert_eq!(uploads.load(Ordering::SeqCst), 2);
    application.signed_in(COUNCIL).await;
    application.overview(COUNCIL).await.unwrap();
    assert_eq!(uploads.load(Ordering::SeqCst), 2);
    poll().await;
    assert_eq!(uploads.load(Ordering::SeqCst), 4);
    orchestrator_auth::logout().await.unwrap();
    let sync = poll().await;
    assert_eq!(sync.sync_error.unwrap().code, "signed_out");
    assert_eq!(
        application.overview(COUNCIL).await.unwrap().bundles.len(),
        5
    );
}

pub(super) async fn during_download<T>(
    application: &AsmAdminState,
    work: impl std::future::Future<Output = T>,
) -> T {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());

    tokio::select! {
        result = sync_with(application, &url) => panic!("Sync ended early: {result:?}"),
        result = async {
            let (_stream, _) = timeout(LOCAL_LIMIT, listener.accept()).await.unwrap().unwrap();

            work.await
        } => result,
    }
}

#[tokio::test]
async fn signer_selection_does_not_wait_for_an_asm_read() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let application = app(&format!("http://{}", listener.local_addr().unwrap()), 1).await;

    tokio::select! {
        result = application.overview(COUNCIL) => panic!("Read ended early: {result:?}"),
        () = async {
            let (_stream, _) = timeout(LOCAL_LIMIT, listener.accept()).await.unwrap().unwrap();
            timeout(LOCAL_LIMIT, application.select_signer(&key(2).to_string())).await.unwrap().unwrap();
        } => {}
    }
}

#[tokio::test]
async fn local_work_does_not_wait_for_a_download() {
    use strata_asm_common::{SectionState, SectionStateExt, Subprotocol};
    use strata_asm_proto_administration::AdministrationSubprotocol;

    let mut anchor = genesis();
    let mut admin = asm_admin_core::state::decode_admin(&anchor).unwrap();
    admin.enqueue(QueuedUpdate::new(
        7,
        UpdateAction::Defcon3(Defcon3Update),
        110,
    ));
    let section = anchor
        .sections
        .iter_mut()
        .find(|section| section.id == AdministrationSubprotocol::ID)
        .unwrap();
    *section = SectionState::from_state::<AdministrationSubprotocol>(&admin).unwrap();
    let application = council_app(anchor).await;
    let target = CancelTarget {
        update_id: 7,
        action_hex: ACTION.into(),
    };
    let action = application
        .prepare_cancel(COUNCIL, &target)
        .await
        .unwrap()
        .action_hex;
    let pending = current(2, &[2]);
    let id = application
        .import_bundle(COUNCIL, &pending.to_json())
        .await
        .unwrap()
        .bundle_id;

    during_download(&application, async {
        let text = file(4, &[2]).to_json();
        let (overview, sign, create, cancel, import, export) = tokio::join!(
            timeout(LOCAL_LIMIT, application.overview(COUNCIL)),
            timeout(
                LOCAL_LIMIT,
                application.sign(COUNCIL, &id, signature(1, 2, ACTION))
            ),
            timeout(
                LOCAL_LIMIT,
                application.create(COUNCIL, 3, ACTION.into(), signature(1, 3, ACTION))
            ),
            timeout(
                LOCAL_LIMIT,
                application.cancel(
                    COUNCIL,
                    &target,
                    1,
                    action.clone(),
                    signature(1, 1, &action)
                )
            ),
            timeout(LOCAL_LIMIT, application.import_bundle(COUNCIL, &text)),
            timeout(LOCAL_LIMIT, application.export_bundle(COUNCIL, &id)),
        );
        assert!(overview
            .unwrap()
            .unwrap()
            .bundles
            .iter()
            .any(|bundle| bundle.bundle_id == id));
        sign.unwrap().unwrap();
        create.unwrap().unwrap();
        cancel.unwrap().unwrap();
        import.unwrap().unwrap();
        export.unwrap().unwrap();
    })
    .await;
}

async fn during_upload(
    application: &AsmAdminState,
    status: StatusCode,
    work: impl std::future::Future<Output = ()>,
) -> (Sync, BundleFile) {
    let (uploads, mut received) = tokio::sync::mpsc::channel(1);
    let url = serve(Router::new().route(
        BUNDLES,
        get(|| async { "[]" }).post(move |Json(upload): Json<BundleFile>| async move {
            let (resume, wait) = tokio::sync::oneshot::channel();

            if uploads.send((upload.clone(), resume)).await.is_ok() {
                wait.await.unwrap();
            }

            (status, Json(upload))
        }),
    ))
    .await;
    let respond = async {
        let (sent, resume) = received.recv().await.unwrap();
        received.close();
        work.await;
        resume.send(()).unwrap();

        sent
    };

    timeout(LOCAL_LIMIT, async {
        tokio::join!(sync_with(application, &url), respond)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_late_reply_leaves_a_new_signature_for_the_next_upload() {
    for status in [StatusCode::OK, StatusCode::CONFLICT] {
        let application = council_app(genesis()).await;
        let id = application
            .import_bundle(COUNCIL, &current(1, &[2]).to_json())
            .await
            .unwrap()
            .bundle_id;
        let (sync, sent) = during_upload(&application, status, async {
            application
                .sign(COUNCIL, &id, signature(1, 1, ACTION))
                .await
                .unwrap();
        })
        .await;
        assert!(sync.sync_error.is_none());
        assert_eq!(
            sync.refused.len(),
            usize::from(status == StatusCode::CONFLICT)
        );
        assert_eq!(sent.signatures.len(), 1);
        assert!(application.store.lock().await.roles[&COUNCIL].held[&id].queued);

        let (sync, sent) = during_upload(&application, StatusCode::OK, async {}).await;
        assert!(sync.sync_error.is_none() && sync.refused.is_empty());
        assert_eq!(sent.signatures.len(), 2);

        for signature in file(1, &[1, 2]).signatures {
            assert!(sent.signatures.contains(&signature));
        }

        assert!(!application.store.lock().await.roles[&COUNCIL].held[&id].queued);
    }
}

#[tokio::test]
async fn a_returning_signer_was_not_in_the_upload() {
    let application = council_app(genesis()).await;
    let id = application
        .import_bundle(COUNCIL, &file(1, &[1, 2]).to_json())
        .await
        .unwrap()
        .bundle_id;
    let original = application.config().unwrap();
    let rotated = serve_asm(council([1, 3])).await;
    application.config.write().unwrap().custom_strata_rpc_url = Some(rotated);

    let (sync, sent) = during_upload(&application, StatusCode::OK, async {
        *application.config.write().unwrap() = original;
    })
    .await;
    assert_eq!(sent.signatures, file(1, &[1]).signatures);
    assert!(sync.sync_error.is_none());
    assert!(sync.refused.is_empty(), "{:?}", sync.refused);
    assert!(application.store.lock().await.roles[&COUNCIL].held[&id].queued);
}

#[tokio::test]
async fn sign_in_waits_for_an_upload_then_queues_all_held_bundles() {
    let application = council_app(genesis()).await;

    for number in [1, 2] {
        application
            .import_bundle(COUNCIL, &file(number, &[1]).to_json())
            .await
            .unwrap();
    }

    let sign_in = application.signed_in(COUNCIL);
    tokio::pin!(sign_in);
    let (sync, _) = during_upload(&application, StatusCode::OK, async {
        tokio::select! {
            biased;
            _ = &mut sign_in => panic!("Sign-in finished before the upload"),
            view = application.overview(COUNCIL) => assert_eq!(view.unwrap().bundles.len(), 2),
        }
    })
    .await;
    assert!(sync.sync_error.is_none());
    sign_in.await;
    assert!(application.store.lock().await.roles[&COUNCIL]
        .held
        .values()
        .all(|held| held.queued));
}

#[tokio::test]
async fn a_wallet_change_or_failed_asm_read_stops_the_merge() {
    let application = council_app(genesis()).await;
    let id = application
        .import_bundle(COUNCIL, &file(1, &[1]).to_json())
        .await
        .unwrap()
        .bundle_id;

    for change_wallet in [true, false] {
        let (sync, _) = during_upload(&application, StatusCode::OK, async {
            if change_wallet {
                application
                    .select_signer(&key(2).to_string())
                    .await
                    .unwrap();
            } else {
                application.config.write().unwrap().custom_strata_rpc_url = Some("invalid".into());
            }
        })
        .await;
        let error = sync.sync_error.unwrap();
        assert_eq!(error.code, "failed");
        assert!(error.message.contains(if change_wallet {
            "wallet changed"
        } else {
            "ASM unreachable"
        }));
        assert!(application.store.lock().await.roles[&COUNCIL].held[&id].queued);
    }
}
