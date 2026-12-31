//! Keep one Observation per held bundle, in memory only.
use bitcoin::{hashes::sha256, Network};
use serde::{Deserialize, Serialize};
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::actions::MultisigAction;

use crate::{
    bundle::Bundle,
    state::{AsmState, StateError},
    visibility::{change, Change},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Approved,
    Expired,
    AwaitingEnactment,
    Enacted,
    Canceled,
    Superseded,
    OutcomeUnknown,
}

use Status::*;

impl Status {
    fn is_over(self) -> bool {
        self.is_outcome() || self == OutcomeUnknown
    }

    pub fn is_outcome(self) -> bool {
        matches!(self, Enacted | Canceled | Superseded)
    }
}

/// An outcome with this many confirmations is final. The block of the outcome is the first one.
pub const FINAL_CONFIRMATIONS: u32 = 6;

/// Enacted, Canceled or Superseded, and the height of the block that decided it. If the outcome is
/// final, then the block can be an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub status: Status,
    pub height: u32,
    /// A lookup saw the outcome with enough confirmations, so nobody looks it up again. The height
    /// alone does not show this: a reorganization can come together with the last confirmations.
    pub is_final: bool,
}

impl Outcome {
    /// How many more blocks give the outcome enough confirmations.
    pub fn final_in(self, newest_height: u32) -> u32 {
        (FINAL_CONFIRMATIONS - 1).saturating_sub(newest_height.saturating_sub(self.height))
    }
}

/// Keep both facts after the update leaves the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedUpdate {
    pub update_id: u32,
    pub activation_height: u32,
}

#[derive(Clone, Debug)]
pub struct Observation {
    id: sha256::Hash,
    network: Network,
    height: u32,
    status: Status,
    update: Option<ObservedUpdate>,
    visible: bool,
    target_activation: Option<u32>,
    /// The first height at which the bundle was seen as over.
    over_since: Option<u32>,
    is_final: bool,
}

impl Observation {
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn update(&self) -> Option<ObservedUpdate> {
        self.update
    }

    pub fn is_over(&self) -> bool {
        self.status.is_over()
    }

    pub fn outcome(&self) -> Option<Outcome> {
        let status = Some(self.status).filter(|status| status.is_outcome())?;

        Some(Outcome {
            status,
            height: self.over_since?,
            is_final: self.is_final,
        })
    }

    /// Whether old states can still change what this shows about a bundle that is over.
    pub fn needs_lookup(&self) -> bool {
        self.is_over() && !self.is_final
    }

    /// Only for the result of a lookup, which follows a single chain.
    pub(crate) fn looked_up(mut self) -> Self {
        self.is_final = self
            .outcome()
            .is_some_and(|outcome| outcome.final_in(self.height) == 0);

        self
    }

    fn status_after(&self, bundle: &Bundle, state: &AsmState) -> Result<Status, StateError> {
        if self.status.is_over() {
            return Ok(self.status);
        }

        if self
            .update
            .is_some_and(|update| state.height < update.activation_height)
        {
            return Ok(Canceled);
        }

        if 1 < self.height.abs_diff(state.height) {
            return Ok(OutcomeUnknown);
        }

        let queued_before = self.status == AwaitingEnactment;

        if !queued_before && 0 < state.waiting_time(bundle.action()) {
            return Ok(Superseded);
        }

        Ok(
            match change(bundle.action(), state, self.visible, self.target_activation)? {
                Change::Visible => Enacted,
                Change::NotThere => Superseded,
                Change::CannotRead if queued_before => Enacted,
                Change::CannotRead => OutcomeUnknown,
            },
        )
    }
}

/// Apply only on a successful ASM read. A different bundle has no previous observation.
pub fn observe(
    previous: Option<&Observation>,
    bundle: &Bundle,
    state: &AsmState,
    now: u64,
) -> Result<Observation, StateError> {
    let authority = state.authority(bundle.role())?;
    let id = bundle.id();
    let network = bundle.network();
    let previous = previous.filter(|seen| seen.id == id && seen.network == network);
    let unused = authority.last_seqno < bundle.seq_no();
    let remembered = previous.and_then(Observation::update);
    // An over bundle can reopen only on the same entry, or if its number becomes unused.
    let queued =
        if unused || (remembered.is_none() && previous.is_some_and(|seen| seen.status.is_over())) {
            None
        } else {
            state.queued(bundle.action(), remembered.map(|update| update.update_id))
        };

    let status = if unused {
        if bundle.is_expired(now) {
            Expired
        } else if usize::from(authority.threshold) <= bundle.current_signatures(authority).count() {
            Approved
        } else {
            Pending
        }
    } else if queued.is_some() {
        AwaitingEnactment
    } else if let Some(seen) = previous {
        seen.status_after(bundle, state)?
    } else {
        OutcomeUnknown
    };

    let update = if unused {
        None
    } else {
        queued
            .map(|entry| ObservedUpdate {
                update_id: *entry.id(),
                activation_height: entry.activation_height(),
            })
            .or(remembered)
    };
    let over_since = status.is_over().then(|| {
        previous
            .and_then(|seen| seen.over_since)
            .unwrap_or(state.height)
    });
    let target_activation = match bundle.action() {
        MultisigAction::Cancel(cancel) => state
            .queued_target(cancel)
            .map(|queued| queued.activation_height()),
        MultisigAction::Update(_) => None,
    };
    let visible =
        !status.is_over() && change(bundle.action(), state, false, None)? == Change::Visible;

    Ok(Observation {
        id,
        network,
        height: state.height,
        status,
        update,
        visible,
        target_activation,
        over_since,
        is_final: status.is_over() && previous.is_some_and(|seen| seen.is_final),
    })
}

/// Select the cancel to show. For the creation guard, pass only Pending and
/// Approved candidates with a current signature.
pub fn matching_cancel<'a>(
    target: &Bundle,
    update_id: u32,
    candidates: impl IntoIterator<Item = (&'a Bundle, Status)>,
) -> Option<&'a Bundle> {
    let MultisigAction::Update(update) = target.action() else {
        return None;
    };

    candidates
        .into_iter()
        .filter(|(candidate, _)| {
            let MultisigAction::Cancel(cancel) = candidate.action() else {
                return false;
            };

            candidate.network() == target.network()
                && *cancel.target_id() == update_id
                && cancel.update() == update
        })
        .min_by_key(|(bundle, status)| {
            if status.is_over() {
                (true, u64::MAX - bundle.seq_no())
            } else {
                (false, bundle.seq_no())
            }
        })
        .map(|(bundle, _)| bundle)
}

#[derive(Debug, thiserror::Error)]
pub enum SequenceError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error("no higher sequence number fits in u64")]
    Exhausted,
    #[error("sequence number {number} is already used, last used number is {last}")]
    Used { number: u64, last: u64 },
    #[error(
        "sequence number {next} exceeds max_seqno_gap {gap} above the last used number {last}"
    )]
    Gap { next: u64, last: u64, gap: u8 },
}

/// Create, cancel and send check the ASM range. Imports and sync accept any number.
pub fn check_seq_no(state: &AsmState, role: Role, number: u64) -> Result<(), SequenceError> {
    let last = state.authority(role)?.last_seqno;

    if number <= last {
        return Err(SequenceError::Used { number, last });
    }

    if u64::from(state.max_seqno_gap) < number - last {
        return Err(SequenceError::Gap {
            next: number,
            last,
            gap: state.max_seqno_gap,
        });
    }

    Ok(())
}

pub fn next_seq_no<'a>(
    state: &AsmState,
    network: Network,
    role: Role,
    held: impl IntoIterator<Item = &'a Bundle>,
    now: u64,
) -> Result<u64, SequenceError> {
    let authority = state.authority(role)?;
    // Above last, every unexpired bundle is either Pending or Approved.
    let highest = held
        .into_iter()
        .filter(|bundle| {
            bundle.network() == network
                && bundle.role() == role
                && !bundle.is_expired(now)
                && bundle.current_signatures(authority).next().is_some()
        })
        .map(Bundle::seq_no)
        .fold(authority.last_seqno, u64::max);
    let next = highest.checked_add(1).ok_or(SequenceError::Exhausted)?;
    check_seq_no(state, role, next)?;

    Ok(next)
}
