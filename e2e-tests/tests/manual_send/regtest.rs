use std::num::NonZeroU8;
use std::process::Command;
use std::sync::Arc;

use alpen_multisig_e2e_tests::fixtures::{
    administration_init_config, parse_admin_section, DEMO_COSIGN_MNEMONIC, FAST_ENACTMENT,
};
use alpen_multisig_e2e_tests::test_harness::{AsmTestHarness, AsmTestHarnessBuilder};
use anyhow::{anyhow, ensure, Context, Result};
use axum::{routing::post, Json, Router};
use bitcoin::{Amount, BlockHash, Denomination, Network, Transaction};
use bitcoind_async_client::traits::{Reader, Wallet};
use desktop_app::application::commit_funding::{CommitFunding, CommitFundingError};
use desktop_app::application::orchestrator_client::{
    CompleteOrchestratorAuthRequest, OrchestratorClient, StartOrchestratorAuthRequest,
};
use desktop_app::application::{
    pending_reveals, proposals,
    tx_broadcaster::{PairBroadcastError, TxBroadcastError, TxBroadcaster},
};
use desktop_app::domain::action::{Action, MultisigUpdate};
use desktop_app::domain::authority::Authority;
use desktop_app::domain::fee_rate::FeeRate;
use desktop_app::domain::proposal::{Proposal, Signature};
use desktop_app::domain::signer_id::SignerId;
use desktop_app::infrastructure::{
    action_codec, bitcoin_rpc::HttpBitcoinRpcClient, node_broadcaster::NodeBroadcaster,
    orchestrator_client::HttpOrchestratorClient, signing,
};
use serde_json::{json, Value};
use strata_asm_worker::{test_utils::TestAsmWorkerContext, AnchorStateStore};
use strata_btc_types::BlockHashExt;
use strata_identifiers::L1BlockCommitment;
use tokio::sync::{Mutex, MutexGuard};

use super::super::{orchestrator_binary, TestServer};

const NETWORK: Network = Network::Regtest;
pub const ADDED_SIGNER: [u8; 20] = [0x42; 20];

async fn anchor_by_hash(context: &TestAsmWorkerContext, parameter: &Value) -> Result<Value> {
    let hash: BlockHash = serde_json::from_value(parameter.clone())?;
    let height = context.client.get_block_height(&hash).await?;
    let block = L1BlockCommitment::new(height.try_into()?, hash.to_l1_block_id());

    Ok(json!(context.get_anchor_state(&block)?))
}

async fn serve_asm(harness: &AsmTestHarness) -> Result<String> {
    let monitor = harness.asm_handle.monitor().clone();
    let context = harness.context.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let handler = move |Json(request): Json<Value>| {
        let context = context.clone();
        let monitor = monitor.clone();

        async move {
            let result = match request["method"].as_str() {
                Some("strata_asm_getStatus") => Ok(json!(monitor.get_current())),
                Some("strata_asm_getAnchorState") => {
                    anchor_by_hash(&context, &request["params"][0]).await
                }
                method => Err(anyhow!("unexpected ASM RPC method {method:?}")),
            };
            let response = match result {
                Ok(state) => json!({"jsonrpc":"2.0", "id":request["id"], "result":state}),
                Err(error) => {
                    json!({"jsonrpc":"2.0", "id":request["id"], "error":{"code":-32000,"message":error.to_string()}})
                }
            };

            Json(response)
        }
    };
    let app = Router::new().route("/", post(handler));
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve harness ASM") });

    Ok(url)
}

pub fn update_hex(signer: SignerId) -> Result<String> {
    let update = MultisigUpdate {
        role: Authority::StrataAdmin,
        add_signers: vec![signer],
        remove_signers: vec![],
        new_threshold: NonZeroU8::new(2).unwrap(),
    };

    Ok(action_codec::encode_hex(&Action::MultisigUpdate(update))?)
}

fn sign_digest(mnemonic: &str, digest: &str) -> Signature {
    let path = format!("{}/0", FAST_ENACTMENT.derivation_path_prefix);
    let signature =
        signing::sign_with_mnemonic_path(mnemonic, FAST_ENACTMENT.passphrase, &path, digest)
            .expect("fixture signer");

    Signature {
        signer_pubkey: signature.public_key_hex,
        signature_hex: signature.signature_hex,
    }
}

pub fn signature(mnemonic: &str, number: u64, action_hex: &str) -> Signature {
    let digest = signing::compute_sighash(number, action_hex, NETWORK).expect("action digest");

    sign_digest(mnemonic, &digest.sighash_hex)
}

async fn auth_request(base_url: &str, mnemonic: &str) -> Result<CompleteOrchestratorAuthRequest> {
    let challenge = HttpOrchestratorClient::new(base_url.to_owned())
        .auth_challenge(StartOrchestratorAuthRequest {
            authority: "strata_admin".into(),
        })
        .await?;
    let signed = sign_digest(mnemonic, &challenge.challenge_hex);

    Ok(CompleteOrchestratorAuthRequest {
        challenge_id: challenge.challenge_id,
        signer_pubkey: signed.signer_pubkey,
        signature_hex: signed.signature_hex,
        signature_format: "p2wpkh-tx-binding".into(),
    })
}

pub async fn login(base_url: &str, mnemonic: &str) -> Result<HttpOrchestratorClient> {
    let client = HttpOrchestratorClient::new(base_url.to_owned());
    let session = client
        .auth_verify(auth_request(base_url, mnemonic).await?)
        .await?;

    Ok(client.with_bearer_token(session.token))
}

// Bitcoin Core signs the funding transaction and returns it to the desktop before broadcast.
struct RegtestWallet {
    url: String,
    user: String,
    password: String,
}

impl RegtestWallet {
    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let reply: Value = reqwest::Client::new()
            .post(&self.url)
            .basic_auth(&self.user, Some(&self.password))
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()
            .await?
            .json()
            .await?;
        ensure!(reply["error"].is_null(), "{method}: {}", reply["error"]);

        Ok(reply["result"].clone())
    }
}

#[async_trait::async_trait]
impl CommitFunding for RegtestWallet {
    async fn build_signed_commit(
        &self,
        address: &str,
        sats: u64,
        rate: bitcoin::FeeRate,
    ) -> Result<Transaction, CommitFundingError> {
        let params = json!({
            "outputs": [{(address): Amount::from_sat(sats).to_string_in(Denomination::Bitcoin)}],
            "fee_rate": rate.to_sat_per_vb_ceil(),
            "options": {"add_to_wallet":false},
        });
        let result = self
            .rpc("send", params)
            .await
            .map_err(|error| CommitFundingError::AdminWallet(error.to_string()))?;
        let signed = result["hex"]
            .as_str()
            .expect("Core returned a signed commit");

        Ok(bitcoin::consensus::encode::deserialize_hex(signed).expect("signed commit hex"))
    }
}

// The manual command waits for confirmation. Mine its pair as soon as the node accepts it.
struct MiningBroadcaster {
    node: NodeBroadcaster,
    chain: Arc<AsmTestHarness>,
}

#[async_trait::async_trait]
impl TxBroadcaster for MiningBroadcaster {
    fn name(&self) -> &'static str {
        self.node.name()
    }

    async fn broadcast_pair(&self, commit: &str, reveal: &str) -> Result<(), PairBroadcastError> {
        self.node.broadcast_pair(commit, reveal).await?;
        self.chain
            .mine_block(None)
            .await
            .expect("mine the accepted pair");

        Ok(())
    }

    async fn broadcast_one(&self, transaction: &str) -> Result<(), TxBroadcastError> {
        self.node.broadcast_one(transaction).await
    }
}

pub struct Regtest {
    pub chain: Arc<AsmTestHarness>,
    pub server: TestServer,
    pub asm_url: String,
    pub creator: HttpOrchestratorClient,
    wallet: RegtestWallet,
    bitcoin: Arc<HttpBitcoinRpcClient>,
    _desktop_session: MutexGuard<'static, ()>,
}

impl Regtest {
    pub async fn start() -> Result<Option<Self>> {
        if Command::new("bitcoind").arg("--version").output().is_err() {
            eprintln!("Skipping regtest because bitcoind is unavailable");

            return Ok(None);
        }

        // Desktop commands share a single native login for the process.
        static DESKTOP_SESSION: Mutex<()> = Mutex::const_new(());
        let desktop_session = DESKTOP_SESSION.lock().await;
        let config =
            administration_init_config(&parse_admin_section(FAST_ENACTMENT.admin_section_json));
        let chain = AsmTestHarnessBuilder::default()
            .with_admin_config(config)
            .with_txindex()
            .build()
            .await?;
        let asm_url = serve_asm(&chain).await?;
        let cookie = chain
            .bitcoind
            .params
            .get_cookie_values()?
            .context("regtest cookie")?;
        let wallet = RegtestWallet {
            url: chain.bitcoind.rpc_url(),
            user: cookie.user,
            password: cookie.password,
        };
        let bitcoin = Arc::new(HttpBitcoinRpcClient::new(
            &wallet.url,
            &wallet.user,
            &wallet.password,
        ));
        let mut command = Command::new(orchestrator_binary());
        command
            .env("STRATA_ADMIN_STATE_RPC_URL", &asm_url)
            .env("BITCOIN_NETWORK", "regtest")
            .env("BITCOIN_RPC_URL", &wallet.url)
            .env("BITCOIN_RPC_USER", &wallet.user)
            .env("BITCOIN_RPC_PASS", &wallet.password)
            .env("DATABASE_URL", "")
            .env("ORCHESTRATOR_PROFILE", "test");
        let server = TestServer::start_with(command).await;
        let base_url = &server.base_url;
        desktop_app::application::orchestrator_auth::complete_auth(
            base_url,
            auth_request(base_url, FAST_ENACTMENT.mnemonic).await?,
        )
        .await
        .map_err(anyhow::Error::msg)?;
        let creator =
            desktop_app::application::orchestrator_auth::authenticated_client_for(base_url)
                .map_err(anyhow::Error::msg)?;

        Ok(Some(Self {
            chain: Arc::new(chain),
            server,
            asm_url,
            creator,
            wallet,
            bitcoin,
            _desktop_session: desktop_session,
        }))
    }

    pub async fn create_pending(&self, action_hex: &str) -> Result<Proposal> {
        let number = self.creator.get_next_seq_no().await?;
        let signed = signature(FAST_ENACTMENT.mnemonic, number, action_hex);
        let proposal =
            proposals::create_update_action(&self.creator, action_hex, number, &signed, None)
                .await?;
        assert_eq!(proposal.status, "pending");
        assert_eq!(proposal.signatures.len(), 1);

        Ok(proposal)
    }

    pub async fn send_manual(
        &self,
        action_hex: &str,
        number: u64,
        initial: Signature,
    ) -> Result<()> {
        let signatures = [initial, signature(DEMO_COSIGN_MNEMONIC, number, action_hex)];
        let sources: [Arc<dyn TxBroadcaster>; 1] = [Arc::new(MiningBroadcaster {
            node: NodeBroadcaster::new(self.bitcoin.clone()),
            chain: self.chain.clone(),
        })];
        let pending = pending_reveals::new();
        let cache = Default::default();
        let change = self.chain.client.get_new_address().await?.script_pubkey();
        let (_, reveal) = proposals::broadcast_manual(
            &sources,
            self.bitcoin.as_ref(),
            &self.asm_url,
            self.chain.asm_params.magic,
            NETWORK,
            action_hex,
            number,
            "strata_admin",
            &signatures,
            FeeRate::new(5_000, 1_000)?,
            20,
            30_000,
            &self.wallet,
            change,
            &pending,
            &cache,
        )
        .await?;
        let block = self
            .chain
            .client
            .get_block_hash(self.chain.get_processed_height()?)
            .await?;

        self.assert_reveal_mined(block, &reveal).await
    }

    async fn assert_reveal_mined(&self, block: BlockHash, reveal: &str) -> Result<()> {
        let block = self.chain.get_block(block).await?;
        assert!(block
            .txdata
            .iter()
            .any(|transaction| transaction.compute_txid().to_string() == reveal));

        Ok(())
    }

    pub async fn manual_update(&self) -> Result<Proposal> {
        let proposal = self
            .create_pending(&update_hex(SignerId::from_program(ADDED_SIGNER))?)
            .await?;
        let initial = &proposal.signatures[0];
        self.send_manual(
            &proposal.action_hex,
            proposal.seq_no,
            Signature {
                signer_pubkey: initial.signer_pubkey.clone(),
                signature_hex: initial.signature_hex.clone(),
            },
        )
        .await?;

        Ok(self.creator.get_proposal(&proposal.action_id).await?)
    }

    pub async fn send_online(&self, approved: &Proposal) -> Result<()> {
        let sources: [Arc<dyn TxBroadcaster>; 1] =
            [Arc::new(NodeBroadcaster::new(self.bitcoin.clone()))];
        let (_, reveal) = proposals::submit_commit_then_reveal(
            &self.creator,
            &sources,
            &self.asm_url,
            self.chain.asm_params.magic,
            NETWORK,
            &approved.action_id,
            FeeRate::new(5_000, 1_000)?,
            &self.wallet,
            self.chain.client.get_new_address().await?.script_pubkey(),
            &pending_reveals::new(),
            &Default::default(),
            proposals::SendMode::Claim,
        )
        .await?;
        let hash = self.chain.mine_block(None).await?;

        self.assert_reveal_mined(hash, &reveal).await
    }
}
