use super::*;
use asm_admin_core::bundle::{BundleFile, SignatureFile, BUNDLE_TYPE, BUNDLE_VERSION};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use bitcoin::{
    secp256k1::{SecretKey, SECP256K1},
    Address, CompressedPublicKey, Network,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use ssz::Encode;
use strata_asm_txs_admin::{
    actions::{
        updates::{Defcon3Update, StrataSecurityCouncilMultisigUpdate},
        MultisigAction, UpdateAction,
    },
    signing_message::SigningMessage,
};
use tower::util::ServiceExt;

const FIRST_SECRET: &str = "0000000000000000000000000000000000000000000000000000000000000001";
const SECOND_SECRET: &str = "0000000000000000000000000000000000000000000000000000000000000002";
const THIRD_SECRET: &str = "0000000000000000000000000000000000000000000000000000000000000003";
const FIRST_PUBLIC: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

const NON_MEMBER_PUBLIC: &str =
    "03aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn test_state(rpc_url: &str, pool: Option<sqlx::PgPool>) -> AppState {
    AppState::new(
        crate::asm_admin::database::Database::new(pool),
        rpc_url.to_string(),
        120_000,
        240_000,
        bitcoin::Network::Regtest,
    )
}

fn test_app() -> Router {
    router(test_state("mock://asm-membership", None))
}

fn json_request(
    method: &str,
    uri: &str,
    body: Option<Value>,
    bearer: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }

    match body {
        Some(b) => builder
            .body(Body::from(serde_json::to_vec(&b).unwrap()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn response_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn sign_digest(secret_key_hex: &str, challenge_hex: &str) -> String {
    use bitcoin::secp256k1::{Message, Secp256k1, SecretKey};
    let sk_bytes = hex::decode(secret_key_hex).unwrap();
    let sk = SecretKey::from_slice(&sk_bytes).unwrap();
    let digest = hex::decode(challenge_hex).unwrap();
    let msg = Message::from_digest_slice(&digest).unwrap();
    let sig = Secp256k1::new().sign_ecdsa(&msg, &sk);
    hex::encode(sig.serialize_compact())
}

async fn login(app: Router, authority: &str) -> String {
    let req = json_request(
        "POST",
        "/api/v1/auth/challenge",
        Some(json!({ "authority": authority })),
        None,
    );
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let challenge = response_json(resp).await;
    let challenge_id = challenge["challenge_id"].as_str().unwrap();
    let challenge_hex = challenge["challenge_hex"].as_str().unwrap();
    let signature_hex = sign_digest(FIRST_SECRET, challenge_hex);

    let req = json_request(
        "POST",
        "/api/v1/auth/verify",
        Some(json!({
            "challenge_id": challenge_id,
            "signer_pubkey": FIRST_PUBLIC,
            "signature_hex": signature_hex,
            "signature_format": "p2wpkh-tx-binding"
        })),
        None,
    );
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = response_json(resp).await;
    body["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn test_auth_verify_non_member_rejected() {
    let app = test_app();
    let req = json_request(
        "POST",
        "/api/v1/auth/challenge",
        Some(json!({ "authority": "strata_admin" })),
        None,
    );
    let resp = app.clone().oneshot(req).await.unwrap();
    let challenge = response_json(resp).await;
    let req = json_request(
        "POST",
        "/api/v1/auth/verify",
        Some(json!({
            "challenge_id": challenge["challenge_id"],
            "signer_pubkey": NON_MEMBER_PUBLIC,
            "signature_hex": "00",
            "signature_format": "p2wpkh-tx-binding"
        })),
        None,
    );
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_auth_verify_signer_a_fixture_accepted() {
    let app = test_app();
    let token = login(app, "strata_admin").await;
    assert!(!token.is_empty());
}

/// The Payout Admin is the remaining authority with no ASM role upstream, and so the one this
/// invariant can still be stated with.
#[tokio::test]
async fn test_auth_verify_unmapped_authority_is_fail_closed() {
    let app = test_app();
    let req = json_request(
        "POST",
        "/api/v1/auth/challenge",
        Some(json!({ "authority": "payout_admin" })),
        None,
    );
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let challenge = response_json(resp).await;
    let challenge_id = challenge["challenge_id"].as_str().unwrap();
    let challenge_hex = challenge["challenge_hex"].as_str().unwrap();
    let signature_hex = sign_digest(FIRST_SECRET, challenge_hex);

    let req = json_request(
        "POST",
        "/api/v1/auth/verify",
        Some(json!({
            "challenge_id": challenge_id,
            "signer_pubkey": FIRST_PUBLIC,
            "signature_hex": signature_hex,
            "signature_format": "p2wpkh-tx-binding"
        })),
        None,
    );
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_auth_verify_fails_closed_when_rpc_unavailable() {
    let app = router(test_state("http://127.0.0.1:1", None));
    let req = json_request(
        "POST",
        "/api/v1/auth/challenge",
        Some(json!({ "authority": "strata_admin" })),
        None,
    );
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let challenge = response_json(resp).await;
    let challenge_id = challenge["challenge_id"].as_str().unwrap();
    let challenge_hex = challenge["challenge_hex"].as_str().unwrap();
    let signature_hex = sign_digest(FIRST_SECRET, challenge_hex);

    let req = json_request(
        "POST",
        "/api/v1/auth/verify",
        Some(json!({
            "challenge_id": challenge_id,
            "signer_pubkey": FIRST_PUBLIC,
            "signature_hex": signature_hex,
            "signature_format": "p2wpkh-tx-binding"
        })),
        None,
    );
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_expired_session_is_rejected() {
    let mut state = test_state("mock://asm-membership", None);
    state.auth_session_ttl_ms = 0;
    let app = router(state);
    let token = login(app.clone(), "strata_admin").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let req = json_request("GET", BUNDLES, None, Some(&token));
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

const DEFCON_THREE: MultisigAction = MultisigAction::Update(UpdateAction::Defcon3(Defcon3Update));

fn signed(action: MultisigAction, number: u64, secrets: &[&str]) -> BundleFile {
    let digest = SigningMessage::for_action(&action, number, Network::Regtest).compute_sighash();
    let signatures = secrets
        .iter()
        .map(|secret| SignatureFile {
            signer_pubkey: secret
                .parse::<SecretKey>()
                .unwrap()
                .public_key(SECP256K1)
                .to_string(),
            signature_hex: sign_digest(secret, &hex::encode(digest.0)),
        })
        .collect();

    BundleFile {
        bundle_type: BUNDLE_TYPE.into(),
        version: BUNDLE_VERSION,
        network: Network::Regtest,
        created_at_unix_seconds: 1,
        seq_no: number,
        action_hex: hex::encode(action.as_ssz_bytes()),
        signatures,
    }
}

async fn bundles(
    app: &Router,
    token: &str,
    file: Option<&BundleFile>,
    expected: StatusCode,
) -> Value {
    let method = if file.is_some() { "POST" } else { "GET" };
    let request = json_request(method, BUNDLES, file.map(|file| json!(file)), Some(token));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = response_json(response).await;
    assert_eq!(status, expected, "{body}");

    body
}

#[tokio::test]
async fn both_routes_require_an_asm_session() {
    let app = test_app();

    for method in ["GET", "POST"] {
        for bearer in [None, Some("invalid")] {
            let request = json_request(method, BUNDLES, None, bearer);
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response_json(response).await["errorCode"], "unauthorized");
        }
    }
}

#[tokio::test]
async fn invalid_files_are_final_refusals_and_upload_size_is_limited() {
    let app = test_app();
    let token = login(app.clone(), "security_council").await;
    let text = signed(DEFCON_THREE, 1, &[]).to_json();

    for body in [
        "not JSON".into(),
        json!([BUNDLE_TYPE, 1, "regtest", 0, 1, "010a", []]).to_string(),
        text.replace("[]", r#"[["00","00"]]"#),
        text.replacen('{', "{\"seqNo\":2,", 1),
        text.replacen('{', "{\"role\":\"security_council\",", 1),
        text.replace("regtest", "signet"),
        text.replace("010a", "ff"),
        text.replace(BUNDLE_TYPE, "other"),
        text.replace("\"version\": 1", "\"version\": 2"),
    ] {
        let mut request = json_request("POST", BUNDLES, None, Some(&token));
        *request.body_mut() = Body::from(body);
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response_json(response).await["errorCode"], "bad_request");
    }

    let mut request = json_request("POST", BUNDLES, None, Some(&token));
    *request.body_mut() = Body::from(" ".repeat(2 * 1024 * 1024 + 1));
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        response_json(response).await["errorCode"],
        "payload_too_large"
    );

    let mut request = json_request("POST", BUNDLES, None, Some(&token));
    *request.body_mut() = Body::from(vec![0xff]);
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_json(response).await["errorCode"], "bad_request");
    assert_eq!(bundles(&app, &token, None, StatusCode::OK).await, json!([]));
}

#[tokio::test]
async fn same_action_and_number_merge_in_either_order() {
    let first = signed(DEFCON_THREE, u64::MAX, &[FIRST_SECRET]);
    let mut second = signed(DEFCON_THREE, u64::MAX, &[SECOND_SECRET]);
    second.created_at_unix_seconds = 2;
    second.action_hex.make_ascii_uppercase();
    let mut expected = signed(DEFCON_THREE, u64::MAX, &[FIRST_SECRET, SECOND_SECRET]);
    expected.created_at_unix_seconds = 2;

    for (earlier, later) in [(&first, &second), (&second, &first)] {
        let app = test_app();
        let token = login(app.clone(), "security_council").await;
        bundles(&app, &token, Some(earlier), StatusCode::OK).await;

        for file in [later, earlier] {
            assert_eq!(
                bundles(&app, &token, Some(file), StatusCode::OK).await,
                json!(expected)
            );
        }

        assert_eq!(
            bundles(&app, &token, None, StatusCode::OK).await,
            json!([expected])
        );
    }
}

/// Serve genuine administration sections with changing Council membership.
fn asm_status(second_council_secret: &str) -> Value {
    use strata_asm_common::AsmSpec;
    use strata_asm_params::AsmParams;
    use strata_asm_spec::StrataAsmSpec;

    let example = include_str!("../../../scripts/asm-params.example.json").replace(
        "REPLACE_WITH_64_HEX_CHARS_FROM_getblockhash_101",
        &"00".repeat(32),
    );
    let mut params: Value = serde_json::from_str(&example).unwrap();
    let admin = &mut params["subprotocols"][0]["Admin"];
    let address = |secret: &str| {
        let key = secret.parse::<SecretKey>().unwrap().public_key(SECP256K1);

        Address::p2wpkh(&CompressedPublicKey(key), Network::Regtest).to_string()
    };
    admin["strata_administrator"]["signers"] =
        json!([address(FIRST_SECRET), address(THIRD_SECRET)]);
    admin["strata_security_council"]["signers"] =
        json!([address(FIRST_SECRET), address(second_council_secret)]);
    let params: AsmParams = serde_json::from_value(params).unwrap();
    let anchor = StrataAsmSpec.construct_genesis_state(&params);

    json!({"jsonrpc":"2.0", "id":1, "result":{"cur_state":anchor}})
}

async fn bundle_flow(pool: Option<sqlx::PgPool>) {
    use std::num::NonZeroU8;
    use strata_asm_admin_threshold_sig::ThresholdConfigUpdate;

    let (status, current) = tokio::sync::watch::channel(asm_status(SECOND_SECRET));
    let rpc = Router::new().route(
        "/",
        post(move || async move { ([("connection", "close")], Json(current.borrow().clone())) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, rpc).await.unwrap() });
    let app = router(test_state(&url, pool));
    let council = login(app.clone(), "security_council").await;
    let admin = login(app.clone(), "strata_admin").await;
    let first = signed(DEFCON_THREE, 42, &[FIRST_SECRET]);
    let second = signed(DEFCON_THREE, 42, &[SECOND_SECRET]);
    let expected = signed(DEFCON_THREE, 42, &[FIRST_SECRET, SECOND_SECRET]);
    let (left, right) = tokio::join!(
        bundles(&app, &council, Some(&first), StatusCode::OK),
        bundles(&app, &council, Some(&second), StatusCode::OK)
    );
    assert!(left == json!(expected) || right == json!(expected));
    assert_eq!(
        bundles(&app, &council, None, StatusCode::OK).await,
        json!([expected])
    );
    assert_eq!(bundles(&app, &admin, None, StatusCode::OK).await, json!([]));

    let update =
        ThresholdConfigUpdate::try_new(vec![], vec![], NonZeroU8::new(2).unwrap()).unwrap();
    let rotation = signed(
        MultisigAction::Update(UpdateAction::StrataSecurityCouncilMultisig(
            StrataSecurityCouncilMultisigUpdate::new(update),
        )),
        42,
        &[THIRD_SECRET],
    );
    let missing = json!({"error":"not found","errorCode":"not_found"});
    assert_eq!(
        bundles(&app, &council, Some(&rotation), StatusCode::NOT_FOUND).await,
        missing
    );
    assert_eq!(
        bundles(&app, &admin, Some(&rotation), StatusCode::OK).await,
        json!(rotation)
    );
    assert_eq!(
        bundles(&app, &council, Some(&rotation), StatusCode::NOT_FOUND).await,
        missing
    );
    assert_eq!(
        bundles(&app, &admin, Some(&first), StatusCode::NOT_FOUND).await,
        missing
    );
    assert_eq!(
        bundles(&app, &admin, None, StatusCode::OK).await,
        json!([rotation])
    );
    assert_eq!(
        bundles(&app, &council, None, StatusCode::OK).await,
        json!([expected])
    );

    // A valid Administrator key and a Council signature for another number both drop out.
    let mut invalid = signed(DEFCON_THREE, 0, &[THIRD_SECRET]);
    invalid.signatures.extend(first.signatures.clone());
    let unsigned = signed(DEFCON_THREE, 0, &[]);
    assert_eq!(
        bundles(&app, &council, Some(&invalid), StatusCode::OK).await,
        json!(unsigned)
    );

    status.send_replace(asm_status(THIRD_SECRET));
    let new = signed(DEFCON_THREE, 42, &[THIRD_SECRET]);
    let merged = bundles(&app, &council, Some(&new), StatusCode::OK).await;
    assert_eq!(merged["signatures"].as_array().unwrap().len(), 3);

    for signature in expected.signatures.iter().chain(&new.signatures) {
        assert!(merged["signatures"]
            .as_array()
            .unwrap()
            .contains(&json!(signature)));
    }

    let departed = signed(DEFCON_THREE, 0, &[SECOND_SECRET]);
    assert_eq!(
        bundles(&app, &council, Some(&departed), StatusCode::OK).await,
        json!(unsigned)
    );
    server.abort();
    let _ = server.await;
    assert_eq!(
        bundles(
            &app,
            &council,
            Some(&first),
            StatusCode::SERVICE_UNAVAILABLE
        )
        .await["errorCode"],
        "unavailable"
    );
    assert_eq!(
        bundles(&app, &council, Some(&rotation), StatusCode::NOT_FOUND).await,
        missing
    );
    let mut wrong_network = first;
    wrong_network.network = Network::Signet;
    bundles(
        &app,
        &council,
        Some(&wrong_network),
        StatusCode::BAD_REQUEST,
    )
    .await;

    let list = bundles(&app, &council, None, StatusCode::OK).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(list.as_array().unwrap().contains(&merged));
    assert!(list.as_array().unwrap().contains(&json!(unsigned)));
}

#[tokio::test]
async fn concurrent_uploads_role_separation_and_rotation() {
    bundle_flow(None).await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn postgres_concurrent_uploads_role_separation_rotation_and_damaged_rows() {
    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    sqlx::query("DELETE FROM asm_admin_bundles")
        .execute(&pool)
        .await
        .unwrap();
    bundle_flow(Some(pool.clone())).await;

    let app = router(test_state("mock://asm-membership", Some(pool.clone())));
    let token = login(app.clone(), "security_council").await;
    let file = signed(DEFCON_THREE, 42, &[FIRST_SECRET]);
    let mut damaged = file.clone();
    damaged.signatures[0].signature_hex = "00".into();

    for body in [damaged.to_json(), "broken".to_string()] {
        sqlx::query("UPDATE asm_admin_bundles SET body = $1 WHERE role = $2")
            .bind(body)
            .bind(strata_asm_admin_types::Role::StrataSecurityCouncil.name())
            .execute(&pool)
            .await
            .unwrap();

        for upload in [None, Some(&file)] {
            let error = bundles(&app, &token, upload, StatusCode::INTERNAL_SERVER_ERROR).await;
            assert_eq!(error["errorCode"], "internal_error");
        }
    }
}

#[tokio::test]
async fn a_misfiled_bundle_is_never_returned_or_overwritten() {
    use crate::asm_admin::database::Database;
    use strata_asm_admin_types::Role;

    let state = test_state("mock://asm-membership", None);
    let Database::Memory(rows) = &state.database else {
        unreachable!()
    };
    let app = router(state.clone());
    let council = login(app.clone(), "security_council").await;
    let admin = login(app.clone(), "strata_admin").await;
    let file = signed(DEFCON_THREE, 42, &[FIRST_SECRET]);
    bundles(&app, &council, Some(&file), StatusCode::OK).await;
    rows.lock().await.values_mut().next().unwrap().0 = Role::StrataAdministrator.name().into();

    for (token, upload) in [(&admin, None), (&council, Some(&file))] {
        let error = bundles(&app, token, upload, StatusCode::INTERNAL_SERVER_ERROR).await;
        assert_eq!(
            error,
            json!({"error":"internal error", "errorCode":"internal_error"})
        );
    }
}

#[tokio::test]
async fn storage_failure_is_retryable_on_both_routes() {
    let pool = sqlx::PgPool::connect_lazy("postgres://localhost").unwrap();
    pool.close().await;
    let app = router(test_state("mock://asm-membership", Some(pool)));
    let token = login(app.clone(), "security_council").await;
    let file = signed(DEFCON_THREE, 1, &[]);

    for upload in [None, Some(&file)] {
        let error = bundles(&app, &token, upload, StatusCode::INTERNAL_SERVER_ERROR).await;
        assert_eq!(error["errorCode"], "internal_error");
    }
}
