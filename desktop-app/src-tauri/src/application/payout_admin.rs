//! Payout workflows. Reviews are single-use snapshots held in Rust; device calls are blocking.
//! Block payouts bundles live in the in-memory [`local_database`]; the coordinator only signs the
//! admin in and synchronizes bundles between apps.
mod local_database;

use super::wallet_session::WalletSession;
use crate::infrastructure::{
    hw_wallet::ledger::payout_admin as device,
    node_config_store::{connect_electrum, NodeConfig},
    payout_admin_policy_store::PolicyStore,
};
use bdk_wallet::KeychainKind;
use bitcoin::secp256k1::XOnlyPublicKey;
use bitcoin::{
    bip32::{ChildNumber, DerivationPath, Fingerprint},
    psbt::Psbt,
    Network, OutPoint, Transaction, TxOut, Txid,
};
use local_database::{ChainCheck, ChainFacts, LocalDatabase, Source};
use payout_admin_core::{
    block_payouts_tx::{self, ChangeOutput, FeeInput, InvalidSignature},
    bundle::{self, Bundle, BundleError, BundleFile},
    bundler::{self, AvailableCoin, BundledClaim},
    deployment,
    electrum::{self, chain_facts, HistoryScan, SpendCheck},
    policy,
    report::{self, ConnectorState, MinedBlock, MinedTx},
    wire, AdminSigner, Deployment,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    str::FromStr,
    sync::{Arc, RwLock},
    time::{Duration, Instant, SystemTime},
};

macro_rules! session_id {
    ($name:ident) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
        struct $name(uuid::Uuid);

        impl FromStr for $name {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, String> {
                uuid::Uuid::parse_str(text)
                    .map(Self)
                    .map_err(|_| format!("Invalid {}", stringify!($name)))
            }
        }

        impl $name {
            fn new() -> Self {
                Self(uuid::Uuid::new_v4())
            }
        }
    };
}

session_id!(ReviewId);
session_id!(VerificationId);
session_id!(BundleId);
session_id!(BundledTransactionId);

async fn run_blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| error.to_string())?
}

#[derive(Clone)]
struct Coordinator {
    url: reqwest::Url,
    session: Option<Session>,
}

#[derive(Clone)]
struct Session {
    token: [u8; 32],
    expires: SystemTime,
}

impl Coordinator {
    async fn request<T: DeserializeOwned>(
        &self,
        route: &str,
        body: Option<Value>,
    ) -> Result<T, String> {
        let response = self.send(route, body).await?;

        if !response.status().is_success() {
            return Err(format!(
                "Coordinator {}: {}",
                response.status(),
                response.text().await.map_err(|error| error.to_string())?
            ));
        }

        response.json().await.map_err(|error| error.to_string())
    }

    /// GET or POST on a sync route (bundles or Past), sorted by what the app does with a failure.
    async fn sync_call(
        &self,
        route: &str,
        upload: Option<&BundleFile>,
    ) -> Result<reqwest::Response, SyncFailure> {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.expires <= SystemTime::now())
        {
            return Err(SyncFailure::Session(
                "Sign in again: session expired".into(),
            ));
        }

        let body = upload
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| SyncFailure::Unavailable(error.to_string()))?;
        let response = self
            .send(route, body)
            .await
            .map_err(SyncFailure::Unavailable)?;
        let status = response.status();

        if status.is_success() {
            return Ok(response);
        }

        let message = format!(
            "Coordinator {status}: {}",
            response.text().await.unwrap_or_default()
        );

        // "Coordinator 401" lets the screens end an expired session.
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SyncFailure::Session(message));
        }

        if is_refusal(status) {
            return Err(SyncFailure::Refused(message));
        }

        Err(SyncFailure::Unavailable(message))
    }

    /// Uploads one bundle and returns the coordinator's merged copy.
    async fn upload(&self, file: &BundleFile) -> Result<BundleFile, SyncFailure> {
        self.sync_call(wire::BUNDLES, Some(file))
            .await?
            .json()
            .await
            .map_err(|error| SyncFailure::Unavailable(error.to_string()))
    }

    /// Every bundle the coordinator holds. An entry that is not a bundle file is returned as its
    /// parse error, so one bad entry does not stop the others.
    async fn bundles(&self) -> Result<Vec<Result<BundleFile, String>>, SyncFailure> {
        let entries: Vec<Value> = self
            .sync_call(wire::BUNDLES, None)
            .await?
            .json()
            .await
            .map_err(|error| SyncFailure::Unavailable(error.to_string()))?;

        Ok(entries
            .into_iter()
            .map(|entry| serde_json::from_value(entry).map_err(|error| error.to_string()))
            .collect())
    }

    /// The coordinator's Past list.
    async fn past(&self) -> Result<Vec<wire::PastTransaction>, SyncFailure> {
        self.sync_call(wire::PAST, None)
            .await?
            .json()
            .await
            .map_err(|error| SyncFailure::Unavailable(error.to_string()))
    }

    async fn send(&self, route: &str, body: Option<Value>) -> Result<reqwest::Response, String> {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.expires <= SystemTime::now())
        {
            return Err("Sign in again: session expired".into());
        }

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| error.to_string())?;
        let url = self.url.join(route).map_err(|error| error.to_string())?;
        let request = match body {
            Some(body) => client.post(url).json(&body),
            None => client.get(url),
        };
        let request = if let Some(session) = &self.session {
            request.bearer_auth(hex::encode(session.token))
        } else {
            request
        };

        let response = request.send().await.map_err(|error| {
            let origin = self.url.origin().ascii_serialization();

            format!("Coordinator at {origin}: {}", error.without_url())
        })?;

        Ok(response)
    }
}

/// Whether the coordinator refused a sync call for good: it found the bundle invalid (400, 409,
/// 422) or the request unusable (413, 415). Every other failure, 408 and 429 included, is retried
/// on the next poll, so a bundle never leaves the upload queue without an acknowledgment or such a
/// refusal.
fn is_refusal(status: reqwest::StatusCode) -> bool {
    use reqwest::StatusCode;

    matches!(
        status,
        StatusCode::BAD_REQUEST
            | StatusCode::CONFLICT
            | StatusCode::PAYLOAD_TOO_LARGE
            | StatusCode::UNSUPPORTED_MEDIA_TYPE
            | StatusCode::UNPROCESSABLE_ENTITY
    )
}

/// Why a bundle sync call failed.
enum SyncFailure {
    /// The coordinator session ended; the screens sign the admin out.
    Session(String),
    /// The coordinator refused the upload for good (an invalid bundle).
    Refused(String),
    /// The coordinator or its Electrum server cannot answer now; the next poll tries again.
    Unavailable(String),
}

/// What the last sync with the coordinator reported, for the Pending tab.
#[derive(Default)]
struct Synchronization {
    error: Option<String>,
    refused: Vec<String>,
}

/// What a signature paste or a Ledger signature added to a pending PSBT.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignaturesResult {
    added: usize,
    already_present: usize,
    invalid: Vec<InvalidSignature>,
}

#[derive(Clone)]
struct Identity {
    signer: AdminSigner,
    app: device::LedgerApp,
    network: Network,
}

#[derive(Clone)]
enum Payload {
    SignIn(Coordinator, wire::ChallengeResponse),
    /// The reviewed PSBT and where it comes from.
    Transaction(Psbt, Signing),
}

/// Where a reviewed PSBT comes from.
#[derive(Clone)]
enum Signing {
    /// A PSBT of the open "Block payouts" dialog, with the false-claim report it was built from.
    Dialog(Box<report::Report>),
    /// A pending PSBT of this held bundle; the verified claims of the local database cover it.
    Pending(bundle::BundleId),
}

enum Deadline {
    Challenge(SystemTime),
    Transaction(Instant),
}

struct Review {
    expires: Deadline,
    payload: Payload,
}

type BundledTransactions = HashMap<BundledTransactionId, (Psbt, report::Report)>;

/// One sitting in the desktop app. One lock lets these fields change together.
/// Closing the app drops this state. Here “session” means the payout admin's sitting,
/// distinct from both the coordinator sign-in session and `WalletSession`.
#[derive(Default)]
struct SessionState {
    /// The verified deployment and roster from the most recent load.
    deployment: Option<Deployment>,
    roster: Option<payout_admin_core::SignerRoster>,
    /// Identity from the most recent Ledger read.
    identity: Option<Identity>,
    /// Set at sign-in, unusable after expiry, cleared by identity reads and deployment loads.
    coordinator: Option<Coordinator>,
    /// Single-use reviews refused after their deadline. A sign-in review, identity read
    /// or deployment load clears them all. Transaction reviews can remain here after expiry.
    open_reviews: HashMap<ReviewId, Review>,
    /// Valid claims and ID of the last report check, cleared on identity read or deployment load.
    ready_for_bundling: Option<(VerificationId, Vec<(BundledClaim, report::Report)>)>,
    /// Last bundle and its PSBTs by transaction ID, cleared on identity read or deployment load.
    last_bundle: Option<(BundleId, BundledTransactions)>,
    /// The bundle of the open "Block payouts" dialog in the local database. Its first
    /// confirmation on the Ledger creates it with every PSBT of `last_bundle`; from then on the
    /// claims and the fee rate of the dialog are fixed. Cleared when the dialog closes, on
    /// sign-out, identity read or deployment load; the bundle stays in the local database.
    dialog_bundle: Option<bundle::BundleId>,
    /// IDs of this admin's own pending block payouts transactions. `WalletService` holds
    /// their fee coin reservations. This list identifies which reservations to release.
    /// A transaction this admin created is added just before the Ledger signs it.
    /// Failed or rejected signing removes the ID and releases its coins. Refreshing Pending
    /// or bundling does the same for IDs that are not in a bundle of the local database that
    /// has not expired. Before each Admin Wallet Send,
    /// Estimate, or Fee bump, all entries and reservations are cleared and rebuilt from those
    /// PSBTs in which this admin signed a fee input that spends this wallet's coins. Closing the
    /// app drops them all.
    own_pending_txids: Vec<Txid>,
    /// Pending bundles, Past transactions and verified claims. Sign-out, identity reads and
    /// deployment loads keep it; closing the app deletes it.
    database: LocalDatabase,
}

#[derive(Debug, Clone)]
enum ReportFailure {
    Wrong(String),
    Waiting(String),
    Other(String),
}

impl ReportFailure {
    // The core returns text for both unresolved transactions and chain-check failures.
    fn from_chain(reason: String) -> Self {
        let detail = reason
            .strip_prefix("Contest ")
            .and_then(|text| text.split_once(": "))
            .map_or(reason.as_str(), |(_, detail)| detail);

        if reason == report::INPUT_MISMATCH {
            return Self::Wrong(reason);
        }

        if detail.starts_with("Your Electrum server does not know the ")
            || detail.ends_with(" is not mined yet.")
        {
            return Self::Waiting(reason);
        }

        Self::Other(reason)
    }
}

impl From<ReportFailure> for String {
    fn from(failure: ReportFailure) -> Self {
        match failure {
            ReportFailure::Wrong(reason)
            | ReportFailure::Waiting(reason)
            | ReportFailure::Other(reason) => reason,
        }
    }
}

/// Desktop state shared across payout commands, including the active session, verified claims, and signing reviews.
pub struct PayoutAdminState {
    inner: tokio::sync::Mutex<SessionState>,
    policies: PolicyStore,
    config: Arc<RwLock<NodeConfig>>,
    wallet: WalletSession,
}

impl PayoutAdminState {
    /// Starts an empty payout session using the supplied node config, wallet session, and policy store directory.
    pub fn new(
        config: Arc<RwLock<NodeConfig>>,
        wallet: WalletSession,
        directory: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            inner: tokio::sync::Mutex::new(SessionState::default()),
            policies: PolicyStore::new(directory),
            config,
            wallet,
        }
    }

    fn admin_wallet_network(&self) -> Result<Network, String> {
        self.wallet
            .current()
            .map(|wallet| Ok(wallet.network()))
            .unwrap_or_else(|| {
                crate::infrastructure::network_env::network_from_env()
                    .map_err(|error| error.to_string())
            })
    }

    async fn with_electrum<T: Send + 'static, E: From<ReportFailure> + Send + 'static>(
        &self,
        operation: impl FnOnce(&bdk_electrum::electrum_client::Client) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E> {
        let url = self
            .config
            .read()
            .map_err(|error| ReportFailure::Other(error.to_string()))?
            .electrum_url()
            .to_string();

        tokio::task::spawn_blocking(move || {
            let electrum = connect_electrum(&url).map_err(|error| {
                ReportFailure::Waiting(format!("Electrum server at {url}: {error}"))
            })?;

            operation(&electrum)
        })
        .await
        .map_err(|error| ReportFailure::Other(error.to_string()))?
    }

    /// Reads the Ledger account identity and optionally displays and checks its first receive address.
    pub async fn ledger_identity(&self, show_address: bool) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        let network = self.admin_wallet_network()?;
        let (app, fingerprint, xpub) = run_blocking(move || {
            let app = device::open_app()?;
            app.check_supported(network)?;
            let (fingerprint, xpub) = device::read_identity(&deployment::account_path(network))?;

            Ok((app, fingerprint, xpub))
        })
        .await?;
        let signer =
            AdminSigner::from_device(fingerprint, xpub).map_err(|error| error.to_string())?;

        if show_address {
            let policy = policy::admin_wallet_policy(&signer, network);
            let address =
                run_blocking(move || device::policy_address(&policy, None, 0, true)).await?;
            let expected = bitcoin::ScriptBuf::new_p2tr(
                &bitcoin::secp256k1::Secp256k1::new(),
                signer.xonly(),
                None,
            );

            if address.script_pubkey() != expected {
                return Err("Device address does not match admin key".into());
            }
        }

        state.open_reviews.clear();
        state.coordinator = None;
        state.last_bundle = None;
        state.dialog_bundle = None;
        state.ready_for_bundling = None;
        let result = json!({"adminKey":signer.xonly().to_string(), "expectedAddress":bitcoin::Address::p2tr(&bitcoin::secp256k1::Secp256k1::new(), signer.xonly(), None, device_network(network)).to_string(),"accountXpub":xpub,"fingerprint":signer.fingerprint().to_string()});
        state.identity = Some(Identity {
            signer,
            app,
            network,
        });

        Ok(result)
    }

    async fn bridge_state(&self) -> Result<strata_asm_proto_bridge::BridgeStateV1, String> {
        let url = self
            .config
            .read()
            .map_err(|error| error.to_string())?
            .strata_rpc_url()
            .to_owned();

        crate::infrastructure::asm_status_rpc::fetch_bridge_state(&url)
            .await
            .map_err(|error| format!("Cannot reach or verify the ASM endpoint at {url}: {error}"))
    }

    pub async fn check_asm(&self) -> Result<(), String> {
        Deployment::history_keys(self.bridge_state().await?.operators())
            .map(|_| ())
            .map_err(|error| format!("Cannot reach or verify the ASM endpoint: {error}"))
    }

    async fn deployment_from_asm(
        &self,
        roster: &payout_admin_core::SignerRoster,
    ) -> Result<Deployment, String> {
        Deployment::load(roster, self.bridge_state().await?.operators()).map_err(
            |error| match error {
                payout_admin_core::DeploymentError::History(_) => {
                    format!("Cannot reach or verify the ASM endpoint: {error}")
                }
                _ => error.to_string(),
            },
        )
    }

    async fn refresh_deployment(&self, state: &mut SessionState) -> Result<(), String> {
        let roster = state.roster.as_ref().ok_or("Load signers.toml first")?;
        state.deployment = Some(self.deployment_from_asm(roster).await?);

        Ok(())
    }

    pub async fn load_deployment(&self, signers: std::path::PathBuf) -> Result<Value, String> {
        let roster = payout_admin_core::SignerRoster::from_toml(
            &std::fs::read_to_string(signers).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let deployment = self.deployment_from_asm(&roster).await?;

        if deployment.network() != self.admin_wallet_network()? {
            return Err("Deployment network differs from Admin Wallet".into());
        }

        let result = json!({"network":deployment.network().to_string(),"deploymentDigest":deployment.digest(),"threshold":deployment.threshold(),"adminKeys":deployment.admin_keys().iter().map(ToString::to_string).collect::<Vec<_>>(),"nOfN":deployment.covenant().n_of_n_xonly().to_string(),"connectorAddress":policy::connector_address(&deployment).to_string(),"warnings":deployment.warnings()});
        let mut state = self.inner.lock().await;
        state.roster = Some(roster);
        state.deployment = Some(deployment);
        state.coordinator = None;
        state.open_reviews.clear();
        state.last_bundle = None;
        state.dialog_bundle = None;
        state.ready_for_bundling = None;

        Ok(result)
    }

    /// Fetches a sign-in nonce and saves the challenge for the admin to review before signing.
    pub async fn sign_in_review(&self, url: String) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        let (deployment, identity) = state.checked_deployment_and_identity()?;
        let coordinator_client = Coordinator::new(&url)?;
        let challenge: wire::ChallengeResponse = coordinator_client
            .request(wire::CHALLENGE, Some(json!({})))
            .await?;
        let review_id = ReviewId::new();
        let message = wire::sign_in_message(
            &coordinator_client.url.origin().ascii_serialization(),
            &challenge.nonce,
        );
        let result = json!({"reviewId":review_id,"coordinatorUrl":coordinator_client.url.origin().ascii_serialization(),"adminKey":identity.signer.xonly().to_string(),"nonce":challenge.nonce,"expiresAtUnixSeconds":wire::unix_seconds::seconds(challenge.expires_at).map_err(|error| error.to_string())?,"deviceScreens":["Review message",format!("Path: {}",deployment::admin_key_path(deployment.network())),format!("Message: {message}"),"Sign message"]});
        state.open_reviews.clear();
        state.open_reviews.insert(
            review_id,
            Review {
                expires: Deadline::Challenge(challenge.expires_at),
                payload: Payload::SignIn(coordinator_client, challenge),
            },
        );

        Ok(result)
    }

    /// Consumes the review, signs the sign-in message on the Ledger, and saves the verified coordinator session.
    pub async fn sign_in(&self, review_id: String) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        let Payload::SignIn(mut coordinator_client, challenge) =
            state.take_review(review_id.parse()?)?
        else {
            return Err("Not a sign-in review".into());
        };
        state.coordinator = None;
        let (deployment, identity) = state.checked_deployment_and_identity()?;
        let signer = identity.signer.clone();
        let app = identity.app.clone();
        let network = deployment.network();
        let message = wire::sign_in_message(
            &coordinator_client.url.origin().ascii_serialization(),
            &challenge.nonce,
        );
        let signature = run_blocking(move || {
            if device::open_app()? != app {
                return Err("Ledger app changed; read identity and review again".into());
            }

            let signature = device::sign_message(
                &message,
                &deployment::admin_key_path(network),
                signer.fingerprint(),
            )?;

            if bitcoin::PublicKey::from_str(&signature.public_key_hex)
                .map_err(|error| error.to_string())?
                .inner
                .x_only_public_key()
                .0
                != signer.xonly()
            {
                return Err("Ledger signed with another key".into());
            }

            to_bip137_base64(
                &hex::decode(signature.signature_hex).map_err(|error| error.to_string())?,
            )
        })
        .await?;
        let session: wire::VerifyResponse = coordinator_client
            .request(
                wire::VERIFY,
                Some(
                    serde_json::to_value(wire::VerifyRequest {
                        nonce: challenge.nonce,
                        signature,
                    })
                    .map_err(|error| error.to_string())?,
                ),
            )
            .await?;

        if session.admin_key != identity.signer.xonly() || session.expires_at <= SystemTime::now() {
            return Err("Coordinator returned another identity or expired session".into());
        }

        coordinator_client.session = Some(Session {
            token: session.session_token,
            expires: session.expires_at,
        });
        let deployment = deployment.clone();
        state.coordinator = Some(coordinator_client);
        // A later sign-in merges the local database with the coordinator: the next poll uploads
        // every held bundle of the loaded payout configuration, then takes in the coordinator's
        // list. Bundles of another network or signers.toml never go to this coordinator.
        state.database.mark_all_unsynced(&deployment);

        Ok(
            json!({"adminKey":session.admin_key,"expiresAtUnixSeconds":wire::unix_seconds::seconds(session.expires_at).map_err(|error| error.to_string())?}),
        )
    }

    /// Forgets the coordinator session token, open reviews, and the last bundle. The local database
    /// (bundles, Past transactions, verified claims) stays. The coordinator has no logout route,
    /// so its token stays valid there until it expires.
    pub async fn sign_out(&self) -> Result<(), String> {
        self.inner.lock().await.sign_out();

        Ok(())
    }
}

impl SessionState {
    fn sign_out(&mut self) {
        self.coordinator = None;
        self.open_reviews.clear();
        self.ready_for_bundling = None;
        self.last_bundle = None;
        self.dialog_bundle = None;
    }

    /// The PSBTs whose inputs are spoken for: every PSBT of a held bundle that has not expired,
    /// the bundle of the open "Block payouts" dialog included.
    fn live_psbts(&self, now: SystemTime) -> impl Iterator<Item = &Psbt> {
        self.database.live_psbts(now)
    }

    /// Adds a Ledger signature from the open "Block payouts" dialog to the local database. The
    /// first one adds the dialog's bundle, `created` (every PSBT the dialog built), so the
    /// unsigned PSBTs stay next to the signed one. Every signature goes into the bundle at once,
    /// so a PSBT that reaches quorum is broadcast on the next refresh. Returns how many
    /// signatures were added.
    fn add_dialog_signature(
        &mut self,
        deployment: &Deployment,
        created: Option<Bundle>,
        signed: &Psbt,
        now: SystemTime,
    ) -> Result<usize, String> {
        let bundle_id = match (created, self.dialog_bundle) {
            (Some(bundle), _) => {
                let bundle_id = self
                    .database
                    .add_created(deployment, bundle, now)
                    .map_err(|error| error.to_string())?;
                self.dialog_bundle = Some(bundle_id);

                bundle_id
            }
            (None, Some(bundle_id)) => bundle_id,
            (None, None) => return Err("Bundle is stale; bundle again".into()),
        };

        // Invariant: a signature of the dialog goes only into the dialog's own bundle.
        self.database
            .merge_signed(deployment, &bundle_id, signed)
            .map_err(|error| error.to_string())
    }

    fn checked_deployment_and_identity(&self) -> Result<(&Deployment, Identity), String> {
        let deployment = self.deployment.as_ref().ok_or("Load deployment first")?;
        let mut identity = self.identity.clone().ok_or("Read Ledger identity first")?;

        if identity.network != deployment.network() {
            return Err("Ledger identity network changed".into());
        }

        identity.signer = deployment
            .signers()
            .iter()
            .find(|signer| {
                signer.xonly() == identity.signer.xonly()
                    && signer.fingerprint() == identity.signer.fingerprint()
                    && signer.account_xpub() == identity.signer.account_xpub()
            })
            .cloned()
            .ok_or("Ledger identity is not in signers.toml")?;

        Ok((deployment, identity))
    }

    fn take_review(&mut self, key: ReviewId) -> Result<Payload, String> {
        let review = self
            .open_reviews
            .remove(&key)
            .ok_or("Review is stale or already consumed")?;

        if match review.expires {
            Deadline::Challenge(time) => time <= SystemTime::now(),
            Deadline::Transaction(time) => time <= Instant::now(),
        } {
            return Err("Review expired; review again".into());
        }

        Ok(review.payload)
    }
}

impl device::LedgerApp {
    fn check_supported(&self, network: Network) -> Result<(), String> {
        let expected = if network == Network::Bitcoin {
            "Bitcoin"
        } else {
            "Bitcoin Test"
        };

        if self.name != expected || self.version < (2, 4, 6) {
            return Err(format!("Open {expected} 2.4.6 or newer on Ledger"));
        }

        Ok(())
    }
}

use bdk_electrum::electrum_client::ElectrumApi;

fn fetch_transaction_with_block(
    electrum: &bdk_electrum::electrum_client::Client,
    txid: Txid,
) -> Result<Option<MinedTx>, String> {
    let Some(value) =
        electrum::report_transaction(electrum, txid).map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let transaction =
        electrum::decode_transaction(&value, txid).map_err(|error| error.to_string())?;
    let confirmations = value["confirmations"].as_u64().unwrap_or(0);
    let block = if 0 < confirmations {
        Some(MinedBlock::new(
            (electrum
                .block_headers_subscribe()
                .map_err(|error| error.to_string())?
                .height as u64
                + 1)
            .checked_sub(confirmations)
            .ok_or("Electrum returned inconsistent confirmations")?,
            confirmations,
        ))
    } else {
        None
    };

    Ok(Some(MinedTx::new(transaction, block)))
}

fn fetch_outputs(
    client: &bdk_electrum::electrum_client::Client,
    outpoints: &BTreeSet<OutPoint>,
) -> Result<HashMap<OutPoint, TxOut>, String> {
    electrum::spent_outputs(client, outpoints, electrum::ParentRequest::Verbose)
        .map_err(|error| error.to_string())
}

/// Broadcasts a finalized block payouts transaction through Electrum.
fn broadcast(
    electrum: &bdk_electrum::electrum_client::Client,
    transaction: &Transaction,
) -> Result<(), String> {
    let txid = electrum
        .transaction_broadcast(transaction)
        .map_err(|error| error.to_string())?;

    if txid != transaction.compute_txid() {
        return Err("Electrum answered with another transaction ID".into());
    }

    Ok(())
}

fn check_inputs_on_chain(
    electrum: &bdk_electrum::electrum_client::Client,
    psbt: &Psbt,
) -> Result<(), ReportFailure> {
    let mut spends = SpendCheck::default();
    for (input, metadata) in psbt.unsigned_tx.input.iter().zip(&psbt.inputs) {
        let parent = fetch_transaction_with_block(electrum, input.previous_output.txid)
            .map_err(ReportFailure::Waiting)?
            .ok_or_else(|| {
                ReportFailure::Other("Electrum does not know the input transaction".into())
            })?;
        let prevout = parent
            .tx()
            .output
            .get(input.previous_output.vout as usize)
            .ok_or_else(|| ReportFailure::Other("Input output index is missing".into()))?;

        if parent.block().is_none() || metadata.witness_utxo.as_ref() != Some(prevout) {
            return Err(ReportFailure::Other(
                "Input is unconfirmed or its amount/script differs from the chain".into(),
            ));
        }

        if spends
            .is_spent_in_block(electrum, input.previous_output, &prevout.script_pubkey)
            .map_err(|error| ReportFailure::Waiting(error.to_string()))?
        {
            return Err(ReportFailure::Other(format!(
                "Input {} already spent in a block",
                input.previous_output
            )));
        }
    }

    Ok(())
}

fn fetch_report_transactions(
    electrum: &bdk_electrum::electrum_client::Client,
    reports: &[report::Report],
) -> Result<HashMap<Txid, MinedTx>, String> {
    let mut transactions = HashMap::new();
    for report in reports {
        report.fetch_transactions(&mut transactions, |txid| {
            fetch_transaction_with_block(electrum, txid)
        })?;
    }

    Ok(transactions)
}

fn verify_claims_on_chain(
    electrum: &bdk_electrum::electrum_client::Client,
    deployment: &Deployment,
    reports: &[report::Report],
    transactions: &HashMap<Txid, MinedTx>,
) -> Result<Vec<report::VerifiedReport>, String> {
    let scripts: HashSet<_> = deployment
        .covenants()
        .iter()
        .map(|covenant| covenant.connector_script())
        .collect();
    let mut spends = SpendCheck::default();
    let mut connectors = HashMap::new();
    for report in reports {
        for &contest in report.contest_txids() {
            let Ok(outpoint) = report::claim_outpoint(transactions, contest) else {
                continue;
            };
            let output = transactions
                .get(&outpoint.txid)
                .and_then(|claim| claim.tx().output.get(outpoint.vout as usize))
                .filter(|output| scripts.contains(&output.script_pubkey));

            if let Some(output) = output {
                if spends
                    .is_spent_in_block(electrum, outpoint, &output.script_pubkey)
                    .map_err(|error| error.to_string())?
                {
                    connectors.insert(outpoint, ConnectorState::SpentConfirmed);
                }
            }
        }
    }

    Ok(report::verify_reports(
        deployment,
        reports,
        transactions,
        &connectors,
    ))
}

/// What the claims of a PSBT are checked against right before the Ledger prompt.
enum Evidence<'a> {
    /// A PSBT of the "Block payouts" dialog: the false-claim report it was built from.
    Dialog(&'a report::Report),
    /// A pending PSBT: the false-claim reports that verified its claims, kept in memory only
    /// ([`payout_admin_core::verification::VerifiedClaims::reports_for`]).
    Pending(&'a [report::Report]),
}

/// Checks the verdicts of the false-claim reports that verified a pending PSBT, checked against
/// Electrum again: every one is still valid, and together they cover every claim input.
fn check_pending_verdicts(
    verified: &[report::VerifiedReport],
    inputs: &[OutPoint],
) -> Result<(), ReportFailure> {
    for claim in verified {
        if let report::ReportVerdict::Invalid(reason) | report::ReportVerdict::Spent(reason) =
            claim.verdict()
        {
            let contest = claim
                .report()
                .contest_txids()
                .first()
                .map_or_else(String::new, ToString::to_string);

            return Err(ReportFailure::from_chain(format!(
                "Contest {contest}: {reason}"
            )));
        }
    }

    let covered: BTreeSet<OutPoint> = verified
        .iter()
        .filter_map(report::VerifiedReport::new_claim_admin_payout_outpoint)
        .collect();

    if inputs.is_empty() || !inputs.iter().all(|input| covered.contains(input)) {
        return Err(ReportFailure::Wrong(report::INPUT_MISMATCH.into()));
    }

    Ok(())
}

impl PayoutAdminState {
    /// Checks the report against this signer's Electrum server: it must cover the transaction's
    /// claim inputs exactly, every claim must pass, and the inputs must match the chain. Signing a
    /// PSBT of the "Block payouts" dialog calls this right before the Ledger prompt (signing
    /// invariant).
    async fn verify_transaction_report(
        &self,
        deployment: &Deployment,
        report: &report::Report,
        analysis: &block_payouts_tx::Analysis,
        psbt: &Psbt,
    ) -> Result<(), ReportFailure> {
        let inputs: Vec<_> = analysis
            .connector_inputs()
            .iter()
            .map(|input| input.admin_payout_outpoint())
            .collect();
        let report = report.clone();
        let psbt = psbt.clone();
        let deployment = deployment.clone();
        self.with_electrum(move |electrum| {
            let transactions = fetch_report_transactions(electrum, std::slice::from_ref(&report))
                .map_err(ReportFailure::Waiting)?;
            let selected = report
                .for_inputs(&inputs, false, |contest| {
                    report::claim_outpoint(&transactions, contest)
                })
                .map_err(ReportFailure::from_chain)?;

            for claim in verify_claims_on_chain(
                electrum,
                &deployment,
                std::slice::from_ref(&selected),
                &transactions,
            )
            .map_err(ReportFailure::Waiting)?
            {
                if let report::ReportVerdict::Invalid(reason)
                | report::ReportVerdict::Spent(reason) = claim.verdict()
                {
                    let contest = claim.report().contest_txids()[0];

                    return Err(ReportFailure::from_chain(format!(
                        "Contest {contest}: {reason}"
                    )));
                }
            }

            // Input classification uses PSBT metadata. Check its prevouts against Electrum.
            check_inputs_on_chain(electrum, &psbt)
        })
        .await
    }

    /// Checks the claims of a PSBT against Electrum again, at review and right before the Ledger
    /// prompt. A PSBT of the "Block payouts" dialog: its false-claim report, as above. A pending
    /// PSBT: the false-claim reports that verified its claims ([`LocalDatabase::signable`]) must
    /// still be valid on chain (mined contests, ACK depth, unspent claims) and cover every claim
    /// input; every input must match Electrum and be unspent.
    async fn recheck_claims(
        &self,
        deployment: &Deployment,
        evidence: Evidence<'_>,
        analysis: &block_payouts_tx::Analysis,
        psbt: &Psbt,
    ) -> Result<(), String> {
        match evidence {
            Evidence::Dialog(report) => self
                .verify_transaction_report(deployment, report, analysis, psbt)
                .await
                .map_err(String::from),
            Evidence::Pending(reports) => {
                let psbt = psbt.clone();
                let deployment = deployment.clone();
                let reports = reports.to_vec();
                let inputs: Vec<_> = analysis
                    .connector_inputs()
                    .iter()
                    .map(|input| input.admin_payout_outpoint())
                    .collect();

                self.with_electrum(move |electrum| {
                    let transactions = fetch_report_transactions(electrum, &reports)
                        .map_err(ReportFailure::Waiting)?;
                    let verified =
                        verify_claims_on_chain(electrum, &deployment, &reports, &transactions)
                            .map_err(ReportFailure::Waiting)?;
                    check_pending_verdicts(&verified, &inputs)?;

                    check_inputs_on_chain(electrum, &psbt)
                })
                .await
                .map_err(String::from)
            }
        }
    }
}

impl PayoutAdminState {
    /// The "Block payouts" dialog's report check: checks pasted reports against Electrum, records
    /// the valid claims as verified, and saves them under a verification ID for bundling.
    pub async fn check_reports(&self, text: String) -> Result<Value, String> {
        self.verify_reports(text, false).await
    }

    /// The Pending tab's "Verify false-claim reports": like [`Self::check_reports`], but only the
    /// leftover claims (in no held bundle) are saved for bundling, so the "Block payouts" dialog
    /// opens with them.
    pub async fn verify_pending_reports(&self, text: String) -> Result<Value, String> {
        self.verify_reports(text, true).await
    }

    async fn verify_reports(&self, text: String, leftovers_only: bool) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        self.refresh_deployment(&mut state).await?;
        let deployment = state.deployment.clone().ok_or("Load deployment first")?;
        let (parsed_reports, malformed) = report::parse_paste(&text, deployment.network())
            .map_err(|error| error.to_string())?
            .into_parts();
        let checked_deployment = deployment.clone();
        let reports = self
            .with_electrum(move |electrum| {
                let transactions = fetch_report_transactions(electrum, &parsed_reports)?;

                verify_claims_on_chain(
                    electrum,
                    &checked_deployment,
                    &parsed_reports,
                    &transactions,
                )
            })
            .await?;
        // Reports pasted here and in the "Block payouts" dialog count as seen.
        let newly_verified = state.database.record_reports(&reports);
        let mut seen = HashSet::new();
        let claims: Vec<_> = reports
            .iter()
            .filter(|report| matches!(report.verdict(), report::ReportVerdict::Valid))
            .filter(|report| seen.insert(report.new_claim_admin_payout_outpoint()))
            .filter_map(|report| {
                Some((
                    BundledClaim::new(
                        report.new_claim_admin_payout_outpoint()?.txid,
                        report.n_of_n()?,
                    ),
                    report.report().clone(),
                ))
            })
            .collect();
        let leftovers = state.database.leftover_claims(
            &deployment,
            SystemTime::now(),
            claims.iter().map(|(claim, _)| claim.outpoint()),
        );
        let claims = if leftovers_only {
            claims
                .into_iter()
                .filter(|(claim, _)| leftovers.contains(&claim.outpoint()))
                .collect()
        } else {
            claims
        };
        let key = VerificationId::new();
        state.ready_for_bundling = Some((key, claims));

        Ok(
            json!({"verificationId":key,"reports":reports,"malformed":malformed,"newlyVerified":newly_verified.len(),"leftovers":leftovers}),
        )
    }

    /// Uploads the bundles that changed here, then takes in every bundle the coordinator holds and
    /// the entries of its Past list that this app does not know. A session failure ends the
    /// refresh. Other failures are reported per bundle and retried on the next poll; they do not
    /// stop the other uploads, the download or the refresh.
    async fn synchronize(
        &self,
        state: &mut SessionState,
        deployment: &Deployment,
        coordinator: &Coordinator,
        now: SystemTime,
    ) -> Result<Synchronization, String> {
        let mut sync = Synchronization::default();
        let mut replies = Vec::new();
        for sent in state.database.unsynced(deployment) {
            match coordinator.upload(&sent.to_file()).await {
                Ok(reply) => replies.push((sent, reply)),
                Err(SyncFailure::Refused(reason)) => {
                    state.database.refused_upload(&sent.id());
                    sync.refused.push(format!(
                        "The coordinator refused bundle {}: {reason}",
                        sent.id()
                    ));
                }
                Err(SyncFailure::Session(reason)) => return Err(reason),
                // The bundle stays queued; the other uploads and the download go on.
                Err(SyncFailure::Unavailable(reason)) => sync.error = Some(reason),
            }
        }

        let mut files = Vec::new();
        match coordinator.bundles().await {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(file) => files.push(file),
                        Err(error) => sync.refused.push(format!(
                            "The coordinator sent a bundle that is not valid: {error}"
                        )),
                    }
                }
            }
            Err(SyncFailure::Session(reason)) => return Err(reason),
            Err(SyncFailure::Refused(reason) | SyncFailure::Unavailable(reason)) => {
                sync.error = Some(reason);
            }
        }

        match coordinator.past().await {
            Ok(entries) => self.take_past(state, &entries).await,
            Err(SyncFailure::Session(reason)) => return Err(reason),
            Err(SyncFailure::Refused(reason) | SyncFailure::Unavailable(reason)) => {
                sync.error = Some(reason);
            }
        }

        // A listed file identical to the app's checked copy needs no Electrum lookup.
        files.retain(|file| !state.database.holds_file(file));

        if replies.is_empty() && files.is_empty() {
            return Ok(sync);
        }

        // One lookup per bundle, so a failed lookup holds back only that bundle.
        let lookups: Vec<BTreeSet<OutPoint>> = replies
            .iter()
            .map(|(_, reply)| reply.input_outpoints())
            .chain(files.iter().map(BundleFile::input_outpoints))
            .collect();
        let outputs = self
            .with_electrum(move |electrum| {
                Ok::<_, String>(
                    lookups
                        .iter()
                        .map(|outpoints| fetch_outputs(electrum, outpoints))
                        .collect::<Vec<_>>(),
                )
            })
            .await;
        let mut outputs = match outputs {
            Ok(outputs) => outputs.into_iter(),
            Err(error) => {
                sync.error = Some(error);

                return Ok(sync);
            }
        };
        for ((sent, reply), fetched) in replies.into_iter().zip(&mut outputs) {
            let bundle_id = sent.id();
            let received = fetched
                .map_err(BundleError::ChainUnavailable)
                .and_then(|mut chain| {
                    state
                        .database
                        .receive_reply(deployment, &sent, reply, now, &mut chain)
                });

            // Invariant: an upload leaves the queue only when the coordinator's answer passed
            // the checks and holds every signature that was sent.
            match received {
                Ok(true) => {}
                Ok(false) => sync.refused.push(format!(
                    "The coordinator's answer for bundle {bundle_id} lacks signatures that were sent; sending it again"
                )),
                Err(error) if local_database::is_retryable(&error) => {
                    sync.error = Some(format!("Bundle {bundle_id} waits: {error}"));
                }
                Err(error) => sync.refused.push(format!(
                    "The coordinator answered bundle {bundle_id} with a bundle that is not valid: {error}"
                )),
            }
        }
        for (file, fetched) in files.into_iter().zip(outputs) {
            let received = fetched
                .map_err(BundleError::ChainUnavailable)
                .and_then(|mut chain| {
                    state
                        .database
                        .receive(deployment, file, now, &mut chain, Source::Coordinator)
                });

            if let Err(error) = received {
                if local_database::is_retryable(&error) {
                    sync.error = Some(format!("A bundle from the coordinator waits: {error}"));
                } else {
                    sync.refused.push(error.to_string());
                }
            }
        }

        Ok(sync)
    }

    /// Check each unknown coordinator Past entry with this app's Electrum server. Only a
    /// confirmed result is kept, so an unconfirmed entry or failed lookup is retried next sync.
    async fn take_past(&self, state: &mut SessionState, entries: &[wire::PastTransaction]) {
        let checks: Vec<ChainCheck> = state
            .database
            .past_to_check(entries)
            .into_iter()
            .map(|txid| ChainCheck {
                txid,
                inputs: Vec::new(),
            })
            .collect();

        if checks.is_empty() {
            return;
        }

        let looked_up = self
            .with_electrum(move |electrum| {
                Ok::<_, String>(
                    checks
                        .iter()
                        .filter_map(|check| {
                            chain_facts(electrum, std::slice::from_ref(check), HistoryScan::Full)
                                .ok()?
                                .remove(&check.txid)
                                .map(|chain| (check.txid, chain))
                        })
                        .collect::<BTreeMap<Txid, ChainFacts>>(),
                )
            })
            .await;

        if let Ok(checked) = looked_up {
            state.database.take_past(&checked);
        }
    }

    /// Refreshes the local database: syncs with the coordinator when signed in, sorts every PSBT
    /// into Pending, Past or neither from Electrum, and broadcasts every fully signed pending PSBT
    /// that this app has not broadcast yet.
    pub async fn pending_and_past(&self) -> Result<Value, String> {
        let mut state = self.inner.lock().await;

        if state.database.holds_bundles() {
            // A failed refresh keeps the last key set. Review, signing and report checks refresh
            // again and report the error there.
            let _ = self.refresh_deployment(&mut state).await;
        }

        let deployment = state.deployment.clone().ok_or("Load deployment first")?;
        let now = SystemTime::now();
        let sync = match state.coordinator.clone() {
            Some(coordinator) => {
                self.synchronize(&mut state, &deployment, &coordinator, now)
                    .await?
            }
            None => Synchronization::default(),
        };
        let checks = state.database.chain_checks();
        let facts = if checks.is_empty() {
            BTreeMap::new()
        } else {
            self.with_electrum(move |electrum| {
                chain_facts(electrum, &checks, HistoryScan::Full).map_err(|error| error.to_string())
            })
            .await?
        };
        let mut refresh = state.database.refresh(&deployment, now, &facts);
        let due = state.database.broadcast_due(&refresh);

        if !due.is_empty() {
            let transactions: Vec<_> = due
                .into_iter()
                .map(|(txid, psbt)| {
                    (
                        txid,
                        block_payouts_tx::finalize(&deployment, &psbt)
                            .map_err(|error| error.to_string()),
                    )
                })
                .collect();
            let txids: Vec<Txid> = transactions.iter().map(|(txid, _)| *txid).collect();
            let results = self
                .with_electrum(move |electrum| {
                    Ok::<_, String>(
                        transactions
                            .into_iter()
                            .map(|(txid, transaction)| {
                                (
                                    txid,
                                    transaction
                                        .and_then(|transaction| broadcast(electrum, &transaction)),
                                )
                            })
                            .collect::<BTreeMap<_, _>>(),
                    )
                })
                .await;
            // Without a connection to Electrum, every due transaction shows the error and
            // "Rebroadcast".
            let results = results.unwrap_or_else(|error| {
                txids
                    .into_iter()
                    .map(|txid| (txid, Err(error.clone())))
                    .collect()
            });
            for psbt in refresh
                .pending
                .iter_mut()
                .flat_map(|pending| pending.psbts.iter_mut())
            {
                if let Some(result) = results.get(&psbt.txid) {
                    psbt.broadcast = Some(result.clone().err());
                }
            }
            for (txid, result) in results {
                state.database.record_broadcast(txid, result);
            }
        }

        if let Some(wallet) = self.wallet.current() {
            release_stale_reservations(&mut state, &wallet);
        }

        let admin_keys = deployment.admin_keys();
        let me = state
            .checked_deployment_and_identity()
            .ok()
            .map(|(_, identity)| identity.signer);
        // Whether this admin still has to sign a fee input of their own, even if their claim
        // signatures arrived by paste.
        let unsigned_own_fee_inputs = |bundle_id, txid| {
            me.as_ref()
                .zip(state.database.psbt(bundle_id, txid))
                .is_some_and(|(me, psbt)| {
                    has_unsigned_own_fee_inputs(&deployment, me, psbt).unwrap_or(false)
                })
        };
        let seconds = |time: SystemTime| wire::unix_seconds::seconds(time).ok();
        let bundles: Vec<Value> = refresh
            .pending
            .iter()
            .map(|pending| {
                let psbts: Vec<Value> = pending
                    .psbts
                    .iter()
                    .map(|psbt| {
                        let claim_inputs: Vec<_> = psbt
                            .analysis
                            .connector_inputs()
                            .iter()
                            .zip(&psbt.claims_verified)
                            .map(|(input, verified)| {
                                json!({"outpoint":input.admin_payout_outpoint(),"verified":verified})
                            })
                            .collect();
                        let signed_by: Vec<_> = psbt
                            .analysis
                            .signers()
                            .iter()
                            .filter_map(|index| admin_keys.get(*index))
                            .map(ToString::to_string)
                            .collect();

                        json!({"txid":psbt.txid,"claimInputs":claim_inputs,"claimInputCount":claim_inputs.len(),"adminsSigned":psbt.analysis.admins_signed(),"signaturesNeeded":psbt.analysis.signatures_needed(),"signedBy":signed_by,"verified":psbt.verified,"fullySigned":psbt.fully_signed,"unsignedOwnFeeInputs":unsigned_own_fee_inputs(&pending.id, &psbt.txid),"broadcast":psbt.broadcast.as_ref().map(|error| json!({"error":error}))})
                    })
                    .collect();

                json!({"bundleId":pending.id.to_string(),"createdAtUnixSeconds":seconds(pending.created_at),"expiresAtUnixSeconds":pending.expires_at.and_then(seconds),"pending":psbts})
            })
            .collect();
        let past: Vec<Value> = refresh
            .past
            .iter()
            .map(|past| json!({"txid":past.txid,"blockTimeUnixSeconds":past.block_time.and_then(seconds)}))
            .collect();

        Ok(
            json!({"hidden":refresh.hidden,"bundles":bundles,"past":past,"sharedInputs":refresh.shared_inputs,"syncError":sync.error,"refused":sync.refused}),
        )
    }

    /// Imports a bundle file: the same checks as every incoming bundle; a known bundle gains the
    /// file's signatures. Needs Electrum to check the inputs.
    pub async fn import_bundle(&self, text: String) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        self.refresh_deployment(&mut state).await?;
        let deployment = state.deployment.clone().ok_or("Load deployment first")?;
        let file = BundleFile::from_json(&text).map_err(|error| error.to_string())?;
        let outpoints = file.input_outpoints();
        let mut chain = self
            .with_electrum(move |electrum| fetch_outputs(electrum, &outpoints))
            .await?;
        let received = state
            .database
            .receive(
                &deployment,
                file,
                SystemTime::now(),
                &mut chain,
                Source::File,
            )
            .map_err(|error| error.to_string())?
            .ok_or("The bundle file was not taken in")?;

        Ok(
            json!({"bundleId":received.bundle_id.to_string(),"wasKnown":received.was_known,"addedSignatures":received.added_signatures}),
        )
    }

    /// The bundle file of a held bundle, for a file save.
    pub async fn export_bundle(&self, bundle_id: String) -> Result<String, String> {
        let bundle_id = bundle_id
            .parse()
            .map_err(|_| "Invalid bundle ID".to_string())?;
        let state = self.inner.lock().await;

        Ok(state
            .database
            .bundle(&bundle_id)
            .ok_or("The bundle is no longer held")?
            .to_file()
            .to_json())
    }

    /// The admin signatures of a pending PSBT as text, one per line.
    pub async fn copy_signatures(&self, bundle_id: String, txid: String) -> Result<String, String> {
        let bundle_id = parse_bundle_id(&bundle_id)?;
        let txid = parse_txid(&txid)?;
        let state = self.inner.lock().await;
        let deployment = state.deployment.as_ref().ok_or("Load deployment first")?;
        let psbt = state
            .database
            .psbt(&bundle_id, &txid)
            .ok_or("The block payouts transaction is no longer pending")?;

        Ok(block_payouts_tx::signatures_text(
            &block_payouts_tx::export_signatures(deployment, psbt)
                .map_err(|error| error.to_string())?,
        ))
    }

    /// The raw transaction (hex) of a fully signed pending PSBT, for a third-party broadcast.
    pub async fn export_transaction(
        &self,
        bundle_id: String,
        txid: String,
    ) -> Result<String, String> {
        let bundle_id = parse_bundle_id(&bundle_id)?;
        let txid = parse_txid(&txid)?;
        let state = self.inner.lock().await;
        let deployment = state.deployment.as_ref().ok_or("Load deployment first")?;
        let psbt = state
            .database
            .psbt(&bundle_id, &txid)
            .ok_or("The block payouts transaction is no longer pending")?;

        if !block_payouts_tx::analyze(deployment, psbt)
            .map_err(|error| error.to_string())?
            .is_complete()
        {
            return Err("The block payouts transaction is not fully signed".into());
        }

        Ok(bitcoin::consensus::encode::serialize_hex(
            &block_payouts_tx::finalize(deployment, psbt).map_err(|error| error.to_string())?,
        ))
    }

    /// Adds pasted signature lines to a pending PSBT.
    pub async fn paste_signatures(
        &self,
        bundle_id: String,
        txid: String,
        signatures: String,
    ) -> Result<SignaturesResult, String> {
        let bundle_id = parse_bundle_id(&bundle_id)?;
        let txid = parse_txid(&txid)?;
        let mut state = self.inner.lock().await;
        let deployment = state.deployment.clone().ok_or("Load deployment first")?;
        let outcome = state
            .database
            .paste_signatures(&deployment, &bundle_id, &txid, &signatures)
            .map_err(|error| error.to_string())?;

        Ok(SignaturesResult {
            added: outcome.added().len(),
            already_present: outcome.already_present(),
            invalid: outcome.into_invalid(),
        })
    }

    /// Broadcasts a fully signed pending PSBT again through Electrum.
    pub async fn rebroadcast(&self, bundle_id: String, txid: String) -> Result<Value, String> {
        let bundle_id = parse_bundle_id(&bundle_id)?;
        let txid = parse_txid(&txid)?;
        let mut state = self.inner.lock().await;
        let deployment = state.deployment.clone().ok_or("Load deployment first")?;
        let psbt = state
            .database
            .psbt(&bundle_id, &txid)
            .ok_or("The block payouts transaction is no longer pending")?;
        let transaction =
            block_payouts_tx::finalize(&deployment, psbt).map_err(|error| error.to_string())?;
        let result = self
            .with_electrum(move |electrum| Ok::<_, String>(broadcast(electrum, &transaction)))
            .await?;
        state.database.record_broadcast(txid, result.clone());

        Ok(json!({"txid":txid,"broadcastError":result.err()}))
    }

    /// Closes the "Block payouts" dialog. Its bundle, created at the dialog's first confirmation
    /// on the Ledger, stays in the local database. Closing before that creates nothing.
    pub async fn finish_block_payouts(&self) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        let created = state.dialog_bundle.take();
        state.last_bundle = None;
        let transactions = created
            .and_then(|bundle_id| state.database.bundle(&bundle_id))
            .map_or(0, |bundle| bundle.psbts().len());

        Ok(
            json!({"bundleId":created.map(|bundle_id| bundle_id.to_string()),"transactions":transactions}),
        )
    }

    /// The bundle of the "Block payouts" dialog: every PSBT of `last_bundle`, checked like every
    /// bundle ([`Bundle::create`]).
    async fn create_dialog_bundle(
        &self,
        deployment: &Deployment,
        psbts: Vec<Psbt>,
    ) -> Result<Bundle, String> {
        let outpoints: BTreeSet<OutPoint> = psbts
            .iter()
            .flat_map(|psbt| psbt.unsigned_tx.input.iter())
            .map(|input| input.previous_output)
            .collect();
        let mut chain = self
            .with_electrum(move |electrum| fetch_outputs(electrum, &outpoints))
            .await?;

        Bundle::create(deployment, SystemTime::now(), psbts, &mut chain)
            .map_err(|error: BundleError| error.to_string())
    }

    /// Groups selected verified claims and funds them at the requested rate in tenths of a sat/vB.
    pub async fn bundle_claims(
        &self,
        verification_id: String,
        fee_rate: u64,
        removed: Vec<String>,
    ) -> Result<Value, String> {
        let mut state = self.inner.lock().await;

        if state.dialog_bundle.is_some() {
            return Err(
                "The transactions are fixed since the first confirmation; close the page to start again"
                    .into(),
            );
        }

        let (deployment, identity) = state.checked_deployment_and_identity()?;
        let deployment = deployment.clone();
        let removed = removed
            .iter()
            .map(|text| OutPoint::from_str(text))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let verification_id = verification_id.parse()?;
        let claims = state
            .ready_for_bundling
            .as_ref()
            .filter(|(key, _)| *key == verification_id)
            .map(|(_, claims)| claims)
            .ok_or("False-claim reports are stale; verify again")?
            .iter()
            .filter(|(claim, _)| !removed.contains(&claim.outpoint()))
            .cloned()
            .collect::<Vec<_>>();
        let scripts: HashMap<_, _> = deployment
            .covenants()
            .iter()
            .map(|entry| (entry.n_of_n(), entry.connector_script()))
            .collect();
        let recheck = claims.clone();
        let claims = self
            .with_electrum(move |electrum| {
                let mut spends = SpendCheck::default();
                recheck
                    .into_iter()
                    .filter_map(|(claim, report)| {
                        let Some(script) = scripts.get(&claim.n_of_n()) else {
                            return Some(Err(
                                "Unknown N/N key; verify false-claim reports again".into()
                            ));
                        };
                        match spends.is_spent_in_block(electrum, claim.outpoint(), script) {
                            Ok(false) => Some(Ok((claim, report))),
                            Ok(true) => None,
                            Err(error) => Some(Err(error.to_string())),
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        let wallet_service = self
            .wallet
            .current()
            .ok_or("Connect the Admin Wallet first")?;
        wallet_service
            .sync()
            .await
            .map_err(|error| error.to_string())?;
        let wallet = wallet_service.wallet.lock().await;
        check_admin_wallet_matches_signer(&wallet, &identity.signer, deployment.network())?;
        release_stale_reservations(&mut state, &wallet_service);
        let reserved = wallet_service.reserved_outpoints();
        let blocked = inputs_of_pending_block_payouts_txs(state.live_psbts(SystemTime::now()));
        let mut fees = HashMap::new();
        for coin in wallet.list_unspent().filter(|unspent| {
            unspent.chain_position.is_confirmed()
                && !reserved.contains(&unspent.outpoint)
                && !blocked.contains(&unspent.outpoint)
        }) {
            let AdminWalletKey { key, path } = derive_admin_wallet_key(
                &identity.signer,
                deployment.network(),
                coin.keychain,
                coin.derivation_index,
            )?;
            fees.insert(coin.outpoint, (coin.txout, key, path));
        }
        let index = first_unused_change_index(&wallet);
        let AdminWalletKey {
            key: change_key,
            path: change_path,
        } = derive_admin_wallet_key(
            &identity.signer,
            deployment.network(),
            KeychainKind::Internal,
            index,
        )?;
        let change_script = bitcoin::ScriptBuf::new_p2tr(
            &bitcoin::secp256k1::Secp256k1::verification_only(),
            change_key,
            None,
        );
        let coins = fees
            .iter()
            .map(|(&outpoint, (txout, _, _))| AvailableCoin::new(outpoint, txout.value))
            .collect::<Vec<_>>();
        let bundle = bundler::bundle(
            &deployment,
            &claims,
            &coins,
            payout_admin_core::fees::FeeRate::new(fee_rate).map_err(|error| error.to_string())?,
            &change_script,
        )?;
        let mut transactions = Vec::new();
        let mut psbts = HashMap::new();
        let total_fee = bundle.total_fee().ok_or("total fee overflow")?;
        for transaction in bundle.txs() {
            let key = BundledTransactionId::new();
            transactions.push(json!({"transactionId":key,"claims":transaction.claims(),"claimInputCount":transaction.claims().len(),"feeSat":transaction.fee().to_sat(),"vsize":transaction.vsize(),"changeSat":transaction.change().to_sat(),"errors":transaction.errors().iter().map(|error| error.message()).collect::<Vec<_>>() }));

            if transaction.is_ok() {
                let change = ChangeOutput::new(
                    transaction.change(),
                    change_key,
                    identity.signer.fingerprint(),
                    change_path.clone(),
                )
                .map_err(|error| error.to_string())?;
                let selected = transaction
                    .fee_coins()
                    .iter()
                    .map(|coin| {
                        let (txout, internal_key, path) = &fees[&coin.outpoint()];

                        FeeInput::new(
                            coin.outpoint(),
                            txout,
                            *internal_key,
                            identity.signer.fingerprint(),
                            path.clone(),
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?;
                psbts.insert(
                    key,
                    (
                        block_payouts_tx::build_psbt_for_covenant(
                            &deployment,
                            deployment
                                .covenants()
                                .iter()
                                .find(|entry| entry.n_of_n() == transaction.claims()[0].n_of_n())
                                .ok_or("Unknown N/N key")?,
                            &transaction.connectors(),
                            &selected,
                            &change,
                        )
                        .map_err(|error| error.to_string())?,
                        transaction.report().clone(),
                    ),
                );
            }
        }
        let bundle_id = BundleId::new();
        state.last_bundle = Some((bundle_id, psbts));

        Ok(
            json!({"bundleId":bundle_id,"transactions":transactions,"totalFeeSat":total_fee.to_sat()}),
        )
    }

    /// Checks a PSBT of the "Block payouts" dialog (`bundle`: dialog bundle and transaction) or a
    /// pending PSBT (`pending`: held bundle ID and transaction ID) and saves it under a review ID
    /// for Ledger signing.
    pub async fn review_block_payouts_tx(
        &self,
        bundle: Option<(String, String)>,
        pending: Option<(String, String)>,
    ) -> Result<Value, String> {
        let mut state = self.inner.lock().await;
        self.refresh_deployment(&mut state).await?;
        let (deployment, identity) = state.checked_deployment_and_identity()?;
        let own = bundle.is_some();
        let mut pending_reports = Vec::new();
        let (mut psbt, signing) = match bundle {
            Some((bundle, transaction)) => {
                let bundle = bundle.parse()?;
                let transaction: BundledTransactionId = transaction.parse()?;

                let (psbt, report) = state
                    .last_bundle
                    .as_ref()
                    .filter(|(key, _)| *key == bundle)
                    .and_then(|(_, transactions)| transactions.get(&transaction))
                    .cloned()
                    .ok_or("Bundle is stale or has errors")?;

                (psbt, Signing::Dialog(Box::new(report)))
            }
            None => {
                let (bundle_id, txid) = pending.ok_or("Missing transaction")?;
                let bundle_id = parse_bundle_id(&bundle_id)?;
                let txid = parse_txid(&txid)?;
                // Invariant: only a verified PSBT of a held bundle reaches the Ledger review.
                let (psbt, _, reports) =
                    state
                        .database
                        .signable(deployment, &bundle_id, &txid, SystemTime::now())?;
                pending_reports = reports;

                (psbt, Signing::Pending(bundle_id))
            }
        };
        let analysis = block_payouts_tx::normalize(deployment, &mut psbt)
            .map_err(|error| error.to_string())?;
        block_payouts_tx::check_change_output(deployment, &psbt)
            .map_err(|error| error.to_string())?;

        if analysis.vsize().saturating_mul(10_000) < analysis.fee().to_sat() {
            return Err("Transaction fee exceeds 10,000 sat/vB".into());
        }

        let evidence = match &signing {
            Signing::Dialog(report) => Evidence::Dialog(report),
            Signing::Pending(_) => Evidence::Pending(&pending_reports),
        };
        self.recheck_claims(deployment, evidence, &analysis, &psbt)
            .await?;
        let key = ReviewId::new();
        let screens = identity.ledger_screens(
            deployment,
            &psbt,
            own || has_unsigned_own_fee_inputs(deployment, &identity.signer, &psbt)?,
            &self.policies,
        )?;
        let result = json!({"reviewId":key,"blockPayoutsTxid":analysis.block_payouts_txid().to_string(),"claims":analysis.connector_inputs().iter().map(|connector_input| BundledClaim::new(connector_input.admin_payout_outpoint().txid, analysis.covenant().n_of_n())).collect::<Vec<_>>(),"claimInputCount":analysis.connector_inputs().len(),"feeSat":analysis.fee().to_sat(),"vsize":analysis.vsize(),"changeAddress":bitcoin::Address::from_script(&psbt.unsigned_tx.output[0].script_pubkey,device_network(deployment.network())).map_err(|error| error.to_string())?.to_string(),"changeSat":analysis.change().to_sat(),"deviceScreens":screens,"pinLockWarning":15 <= analysis.connector_inputs().len(),"warnings":deployment.warnings()});
        state.open_reviews.insert(
            key,
            Review {
                expires: Deadline::Transaction(
                    Instant::now()
                        .checked_add(Duration::from_secs(300))
                        .ok_or("Review deadline out of range")?,
                ),
                payload: Payload::Transaction(psbt, signing),
            },
        );

        Ok(result)
    }

    /// Consumes the transaction review and signs with the Ledger. The signatures go into the PSBT's
    /// bundle in the local database at once. The first confirmation in the "Block payouts" dialog
    /// creates the dialog's bundle with every PSBT the dialog built.
    pub async fn sign_block_payouts_tx(
        &self,
        review_id: String,
        own: bool,
    ) -> Result<SignaturesResult, String> {
        let mut state = self.inner.lock().await;
        self.refresh_deployment(&mut state).await?;
        let Payload::Transaction(mut psbt, signing) = state.take_review(review_id.parse()?)? else {
            return Err("Not a transaction review".into());
        };

        if own != matches!(signing, Signing::Dialog(_)) {
            return Err("Review belongs to another action".into());
        }

        let (deployment, identity) = state.checked_deployment_and_identity()?;
        let deployment = deployment.clone();
        let analysis =
            block_payouts_tx::analyze(&deployment, &psbt).map_err(|error| error.to_string())?;
        // The first confirmation in the dialog fixes the dialog's bundle: every PSBT it built.
        let created = if own && state.dialog_bundle.is_none() {
            let psbts: Vec<Psbt> = state
                .last_bundle
                .as_ref()
                .map(|(_, transactions)| {
                    transactions
                        .values()
                        .map(|(built, _)| built.clone())
                        .collect()
                })
                .unwrap_or_default();

            if !psbts
                .iter()
                .any(|built| built.unsigned_tx == psbt.unsigned_tx)
            {
                return Err("Bundle is stale or has errors".into());
            }

            Some(self.create_dialog_bundle(&deployment, psbts).await?)
        } else {
            if own
                && !state
                    .dialog_bundle
                    .and_then(|bundle_id| state.database.bundle(&bundle_id))
                    .is_some_and(|held| held.psbt(&analysis.block_payouts_txid()).is_some())
            {
                return Err("The transaction is not in the bundle of this dialog".into());
            }

            None
        };

        // Invariant: the Ledger signs a pending PSBT only while a held bundle that has not
        // expired holds it and the verified claims cover every claim input. The transaction ID
        // names the unsigned transaction, which never changes. The false-claim reports that
        // verified it are checked against Electrum again below.
        let pending_reports = match &signing {
            Signing::Dialog(_) => Vec::new(),
            Signing::Pending(bundle_id) => {
                state
                    .database
                    .signable(
                        &deployment,
                        bundle_id,
                        &analysis.block_payouts_txid(),
                        SystemTime::now(),
                    )?
                    .2
            }
        };

        let wallet_service = self.wallet.current().ok_or("Connect Admin Wallet first")?;

        let fee_pass = own || has_unsigned_own_fee_inputs(&deployment, &identity.signer, &psbt)?;
        let previously_reserved = state
            .own_pending_txids
            .contains(&analysis.block_payouts_txid());

        if fee_pass {
            if !own {
                let status = wallet_service
                    .sync()
                    .await
                    .map_err(|error| error.to_string())?;

                if let Some(error) = status.last_error {
                    return Err(error.message);
                }
            }

            let wallet = wallet_service.wallet.lock().await;
            check_admin_wallet_matches_signer(&wallet, &identity.signer, deployment.network())?;

            if own
                && psbt.unsigned_tx.output[0].script_pubkey
                    != wallet
                        .peek_address(
                            bdk_wallet::KeychainKind::Internal,
                            first_unused_change_index(&wallet),
                        )
                        .address
                        .script_pubkey()
            {
                return Err("Change address is no longer first unused; bundle again".into());
            }

            // A fee coin that another pending block payouts transaction also spends is a notice,
            // not a refusal: Bitcoin confirms one of them. Only an Admin Wallet send blocks it.
            let reserved = reservations_blocking_fee_coins(
                wallet_service.reserved_outpoints(),
                state.live_psbts(SystemTime::now()).filter(|other| {
                    state
                        .own_pending_txids
                        .contains(&other.unsigned_tx.compute_txid())
                }),
            );

            if analysis
                .fee_inputs()
                .iter()
                .filter(|input| own || !input.signed())
                .any(|fee_input| {
                    (own || !previously_reserved) && reserved.contains(&fee_input.outpoint())
                        || wallet.get_utxo(fee_input.outpoint()).is_none()
                })
            {
                return Err("Fee coins are no longer available; bundle again".into());
            }

            wallet_service.reserve_inputs(&psbt.unsigned_tx);

            if !previously_reserved {
                state.own_pending_txids.push(analysis.block_payouts_txid());
            }
        }

        // Signing invariant: no Ledger prompt without the claims checked in this same call.
        let evidence = match &signing {
            Signing::Dialog(report) => Evidence::Dialog(report),
            Signing::Pending(_) => Evidence::Pending(&pending_reports),
        };
        let signed = async {
            self.recheck_claims(&deployment, evidence, &analysis, &psbt)
                .await?;
            self.sign_on_ledger(&deployment, &identity, &mut psbt, fee_pass)
                .await
        }
        .await;

        if let Err(error) = signed {
            if fee_pass && !previously_reserved {
                wallet_service.release_reservation(analysis.block_payouts_txid());
                state
                    .own_pending_txids
                    .retain(|txid| *txid != analysis.block_payouts_txid());
            }

            return Err(error);
        }

        let added = match signing {
            Signing::Dialog(_) => {
                state.add_dialog_signature(&deployment, created, &psbt, SystemTime::now())?
            }
            Signing::Pending(bundle_id) => state
                .database
                .merge_signed(&deployment, &bundle_id, &psbt)
                .map_err(|error| error.to_string())?,
        };

        Ok(SignaturesResult {
            added,
            ..SignaturesResult::default()
        })
    }

    async fn sign_on_ledger(
        &self,
        deployment: &Deployment,
        identity: &Identity,
        psbt: &mut Psbt,
        own: bool,
    ) -> Result<(), String> {
        let app = identity.app.clone();
        run_blocking(move || {
            if device::open_app()? == app {
                Ok(())
            } else {
                Err("Ledger app changed; read identity again".into())
            }
        })
        .await?;
        let fingerprint = identity.signer.fingerprint();
        let analysis =
            block_payouts_tx::analyze(deployment, psbt).map_err(|error| error.to_string())?;
        let policy = policy::admin_multisig_policy(deployment, analysis.covenant());
        let policy_id = device::policy_id(&policy);
        let hmac = match self.policies.get(fingerprint, &policy_id) {
            Some(hmac) => hmac,
            None => {
                let registration_policy = policy.clone();
                let expected = analysis.covenant().connector_script();
                let hmac = run_blocking(move || {
                    let hmac = device::register_policy(&registration_policy, fingerprint)?;
                    let address =
                        device::policy_address(&registration_policy, Some(hmac), 0, false)?;

                    if address.script_pubkey() != expected {
                        return Err("Ledger policy does not match connector".into());
                    }

                    Ok(hmac)
                })
                .await?;
                self.policies.save(fingerprint, &policy_id, &hmac)?;

                hmac
            }
        };
        let mut work = psbt.clone();
        let fee_policy = policy::admin_wallet_policy(&identity.signer, deployment.network());
        work = run_blocking(move || {
            device::sign_psbt(&mut work, &policy, Some(hmac), fingerprint)?;

            if own {
                device::sign_psbt(&mut work, &fee_policy, None, fingerprint)?;
            }

            Ok(work)
        })
        .await?;

        if work.unsigned_tx != psbt.unsigned_tx {
            return Err("Device changed reviewed transaction".into());
        }

        let analysis = block_payouts_tx::normalize(deployment, &mut work)
            .map_err(|error| error.to_string())?;

        if !analysis.signed_by(identity.signer.index())
            || own
                && analysis
                    .fee_inputs()
                    .iter()
                    .any(|fee_input| !fee_input.signed())
        {
            return Err("Ledger did not sign every required input".into());
        }

        *psbt = work;

        Ok(())
    }
}

impl Coordinator {
    /// Builds the coordinator origin from the app's coordinator URL. The other roles use
    /// the `/api/v1` path, which the payout routes already include.
    fn new(url: &str) -> Result<Self, String> {
        let parsed = reqwest::Url::parse(url.trim()).map_err(|error| error.to_string())?;

        if !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || !matches!(parsed.path(), "/" | "/api/v1" | "/api/v1/")
            || !(parsed.scheme() == "https"
                || parsed.scheme() == "http"
                    && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
        {
            return Err("Use an HTTPS coordinator origin (HTTP is allowed on localhost)".into());
        }

        Ok(Self {
            url: parsed.join("/").map_err(|error| error.to_string())?,
            session: None,
        })
    }
}

fn parse_txid(text: &str) -> Result<Txid, String> {
    Txid::from_str(text).map_err(|error| error.to_string())
}

fn parse_bundle_id(text: &str) -> Result<bundle::BundleId, String> {
    text.parse().map_err(|_| "Invalid bundle ID".to_string())
}

fn release_stale_reservations(
    state: &mut SessionState,
    wallet: &super::wallet_service::WalletService,
) {
    let live: HashSet<Txid> = state
        .live_psbts(SystemTime::now())
        .map(|psbt| psbt.unsigned_tx.compute_txid())
        .collect();
    state.own_pending_txids.retain(|txid| {
        let is_live = live.contains(txid);

        if !is_live {
            wallet.release_reservation(*txid);
        }

        is_live
    });
}

/// The reserved Admin Wallet coins that keep a fee input from being signed: every reservation
/// except those of this admin's own pending block payouts transactions (`own`). Two block payouts
/// transactions that spend the same fee coin are a notice, not a refusal.
fn reservations_blocking_fee_coins<'a>(
    reserved: Vec<OutPoint>,
    own: impl IntoIterator<Item = &'a Psbt>,
) -> HashSet<OutPoint> {
    let own: HashSet<OutPoint> = inputs_of_pending_block_payouts_txs(own)
        .into_iter()
        .collect();

    reserved
        .into_iter()
        .filter(|outpoint| !own.contains(outpoint))
        .collect()
}

/// Whether this admin signed a fee input of the PSBT: an input that pays from this Admin Wallet
/// (`is_mine`) and holds a key-path signature. Only such PSBTs keep Admin Wallet reservations.
fn has_own_fee_signature(psbt: &Psbt, is_mine: impl Fn(&bitcoin::ScriptBuf) -> bool) -> bool {
    psbt.inputs.iter().any(|input| {
        input.tap_key_sig.is_some()
            && input
                .witness_utxo
                .as_ref()
                .is_some_and(|output| is_mine(&output.script_pubkey))
    })
}

fn inputs_of_pending_block_payouts_txs<'a>(
    psbts: impl IntoIterator<Item = &'a Psbt>,
) -> Vec<OutPoint> {
    psbts
        .into_iter()
        .flat_map(|psbt| psbt.unsigned_tx.input.iter())
        .map(|input| input.previous_output)
        .collect()
}

struct AdminWalletKey {
    key: XOnlyPublicKey,
    path: DerivationPath,
}

fn derive_admin_wallet_key(
    me: &AdminSigner,
    network: Network,
    keychain: KeychainKind,
    index: u32,
) -> Result<AdminWalletKey, String> {
    let branch = u32::from(keychain == KeychainKind::Internal);
    let suffix = [
        ChildNumber::Normal { index: branch },
        ChildNumber::from_normal_idx(index).map_err(|error| error.to_string())?,
    ];
    let key = me
        .account_xpub()
        .derive_pub(&bitcoin::secp256k1::Secp256k1::new(), &suffix)
        .map_err(|error| error.to_string())?
        .public_key
        .x_only_public_key()
        .0;

    Ok(AdminWalletKey {
        key,
        path: deployment::account_path(network).extend(suffix),
    })
}

fn check_admin_wallet_matches_signer(
    wallet: &bdk_wallet::Wallet,
    me: &AdminSigner,
    network: Network,
) -> Result<(), String> {
    if wallet.network() != network
        || wallet
            .peek_address(bdk_wallet::KeychainKind::External, 0)
            .address
            .script_pubkey()
            != bitcoin::ScriptBuf::new_p2tr(&bitcoin::secp256k1::Secp256k1::new(), me.xonly(), None)
    {
        return Err("Admin Wallet differs from payout Ledger identity".into());
    }

    Ok(())
}

// Both supported app versions use this threshold. In 2.5.1 it requires FULL display:
// Taproot DEFAULT/ALL passes commit all input amounts and outputs.
fn is_fee_high(fee: u64, inputs: u64) -> bool {
    u128::from(inputs) <= u128::from(fee) * 10 && 100_000 < inputs
}

fn device_network(network: Network) -> Network {
    if network == Network::Bitcoin {
        Network::Bitcoin
    } else {
        Network::Testnet
    }
}

fn format_key_slots(slot_count: usize) -> String {
    let slots: Vec<String> = (1..=slot_count).map(|i| format!("@{i}")).collect();
    match slots.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => slots.join(""),
    }
}

impl Identity {
    fn ledger_screens(
        &self,
        deployment: &Deployment,
        psbt: &Psbt,
        own: bool,
        store: &PolicyStore,
    ) -> Result<Vec<String>, String> {
        let analysis =
            block_payouts_tx::analyze(deployment, psbt).map_err(|error| error.to_string())?;
        let policy = policy::admin_multisig_policy(deployment, analysis.covenant());
        let newer = (2, 5, 0) <= self.app.version;
        let warns_high_fee = is_fee_high(analysis.fee().to_sat(), analysis.input_total().to_sat());
        let mut lines = Vec::new();

        if (2, 5, 1) < self.app.version {
            lines.push("Screens checked on Bitcoin 2.4.6 and 2.5.1; reject if this newer app shows different values".into());
        }

        if store
            .get(self.signer.fingerprint(), &device::policy_id(&policy))
            .is_none()
        {
            lines.push("Register account".into());
            lines.push(format!("Account name: {}", policy.name()));

            if newer {
                lines.extend([
                    "Primary spending path: Main path: spendable by @0".into(),
                    format!(
                        "Spending path #1: Any {} of {} must sign",
                        deployment.threshold(),
                        format_key_slots(policy.keys().len() - 1)
                    ),
                ]);
            }

            lines.push(format!("Wallet policy: {}", policy.template()));
            lines.extend(
                device::to_ledger_policy(&policy)
                    .keys
                    .iter()
                    .enumerate()
                    .map(|(i, derived_key)| {
                        format!(
                            "{} key@{i}: {derived_key}",
                            if i == self.signer.index() + 1 {
                                "Our"
                            } else {
                                "Their"
                            }
                        )
                    }),
            );
        }

        let device_network = device_network(deployment.network());
        let amount = |sats| {
            let unit = if device_network == Network::Bitcoin {
                "BTC"
            } else {
                "TEST"
            };
            let decimal =
                bitcoin::Amount::from_sat(sats).to_string_in(bitcoin::Denomination::Bitcoin);

            format!("{decimal} {unit}")
        };
        let fee_inputs: u64 = analysis
            .fee_inputs()
            .iter()
            .map(|fee_input| fee_input.value().to_sat())
            .sum();
        let claims = analysis.input_total().to_sat() - fee_inputs;
        let warning = "Security risk: There are external inputs. Reject if not sure. Continue anyway only if all reviewed values match (the other signing pass owns these inputs).";
        lines.extend([
            "Sign claim inputs".into(),
            warning.into(),
            format!(
                "{}: {}",
                if newer { "From account" } else { "From" },
                policy.name()
            ),
            format!("Amount: {}", amount(analysis.change().to_sat())),
            format!(
                "To: {}",
                bitcoin::Address::from_script(
                    &psbt.unsigned_tx.output[0].script_pubkey,
                    device_network
                )
                .map_err(|error| error.to_string())?
            ),
        ]);

        if warns_high_fee {
            lines.push("High fees warning — Fees are above 10% of total amount".into());
        }

        if newer {
            lines.extend([
                format!("External amounts: {}", amount(fee_inputs)),
                format!("You spend: {}", amount(claims)),
            ]);
        }

        lines.push(format!("Fees: {}", amount(analysis.fee().to_sat())));

        if own {
            lines.extend(["Sign fee inputs".into(), warning.into()]);

            if !newer {
                lines.push(format!(
                    "Amount: 0 {} (self-transfer)",
                    if deployment.network() == Network::Bitcoin {
                        "BTC"
                    } else {
                        "TEST"
                    }
                ));
            }

            if warns_high_fee {
                lines.push("High fees warning — Fees are above 10% of total amount".into());
            }

            if newer {
                lines.extend([
                    format!("External amounts: {}", amount(claims)),
                    if analysis.change().to_sat() <= fee_inputs {
                        format!(
                            "You spend: {}",
                            amount(fee_inputs - analysis.change().to_sat())
                        )
                    } else {
                        format!(
                            "You receive: {}",
                            amount(analysis.change().to_sat() - fee_inputs)
                        )
                    },
                ]);
            }

            lines.push(format!("Fees: {}", amount(analysis.fee().to_sat())));
        }

        Ok(lines)
    }
}

impl PayoutAdminState {
    /// Refresh before Send, including after restart: rebuilt from the local database, so it works
    /// offline too.
    pub async fn refresh_own_pending_reservations(&self) -> Result<impl Drop + '_, String> {
        let mut state = self.inner.lock().await;

        if state.deployment.is_none()
            && self
                .config
                .read()
                .map_err(|error| error.to_string())?
                .payout_signers_path
                .is_none()
        {
            return Ok(state);
        }

        if state.deployment.is_none() {
            return Err("Load payout deployment before sending".into());
        }

        let transactions: Vec<Psbt> = state.live_psbts(SystemTime::now()).cloned().collect();
        let wallet_service = self.wallet.current().ok_or("Connect Admin Wallet first")?;
        let wallet = wallet_service.wallet.lock().await;
        for txid in &state.own_pending_txids {
            wallet_service.release_reservation(*txid);
        }
        state.own_pending_txids.clear();
        for psbt in transactions {
            // Only what this admin authorized here keeps its coins reserved; an unsigned
            // proposal that names this wallet's coins does not.
            if !has_own_fee_signature(&psbt, |script| wallet.is_mine(script.clone())) {
                continue;
            }

            let transaction = psbt.unsigned_tx;
            wallet_service.reserve_inputs(&transaction);
            state.own_pending_txids.push(transaction.compute_txid());
        }

        Ok(state)
    }
}

fn has_unsigned_own_fee_inputs(
    deployment: &Deployment,
    me: &AdminSigner,
    psbt: &Psbt,
) -> Result<bool, String> {
    let analysis =
        block_payouts_tx::analyze(deployment, psbt).map_err(|error| error.to_string())?;

    if !analysis
        .fee_inputs()
        .iter()
        .any(|fee_input| !fee_input.signed())
    {
        return Ok(false);
    }

    let ours = |origins: &std::collections::BTreeMap<
        XOnlyPublicKey,
        (Vec<bitcoin::TapLeafHash>, (Fingerprint, DerivationPath)),
    >,
                script: &bitcoin::Script| {
        origins.iter().any(|(key, (_, (fingerprint, path)))| {
            let parts = path.as_ref();

            if *fingerprint != me.fingerprint() || parts.len() != 5 {
                return false;
            }

            let (ChildNumber::Normal { index: branch }, ChildNumber::Normal { index }) =
                (parts[3], parts[4])
            else {
                return false;
            };
            let keychain = match branch {
                0 => KeychainKind::External,
                1 => KeychainKind::Internal,
                _ => return false,
            };

            derive_admin_wallet_key(me, deployment.network(), keychain, index).is_ok_and(
                |AdminWalletKey {
                     key: derived_key,
                     path: derived_path,
                 }| {
                    derived_key == *key
                        && derived_path == *path
                        && script
                            == &bitcoin::ScriptBuf::new_p2tr(
                                &bitcoin::secp256k1::Secp256k1::new(),
                                derived_key,
                                None,
                            )
                },
            )
        })
    };

    Ok(ours(
        &psbt.outputs[0].tap_key_origins,
        &psbt.unsigned_tx.output[0].script_pubkey,
    ) && analysis
        .fee_inputs()
        .iter()
        .filter(|fee_input| !fee_input.signed())
        .all(|fee_input| {
            psbt.inputs[fee_input.input_index()]
                .witness_utxo
                .as_ref()
                .is_some_and(|previous_output| {
                    ours(
                        &psbt.inputs[fee_input.input_index()].tap_key_origins,
                        &previous_output.script_pubkey,
                    )
                })
        }))
}

fn first_unused_change_index(wallet: &bdk_wallet::Wallet) -> u32 {
    wallet
        .spk_index()
        .unused_keychain_spks(bdk_wallet::KeychainKind::Internal)
        .next()
        .map(|(index, _)| index)
        .unwrap_or_else(|| wallet.next_derivation_index(bdk_wallet::KeychainKind::Internal))
}

fn to_bip137_base64(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() != 65 || bytes[64] > 3 {
        return Err("Invalid Ledger signature".into());
    }

    let mut compact = vec![31 + bytes[64]];
    compact.extend_from_slice(&bytes[..64]);

    Ok(
        bitcoin::sign_message::MessageSignature::from_slice(&compact)
            .map_err(|error| error.to_string())?
            .to_base64(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::hashes::Hash;
    use payout_admin_core::test_support::{change, fee_coin, sign_as, sign_fee, Fixture};

    #[test]
    fn coordinator_origin_accepts_the_app_coordinator_url() {
        for url in [
            "http://127.0.0.1:3000/api/v1",
            "http://127.0.0.1:3000/api/v1/",
            "http://127.0.0.1:3000",
        ] {
            assert_eq!(
                Coordinator::new(url).unwrap().url.as_str(),
                "http://127.0.0.1:3000/"
            );
        }
        for url in [
            "http://example.com",
            "https://example.com/other",
            "https://u:p@example.com",
        ] {
            assert!(Coordinator::new(url).is_err());
        }
    }

    #[test]
    fn only_an_invalid_bundle_answer_is_a_refusal() {
        use reqwest::StatusCode;

        for status in [StatusCode::BAD_REQUEST, StatusCode::CONFLICT] {
            assert!(is_refusal(status));
        }

        // A timeout, rate limit, missing route or server failure keeps the bundle queued.
        for status in [
            StatusCode::REQUEST_TIMEOUT,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::NOT_FOUND,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert!(!is_refusal(status));
        }
    }

    #[test]
    fn sign_in_compact_signature_preserves_recovery_id_and_key() {
        let fixture = Fixture::new(2, 1);
        let key = fixture.admin_keypair(0);
        let message = bitcoin::secp256k1::Message::from_digest(
            bitcoin::sign_message::signed_msg_hash("nonce").to_byte_array(),
        );
        let signature = bitcoin::secp256k1::Secp256k1::new()
            .sign_ecdsa_recoverable(&message, &key.secret_key());
        let (recovery, bytes) = signature.serialize_compact();
        let mut ledger = bytes.to_vec();
        ledger.push(recovery.to_i32() as u8);
        let encoded = to_bip137_base64(&ledger).unwrap();
        let parsed = bitcoin::sign_message::MessageSignature::from_base64(&encoded).unwrap();
        assert_eq!(parsed.signature, signature);
        assert!(parsed.compressed);
        ledger[64] = 4;
        assert!(to_bip137_base64(&ledger).is_err());
    }

    #[test]
    fn reviews_are_single_use_and_expire_before_device_access() {
        let mut inner = SessionState::default();
        let live = ReviewId::new();
        let expired = ReviewId::new();
        let payload = Payload::SignIn(
            Coordinator {
                url: "http://localhost".parse().unwrap(),
                session: None,
            },
            wire::ChallengeResponse {
                nonce: "nonce".into(),
                expires_at: SystemTime::now()
                    .checked_add(Duration::from_secs(1))
                    .unwrap(),
            },
        );
        inner.open_reviews.insert(
            live,
            Review {
                expires: Deadline::Challenge(
                    SystemTime::now()
                        .checked_add(Duration::from_secs(1))
                        .unwrap(),
                ),
                payload: payload.clone(),
            },
        );
        assert!(inner.take_review(live).is_ok());
        assert!(inner.take_review(live).is_err());
        inner.open_reviews.insert(
            expired,
            Review {
                expires: Deadline::Challenge(SystemTime::UNIX_EPOCH),
                payload,
            },
        );
        assert!(inner.take_review(expired).is_err());
        assert!(inner.open_reviews.is_empty());
    }

    #[test]
    fn sign_out_forgets_coordinator_token_and_reviews() {
        let coordinator = Coordinator {
            url: "http://localhost".parse().unwrap(),
            session: Some(Session {
                token: [7; 32],
                expires: SystemTime::now()
                    .checked_add(Duration::from_secs(60))
                    .unwrap(),
            }),
        };
        let mut inner = SessionState {
            coordinator: Some(coordinator.clone()),
            ..SessionState::default()
        };
        inner.open_reviews.insert(
            ReviewId::new(),
            Review {
                expires: Deadline::Transaction(Instant::now()),
                payload: Payload::SignIn(
                    coordinator,
                    wire::ChallengeResponse {
                        nonce: "nonce".into(),
                        expires_at: SystemTime::UNIX_EPOCH,
                    },
                ),
            },
        );
        inner.ready_for_bundling = Some((VerificationId::new(), Vec::new()));
        inner.last_bundle = Some((BundleId::new(), HashMap::new()));

        inner.dialog_bundle = Some(bundle::BundleId::from_txids([]));

        inner.sign_out();

        assert!(inner.coordinator.is_none());
        assert!(inner.dialog_bundle.is_none());
        assert!(inner.open_reviews.is_empty());
        assert!(inner.ready_for_bundling.is_none());
        assert!(inner.last_bundle.is_none());
    }

    #[test]
    fn ledger_high_fee_boundaries() {
        assert!(!is_fee_high(10_000, 100_000));
        assert!(!is_fee_high(10_000, 100_001));
        assert!(is_fee_high(10_001, 100_001));
        assert!(is_fee_high(20_000, 200_000));
        assert!(!is_fee_high(19_999, 200_000));
        assert_eq!(format_key_slots(3), "@1, @2 and @3");
    }

    #[test]
    fn chain_report_failures_tell_wrong_from_waiting() {
        const CHAIN_ERROR: &str = "Contest abc: The contest must have exactly one input.";

        assert!(matches!(
            ReportFailure::from_chain(report::INPUT_MISMATCH.into()),
            ReportFailure::Wrong(_)
        ));

        for reason in [
            "Your Electrum server does not know the contest transaction abc.",
            "Contest abc: The ack transaction def is not mined yet.",
        ] {
            assert!(matches!(
                ReportFailure::from_chain(reason.into()),
                ReportFailure::Waiting(_)
            ));
        }

        // A message produced by the core itself, so a reworded core message fails this test.
        let fixture = payout_admin_core::test_support::Fixture::new(3, 2);
        let unknown = fixture
            .game(&fixture.deployment(), 0)
            .report()
            .for_inputs(&[], false, |contest| {
                report::claim_outpoint(&HashMap::new(), contest)
            })
            .unwrap_err();
        assert!(matches!(
            ReportFailure::from_chain(unknown),
            ReportFailure::Waiting(_)
        ));
        assert_eq!(
            String::from(ReportFailure::from_chain(CHAIN_ERROR.into())),
            CHAIN_ERROR
        );
    }

    #[test]
    fn the_first_confirmation_in_the_dialog_keeps_every_psbt_the_dialog_built() {
        let fixture = Fixture::new(3, 2);
        let deployment = fixture.deployment();
        let psbt_for = |variant: u32, coin: &block_payouts_tx::FeeInput| {
            block_payouts_tx::build_psbt(
                &deployment,
                &[block_payouts_tx::ConnectorRef::new(
                    fixture.game(&deployment, variant).claim_txid(),
                )],
                std::slice::from_ref(coin),
                &change(&fixture, 49_000),
            )
            .unwrap()
        };
        let coins = [
            fee_coin(&fixture, 0, 0, 50_000),
            fee_coin(&fixture, 0, 1, 50_000),
            fee_coin(&fixture, 0, 2, 50_000),
        ];
        let built = vec![psbt_for(0, &coins[0]), psbt_for(1, &coins[1])];
        let mut chain: HashMap<OutPoint, TxOut> = built
            .iter()
            .flat_map(|psbt| {
                psbt.unsigned_tx
                    .input
                    .iter()
                    .zip(&psbt.inputs)
                    .map(|(input, metadata)| {
                        (
                            input.previous_output,
                            metadata.witness_utxo.clone().unwrap(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let now = SystemTime::now();
        let created = Bundle::create(&deployment, now, built.clone(), &mut chain).unwrap();
        let mut state = SessionState::default();

        // The first confirmation reaches quorum on the first PSBT.
        let mut first = built[0].clone();
        sign_as(&fixture, &deployment, &mut first, 0);
        sign_as(&fixture, &deployment, &mut first, 1);
        sign_fee(&fixture, &mut first, &coins[0], 0);
        assert!(
            0 < state
                .add_dialog_signature(&deployment, Some(created), &first, now)
                .unwrap()
        );
        let bundle_id = state.dialog_bundle.unwrap();

        // The unsigned sibling stays in the bundle, and the complete PSBT is broadcast on the next
        // refresh, before the dialog closes.
        let refresh = state.database.refresh(&deployment, now, &BTreeMap::new());
        assert_eq!(refresh.pending.len(), 1);
        assert_eq!(refresh.pending[0].id, bundle_id);
        assert_eq!(refresh.pending[0].psbts.len(), 2);
        let due: Vec<Txid> = state
            .database
            .broadcast_due(&refresh)
            .into_iter()
            .map(|(txid, _)| txid)
            .collect();
        assert_eq!(due, vec![first.unsigned_tx.compute_txid()]);

        // A later confirmation goes into the same bundle at once.
        let mut second = built[1].clone();
        sign_as(&fixture, &deployment, &mut second, 0);
        assert_eq!(
            state
                .add_dialog_signature(&deployment, None, &second, now)
                .unwrap(),
            1
        );
        assert_eq!(state.dialog_bundle, Some(bundle_id));

        // A transaction outside the dialog's bundle is refused.
        let mut foreign = psbt_for(2, &coins[2]);
        sign_as(&fixture, &deployment, &mut foreign, 0);
        assert!(state
            .add_dialog_signature(&deployment, None, &foreign, now)
            .is_err());
    }

    #[test]
    fn a_shared_fee_coin_is_no_refusal_and_only_signed_psbts_keep_reservations() {
        let fixture = Fixture::new(3, 2);
        let deployment = fixture.deployment();
        let coin = fee_coin(&fixture, 0, 0, 50_000);
        let build = |variant: u32| {
            block_payouts_tx::build_psbt(
                &deployment,
                &[block_payouts_tx::ConnectorRef::new(
                    fixture.game(&deployment, variant).claim_txid(),
                )],
                std::slice::from_ref(&coin),
                &change(&fixture, 49_000),
            )
            .unwrap()
        };
        let mut signed = build(0);
        sign_fee(&fixture, &mut signed, &coin, 0);
        let competing = build(1);
        let wallet_coin = coin.txout().script_pubkey;
        let is_mine = |script: &bitcoin::ScriptBuf| *script == wallet_coin;
        assert!(has_own_fee_signature(&signed, is_mine));
        assert!(!has_own_fee_signature(&competing, is_mine));

        // The coin is reserved by this admin's signed PSBT: the competing one may still be signed.
        let reserved = vec![coin.outpoint()];
        assert!(reservations_blocking_fee_coins(reserved.clone(), [&signed]).is_empty());
        // A coin reserved by an Admin Wallet send blocks it.
        assert_eq!(
            reservations_blocking_fee_coins(reserved, []),
            HashSet::from([coin.outpoint()])
        );
    }

    #[test]
    fn signing_a_pending_psbt_rechecks_the_false_claim_reports_that_verified_it() {
        let fixture = Fixture::new(3, 2);
        let deployment = fixture.deployment();
        let game = fixture.game(&deployment, 0);
        let reports = [game.report()];
        let valid = report::verify_reports(&deployment, &reports, &game.lookup(), &HashMap::new());
        let claim = valid[0].new_claim_admin_payout_outpoint().unwrap();
        assert!(check_pending_verdicts(&valid, &[claim]).is_ok());

        // A shallow reorganization takes the contest out of its block; the claim stays unspent.
        let contest = game.report().contest_txids()[0];
        let mut reorganized = game.lookup();
        let unmined = MinedTx::new(reorganized[&contest].tx().clone(), None);
        reorganized.insert(contest, unmined);
        let stale = report::verify_reports(&deployment, &reports, &reorganized, &HashMap::new());
        assert!(check_pending_verdicts(&stale, &[claim]).is_err());

        let spent_connector: HashMap<_, _> = [(claim, ConnectorState::SpentConfirmed)].into();
        let spent = report::verify_reports(&deployment, &reports, &game.lookup(), &spent_connector);
        assert!(check_pending_verdicts(&spent, &[claim]).is_err());

        // The reports must cover every claim input.
        let other_claim = OutPoint::new(Txid::from_byte_array([3; 32]), 1);
        assert!(check_pending_verdicts(&valid, &[claim, other_claim]).is_err());
        assert!(check_pending_verdicts(&valid, &[]).is_err());
    }

    #[test]
    fn change_and_version_specific_device_checklists_are_bound_to_transaction() {
        let fixture = Fixture::new(3, 2);
        let deployment = fixture.deployment();
        let coin = fee_coin(&fixture, 0, 0, 50_000);
        let psbt = block_payouts_tx::build_psbt(
            &deployment,
            &[block_payouts_tx::ConnectorRef::new(Txid::from_byte_array(
                [7; 32],
            ))],
            &[coin],
            &change(&fixture, 49_000),
        )
        .unwrap();
        block_payouts_tx::check_change_output(&deployment, &psbt).unwrap();
        assert!(has_unsigned_own_fee_inputs(&deployment, &deployment.signers()[0], &psbt).unwrap());
        assert!(
            !has_unsigned_own_fee_inputs(&deployment, &deployment.signers()[1], &psbt).unwrap()
        );
        // Correctly derived origins do not prove ownership of a different script.
        let mut misleading = psbt.clone();
        let other = deployment.signers()[1].clone();
        let AdminWalletKey { key, path } =
            derive_admin_wallet_key(&other, deployment.network(), KeychainKind::Internal, 0)
                .unwrap();
        misleading.outputs[0]
            .tap_key_origins
            .insert(key, (vec![], (other.fingerprint(), path)));
        misleading.unsigned_tx.output[0].script_pubkey =
            bitcoin::ScriptBuf::new_p2tr(&bitcoin::secp256k1::Secp256k1::new(), key, None);
        misleading.outputs[0].tap_internal_key = Some(key);
        block_payouts_tx::check_change_output(&deployment, &misleading).unwrap();
        assert!(
            !has_unsigned_own_fee_inputs(&deployment, &deployment.signers()[0], &misleading)
                .unwrap()
        );
        misleading = psbt.clone();
        misleading.inputs[1].tap_internal_key = Some(other.xonly());
        misleading.inputs[1]
            .witness_utxo
            .as_mut()
            .unwrap()
            .script_pubkey = bitcoin::ScriptBuf::new_p2tr(
            &bitcoin::secp256k1::Secp256k1::new(),
            other.xonly(),
            None,
        );
        assert!(
            !has_unsigned_own_fee_inputs(&deployment, &deployment.signers()[0], &misleading)
                .unwrap()
        );
        let blocked = inputs_of_pending_block_payouts_txs([&psbt]);
        assert_eq!(
            blocked,
            psbt.unsigned_tx
                .input
                .iter()
                .map(|input| input.previous_output)
                .collect::<Vec<_>>()
        );
        let mut identity = Identity {
            signer: deployment.signers()[0].clone(),
            app: device::LedgerApp {
                name: "Bitcoin Test".into(),
                version: (2, 4, 6),
            },
            network: deployment.network(),
        };
        let store = PolicyStore::new(None);
        let old = identity
            .ledger_screens(&deployment, &psbt, true, &store)
            .unwrap();
        assert_eq!(old[0], "Register account");
        assert!(old.iter().any(|screen| screen == "Amount: 0.00049 TEST"));
        assert!(old.iter().any(|screen| screen == "Fees: 0.0000133 TEST"));
        assert!(old
            .iter()
            .any(|screen| screen == "Amount: 0 TEST (self-transfer)"));
        assert!(old.iter().any(|screen| screen.starts_with("To: tb1p")));
        assert!(!old
            .iter()
            .any(|screen| screen.starts_with("External amounts:")));
        identity.app.version = (2, 5, 1);
        let new = identity
            .ledger_screens(&deployment, &psbt, true, &store)
            .unwrap();
        assert!(new
            .iter()
            .any(|screen| screen == "External amounts: 0.0005 TEST"));
        assert!(new
            .iter()
            .any(|screen| screen == "External amounts: 0.0000033 TEST"));
        assert!(new
            .iter()
            .any(|screen| screen == "Spending path #1: Any 2 of @1, @2 and @3 must sign"));
        let expensive = block_payouts_tx::build_psbt(
            &deployment,
            &[block_payouts_tx::ConnectorRef::new(Txid::from_byte_array(
                [9; 32],
            ))],
            &[fee_coin(&fixture, 0, 0, 200_000)],
            &change(&fixture, 150_000),
        )
        .unwrap();
        for version in [(2, 4, 6), (2, 5, 1)] {
            identity.app.version = version;
            for own in [false, true] {
                let lines = identity
                    .ledger_screens(&deployment, &expensive, own, &store)
                    .unwrap();
                assert_eq!(
                    lines
                        .iter()
                        .filter(|screen| screen.starts_with("High fees warning"))
                        .count(),
                    if own { 2 } else { 1 }
                );
            }
        }
        assert!(!old
            .iter()
            .any(|screen_line| screen_line.starts_with("High fees warning")));
        let policy = policy::admin_multisig_policy(&deployment, deployment.covenant());
        store
            .save(
                identity.signer.fingerprint(),
                &device::policy_id(&policy),
                &[1; 32],
            )
            .unwrap();
        assert!(!identity
            .ledger_screens(&deployment, &psbt, false, &store)
            .unwrap()
            .iter()
            .any(|screen_line| screen_line == "Register account"
                || screen_line.starts_with("Account name:")));
        let mut foreign = psbt.clone();
        foreign.outputs[0].tap_key_origins.clear();
        assert!(block_payouts_tx::check_change_output(&deployment, &foreign).is_err());
        assert!((device::LedgerApp {
            name: "Bitcoin Test".into(),
            version: (2, 4, 5)
        })
        .check_supported(Network::Regtest)
        .is_err());
        assert!(identity.app.check_supported(Network::Bitcoin).is_err());
    }

    #[test]
    fn first_change_index_does_not_advance_during_bundling() {
        let fixture = Fixture::new(2, 1);
        let me = fixture.deployment().signers()[0].clone();
        let mut wallet = crate::infrastructure::admin_wallet::wallet::load_watch_only_admin_wallet(
            &me.account_xpub().to_string(),
            Network::Regtest,
            Some(u32::from_le_bytes(me.fingerprint().to_bytes())),
            "86'/1'/73'",
        )
        .unwrap();
        assert_eq!(first_unused_change_index(&wallet), 0);
        wallet.reveal_next_address(bdk_wallet::KeychainKind::Internal);
        assert_eq!(first_unused_change_index(&wallet), 0);
        wallet.mark_used(bdk_wallet::KeychainKind::Internal, 0);
        assert_eq!(first_unused_change_index(&wallet), 1);
        check_admin_wallet_matches_signer(&wallet, &me, Network::Regtest).unwrap();
        assert!(check_admin_wallet_matches_signer(&wallet, &me, Network::Bitcoin).is_err());
    }
}
