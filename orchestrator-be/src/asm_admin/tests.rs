//! The job that looks up outcomes, against ASM states in memory.
use std::{collections::BTreeMap, sync::Mutex};

use anyhow::Result;
use asm_admin_core::{
    bundle::{check_incoming, BundleFile, BUNDLE_TYPE, BUNDLE_VERSION},
    lookup::Nodes,
    state::{authorities, decode_admin},
    status::{Outcome, Status},
};
use bitcoin::{hashes::Hash, BlockHash, Network};
use serde_json::{json, Value};
use ssz::{Decode, Encode};
use strata_asm_admin_types::Role;
use strata_asm_common::{AnchorState, AsmSpec, SectionState, SectionStateExt, Subprotocol};
use strata_asm_proto_administration::{AdministrationSubprotocol, QueuedUpdate};
use strata_asm_spec::StrataAsmSpec;
use strata_asm_txs_admin::actions::{updates::Defcon3Update, UpdateAction};
use strata_identifiers::{Buf32, L1BlockCommitment};

use super::{database::Database, outcomes::OutcomeJob};

const ROLE: Role = Role::StrataSecurityCouncil;
const FIRST: u32 = 101;
const QUEUED_AT: u32 = 103;
const ACTIVATION: u32 = 110;

/// The ASM state after a block. The update with number one is queued from `QUEUED_AT` on, until
/// `leaves_at`. It never takes effect, so it ends Canceled or, at its activation, Superseded.
fn state(height: u32, block: BlockHash, leaves_at: u32) -> AnchorState {
    let example = include_str!("../../../scripts/asm-params.example.json").replace(
        "REPLACE_WITH_64_HEX_CHARS_FROM_getblockhash_101",
        &"00".repeat(32),
    );
    let mut state = StrataAsmSpec.construct_genesis_state(&serde_json::from_str(&example).unwrap());
    state.chain_view.pow_state.last_verified_block =
        L1BlockCommitment::new(height, Buf32(block.to_byte_array()).into());
    let mut admin = decode_admin(&state).unwrap();

    if (QUEUED_AT..leaves_at).contains(&height) {
        let update = UpdateAction::Defcon3(Defcon3Update);
        admin.enqueue(QueuedUpdate::new(7, update, ACTIVATION));
    }

    if QUEUED_AT <= height {
        // Only the ASM can set the last used number. In SSZ it follows the role's byte and the
        // four bytes that locate the signer list.
        let council = admin.authority_mut(ROLE).unwrap();
        let mut bytes = council.as_ssz_bytes();
        bytes[5..13].copy_from_slice(&1u64.to_le_bytes());
        *council = Decode::from_ssz_bytes(&bytes).unwrap();
        assert_eq!(council.last_seqno(), 1);
    }

    let section = state
        .sections
        .iter_mut()
        .find(|section| section.id == AdministrationSubprotocol::ID)
        .unwrap();
    *section = SectionState::from_state::<AdministrationSubprotocol>(&admin).unwrap();

    state
}

#[derive(Default)]
struct Chain {
    states: BTreeMap<u32, (BlockHash, AnchorState)>,
    old_states_read: usize,
    is_down: bool,
}

#[derive(Default)]
struct Memory(Mutex<Chain>);

impl Memory {
    /// Replace every block from `height` on, up to and including `newest`.
    fn mine(&self, height: u32, newest: u32, leaves_at: u32) {
        let mut chain = self.0.lock().unwrap();
        chain.states.split_off(&height);

        for height in height..=newest {
            let block = BlockHash::hash(&[height.to_le_bytes(), leaves_at.to_le_bytes()].concat());
            let state = state(height, block, leaves_at);
            chain.states.insert(height, (block, state));
        }
    }

    fn take_reads(&self) -> usize {
        std::mem::take(&mut self.0.lock().unwrap().old_states_read)
    }
}

impl Nodes for Memory {
    async fn ask_asm(&self, method: &'static str, parameters: Value) -> Result<Value, String> {
        let mut chain = self.0.lock().unwrap();

        if method == "strata_asm_getStatus" {
            let (_, (_, newest)) = chain.states.last_key_value().unwrap();

            return Ok(json!({"cur_state": newest}));
        }

        if chain.is_down {
            return Err("offline".into());
        }

        chain.old_states_read += 1;
        let asked: BlockHash = serde_json::from_value(parameters[0].clone()).unwrap();
        let found = chain.states.values().find(|(block, _)| *block == asked);

        Ok(json!(found.map(|(_, state)| state)))
    }

    async fn block_at(&self, height: u32) -> Result<BlockHash, String> {
        let chain = self.0.lock().unwrap();

        Ok(chain
            .states
            .get(&height)
            .map_or(BlockHash::all_zeros(), |(block, _)| *block))
    }
}

async fn upload(database: &Database) {
    let genesis = state(FIRST, BlockHash::all_zeros(), FIRST);
    let file = BundleFile {
        bundle_type: BUNDLE_TYPE.into(),
        version: BUNDLE_VERSION,
        network: Network::Regtest,
        created_at_unix_seconds: 1,
        seq_no: 1,
        action_hex: "010a".into(),
        sent_reveals: vec![],
        signatures: vec![],
    };
    let signers = authorities(&decode_admin(&genesis).unwrap());
    let checked = check_incoming(file, Network::Regtest, 1, &signers).unwrap();
    database.save(&checked.bundle).await.unwrap();
}

async fn outcome(database: &Database) -> Option<Outcome> {
    let other_role = database.outcomes(Role::StrataAdministrator).await.unwrap();
    assert!(other_role.is_empty());

    database.outcomes(ROLE).await.unwrap().into_values().next()
}

fn ended(status: Status, height: u32, is_final: bool) -> Option<Outcome> {
    Some(Outcome {
        status,
        height,
        is_final,
    })
}

async fn an_outcome_follows_the_chain_until_it_is_final(database: Database) {
    let mut job = OutcomeJob {
        nodes: Memory::default(),
        database: database.clone(),
        network: Network::Regtest,
        looked_up: None,
    };
    job.nodes.mine(FIRST, ACTIVATION - 1, ACTIVATION);
    upload(&database).await;
    job.save_outcomes().await.unwrap();
    assert_eq!(outcome(&database).await, None);

    // One pass per newest block is enough, unless a call failed.
    job.nodes.mine(ACTIVATION, ACTIVATION, ACTIVATION);
    job.nodes.0.lock().unwrap().is_down = true;
    job.save_outcomes().await.unwrap_err();
    assert_eq!(outcome(&database).await, None);
    job.nodes.0.lock().unwrap().is_down = false;
    job.save_outcomes().await.unwrap();
    let superseded = ended(Status::Superseded, ACTIVATION, false);
    assert_eq!(outcome(&database).await, superseded);
    assert_ne!(job.nodes.take_reads(), 0);
    job.save_outcomes().await.unwrap();
    assert_eq!(job.nodes.take_reads(), 0);

    // Another upload keeps the outcome.
    upload(&database).await;
    assert_eq!(outcome(&database).await, superseded);

    // A reorganization puts the update back into the queue, and a later one cancels it.
    job.nodes.mine(106, ACTIVATION - 1, ACTIVATION + 1);
    job.nodes.mine(ACTIVATION, ACTIVATION, ACTIVATION + 1);
    job.save_outcomes().await.unwrap();
    assert_eq!(outcome(&database).await, None);
    job.nodes.mine(107, 111, 108);
    job.save_outcomes().await.unwrap();
    let canceled = ended(Status::Canceled, 108, false);
    assert_eq!(outcome(&database).await, canceled);

    // A node that starts again from the first block says nothing about a later outcome.
    job.nodes.mine(FIRST, FIRST, 108);
    job.save_outcomes().await.unwrap();
    assert_eq!(outcome(&database).await, canceled);

    // With five confirmations another chain still changes the outcome, even if two blocks arrive at
    // once. With six nothing does.
    job.nodes.mine(FIRST, 112, 108);
    job.save_outcomes().await.unwrap();
    job.nodes.mine(108, 114, 109);
    job.save_outcomes().await.unwrap();
    let canceled = ended(Status::Canceled, 109, true);
    assert_eq!(outcome(&database).await, canceled);
    job.nodes.take_reads();
    job.nodes.mine(FIRST, 115, ACTIVATION);
    job.save_outcomes().await.unwrap();
    assert_eq!(outcome(&database).await, canceled);
    assert_eq!(job.nodes.take_reads(), 0);
}

#[tokio::test]
async fn memory_outcomes() {
    an_outcome_follows_the_chain_until_it_is_final(Database::new(None)).await;
}

#[sqlx::test]
#[ignore = "requires DATABASE_URL"]
async fn postgres_outcomes(pool: sqlx::PgPool) {
    let database = Database::new(Some(pool.clone()));
    an_outcome_follows_the_chain_until_it_is_final(database.clone()).await;

    // An outcome that cannot be read is looked up again.
    sqlx::query("UPDATE asm_admin_bundles SET outcome = 'broken'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(outcome(&database).await, None);
    assert_eq!(database.without_final_outcome(0).await.unwrap().len(), 1);
}
