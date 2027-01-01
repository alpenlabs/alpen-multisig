//! Test harness for running the ASM worker as a service against Bitcoin regtest.
//!
//! This module provides subprotocol-agnostic integration-test infrastructure:
//! - Bitcoin regtest node and RPC client (via `strata-test-utils-btcio`)
//! - ASM worker service lifecycle
//! - Block mining and submission to the worker
//! - ASM state queries (processed height, latest state, manifests, MMR leaves)
//! - Generic SPS-50 envelope transaction building (optionally SPS-51 with a keypair)
//!
//! Subprotocol-specific helpers (admin action submission, checkpoint ops, bridge
//! deposit processing, …) are intentionally NOT part of this harness. They will
//! land as extension traits in dedicated modules once there are tests that need
//! them. Today the only harness consumer is `e2e_harness_hello_world`, which
//! exercises the core builder + block mining + state query surface.
//!
//! # Example
//!
//! ```ignore
//! use alpen_multisig_e2e_tests::test_harness::AsmTestHarnessBuilder;
//!
//! let harness = AsmTestHarnessBuilder::default().build().await?;
//! let _hash = harness.mine_block(None).await?;
//! let processed_height = harness.get_processed_height()?;
//! ```

use std::sync::Arc;

use bitcoin::{
    absolute::LockTime,
    blockdata::script,
    hashes::Hash,
    key::UntweakedKeypair,
    secp256k1::{All, Message, Secp256k1, XOnlyPublicKey, SECP256K1},
    sighash::{Prevouts, SighashCache, TapSighashType},
    taproot::{LeafVersion, TaprootBuilder, TaprootSpendInfo},
    transaction::Version,
    Address, Amount, Block, BlockHash, Network, OutPoint, ScriptBuf, Sequence, Transaction, TxIn,
    TxOut, Txid, Witness,
};
use bitcoind_async_client::{
    traits::{Reader, Wallet},
    Client,
};
use corepc_node::Node;
use rand::RngCore;
use strata_asm_common::{AnchorState, AsmManifestHash, AsmSpec};
use strata_asm_params::{
    AdministrationInitConfig, AsmParams, AsmRuntimeParams, BridgeInitConfig, CheckpointInitConfig,
    SubprotocolInstance,
};
use strata_asm_spec::StrataAsmSpec;
use strata_asm_worker::{
    test_utils::{get_l1_anchor, TestAsmWorkerContext},
    AnchorStateStore, AsmWorkerBuilder, AsmWorkerHandle, ExecutionRegistry, ManifestMmrStore,
};
use strata_identifiers::L1BlockCommitment;
use strata_l1_envelope_fmt::{build_envelope_script, EnvelopeScriptBuilder};
use strata_l1_txfmt::{ParseConfig, TagData};
use strata_predicate::PredicateKey;
use strata_tasks::{TaskExecutor, TaskManager};
use strata_test_utils_arb::ArbitraryGenerator;
use tokio::{runtime::Handle, task::block_in_place};

// Test Harness

/// Test harness that manages ASM worker service and Bitcoin regtest.
///
/// This struct provides core infrastructure for integration tests:
/// - Bitcoin regtest node and RPC client
/// - ASM worker service lifecycle
/// - Block mining and submission
/// - State queries
/// - Generic SPS-50 transaction building
///
/// Subprotocol-specific methods are provided via extension traits
/// (`AdminExt`, `CheckpointExt`, etc.) implemented in their respective modules.
#[derive(Debug)]
pub struct AsmTestHarness {
    /// Bitcoin regtest node
    pub bitcoind: Node,
    /// Bitcoin RPC client
    pub client: Arc<Client>,
    /// ASM worker handle for submitting blocks
    pub asm_handle: AsmWorkerHandle,
    /// ASM worker context for querying state
    pub context: TestAsmWorkerContext,
    /// ASM-specific parameters
    pub asm_params: Arc<AsmParams>,
    /// Task executor for spawning tasks
    pub executor: TaskExecutor,
    /// Genesis block height
    pub genesis_height: u64,
}

impl AsmTestHarness {
    /// Default transaction fee.
    pub const DEFAULT_FEE: Amount = Amount::from_sat(1000);

    // Block Mining

    /// Mine a block and wait for ASM worker to process it.
    ///
    /// This will:
    /// 1. Mine a block on regtest (coinbase to given address or a new one)
    /// 2. Submit the block hash to ASM worker
    /// 3. Wait until ASM worker has processed the block
    ///
    /// When this method returns, the block is guaranteed to be processed by ASM.
    ///
    /// # Returns
    /// The block hash of the mined block
    pub async fn mine_block(&self, address: Option<bitcoin::Address>) -> anyhow::Result<BlockHash> {
        // Mine block
        let address = match address {
            Some(addr) => addr,
            None => self.client.get_new_address().await?,
        };

        let block_hashes =
            strata_test_utils_btcio::mine_blocks(&self.bitcoind, &self.client, 1, Some(address))
                .await?;

        let block_hash = block_hashes[0];

        // Submit to ASM worker and wait for processing to complete. The worker resolves the
        // height itself, and the block is fully processed when this returns.
        block_in_place(|| self.asm_handle.submit_block(block_hash))?;

        Ok(block_hash)
    }

    /// Mine multiple blocks, waiting for each to be processed by ASM.
    ///
    /// # Arguments
    /// * `count` - Number of blocks to mine
    ///
    /// # Returns
    /// Vector of block hashes
    pub async fn mine_blocks(&self, count: usize) -> anyhow::Result<Vec<BlockHash>> {
        let mut hashes = Vec::new();
        for _ in 0..count {
            let hash = self.mine_block(None).await?;
            hashes.push(hash);
        }
        Ok(hashes)
    }

    /// Mine until the tip reaches `target_height`, and check that it landed exactly there.
    ///
    /// Tests that care about an activation boundary must read heights from the chain rather than
    /// count blocks: `submit_and_mine_tx` mines as many blocks as it takes to confirm, so a count
    /// taken from a guess about the tip is a race. A target at or below the tip mines nothing.
    pub async fn mine_to(&self, target_height: u64) -> anyhow::Result<()> {
        let tip = self.get_chain_tip().await?;
        let _ = self
            .mine_blocks(target_height.saturating_sub(tip) as usize)
            .await?;
        anyhow::ensure!(
            self.get_chain_tip().await? == target_height.max(tip),
            "mining must end at the requested measured height"
        );
        Ok(())
    }

    // Transaction Submission

    /// Submit a transaction to Bitcoin regtest mempool.
    ///
    /// Note: The transaction must be valid and properly funded
    pub async fn submit_transaction(
        &self,
        tx: &bitcoin::Transaction,
    ) -> anyhow::Result<bitcoin::Txid> {
        let result = self.bitcoind.client.send_raw_transaction(tx)?;
        Ok(result.0.parse()?)
    }

    /// Submit a transaction to mempool and mine blocks until it's included.
    ///
    /// Keeps mining blocks until the transaction is confirmed, then waits for
    /// ASM worker to process the block before returning.
    ///
    /// # Returns
    /// The block hash containing the transaction
    pub async fn submit_and_mine_tx(&self, tx: &Transaction) -> anyhow::Result<BlockHash> {
        let txid = self.submit_transaction(tx).await?;

        // Mine blocks until tx is confirmed
        for _ in 0..10 {
            let block_hash = self.mine_block(None).await?;
            let block = self.get_block(block_hash).await?;

            // Check if our tx is in this block
            if block.txdata.iter().any(|t| t.compute_txid() == txid) {
                return Ok(block_hash);
            }
        }

        anyhow::bail!("Transaction {txid} not included after 10 blocks")
    }

    // State Queries

    /// Get the current chain tip height from Bitcoin.
    pub async fn get_chain_tip(&self) -> anyhow::Result<u64> {
        Ok(self.client.get_blockchain_info().await?.blocks.into())
    }

    /// Get the current processed height from ASM state.
    pub fn get_processed_height(&self) -> anyhow::Result<u64> {
        let (commitment, _) = self
            .get_latest_asm_state()?
            .ok_or_else(|| anyhow::anyhow!("No ASM state available"))?;
        Ok(commitment.height() as u64)
    }

    /// Get the latest anchor state from the worker context, with the block it was built up to.
    pub fn get_latest_asm_state(&self) -> anyhow::Result<Option<(L1BlockCommitment, AnchorState)>> {
        Ok(self
            .context
            .get_latest_anchor_state()?
            .map(|state| (state.last_processed_block(), state)))
    }

    /// Get the anchor state at a specific block.
    pub fn get_asm_state_at(&self, blockid: &L1BlockCommitment) -> anyhow::Result<AnchorState> {
        Ok(self.context.get_anchor_state(blockid)?)
    }

    /// Get a block from Bitcoin.
    pub async fn get_block(&self, block_hash: BlockHash) -> anyhow::Result<Block> {
        Ok(self.client.get_block(&block_hash).await?)
    }

    /// Get the number of MMR leaves (sentinels plus manifest hashes) stored.
    pub fn get_mmr_leaf_count(&self) -> u64 {
        self.context.mmr_leaf_count()
    }

    /// Get a manifest hash by leaf index.
    pub fn get_manifest_hash(&self, index: u64) -> anyhow::Result<AsmManifestHash> {
        Ok(self.context.get_manifest_hash(index)?)
    }

    // Funding & Wallet

    /// Create a funding UTXO for transaction building.
    ///
    /// This uses Bitcoin Core's send_to_address to create a new UTXO
    /// with the specified amount, which can then be used as an input.
    ///
    /// # Arguments
    /// * `address` - Address to send funds to
    /// * `amount` - Amount to send (including fees)
    ///
    /// # Returns
    /// (txid, vout) of the created UTXO
    pub(crate) async fn create_funding_utxo(
        &self,
        address: &Address,
        amount: Amount,
    ) -> anyhow::Result<(Txid, u32)> {
        let funding_txid_str = self
            .bitcoind
            .client
            .send_to_address(address, amount)?
            .0
            .to_string();
        let funding_txid: Txid = funding_txid_str.parse()?;

        let funding_tx = self
            .client
            .get_raw_transaction_verbosity_zero(&funding_txid)
            .await?
            .0;

        let prev_vout = funding_tx
            .output
            .iter()
            .enumerate()
            .find(|(_, output)| output.script_pubkey == address.script_pubkey())
            .map(|(idx, _)| idx as u32)
            .ok_or_else(|| anyhow::anyhow!("Could not find output in funding transaction"))?;

        Ok((funding_txid, prev_vout))
    }

    // SPS-50 Transaction Building

    /// Build a funded SPS-50 envelope transaction with real UTXOs.
    ///
    /// This creates a proper Bitcoin transaction that:
    /// 1. Spends a real UTXO (funded by mining blocks)
    /// 2. Contains the payload in taproot envelope script format (SPS-51)
    /// 3. Has SPS-50 compliant OP_RETURN tag
    ///
    /// # Arguments
    /// * `sps50_tag` - SPS-50 tag data (subprotocol ID + tx type)
    /// * `payload` - Serialized payload to embed in witness
    pub async fn build_envelope_tx(
        &self,
        sps50_tag: TagData,
        payload: Vec<u8>,
    ) -> anyhow::Result<Transaction> {
        self.build_envelope_tx_inner(sps50_tag, payload, None).await
    }

    /// Build a funded SPS-50 envelope transaction with a specific envelope keypair.
    ///
    /// The keypair's public key is embedded in the envelope script per SPS-51,
    /// and the tapscript spend is signed with the keypair's secret key.
    pub async fn build_envelope_tx_with_keypair(
        &self,
        sps50_tag: TagData,
        payload: Vec<u8>,
        envelope_keypair: &UntweakedKeypair,
    ) -> anyhow::Result<Transaction> {
        self.build_envelope_tx_inner(sps50_tag, payload, Some(envelope_keypair))
            .await
    }

    async fn build_envelope_tx_inner(
        &self,
        sps50_tag: TagData,
        payload: Vec<u8>,
        envelope_keypair: Option<&UntweakedKeypair>,
    ) -> anyhow::Result<Transaction> {
        let fee = Self::DEFAULT_FEE;
        let dust_amount = Amount::from_sat(1000);
        let funding_amount = fee + dust_amount + Amount::from_sat(1000);

        let secp = Secp256k1::new();

        // Generate a random keypair (used as internal key in both paths)
        let mut rng = rand::thread_rng();
        let mut key_bytes = [0u8; 32];
        rng.fill_bytes(&mut key_bytes);
        let random_keypair = UntweakedKeypair::from_seckey_slice(&secp, &key_bytes)?;

        let keypair = envelope_keypair.unwrap_or(&random_keypair);
        let (internal_key, _parity) = XOnlyPublicKey::from_keypair(keypair);

        // Build the reveal script. When an envelope keypair is provided, use the
        // real SPS-51 envelope format (pubkey + OP_CHECKSIG + data). Otherwise
        // use a simple OP_TRUE envelope for subprotocols that don't need SPS-51.
        let reveal_script = if envelope_keypair.is_some() {
            EnvelopeScriptBuilder::with_pubkey(&internal_key.serialize())?
                .add_envelope(&payload)?
                .build()?
        } else {
            build_simple_envelope_script(&payload)
        };

        // Create taproot spend info
        let taproot_spend_info =
            create_taproot_spend_info(&secp, internal_key, reveal_script.clone())?;

        // Create taproot address for the commit output
        let taproot_address = Address::p2tr(
            &secp,
            internal_key,
            taproot_spend_info.merkle_root(),
            Network::Regtest,
        );

        // Fund the taproot address (commit transaction)
        let (commit_txid, commit_vout) = self
            .create_funding_utxo(&taproot_address, funding_amount)
            .await?;
        let commit_outpoint = OutPoint::new(commit_txid, commit_vout);

        // Build SPS-50 compliant OP_RETURN tag
        let op_return_script = ParseConfig::new(self.asm_params.genesis.magic)
            .encode_script_buf(&sps50_tag.as_ref())?;

        let op_return_output = TxOut {
            value: Amount::ZERO,
            script_pubkey: op_return_script,
        };

        // Change output
        let change_amount = funding_amount - fee;
        let change_address = self.client.get_new_address().await?;
        let change_output = TxOut {
            value: change_amount,
            script_pubkey: change_address.script_pubkey(),
        };

        // Build control block for tapscript spend
        let control_block = taproot_spend_info
            .control_block(&(reveal_script.clone(), LeafVersion::TapScript))
            .ok_or_else(|| anyhow::anyhow!("Failed to create control block"))?;

        // Build unsigned tx first
        let tx_input = TxIn {
            previous_output: commit_outpoint,
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::new(),
        };

        let mut reveal_tx = Transaction {
            version: Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![tx_input],
            output: vec![op_return_output, change_output],
        };

        // Build witness. SPS-51 envelopes need a Schnorr signature; simple
        // envelopes just need the script and control block.
        let mut witness = Witness::new();
        if envelope_keypair.is_some() {
            let commit_output = TxOut {
                value: funding_amount,
                script_pubkey: taproot_address.script_pubkey(),
            };
            let leaf_hash =
                bitcoin::TapLeafHash::from_script(&reveal_script, LeafVersion::TapScript);
            let sighash = SighashCache::new(&reveal_tx).taproot_script_spend_signature_hash(
                0,
                &Prevouts::All(&[&commit_output]),
                leaf_hash,
                TapSighashType::Default,
            )?;
            let msg = Message::from_digest_slice(&sighash.to_byte_array())?;
            let signature = SECP256K1.sign_schnorr(&msg, keypair);
            witness.push(signature.as_ref());
        }
        witness.push(reveal_script.as_bytes());
        witness.push(control_block.serialize());
        reveal_tx.input[0].witness = witness;

        Ok(reveal_tx)
    }
}

// Helper Functions

/// Build a simple envelope script for subprotocols that don't need SPS-51 auth.
///
/// Creates an `OP_FALSE OP_IF <data> OP_ENDIF OP_TRUE` tapscript.
/// Uses [`build_envelope_script`] for the envelope body and appends `OP_TRUE`
/// so the tapscript leaves a truthy value on the stack (no CHECKSIG).
fn build_simple_envelope_script(payload: &[u8]) -> ScriptBuf {
    let envelope = build_envelope_script(payload).expect("envelope build should not fail in tests");
    script::Builder::from(envelope.into_bytes())
        .push_int(1)
        .into_script()
}

/// Create taproot spend info with reveal script.
///
/// Builds a taproot tree with the reveal script as a leaf.
fn create_taproot_spend_info(
    secp: &Secp256k1<All>,
    internal_key: XOnlyPublicKey,
    reveal_script: ScriptBuf,
) -> anyhow::Result<TaprootSpendInfo> {
    let taproot_spend_info = TaprootBuilder::new()
        .add_leaf(0, reveal_script)?
        .finalize(secp, internal_key)
        .map_err(|_| anyhow::anyhow!("Failed to finalize taproot spend info"))?;

    Ok(taproot_spend_info)
}

// Builder

/// Builder for [`AsmTestHarness`] with optional subprotocol config overrides.
///
/// Any subprotocol configs not explicitly set will use arbitrary-generated defaults.
///
/// # Example
///
/// ```ignore
/// let harness = AsmTestHarnessBuilder::default()
///     .with_admin_config(my_admin_config)
///     .build()
///     .await?;
/// ```
#[derive(Debug, Default)]
pub struct AsmTestHarnessBuilder {
    genesis_height: Option<u64>,
    admin_config: Option<AdministrationInitConfig>,
    bridge_config: Option<BridgeInitConfig>,
    checkpoint_config: Option<CheckpointInitConfig>,
    txindex: bool,
}

impl AsmTestHarnessBuilder {
    /// Default genesis block height for tests.
    pub const DEFAULT_GENESIS_HEIGHT: u64 = 101;

    /// Sets the genesis block height (default: [`Self::DEFAULT_GENESIS_HEIGHT`]).
    pub fn with_genesis_height(mut self, height: u64) -> Self {
        self.genesis_height = Some(height);
        self
    }

    /// Overrides the admin subprotocol config.
    pub fn with_admin_config(mut self, config: AdministrationInitConfig) -> Self {
        self.admin_config = Some(config);
        self
    }

    /// Overrides the bridge subprotocol config.
    pub fn with_bridge_config(mut self, config: BridgeInitConfig) -> Self {
        self.bridge_config = Some(config);
        self
    }

    /// Overrides the checkpoint subprotocol config.
    pub fn with_checkpoint_config(mut self, config: CheckpointInitConfig) -> Self {
        self.checkpoint_config = Some(config);
        self
    }

    /// Enables transaction indexing (`-txindex`) on the Bitcoin regtest node.
    ///
    /// Required for subprotocols that fetch confirmed non-wallet transactions
    /// as auxiliary data (e.g., bridge deposit processing needs the DRT).
    pub fn with_txindex(mut self) -> Self {
        self.txindex = true;
        self
    }

    /// Builds the test harness, applying any subprotocol config overrides.
    pub async fn build(self) -> anyhow::Result<AsmTestHarness> {
        // 1. Start Bitcoin regtest (with txindex if requested)
        let (bitcoind, client) = if self.txindex {
            strata_test_utils_btcio::get_bitcoind_and_client_with_txindex()
        } else {
            strata_test_utils_btcio::get_bitcoind_and_client()
        };

        self.build_with_node(bitcoind, client).await
    }

    /// Use a fresh node with a test-specific mempool policy.
    pub async fn build_with_node(
        self,
        bitcoind: Node,
        client: Client,
    ) -> anyhow::Result<AsmTestHarness> {
        let genesis_height = self.genesis_height.unwrap_or(Self::DEFAULT_GENESIS_HEIGHT);
        let client = Arc::new(client);

        // 2. Mine blocks to genesis height
        strata_test_utils_btcio::mine_blocks(&bitcoind, &client, genesis_height as usize, None)
            .await?;

        let genesis_hash = client.get_block_hash(genesis_height).await?;

        // 3. Setup parameters
        let genesis_view = get_l1_anchor(&client, &genesis_hash).await?;

        // 4. Build AsmParams via arbitrary, then apply overrides
        let mut asm_params = AsmParams {
            genesis: ArbitraryGenerator::new().generate(),
            runtime: AsmRuntimeParams { spec_v2: None },
        };

        for instance in &mut asm_params.genesis.subprotocols {
            match instance {
                SubprotocolInstance::Admin(ref mut cfg) => {
                    if let Some(ref override_cfg) = self.admin_config {
                        *cfg = override_cfg.clone();
                    }
                }
                SubprotocolInstance::Bridge(ref mut cfg) => {
                    if let Some(ref override_cfg) = self.bridge_config {
                        *cfg = override_cfg.clone();
                    }
                }
                SubprotocolInstance::Checkpoint(ref mut cfg) => {
                    if let Some(ref override_cfg) = self.checkpoint_config {
                        *cfg = override_cfg.clone();
                    }
                }
            }
        }

        // Also moves the checkpoint start to the anchor.
        asm_params.genesis.set_anchor(genesis_view);
        let asm_params = Arc::new(asm_params);

        // 5. Create worker context
        let context = TestAsmWorkerContext::new((*client).clone());

        // 6. Create task executor
        let task_manager = TaskManager::new(Handle::current());
        let executor = task_manager.create_executor();

        // 7. Launch ASM worker service, with the spec registered under the predicate the genesis
        // names
        let predicate = PredicateKey::always_accept();
        let mut registry = ExecutionRegistry::default();
        registry.register(predicate.clone(), StrataAsmSpec)?;
        let asm_handle = AsmWorkerBuilder::new()
            .with_context(context.clone())
            .with_genesis(
                StrataAsmSpec.construct_genesis_state(&asm_params.genesis),
                predicate,
            )
            .with_registry(registry)
            .launch(&executor)?;

        let harness = AsmTestHarness {
            bitcoind,
            client,
            asm_handle,
            context,
            asm_params,
            executor,
            genesis_height,
        };

        // Submit genesis block and wait for processing to complete. Genesis already has a stored
        // anchor, so this is a no-op for the worker.
        block_in_place(|| harness.asm_handle.submit_block(genesis_hash))?;

        Ok(harness)
    }
}
