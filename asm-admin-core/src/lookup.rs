//! Find how a bundle ended from a few old ASM states instead of every block.
//! The app and the coordinator use the same code, each with its own nodes.
use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::Mutex,
};

use bitcoin::{hashes::Hash, BlockHash};
use serde_json::{json, Value};
use strata_asm_common::AnchorState;

use crate::{
    bundle::Bundle,
    state::{decode_anchor, AsmState},
    status::{observe, Observation, FINAL_CONFIRMATIONS},
};

/// Where the old states come from. An error means that nothing is known, so try again later.
pub trait Nodes: Sync {
    /// The result of one RPC call to the ASM node.
    fn ask_asm(
        &self,
        method: &'static str,
        parameters: Value,
    ) -> impl Future<Output = Result<Value, String>> + Send;

    /// The block that Electrum has at a height.
    fn block_at(&self, height: u32) -> impl Future<Output = Result<BlockHash, String>> + Send;
}

/// The newest state of the ASM node and the block it was built from.
pub struct Newest {
    pub state: AsmState,
    pub block: BlockHash,
}

fn block_of(anchor: &AnchorState) -> BlockHash {
    BlockHash::from_byte_array(*anchor.last_processed_block().blkid().as_ref())
}

pub async fn fetch_newest(nodes: &impl Nodes) -> Result<Newest, String> {
    let status = nodes.ask_asm("strata_asm_getStatus", json!([])).await?;
    let anchor = decode_anchor(&status).map_err(|error| error.to_string())?;
    let state = AsmState::from_anchor(&anchor).map_err(|error| error.to_string())?;

    Ok(Newest {
        state,
        block: block_of(&anchor),
    })
}

/// The state right after the block at `height`. `None` means that the ASM node answered and has no
/// readable state there.
async fn fetch_state_at(nodes: &impl Nodes, height: u32) -> Result<Option<AsmState>, String> {
    let block = nodes.block_at(height).await?;
    let answer = nodes
        .ask_asm("strata_asm_getAnchorState", json!([block]))
        .await?;
    let Ok(anchor) = serde_json::from_value::<AnchorState>(answer) else {
        return Ok(None);
    };
    let answered = block_of(&anchor);

    if answered != block {
        return Err(format!(
            "The ASM returned the state of block {answered} instead of {block}"
        ));
    }

    Ok(AsmState::from_anchor(&anchor).ok())
}

async fn check_chain(nodes: &impl Nodes, newest: &Newest) -> Result<(), String> {
    let height = newest.state.height;

    if nodes.block_at(height).await? != newest.block {
        return Err(format!(
            "Electrum and the ASM have different blocks at height {height}"
        ));
    }

    Ok(())
}

/// Look up all bundles. They share the answers of the nodes, including failures, so that each
/// height costs one request.
///
/// If the ASM and Electrum have different blocks before or after the lookups, then the old states
/// can come from two chains, and there are no results at all.
pub async fn look_up_all(
    nodes: &impl Nodes,
    newest: &Newest,
    bundles: Vec<Bundle>,
    now: u64,
) -> Result<Vec<(Bundle, Result<Option<Observation>, String>)>, String> {
    check_chain(nodes, newest).await?;

    let answers = Mutex::new(HashMap::new());
    let state_at = async |height: u32| {
        let known = answers.lock().expect("no panic").get(&height).cloned();

        if let Some(answer) = known {
            return answer;
        }

        let answer = fetch_state_at(nodes, height).await;
        answers
            .lock()
            .expect("no panic")
            .insert(height, answer.clone());

        answer
    };
    let mut found = vec![];

    for bundle in bundles {
        let seen = look_up(&bundle, &newest.state, now, &state_at).await;
        found.push((bundle, seen));
    }

    check_chain(nodes, &fetch_newest(nodes).await?).await?;
    check_chain(nodes, newest).await?;

    Ok(found)
}

/// Apply `observe` to a few old states, then to `newest`.
///
/// If the newest state says that the number is unused or that the update is queued, then no old
/// state changes that.
///
/// If the old states do not show the block that used the number, then they decide nothing. That
/// takes the states of two adjacent blocks, with the number unused in the first and used in the
/// second. Without them a later identical action could pass for this one.
///
/// `None` means that missing states leave the outcome open. An Outcome unknown is a result: the
/// states are there and do not tell.
pub(crate) async fn look_up<Answer>(
    bundle: &Bundle,
    newest: &AsmState,
    now: u64,
    state_at: impl Fn(u32) -> Answer,
) -> Result<Option<Observation>, String>
where
    Answer: Future<Output = Result<Option<AsmState>, String>>,
{
    let see = |previous: Option<&Observation>, state: &AsmState| {
        observe(previous, bundle, state, now).map_err(|error| error.to_string())
    };
    // `None` if the state lacks the role's authority. It is then as unusable as a missing state.
    let is_used = |state: &AsmState| {
        let authority = state.authority(bundle.role()).ok()?;

        Some(bundle.seq_no() <= authority.last_seqno)
    };
    let newest_alone = see(None, newest)?;

    if !newest_alone.is_over() {
        return Ok(Some(newest_alone));
    }

    // The number is used at `used`. It is unused or unknown at `before`.
    let (mut before, mut used) = (0, newest.height);

    while before + 1 < used {
        let middle = before + (used - before) / 2;

        if state_at(middle).await?.as_ref().and_then(is_used) == Some(true) {
            used = middle;
        } else {
            before = middle;
        }
    }

    let (Some(unused), Some(first_used)) = (state_at(before).await?, state_at(used).await?) else {
        return Ok(None);
    };

    if is_used(&unused) != Some(false) || is_used(&first_used) != Some(true) {
        return Ok(None);
    }

    let mut seen = see(Some(&see(None, &unused)?), &first_used)?;
    // If the outcome is not final yet, then the states of the last blocks show its exact block.
    let mut heights: BTreeSet<u32> =
        (newest.height.saturating_sub(FINAL_CONFIRMATIONS - 1)..newest.height).collect();

    if let Some(update) = seen.update() {
        heights.extend([
            update.activation_height.saturating_sub(1),
            update.activation_height,
        ]);
    }

    let mut is_missing = false;

    for height in heights {
        if used < height && height < newest.height && !seen.is_over() {
            match state_at(height).await? {
                Some(state) if is_used(&state).is_some() => seen = see(Some(&seen), &state)?,
                _ => is_missing = true,
            }
        }
    }

    let seen = see(Some(&seen), newest)?.looked_up();

    Ok(Some(seen).filter(|seen| !is_missing || seen.outcome().is_some()))
}
