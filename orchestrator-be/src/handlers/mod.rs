use crate::state::AppState;
use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, patch, post},
    Json, Router,
};
use serde_json::{json, Value};

pub mod auth;
pub mod auth_session;
pub mod proposals;

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn ready(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    state
        .btc_client
        .estimate_fee_rate_sats_per_vb(1)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(json!({ "status": "ready" })))
}

pub fn router(state: AppState) -> Router {
    let r = Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        // Auth
        .route("/auth/challenge", post(auth::auth_challenge))
        .route("/auth/verify", post(auth::auth_verify))
        .route("/auth/logout", post(auth::auth_logout))
        // Proposals
        .route("/proposals/next-seq-no", get(proposals::get_next_seq_no))
        .route("/proposals", get(proposals::list_proposals))
        .route("/proposals", post(proposals::create_proposal))
        .route("/proposals/:action_id", get(proposals::get_proposal))
        .route("/proposals/:action_id", patch(proposals::patch_proposal))
        .route(
            "/proposals/:action_id/approve",
            post(proposals::approve_action),
        )
        .route(
            "/proposals/:action_id/broadcast/claim",
            post(proposals::claim_broadcast),
        )
        .route(
            "/proposals/:action_id/broadcast",
            patch(proposals::report_broadcast_progress),
        )
        .route(
            "/proposals/:action_id/broadcast/attempts",
            post(proposals::register_broadcast_attempt),
        )
        .route(
            "/proposals/:action_id/broadcast/attempts/check",
            get(proposals::check_broadcast_attempt),
        )
        .route(
            "/proposals/:action_id/cancel",
            post(proposals::create_cancel_proposal),
        )
        .route(
            "/proposals/:action_id/cancel-target-status",
            get(proposals::get_cancel_target_status),
        );

    r.with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use tower::util::ServiceExt;

    const SIGNER_A_SK: &str = "0000000000000000000000000000000000000000000000000000000000000001";
    const SIGNER_B_SK: &str = "0000000000000000000000000000000000000000000000000000000000000002";
    const SIGNER_A_PK: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

    fn signer_b_pk() -> String {
        use bitcoin::secp256k1::{PublicKey, Secp256k1, SecretKey};
        let mut sk_bytes = [0u8; 32];
        sk_bytes[31] = 2;
        let sk = SecretKey::from_slice(&sk_bytes).expect("valid test key");
        hex::encode(PublicKey::from_secret_key(&Secp256k1::new(), &sk).serialize())
    }
    const NON_MEMBER_PK: &str =
        "03aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn test_app_with_rpc_url(rpc_url: &str) -> Router {
        test_app_with(rpc_url, 240_000, 7)
    }

    fn test_app_with(rpc_url: &str, auth_session_ttl_ms: u64, proposal_expiry_days: u64) -> Router {
        let repo = Arc::new(crate::infrastructure::memory_repo::InMemoryProposalRepository::new());
        test_app_on(repo, rpc_url, auth_session_ttl_ms, proposal_expiry_days)
    }

    /// An app over `repo`, so two apps with different expiry windows can share one proposal.
    fn test_app_on(
        repo: Arc<crate::infrastructure::memory_repo::InMemoryProposalRepository>,
        rpc_url: &str,
        auth_session_ttl_ms: u64,
        proposal_expiry_days: u64,
    ) -> Router {
        use crate::infrastructure::bitcoin_rpc::HttpBitcoinRpcClient;

        let btc_client = Arc::new(HttpBitcoinRpcClient::new(
            "http://127.0.0.1:18443",
            "user",
            "pass",
        ));
        router(AppState::new(
            repo,
            rpc_url.to_string(),
            120_000,
            auth_session_ttl_ms,
            btc_client,
            proposal_expiry_days,
            bitcoin::Network::Regtest,
        ))
    }

    fn test_app() -> Router {
        test_app_with_rpc_url("mock://asm-membership")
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

    fn create_action_body(action_hex: &str, signer: &str, secret_key: &str) -> Value {
        json!({
            "seq_no": 1,
            "action_hex": action_hex,
            "signer_pubkey": signer,
            "signature_hex": sign_action(action_hex, 1, secret_key)
        })
    }

    fn create_body() -> Value {
        create_action_body(
            &crate::infrastructure::action_codec::test_fixture_action_hex(),
            SIGNER_A_PK,
            SIGNER_A_SK,
        )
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

    fn sign_action(action_hex: &str, seq_no: u64, secret_key: &str) -> String {
        use crate::infrastructure::action_codec::decode_multisig_action_hex;
        use strata_asm_txs_admin::signing_message::SigningMessage;

        let action = decode_multisig_action_hex(action_hex).unwrap();
        let sighash = SigningMessage::for_action(&action, seq_no, bitcoin::Network::Regtest)
            .compute_sighash();

        sign_digest(secret_key, &hex::encode(sighash.0))
    }

    fn signer_b_approval(proposal: &Value) -> Value {
        json!({
            "signer_pubkey": signer_b_pk(),
            "signature_hex": sign_action(
                proposal["action_hex"].as_str().unwrap(),
                proposal["seq_no"].as_u64().unwrap(),
                SIGNER_B_SK
            )
        })
    }

    async fn login(app: Router, signer_sk: &str, signer_pk: &str) -> String {
        let req = json_request(
            "POST",
            "/auth/challenge",
            Some(json!({ "authority": "strata_admin" })),
            None,
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let challenge = response_json(resp).await;
        let challenge_id = challenge["challenge_id"].as_str().unwrap();
        let challenge_hex = challenge["challenge_hex"].as_str().unwrap();
        let signature_hex = sign_digest(signer_sk, challenge_hex);

        let req = json_request(
            "POST",
            "/auth/verify",
            Some(json!({
                "challenge_id": challenge_id,
                "signer_pubkey": signer_pk,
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
            "/auth/challenge",
            Some(json!({ "authority": "strata_admin" })),
            None,
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        let challenge = response_json(resp).await;
        let req = json_request(
            "POST",
            "/auth/verify",
            Some(json!({
                "challenge_id": challenge["challenge_id"],
                "signer_pubkey": NON_MEMBER_PK,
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
        let token = login(app, SIGNER_A_SK, SIGNER_A_PK).await;
        assert!(!token.is_empty());
    }

    /// The Payout Admin is the remaining authority with no ASM role upstream, and so the one this
    /// invariant can still be stated with.
    #[tokio::test]
    async fn test_auth_verify_unmapped_authority_is_fail_closed() {
        let app = test_app();
        let req = json_request(
            "POST",
            "/auth/challenge",
            Some(json!({ "authority": "payout_admin" })),
            None,
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let challenge = response_json(resp).await;
        let challenge_id = challenge["challenge_id"].as_str().unwrap();
        let challenge_hex = challenge["challenge_hex"].as_str().unwrap();
        let signature_hex = sign_digest(SIGNER_A_SK, challenge_hex);

        let req = json_request(
            "POST",
            "/auth/verify",
            Some(json!({
                "challenge_id": challenge_id,
                "signer_pubkey": SIGNER_A_PK,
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
        let app = test_app_with_rpc_url("http://127.0.0.1:1");
        let req = json_request(
            "POST",
            "/auth/challenge",
            Some(json!({ "authority": "strata_admin" })),
            None,
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let challenge = response_json(resp).await;
        let challenge_id = challenge["challenge_id"].as_str().unwrap();
        let challenge_hex = challenge["challenge_hex"].as_str().unwrap();
        let signature_hex = sign_digest(SIGNER_A_SK, challenge_hex);

        let req = json_request(
            "POST",
            "/auth/verify",
            Some(json!({
                "challenge_id": challenge_id,
                "signer_pubkey": SIGNER_A_PK,
                "signature_hex": signature_hex,
                "signature_format": "p2wpkh-tx-binding"
            })),
            None,
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_create_proposal_requires_bearer() {
        let app = test_app();
        let req = json_request("POST", "/proposals", Some(create_body()), None);
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn generic_create_rejects_cancel_actions() {
        use crate::infrastructure::action_codec::{cancel_action_hex, test_fixture_action_hex};

        let app = test_app();
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let cancel_hex = cancel_action_hex(&test_fixture_action_hex(), 0);
        let body = create_action_body(&cancel_hex, SIGNER_A_PK, SIGNER_A_SK);
        let request = json_request("POST", "/proposals", Some(body), Some(&token));
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(response_json(response).await["error"]
            .as_str()
            .unwrap()
            .contains("/proposals/:action_id/cancel"));

        let request = json_request("GET", "/proposals", None, Some(&token));
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response_json(response).await["proposals"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    /// Sessions stay time-bounded: once a Bearer token is past its expiry it is refused, whatever the TTL.
    #[tokio::test]
    async fn test_expired_session_is_rejected() {
        let app = test_app_with("mock://asm-membership", 0, 7);
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;

        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token));
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    /// AC 17: the Defcon 1 gate holds against a caller that never touches the UI. The second half —
    /// that nothing was persisted — is what the criterion actually asks for.
    #[tokio::test]
    async fn test_create_defcon_1_refused_for_a_non_council_session() {
        let app = test_app();
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;

        let body = create_action_body(
            &crate::infrastructure::action_codec::test_fixture_defcon_1_action_hex(),
            SIGNER_A_PK,
            SIGNER_A_SK,
        );
        let req = json_request("POST", "/proposals", Some(body), Some(&token));
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let req = json_request("GET", "/proposals", None, Some(&token));
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let listed = response_json(resp).await;
        assert!(listed["proposals"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_create_and_get_with_bearer() {
        let app = test_app();
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;

        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token));
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap().to_string();

        let req = json_request(
            "GET",
            &format!("/proposals/{action_id}"),
            None,
            Some(&token),
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    /// #551: every response carries the expiry the backend itself enforces, from the configured
    /// window, so a client never has to recompute it from a constant of its own.
    #[tokio::test]
    async fn test_responses_serve_expires_at_from_the_configured_window() {
        const EXPIRY_DAYS: i64 = 3;
        let app = test_app_with("mock://asm-membership", 240_000, EXPIRY_DAYS as u64);
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let window_ms = EXPIRY_DAYS * 24 * 3600 * 1000;

        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token));
        let created = response_json(app.clone().oneshot(req).await.unwrap()).await;
        let created_at = created["created_at"].as_i64().unwrap();
        assert_eq!(created["expires_at"].as_i64(), Some(created_at + window_ms));

        let action_id = created["action_id"].as_str().unwrap();
        let req = json_request(
            "GET",
            &format!("/proposals/{action_id}"),
            None,
            Some(&token),
        );
        let detail = response_json(app.clone().oneshot(req).await.unwrap()).await;
        assert_eq!(detail["expires_at"].as_i64(), Some(created_at + window_ms));

        let req = json_request("GET", "/proposals", None, Some(&token));
        let list = response_json(app.oneshot(req).await.unwrap()).await;
        assert_eq!(
            list["proposals"][0]["expires_at"].as_i64(),
            Some(created_at + window_ms)
        );
    }

    #[tokio::test]
    async fn test_create_signer_mismatch_rejected() {
        let app = test_app();
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let req = json_request(
            "POST",
            "/proposals",
            Some(create_action_body(
                &crate::infrastructure::action_codec::test_fixture_action_hex(),
                &signer_b_pk(),
                SIGNER_B_SK,
            )),
            Some(&token),
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_get_proposal_wrong_authority_is_indistinguishable_from_missing() {
        use crate::application::traits::ProposalRepository;
        use crate::domain::authority::Authority;
        use crate::domain::proposal::{
            ActionId, BroadcastStatus, Proposal, ProposalSignature, ProposalStatus,
        };
        use crate::infrastructure::memory_repo::InMemoryProposalRepository;

        let repo = Arc::new(InMemoryProposalRepository::new());
        let action_id = "cross_auth_action".to_string();
        repo.save_proposal(Proposal {
            action_id: ActionId(action_id.clone()),
            seq_no: 1,
            authority: Authority::AlpenAdmin,
            status: ProposalStatus::Pending,
            required_signatures: 2,
            action_hex: "deadbeef".to_string(),
            title: None,
            signatures: vec![ProposalSignature {
                signer_pubkey: SIGNER_A_PK.to_string(),
                signature_hex: "sig_a".to_string(),
            }],
            broadcast_status: BroadcastStatus::default(),
            commit_txid: None,
            reveal_txid: None,
            broadcast_error: None,
            target_action_id: None,
            activation_height: None,
            update_id_in_queue: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            broadcast_claimed_at: None,
            broadcast_attempts: Vec::new(),
        })
        .await
        .unwrap();

        let app = {
            use crate::infrastructure::bitcoin_rpc::HttpBitcoinRpcClient;

            let btc_client = Arc::new(HttpBitcoinRpcClient::new(
                "http://127.0.0.1:18443",
                "user",
                "pass",
            ));
            router(AppState::new(
                repo,
                "mock://asm-membership".to_string(),
                120_000,
                240_000,
                btc_client,
                7,
                bitcoin::Network::Regtest,
            ))
        };

        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let req = json_request(
            "GET",
            &format!("/proposals/{action_id}"),
            None,
            Some(&token),
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn test_approve_at_quorum_stays_pending_until_patch_approved() {
        let app = test_app();
        let token_a = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let signer_b = signer_b_pk();
        let token_b = login(app.clone(), SIGNER_B_SK, &signer_b).await;

        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token_a));
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap();

        let req = json_request(
            "POST",
            &format!("/proposals/{action_id}/approve"),
            Some(signer_b_approval(&created)),
            Some(&token_b),
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let approved_resp = response_json(resp).await;
        assert_eq!(approved_resp["status"], "pending");
        assert_eq!(approved_resp["signatures"].as_array().unwrap().len(), 2);

        let req = json_request(
            "PATCH",
            &format!("/proposals/{action_id}"),
            Some(json!({ "proposal_status": "approved" })),
            Some(&token_b),
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let patched = response_json(resp).await;
        assert_eq!(patched["status"], "approved");

        let req = json_request(
            "PATCH",
            &format!("/proposals/{action_id}"),
            Some(json!({ "proposal_status": "approved" })),
            Some(&token_a),
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(response_json(resp).await["status"], "approved");
    }

    /// Once the signing window has closed, an approval is refused and the proposal reads as
    /// expired, even when no read has persisted the transition yet.
    #[tokio::test]
    async fn test_approve_refused_once_the_window_has_closed() {
        // A zero-day window: the proposal is overdue as soon as it exists.
        let app = test_app_with("mock://asm-membership", 240_000, 0);
        let token_a = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let signer_b = signer_b_pk();
        let token_b = login(app.clone(), SIGNER_B_SK, &signer_b).await;
        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token_a));
        let created = response_json(app.clone().oneshot(req).await.unwrap()).await;
        let action_id = created["action_id"].as_str().unwrap();

        let req = json_request(
            "POST",
            &format!("/proposals/{action_id}/approve"),
            Some(signer_b_approval(&created)),
            Some(&token_b),
        );
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        let req = json_request(
            "GET",
            &format!("/proposals/{action_id}"),
            None,
            Some(&token_a),
        );
        let detail = response_json(app.oneshot(req).await.unwrap()).await;
        assert_eq!(detail["status"], "expired");
        assert_eq!(detail["signatures"].as_array().unwrap().len(), 1);
    }

    /// A proposal that reached quorum but was not approved inside its window expires (PRD
    /// §5.3.3); the transition is refused rather than taking it to `approved` late.
    #[tokio::test]
    async fn test_patch_approved_refused_once_the_window_has_closed() {
        let repo = Arc::new(crate::infrastructure::memory_repo::InMemoryProposalRepository::new());
        let open = test_app_on(repo.clone(), "mock://asm-membership", 240_000, 7);
        let token_a = login(open.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let signer_b = signer_b_pk();
        let token_b = login(open.clone(), SIGNER_B_SK, &signer_b).await;
        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token_a));
        let created = response_json(open.clone().oneshot(req).await.unwrap()).await;
        let action_id = created["action_id"].as_str().unwrap();
        let req = json_request(
            "POST",
            &format!("/proposals/{action_id}/approve"),
            Some(signer_b_approval(&created)),
            Some(&token_b),
        );
        assert_eq!(open.oneshot(req).await.unwrap().status(), StatusCode::OK);

        // The same proposal, read by a backend whose window has already closed on it.
        let closed = test_app_on(repo, "mock://asm-membership", 240_000, 0);
        let token = login(closed.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let req = json_request(
            "PATCH",
            &format!("/proposals/{action_id}"),
            Some(json!({ "proposal_status": "approved" })),
            Some(&token),
        );
        let resp = closed.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        let req = json_request(
            "GET",
            &format!("/proposals/{action_id}"),
            None,
            Some(&token),
        );
        let detail = response_json(closed.oneshot(req).await.unwrap()).await;
        assert_eq!(detail["status"], "expired");
    }

    #[tokio::test]
    async fn test_patch_approved_rejected_below_quorum() {
        let app = test_app();
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;

        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token));
        let resp = app.clone().oneshot(req).await.unwrap();
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap();

        let req = json_request(
            "PATCH",
            &format!("/proposals/{action_id}"),
            Some(json!({ "proposal_status": "approved" })),
            Some(&token),
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn test_approve_with_invalid_token_rejected() {
        let app = test_app();
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let req = json_request("POST", "/proposals", Some(create_body()), Some(&token));
        let resp = app.clone().oneshot(req).await.unwrap();
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap();

        let req = json_request(
            "POST",
            &format!("/proposals/{action_id}/approve"),
            Some(json!({
                "signer_pubkey": signer_b_pk(),
                "signature_hex": "sig_b"
            })),
            Some("invalid-token"),
        );
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    /// P-032 (floor): claim on a pending proposal (even at quorum) must return 409.
    #[tokio::test]
    async fn test_claim_broadcast_pending_proposal_returns_conflict() {
        let app = test_app();
        let token_a = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let signer_b = signer_b_pk();
        let token_b = login(app.clone(), SIGNER_B_SK, &signer_b).await;

        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                "/proposals",
                Some(create_body()),
                Some(&token_a),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap();

        // Signer B approves → quorum reached, still pending
        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/approve"),
                Some(signer_b_approval(&created)),
                Some(&token_b),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // Claim while still pending → 409
        let resp = app
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/broadcast/claim"),
                None,
                Some(&token_a),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
    }

    /// P-032 (floor): second claim on an approved proposal must return 409.
    #[tokio::test]
    async fn test_claim_broadcast_second_claim_returns_conflict() {
        let app = test_app();
        let token_a = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let signer_b = signer_b_pk();
        let token_b = login(app.clone(), SIGNER_B_SK, &signer_b).await;

        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                "/proposals",
                Some(create_body()),
                Some(&token_a),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap();

        // Reach quorum
        app.clone()
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/approve"),
                Some(signer_b_approval(&created)),
                Some(&token_b),
            ))
            .await
            .unwrap();

        // Transition to approved
        app.clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/proposals/{action_id}"),
                Some(json!({ "proposal_status": "approved" })),
                Some(&token_a),
            ))
            .await
            .unwrap();

        // First claim → 200
        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/broadcast/claim"),
                None,
                Some(&token_a),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // A fresh empty claim reads as in flight to every desktop, and the raw claim time
        // stays off the payload.
        let resp = app
            .clone()
            .oneshot(json_request(
                "GET",
                &format!("/proposals/{action_id}"),
                None,
                Some(&token_b),
            ))
            .await
            .unwrap();
        let body = response_json(resp).await;
        assert_eq!(body["broadcast_status"], "commit_broadcasted");
        assert_eq!(body["broadcast_claim_stale"], false);
        assert!(body.get("broadcast_claimed_at").is_none());

        // Second claim → 409
        let resp = app
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/broadcast/claim"),
                None,
                Some(&token_b),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
    }

    /// #605: a signer who did not send the pair in flight registers their own beside it; the
    /// payload lists both pairs and the row tracks the new one. A second one of theirs is refused.
    #[tokio::test]
    async fn test_another_signer_registers_their_own_pair() {
        let app = test_app();
        let token_a = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let signer_b = signer_b_pk();
        let token_b = login(app.clone(), SIGNER_B_SK, &signer_b).await;

        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                "/proposals",
                Some(create_body()),
                Some(&token_a),
            ))
            .await
            .unwrap();
        let created = response_json(resp).await;
        let action_id = created["action_id"].as_str().unwrap();
        app.clone()
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/approve"),
                Some(signer_b_approval(&created)),
                Some(&token_b),
            ))
            .await
            .unwrap();
        app.clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/proposals/{action_id}"),
                Some(json!({ "proposal_status": "approved" })),
                Some(&token_a),
            ))
            .await
            .unwrap();

        // Signer A claims and pre-registers its pair.
        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("/proposals/{action_id}/broadcast/claim"),
                None,
                Some(&token_a),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let (commit_a, reveal_a) = ("a".repeat(64), "b".repeat(64));
        let resp = app
            .clone()
            .oneshot(json_request(
                "PATCH",
                &format!("/proposals/{action_id}/broadcast"),
                Some(json!({
                    "broadcast_status": "commit_broadcasted",
                    "commit_txid": commit_a,
                    "reveal_txid": reveal_a,
                })),
                Some(&token_a),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // Asked before signing: A already has a pair on its way, B may send one.
        let check_uri = format!("/proposals/{action_id}/broadcast/attempts/check");
        for (token, expected) in [(&token_a, StatusCode::CONFLICT), (&token_b, StatusCode::OK)] {
            let resp = app
                .clone()
                .oneshot(json_request("GET", &check_uri, None, Some(token)))
                .await
                .unwrap();
            assert_eq!(resp.status(), expected);
        }

        // Signer B registers its own.
        let (commit_b, reveal_b) = ("c".repeat(64), "d".repeat(64));
        let attempts_uri = format!("/proposals/{action_id}/broadcast/attempts");
        let body_b = json!({ "commit_txid": commit_b, "reveal_txid": reveal_b });
        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                &attempts_uri,
                Some(body_b.clone()),
                Some(&token_b),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = response_json(resp).await;
        assert_eq!(body["broadcast_status"], "commit_broadcasted");
        assert_eq!(body["reveal_txid"], reveal_b);
        let attempts = body["broadcast_attempts"].as_array().unwrap();
        assert_eq!(attempts.len(), 2);
        assert_eq!(
            attempts[0]["broadcaster_pubkey"],
            SIGNER_A_PK.to_lowercase()
        );
        assert_eq!(attempts[1]["broadcaster_pubkey"], signer_b.to_lowercase());

        let resp = app
            .oneshot(json_request(
                "POST",
                &attempts_uri,
                Some(json!({ "commit_txid": "e".repeat(64), "reveal_txid": "f".repeat(64) })),
                Some(&token_b),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
    }

    /// P-023: error responses must include a machine-readable `errorCode` field.
    #[tokio::test]
    async fn test_error_response_includes_error_code() {
        let app = test_app();

        // 401 — unauthorized (no bearer)
        let resp = app
            .clone()
            .oneshot(json_request(
                "POST",
                "/proposals",
                Some(create_body()),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let body = response_json(resp).await;
        assert_eq!(body["errorCode"], "unauthorized");

        // 404 — not found
        let token = login(app.clone(), SIGNER_A_SK, SIGNER_A_PK).await;
        let resp = app
            .oneshot(json_request(
                "GET",
                "/proposals/nonexistent-id",
                None,
                Some(&token),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = response_json(resp).await;
        assert_eq!(body["errorCode"], "not_found");
    }
}
