use super::*;
use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use bitcoin::{
    psbt::Psbt,
    secp256k1::{Message, Secp256k1, SecretKey},
    sign_message::{signed_msg_hash, MessageSignature},
    Amount, Txid,
};
use http_body_util::BodyExt;
use payout_admin_core::{
    block_payouts_tx::analyze,
    bundle::{BUNDLE_LIFETIME, BUNDLE_TYPE, BUNDLE_VERSION, FINAL_CONFIRMATIONS},
    past::{ChainCheck, ChainFacts},
    test_support::{self, sign_as, Fixture, CREATED_SECONDS},
};
use std::sync::atomic::{AtomicBool, Ordering};
use tower::ServiceExt;

const ORIGIN: &str = "https://test.example";

/// Bitcoin as the coordinator's Electrum server reports it: spent outputs by outpoint, and chain
/// facts by transaction ID (unconfirmed when missing).
#[derive(Default)]
struct FakeBlockchain {
    outputs: tokio::sync::Mutex<HashMap<OutPoint, TxOut>>,
    facts: tokio::sync::Mutex<BTreeMap<Txid, ChainFacts>>,
    /// Every transaction whose facts the coordinator asked for, in order.
    asked: tokio::sync::Mutex<Vec<Txid>>,
    unreachable: AtomicBool,
}

#[async_trait]
impl blockchain::Blockchain for FakeBlockchain {
    async fn outputs(&self, outpoints: BTreeSet<OutPoint>) -> Result<HashMap<OutPoint, TxOut>> {
        if self.unreachable.load(Ordering::Relaxed) {
            return Err(AppError::Unavailable("connection refused".into()));
        }

        let known = self.outputs.lock().await;

        Ok(outpoints
            .into_iter()
            .filter_map(|outpoint| Some((outpoint, known.get(&outpoint)?.clone())))
            .collect())
    }

    async fn facts(&self, checks: Vec<ChainCheck>) -> Result<BTreeMap<Txid, ChainFacts>> {
        if self.unreachable.load(Ordering::Relaxed) {
            return Err(AppError::Unavailable("connection refused".into()));
        }

        let known = self.facts.lock().await;
        let mut asked = self.asked.lock().await;

        Ok(checks
            .into_iter()
            .map(|check| {
                asked.push(check.txid);

                (
                    check.txid,
                    known.get(&check.txid).copied().unwrap_or_default(),
                )
            })
            .collect())
    }
}

struct Setup {
    fixture: Fixture,
    service: Arc<Service>,
    blockchain: Arc<FakeBlockchain>,
    first: Psbt,
    second: Psbt,
}

fn setup() -> Setup {
    let test_support::Setup {
        fixture,
        deployment,
        single: first,
        pair: second,
        chain,
        ..
    } = test_support::setup();
    let blockchain = Arc::new(FakeBlockchain {
        outputs: tokio::sync::Mutex::new(chain),
        ..Default::default()
    });
    let service = Arc::new(Service {
        public_origin: ORIGIN.into(),
        deployment: tokio::sync::watch::channel(Arc::new(deployment)).0,
        database: Arc::new(database::InMemory::default()),
        blockchain: blockchain.clone(),
        auth: Default::default(),
        challenge_ttl: Duration::from_secs(120),
        session_ttl: Duration::from_secs(86400),
    });

    Setup {
        fixture,
        service,
        blockchain,
        first,
        second,
    }
}

impl Setup {
    fn signed(&self, psbt: &Psbt, admin: usize) -> Psbt {
        let mut psbt = psbt.clone();
        sign_as(&self.fixture, &self.service.deployment(), &mut psbt, admin);

        psbt
    }

    fn signers(&self, file: &BundleFile, txid: &bitcoin::Txid) -> Vec<usize> {
        file.psbts
            .iter()
            .map(|text| text.parse::<Psbt>().unwrap())
            .find(|psbt| psbt.unsigned_tx.compute_txid() == *txid)
            .map(|psbt| {
                analyze(&self.service.deployment(), &psbt)
                    .unwrap()
                    .signers()
            })
            .unwrap()
    }
}

fn file_of(psbts: &[&Psbt]) -> BundleFile {
    BundleFile {
        bundle_type: BUNDLE_TYPE.into(),
        version: BUNDLE_VERSION,
        network: bitcoin::Network::Regtest,
        created_at: unix_seconds::moment(CREATED_SECONDS).unwrap(),
        psbts: psbts.iter().map(ToString::to_string).collect(),
    }
}

fn now() -> SystemTime {
    unix_seconds::moment(CREATED_SECONDS + 60).unwrap()
}

#[tokio::test]
async fn a_valid_bundle_is_persisted_and_returned() {
    let setup = setup();
    let file = file_of(&[&setup.first, &setup.second]);
    let returned = setup.service.receive(file.clone(), now()).await.unwrap();

    assert_eq!(returned.psbts.len(), 2);
    assert_eq!(returned.created_at, file.created_at);
    assert_eq!(setup.service.list().await.unwrap(), vec![returned.clone()]);

    // The same copy again changes nothing.
    assert_eq!(setup.service.receive(file, now()).await.unwrap(), returned);
}

#[tokio::test]
async fn uploads_with_more_signatures_merge() {
    let setup = setup();
    let txid = setup.first.unsigned_tx.compute_txid();
    let by_first_admin = setup.signed(&setup.first, 0);
    let by_second_admin = setup.signed(&setup.first, 1);
    setup
        .service
        .receive(file_of(&[&by_first_admin, &setup.second]), now())
        .await
        .unwrap();
    let merged = setup
        .service
        .receive(file_of(&[&by_second_admin, &setup.second]), now())
        .await
        .unwrap();

    assert_eq!(setup.signers(&merged, &txid), vec![0, 1]);
    assert_eq!(setup.service.list().await.unwrap(), vec![merged]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_uploads_keep_every_signature() {
    let _guard = STORAGE_TEST.lock().await;

    for database in test_databases().await {
        let mut first = setup();
        let mut second = setup();
        Arc::get_mut(&mut first.service).unwrap().database = database.clone();
        Arc::get_mut(&mut second.service).unwrap().database = database;
        let txid = first.first.unsigned_tx.compute_txid();
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let upload = |service: Arc<Service>, file| {
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                service.receive(file, now()).await.unwrap();
            })
        };
        let first_upload = upload(
            first.service.clone(),
            file_of(&[&first.signed(&first.first, 0)]),
        );
        let second_upload = upload(
            second.service.clone(),
            file_of(&[&second.signed(&second.first, 1)]),
        );
        first_upload.await.unwrap();
        second_upload.await.unwrap();

        let stored = first.service.list().await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(first.signers(&stored[0], &txid), vec![0, 1]);
    }
}

#[tokio::test]
async fn a_later_timestamp_lengthens_and_an_earlier_one_never_shortens() {
    let setup = setup();
    let file = file_of(&[&setup.first]);
    setup.service.receive(file.clone(), now()).await.unwrap();
    let mut later = file.clone();
    later.created_at = now();
    let mut earlier = file.clone();
    earlier.created_at = SystemTime::UNIX_EPOCH;

    assert_eq!(
        setup
            .service
            .receive(later, now())
            .await
            .unwrap()
            .created_at,
        now()
    );
    assert_eq!(
        setup
            .service
            .receive(earlier, now())
            .await
            .unwrap()
            .created_at,
        now()
    );
}

#[tokio::test]
async fn an_expired_bundle_is_accepted_and_kept() {
    let setup = setup();
    let long_after = file_of(&[&setup.first]).created_at + 2 * BUNDLE_LIFETIME;
    setup
        .service
        .receive(file_of(&[&setup.first]), long_after)
        .await
        .unwrap();

    assert_eq!(setup.service.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn changed_spent_outputs_are_refused_and_the_stored_copy_stays() {
    let setup = setup();
    let stored = setup
        .service
        .receive(file_of(&[&setup.first]), now())
        .await
        .unwrap();
    // Same unsigned transaction, so the same bundle ID, but another amount for the fee input.
    let mut changed = setup.signed(&setup.first, 0);
    changed.inputs[1].witness_utxo.as_mut().unwrap().value = Amount::from_sat(60_000);

    assert!(matches!(
        setup.service.receive(file_of(&[&changed]), now()).await,
        Err(AppError::BadRequest(_))
    ));
    assert_eq!(setup.service.list().await.unwrap(), vec![stored]);
}

#[tokio::test]
async fn an_unreachable_or_unknowing_electrum_server_gives_a_retryable_error() {
    let setup = setup();
    setup.blockchain.unreachable.store(true, Ordering::Relaxed);

    assert!(matches!(
        setup.service.receive(file_of(&[&setup.first]), now()).await,
        Err(AppError::Unavailable(_))
    ));

    setup.blockchain.unreachable.store(false, Ordering::Relaxed);
    let fee_outpoint = setup.first.unsigned_tx.input[1].previous_output;
    setup.blockchain.outputs.lock().await.remove(&fee_outpoint);

    assert!(matches!(
        setup.service.receive(file_of(&[&setup.first]), now()).await,
        Err(AppError::Unavailable(_))
    ));
    assert!(setup.service.list().await.unwrap().is_empty());
}

async fn request(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: serde_json::Value,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");

    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }

    let result = app
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = result.status();
    let bytes = result.into_body().collect().await.unwrap().to_bytes();

    (status, serde_json::from_slice(&bytes).unwrap())
}

/// Signs the sign-in challenge with `secret` and returns the status and body of the verify call.
async fn sign_in(app: axum::Router, secret: &SecretKey) -> (StatusCode, serde_json::Value) {
    let (_, challenge) = request(
        app.clone(),
        "POST",
        CHALLENGE,
        serde_json::Value::Null,
        None,
    )
    .await;
    let nonce = challenge["nonce"].as_str().unwrap();
    let message =
        Message::from_digest_slice(signed_msg_hash(&sign_in_message(ORIGIN, nonce)).as_ref())
            .unwrap();
    let signature = MessageSignature::new(
        Secp256k1::new().sign_ecdsa_recoverable(&message, secret),
        true,
    )
    .to_base64();

    request(
        app,
        "POST",
        VERIFY,
        serde_json::json!({"nonce": nonce, "signature": signature}),
        None,
    )
    .await
}

#[tokio::test]
async fn bundle_routes_require_sign_in_and_answer_with_bundle_files() {
    let setup = setup();
    let app = handlers::router(setup.service.clone());
    let upload = serde_json::to_value(file_of(&[&setup.first])).unwrap();

    for (method, body) in [("GET", serde_json::Value::Null), ("POST", upload.clone())] {
        for token in [None, Some("zz")] {
            assert_eq!(
                request(app.clone(), method, BUNDLES, body.clone(), token)
                    .await
                    .0,
                StatusCode::UNAUTHORIZED
            );
        }
    }
    assert!(setup.service.list().await.unwrap().is_empty());

    let (status, verified) =
        sign_in(app.clone(), &setup.fixture.admin_keypair(0).secret_key()).await;
    assert_eq!(status, StatusCode::OK);
    let token = verified["sessionToken"].as_str().unwrap();

    let (status, returned) =
        request(app.clone(), "POST", BUNDLES, upload.clone(), Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(returned["type"], BUNDLE_TYPE);
    assert_eq!(returned["version"], BUNDLE_VERSION);
    assert_eq!(returned["network"], "regtest");
    assert_eq!(returned["psbts"], upload["psbts"]);
    assert!(returned["createdAtUnixSeconds"].is_u64());

    let second = serde_json::to_value(file_of(&[&setup.second])).unwrap();
    assert_eq!(
        request(app.clone(), "POST", BUNDLES, second, Some(token))
            .await
            .0,
        StatusCode::OK
    );
    let (status, listed) = request(
        app.clone(),
        "GET",
        BUNDLES,
        serde_json::Value::Null,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let listed: Vec<BundleFile> = serde_json::from_value(listed).unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&serde_json::from_value(returned).unwrap()));

    let mut changed = setup.first.clone();
    changed.inputs[1].witness_utxo.as_mut().unwrap().value = Amount::from_sat(60_000);
    let (status, refusal) = request(
        app.clone(),
        "POST",
        BUNDLES,
        serde_json::to_value(file_of(&[&changed])).unwrap(),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["errorCode"], "bad_request");

    setup.blockchain.unreachable.store(true, Ordering::Relaxed);
    let (status, refusal) =
        request(app.clone(), "POST", BUNDLES, upload.clone(), Some(token)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refusal["errorCode"], "unavailable");

    setup
        .service
        .auth
        .lock()
        .await
        .expire(&hex::decode(token).unwrap().try_into().unwrap());
    let (status, _) = request(app, "GET", BUNDLES, serde_json::Value::Null, Some(token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_challenge_signature_is_single_use() {
    let setup = setup();
    let app = handlers::router(setup.service.clone());
    let (_, challenge) = request(
        app.clone(),
        "POST",
        CHALLENGE,
        serde_json::Value::Null,
        None,
    )
    .await;
    let nonce = challenge["nonce"].as_str().unwrap();
    let message =
        Message::from_digest_slice(signed_msg_hash(&sign_in_message(ORIGIN, nonce)).as_ref())
            .unwrap();
    let signature = MessageSignature::new(
        Secp256k1::new()
            .sign_ecdsa_recoverable(&message, &setup.fixture.admin_keypair(0).secret_key()),
        true,
    )
    .to_base64();
    let body = serde_json::json!({"nonce": nonce, "signature": signature});

    assert_eq!(
        request(app.clone(), "POST", VERIFY, body.clone(), None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        request(app, "POST", VERIFY, body, None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn foreign_key_is_rejected() {
    let setup = setup();
    // Fixture key zero is shared: choose a secret not belonging to any fixture admin.
    let secret = SecretKey::from_slice(&[42; 32]).unwrap();
    assert_ne!(Fixture::new(1, 1).admin_keypair(0).secret_key(), secret);
    let (status, _) = sign_in(handlers::router(setup.service), &secret).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn failed_asm_refresh_keeps_the_previous_configuration() {
    let setup = setup();
    let before = setup.service.deployment.borrow().clone();
    let roster = payout_admin_core::SignerRoster::from_toml(&setup.fixture.roster_toml()).unwrap();
    // Port 1 refuses connections, so the ASM fetch fails.
    setup
        .service
        .refresh_deployment("http://127.0.0.1:1", &roster)
        .await;
    assert!(Arc::ptr_eq(&before, &setup.service.deployment.borrow()));
}

// These tests share the optional PostgreSQL tables.
static STORAGE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The in-memory store, and PostgreSQL with emptied tables when `TEST_DATABASE_URL` is set.
async fn test_databases() -> Vec<Arc<dyn Database>> {
    let mut databases: Vec<Arc<dyn Database>> = vec![Arc::new(database::InMemory::default())];

    if let Ok(url) = std::env::var("TEST_DATABASE_URL") {
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        for table in ["payout_admin_bundles", "payout_admin_past"] {
            sqlx::query(&format!("DELETE FROM {table}"))
                .execute(&pool)
                .await
                .unwrap();
        }
        let old_table: Option<String> =
            sqlx::query_scalar("SELECT to_regclass('payout_admin_records')::text")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(old_table, None);
        databases.push(Arc::new(database::Postgres(pool)));
    }

    databases
}

#[tokio::test]
async fn cleanup_deletes_only_bundles_with_the_classified_timestamp() {
    let _guard = STORAGE_TEST.lock().await;

    for database in test_databases().await {
        let mut setup = setup();
        Arc::get_mut(&mut setup.service).unwrap().database = database.clone();
        let mut renewed = file_of(&[&setup.first]);
        let expired = renewed.created_at + BUNDLE_LIFETIME;
        let unchanged = file_of(&[&setup.second]);
        setup.service.receive(renewed.clone(), now()).await.unwrap();
        setup
            .service
            .receive(unchanged.clone(), now())
            .await
            .unwrap();
        // The list holds every stored bundle, ordered by bundle ID.
        let listed = database.list().await.unwrap();
        let mut stored = vec![renewed.clone(), unchanged];
        stored.sort_by_key(|file| BundleId::from_txids(file.txids()));
        assert_eq!(listed, stored);
        let mut classified = database::Classified::new();

        for file in listed {
            let bundle = StoredBundle::from_file(&file).unwrap();
            let status = bundle.classify(expired, |_| PsbtFacts::default());
            assert!(status.ended);
            classified.insert(bundle.id(), (file.created_at, status));
        }

        renewed.created_at = expired;
        setup
            .service
            .receive(renewed.clone(), expired)
            .await
            .unwrap();
        setup
            .service
            .receive(file_of(&[&setup.signed(&setup.second, 0)]), expired)
            .await
            .unwrap();
        database.end(&classified, &BTreeMap::new()).await.unwrap();
        assert_eq!(database.list().await.unwrap(), vec![renewed.clone()]);
        setup.service.delete_ended(expired).await.unwrap();
        assert_eq!(database.list().await.unwrap(), vec![renewed]);
    }
}

const DEEP: ChainFacts = ChainFacts {
    confirmations: FINAL_CONFIRMATIONS,
    conflict_confirmations: 0,
    block_time: None,
};

fn confirmations(confirmations: u64) -> ChainFacts {
    ChainFacts {
        confirmations,
        ..ChainFacts::default()
    }
}

#[tokio::test]
async fn an_ended_bundle_is_deleted_and_its_deep_transactions_move_to_past() {
    let setup = setup();
    let first = setup.first.unsigned_tx.compute_txid();
    let second = setup.second.unsigned_tx.compute_txid();
    setup
        .service
        .receive(file_of(&[&setup.first, &setup.second]), now())
        .await
        .unwrap();
    let block_time = unix_seconds::moment(CREATED_SECONDS + 600).unwrap();
    setup.blockchain.facts.lock().await.extend([
        (
            first,
            ChainFacts {
                block_time: Some(block_time),
                ..DEEP
            },
        ),
        (second, confirmations(FINAL_CONFIRMATIONS - 1)),
    ]);

    // Cleanup needs confirmation facts even when the parent outputs are unavailable.
    setup.blockchain.outputs.lock().await.clear();

    // One transaction is not final yet: the bundle stays.
    setup.service.delete_ended(now()).await.unwrap();
    assert_eq!(setup.service.list().await.unwrap().len(), 1);
    assert!(setup.service.past().await.unwrap().is_empty());

    // The other transaction lost its input to a confirmed spend 6 deep: the bundle ended.
    setup.blockchain.facts.lock().await.insert(
        second,
        ChainFacts {
            conflict_confirmations: FINAL_CONFIRMATIONS,
            ..ChainFacts::default()
        },
    );
    setup.service.delete_ended(now()).await.unwrap();
    assert!(setup.service.list().await.unwrap().is_empty());
    assert_eq!(
        setup.service.past().await.unwrap(),
        vec![PastTransaction {
            txid: first,
            block_time: Some(block_time),
        }]
    );

    // Both passes checked the transaction while its bundle held it outside Past.
    let asked = setup.blockchain.asked.lock().await.clone();
    assert_eq!(asked.iter().filter(|txid| **txid == first).count(), 2);
}

#[tokio::test]
async fn an_expired_bundle_stays_while_a_transaction_confirms() {
    let setup = setup();
    let first = setup.first.unsigned_tx.compute_txid();
    setup
        .service
        .receive(file_of(&[&setup.first, &setup.second]), now())
        .await
        .unwrap();
    let expired = file_of(&[&setup.first]).created_at + BUNDLE_LIFETIME;
    setup
        .blockchain
        .facts
        .lock()
        .await
        .insert(first, confirmations(1));

    setup.service.delete_ended(expired).await.unwrap();
    assert_eq!(setup.service.list().await.unwrap().len(), 1);

    // The confirming transaction reaches 6 confirmations; the unconfirmed one is dropped.
    setup.blockchain.facts.lock().await.insert(first, DEEP);
    setup.service.delete_ended(expired).await.unwrap();
    assert!(setup.service.list().await.unwrap().is_empty());
    let past: Vec<Txid> = setup
        .service
        .past()
        .await
        .unwrap()
        .iter()
        .map(|entry| entry.txid)
        .collect();
    assert_eq!(past, vec![first]);

    // An expired bundle without a confirming transaction is deleted at once, and nothing moves.
    setup
        .service
        .receive(file_of(&[&setup.second]), now())
        .await
        .unwrap();
    setup.service.delete_ended(expired).await.unwrap();
    assert!(setup.service.list().await.unwrap().is_empty());
    assert_eq!(setup.service.past().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_returning_upload_is_stored_until_cleanup_and_its_transaction_stays_in_past() {
    let _guard = STORAGE_TEST.lock().await;

    for database in test_databases().await {
        let mut setup = setup();
        Arc::get_mut(&mut setup.service).unwrap().database = database;
        let upload = file_of(&[&setup.signed(&setup.first, 0)]);
        setup.service.receive(upload.clone(), now()).await.unwrap();
        setup
            .blockchain
            .facts
            .lock()
            .await
            .insert(setup.first.unsigned_tx.compute_txid(), DEEP);
        setup.service.delete_ended(now()).await.unwrap();
        assert!(setup.service.list().await.unwrap().is_empty());

        let past = setup.service.past().await.unwrap();
        let again = file_of(&[&setup.signed(&setup.first, 1)]);
        setup.service.receive(again.clone(), now()).await.unwrap();
        assert_eq!(setup.service.list().await.unwrap(), [again]);
        assert_eq!(setup.service.past().await.unwrap(), past);
        setup.blockchain.asked.lock().await.clear();
        setup.service.delete_ended(now()).await.unwrap();
        assert!(setup.service.list().await.unwrap().is_empty());
        assert_eq!(setup.service.past().await.unwrap(), past);
        assert!(setup.blockchain.asked.lock().await.is_empty());

        // A bundle without a transaction in Past is stored as usual.
        setup
            .service
            .receive(file_of(&[&setup.second]), now())
            .await
            .unwrap();
        assert_eq!(setup.service.list().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn an_upload_with_some_transactions_in_past_is_stored() {
    let setup = setup();
    let first = setup.first.unsigned_tx.compute_txid();
    let second = setup.second.unsigned_tx.compute_txid();
    let block_time = unix_seconds::moment(CREATED_SECONDS + 600).unwrap();
    setup
        .service
        .receive(file_of(&[&setup.first]), now())
        .await
        .unwrap();
    setup.blockchain.facts.lock().await.insert(
        first,
        ChainFacts {
            block_time: Some(block_time),
            ..DEEP
        },
    );
    setup.service.delete_ended(now()).await.unwrap();
    let in_past = vec![PastTransaction {
        txid: first,
        block_time: Some(block_time),
    }];
    assert_eq!(setup.service.past().await.unwrap(), in_past);

    let upload = file_of(&[&setup.first, &setup.signed(&setup.second, 0)]);
    let stored = setup.service.receive(upload, now()).await.unwrap();
    assert_eq!(setup.service.list().await.unwrap(), vec![stored.clone()]);
    assert_eq!(setup.signers(&stored, &second), vec![0]);
    assert_eq!(setup.service.past().await.unwrap(), in_past);

    // B is not final yet: the bundle stays, and A is not asked about again.
    setup.service.delete_ended(now()).await.unwrap();
    assert_eq!(setup.service.list().await.unwrap().len(), 1);

    // B reaches 6 confirmations: the bundle ends, and A and B are in Past.
    setup.blockchain.facts.lock().await.insert(second, DEEP);
    setup.service.delete_ended(now()).await.unwrap();
    assert!(setup.service.list().await.unwrap().is_empty());
    let past: Vec<PastTransaction> = setup.service.past().await.unwrap();
    assert_eq!(past.len(), 2);
    assert!(past.contains(&in_past[0]));
    let asked = setup.blockchain.asked.lock().await.clone();
    assert_eq!(asked.iter().filter(|txid| **txid == first).count(), 1);
}

#[tokio::test]
async fn the_past_route_requires_sign_in_and_lists_past_transactions() {
    let setup = setup();
    let app = handlers::router(setup.service.clone());
    let txid = setup.first.unsigned_tx.compute_txid();
    setup
        .service
        .receive(file_of(&[&setup.first]), now())
        .await
        .unwrap();
    setup.blockchain.facts.lock().await.insert(
        txid,
        ChainFacts {
            block_time: Some(unix_seconds::moment(CREATED_SECONDS + 600).unwrap()),
            ..DEEP
        },
    );
    setup.service.delete_ended(now()).await.unwrap();

    for token in [None, Some("zz")] {
        assert_eq!(
            request(app.clone(), "GET", PAST, serde_json::Value::Null, token)
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
    }

    let (_, verified) = sign_in(app.clone(), &setup.fixture.admin_keypair(0).secret_key()).await;
    let token = verified["sessionToken"].as_str().unwrap();
    let (status, listed) = request(app, "GET", PAST, serde_json::Value::Null, Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        listed,
        serde_json::json!([{"txid": txid.to_string(), "blockTimeUnixSeconds": CREATED_SECONDS + 600}])
    );
}
