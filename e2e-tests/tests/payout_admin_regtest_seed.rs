//! Docker regtest, Electrum and real coordinator (memory and Postgres), software test keys only.
//! Run from the repo root (Colima already running):
//! `export DOCKER_CONTEXT=colima; docker build -t payout-rt-electrs -f staging/Dockerfile.electrs . && cargo build -p orchestrator-be && PAYOUT_RT_SERVER="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"]+"/debug/server")')" cargo test -p alpen-multisig-e2e-tests --test payout_admin_regtest_seed -- --ignored --nocapture`
//! Owns only payout-rt-* containers and ports 18400..18403; removes services on unwind.
//! Game construction is copied/cut from payout-admin-reference's seeder/common/tools.
mod payout_admin_asm;
mod payout_admin_common;
use payout_admin_core::test_support::NACK_TIMELOCK;
mod payout_admin_tools;
use bitcoin::{
    consensus::encode::{deserialize_hex, serialize_hex},
    hashes::Hash,
    secp256k1::{Message, Secp256k1},
    sign_message::{signed_msg_hash, MessageSignature},
    OutPoint, Psbt,
};
use payout_admin_common::*;
use payout_admin_tools::*;

use payout_admin_core::{
    block_payouts_tx::{self, ConnectorRef},
    bundle::{BundleFile, BUNDLE_TYPE, BUNDLE_VERSION},
    report::{self, MinedBlock, MinedTx, Report, ReportVerdict},
    test_support::{change, fee_coin, fee_coin_at, sign_as, sign_fee, Fixture},
    wire, Deployment,
};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime},
};

async fn indexed(report: &Report, confirmations: u64) -> HashMap<bitcoin::Txid, MinedTx> {
    for _ in 0..120 {
        let height = electrum("blockchain.headers.subscribe", json!([]))
            .ok()
            .and_then(|response| response["height"].as_u64());
        let mut map = HashMap::new();
        report
            .fetch_transactions(&mut map, |id| {
                if let Ok(response) =
                    electrum("blockchain.transaction.get", json!([id.to_string(), true]))
                {
                    if let (Some(hex), Some(confirmations), Some(tip_height)) = (
                        response["hex"].as_str(),
                        response["confirmations"].as_u64(),
                        height,
                    ) {
                        if 0 < confirmations && confirmations <= tip_height + 1 {
                            return Ok::<_, ()>(Some(MinedTx::new(
                                deserialize_hex(hex).unwrap(),
                                Some(MinedBlock::new(
                                    tip_height + 1 - confirmations,
                                    confirmations,
                                )),
                            )));
                        }
                    }
                }
                Ok(None)
            })
            .unwrap();

        if 5 <= map.len()
            && map[&report.counterproof_ack_txid()]
                .block()
                .is_some_and(|block| block.confirmations() == confirmations)
        {
            return map;
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("Electrum did not index report with {confirmations} ACK confirmations");
}

/// The coordinator's copy of the PSBT with this transaction ID, from its list of bundles.
async fn held_psbt(deployment: &Deployment, token: &str, txid: bitcoin::Txid) -> Option<Psbt> {
    let files: Vec<BundleFile> =
        serde_json::from_value(api(wire::BUNDLES, token, None).await).unwrap();

    files
        .iter()
        .flat_map(|file| &file.psbts)
        .map(|text| block_payouts_tx::import_psbt(deployment, text).unwrap())
        .find(|psbt| psbt.unsigned_tx.compute_txid() == txid)
}

#[tokio::test]
async fn kit_asm_history_decodes_with_the_desktop_rpc_client() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let fixture = Fixture::new(3, 2);
    let expected = fixture.deployment().covenant().n_of_n();
    let server =
        tokio::spawn(async move { payout_admin_asm::serve(listener, &fixture).await.unwrap() });
    let bridge = desktop_app::infrastructure::asm_status_rpc::fetch_bridge_state(&url)
        .await
        .unwrap();
    assert_eq!(
        payout_admin_core::Deployment::history_keys(bridge.operators()).unwrap(),
        [expected]
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires Docker/Colima, payout-rt-electrs image and PAYOUT_RT_SERVER; see header command"]
async fn payout_admin_regtest_seed() {
    let started = Instant::now();
    let stack = Stack::start();
    let node = Node;
    let mut ready = false;
    for _ in 0..100 {
        if node.rpc("getblockchaininfo", json!([])).await.is_ok() {
            ready = true;
            break;
        }

        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(ready);
    call(&node, "createwallet", json!(["payout-rt"])).await;
    mine(&node, 110).await;
    stack.electrs();
    let fixture = Fixture::new(3, 2);
    let deployment = fixture.deployment();
    let n_of_n = n_of_n_keypair(&fixture, &deployment);
    let directory = std::env::temp_dir().join(format!("payout-rt-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let signers = directory.join("signers.toml");
    std::fs::write(&signers, fixture.roster_toml()).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let asm_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        payout_admin_asm::serve(listener, &Fixture::new(3, 2))
            .await
            .unwrap()
    });
    for postgres in [false, true] {
        let mut coins = Vec::new();
        for index in 0..2 {
            let coin = fee_coin(&fixture, 0, index, 100_000);
            let address =
                bitcoin::Address::from_script(&coin.txout().script_pubkey, deployment.network())
                    .unwrap();
            let id = call(&node, "sendtoaddress", json!([address.to_string(), 0.001])).await;
            let funded = call(&node, "getrawtransaction", json!([id, true])).await;
            let transaction: bitcoin::Transaction =
                deserialize_hex(funded["hex"].as_str().unwrap()).unwrap();
            let vout = transaction
                .output
                .iter()
                .position(|output| *output == coin.txout())
                .unwrap();
            let outpoint = OutPoint::new(transaction.compute_txid(), vout as u32);
            coins.push(fee_coin_at(&fixture, 0, index, 100_000, outpoint));
        }
        let coin = &coins[0];
        let (_, ack) = acked_game(&node, &fixture, &deployment, &n_of_n).await;
        let new = claim_and_contest(&node, &fixture, &deployment, &n_of_n).await;
        mine(&node, 1).await;
        let report = Report::from_value(
            json!({
                "version": 2, "network": "regtest", "contestTxids": [new.contest.compute_txid()],
                "counterproofAckTxid": ack.compute_txid(),
            }),
            bitcoin::Network::Regtest,
        )
        .unwrap();
        let young = report::verify_reports(
            &deployment,
            std::slice::from_ref(&report),
            &indexed(&report, 2).await,
            &HashMap::new(),
        )
        .remove(0);
        assert!(
            matches!(young.verdict(), ReportVerdict::Invalid(reason) if reason.contains("2 of the 6 confirmations"))
        );
        mine(&node, 4).await;
        let verified = report::verify_reports(
            &deployment,
            std::slice::from_ref(&report),
            &indexed(&report, 6).await,
            &HashMap::new(),
        )
        .remove(0);
        assert_eq!(
            verified.verdict(),
            &ReportVerdict::Valid,
            "{:?}",
            verified.verdict()
        );
        assert_eq!(
            verified.new_claim_admin_payout_outpoint().unwrap().txid,
            new.claim.compute_txid()
        );
        let _server = Coordinator::start(&signers, &asm_url, postgres).await;
        let mut tokens = Vec::new();
        for admin in 0..3 {
            let challenge = api(wire::CHALLENGE, "", Some(json!({}))).await;
            let nonce = challenge["nonce"].as_str().unwrap();
            let message = Message::from_digest(
                signed_msg_hash(&wire::sign_in_message("http://127.0.0.1:18403", nonce))
                    .to_byte_array(),
            );
            let signature = MessageSignature {
                signature: Secp256k1::new()
                    .sign_ecdsa_recoverable(&message, &fixture.admin_keypair(admin).secret_key()),
                compressed: true,
            }
            .to_base64();
            let response = api(
                wire::VERIFY,
                "",
                Some(json!({"nonce":nonce,"signature":signature})),
            )
            .await;
            assert_eq!(response["adminKey"], fixture.admin_xonly(admin).to_string());
            tokens.push(response["sessionToken"].as_str().unwrap().to_owned());
        }
        let claim = [ConnectorRef::new(
            verified.new_claim_admin_payout_outpoint().unwrap().txid,
        )];
        let unsigned = block_payouts_tx::build_psbt(
            &deployment,
            &claim,
            std::slice::from_ref(coin),
            &change(&fixture, 98_000),
        )
        .unwrap();
        // Another admin's bundle for the same claim: only the claim input overlaps.
        let competing = block_payouts_tx::build_psbt(
            &deployment,
            &claim,
            &coins[1..],
            &change(&fixture, 97_000),
        )
        .unwrap();
        assert_ne!(
            competing.unsigned_tx.input[1].previous_output,
            unsigned.unsigned_tx.input[1].previous_output
        );
        let bundle_file = |psbt: &Psbt| {
            serde_json::to_value(BundleFile {
                bundle_type: BUNDLE_TYPE.into(),
                version: BUNDLE_VERSION,
                network: deployment.network(),
                created_at: SystemTime::now(),
                psbts: vec![psbt.to_string()],
            })
            .unwrap()
        };
        let returned_psbt = |response: serde_json::Value| {
            let file: BundleFile = serde_json::from_value(response).unwrap();
            assert_eq!(file.psbts.len(), 1);

            block_payouts_tx::import_psbt(&deployment, &file.psbts[0]).unwrap()
        };
        let txid = unsigned.unsigned_tx.compute_txid();
        let competing_txid = competing.unsigned_tx.compute_txid();
        api(wire::BUNDLES, &tokens[2], Some(bundle_file(&competing))).await;

        let mut first = unsigned.clone();
        sign_fee(&fixture, &mut first, coin, 0);
        sign_as(&fixture, &deployment, &mut first, 0);
        let after_first =
            returned_psbt(api(wire::BUNDLES, &tokens[0], Some(bundle_file(&first))).await);
        let analysis = block_payouts_tx::analyze(&deployment, &after_first).unwrap();
        assert_eq!(analysis.admins_signed(), 1);
        assert_eq!(analysis.signatures_needed(), 2);
        assert!(!analysis.is_complete());

        // The second admin uploads a copy with only their own signature; the coordinator returns
        // the union with the first upload.
        let mut second = unsigned.clone();
        sign_as(&fixture, &deployment, &mut second, 1);
        let merged =
            returned_psbt(api(wire::BUNDLES, &tokens[1], Some(bundle_file(&second))).await);
        let analysis = block_payouts_tx::analyze(&deployment, &merged).unwrap();
        assert!(analysis.signed_by(0) && analysis.signed_by(1));
        assert_eq!(analysis.admins_signed(), 2);
        assert!(
            analysis.is_complete(),
            "the fee signature of the first upload is kept"
        );
        assert_eq!(
            held_psbt(&deployment, &tokens[2], txid).await,
            Some(merged.clone())
        );
        assert_eq!(
            held_psbt(&deployment, &tokens[2], competing_txid).await,
            Some(competing.clone())
        );

        // The fee coin claims 1,000 sat less than Bitcoin holds for it.
        let wrong_amount = fee_coin_at(&fixture, 0, 1, 99_000, coins[1].outpoint());
        let mismatched = block_payouts_tx::build_psbt(
            &deployment,
            &claim,
            &[wrong_amount],
            &change(&fixture, 96_000),
        )
        .unwrap();
        let (status, text) =
            api_status(wire::BUNDLES, &tokens[2], Some(bundle_file(&mismatched))).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{text}");
        assert!(text.contains("differs from Bitcoin"), "{text}");
        assert_eq!(
            held_psbt(
                &deployment,
                &tokens[2],
                mismatched.unsigned_tx.compute_txid()
            )
            .await,
            None
        );

        // The coordinator no longer broadcasts; an app does.
        let transaction = block_payouts_tx::finalize(&deployment, &merged).unwrap();
        call(
            &node,
            "sendrawtransaction",
            json!([serialize_hex(&transaction)]),
        )
        .await;
        assert!(call(&node, "getrawmempool", json!([]))
            .await
            .as_array()
            .unwrap()
            .contains(&json!(txid.to_string())));
        let block = call(
            &node,
            "generatetoaddress",
            json!([1, new_addr(&node).await]),
        )
        .await;
        let mined = call(
            &node,
            "getrawtransaction",
            json!([txid.to_string(), true, block[0]]),
        )
        .await;
        assert_eq!(mined["confirmations"], 1);

        // Both bundles stay while the transaction has fewer than 6 confirmations, and a valid
        // upload is still accepted.
        assert_eq!(
            held_psbt(&deployment, &tokens[2], txid).await,
            Some(merged.clone())
        );
        assert_eq!(
            held_psbt(&deployment, &tokens[2], competing_txid).await,
            Some(competing.clone())
        );
        assert_eq!(
            returned_psbt(api(wire::BUNDLES, &tokens[0], Some(bundle_file(&second))).await),
            merged
        );
        let listed = api(wire::BUNDLES, &tokens[2], None).await;
        assert_eq!(listed.as_array().unwrap().len(), 2);
        assert_eq!(api(wire::PAST, &tokens[2], None).await, json!([]));

        // At 6 confirmations both bundles ended: the confirmed transaction moves to Past, the
        // competing one (its claim input spent 6 deep) is dropped. The coordinator's worker
        // runs every 30 seconds.
        mine(&node, 5).await;
        let mut past = json!([]);
        for _ in 0..90 {
            past = api(wire::PAST, &tokens[1], None).await;

            if past.as_array().is_some_and(|entries| !entries.is_empty()) {
                break;
            }

            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let past: Vec<wire::PastTransaction> = serde_json::from_value(past).unwrap();
        assert_eq!(past.len(), 1, "{past:?}");
        assert_eq!(past[0].txid, txid);
        assert!(past[0].block_time.is_some());
        assert_eq!(api(wire::BUNDLES, &tokens[2], None).await, json!([]));

        // Reuploading a deleted bundle preserves its Past entry.
        assert_eq!(
            returned_psbt(api(wire::BUNDLES, &tokens[0], Some(bundle_file(&second))).await),
            second
        );
        let after: Vec<wire::PastTransaction> =
            serde_json::from_value(api(wire::PAST, &tokens[2], None).await).unwrap();
        assert_eq!(after, past);

        if postgres {
            let pool =
                sqlx::PgPool::connect("postgres://postgres:payout-test@127.0.0.1:18402/postgres")
                    .await
                    .unwrap();
            let past_rows: Vec<String> = sqlx::query_scalar("SELECT txid FROM payout_admin_past")
                .fetch_all(&pool)
                .await
                .unwrap();
            assert_eq!(past_rows, vec![txid.to_string()]);
            // The old per-transaction table is gone after the migrations.
            let old_table: Option<String> =
                sqlx::query_scalar("SELECT to_regclass('payout_admin_records')::text")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(old_table, None);
            pool.close().await;
        }

        eprintln!(
            "{} bundle sync passed",
            if postgres { "Postgres" } else { "memory" }
        );
    }
    std::fs::remove_dir_all(directory).unwrap();
    drop(stack);
    eprintln!("regtest runtime: {:?}", started.elapsed());
}
