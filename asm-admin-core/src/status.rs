//! Keep one Observation per held bundle, in memory only.
use std::collections::BTreeSet;

use bitcoin::{hashes::sha256, Network};
use serde::Serialize;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::actions::{MultisigAction, UpdateAction};

use crate::{
    bundle::Bundle,
    state::{AsmState, StateError},
    visibility::{change, Change},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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
        matches!(self, Enacted | Canceled | Superseded | OutcomeUnknown)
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
}

impl Observation {
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn update(&self) -> Option<ObservedUpdate> {
        self.update
    }

    fn outcome(&self, bundle: &Bundle, state: &AsmState) -> Result<Status, StateError> {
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
        seen.outcome(bundle, state)?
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
    })
}

/// Select the cancel to show. For the creation guard, pass only Pending and
/// Approved candidates with a current signature.
pub fn matching_cancel<'a>(
    network: Network,
    update: &UpdateAction,
    update_id: u32,
    candidates: impl IntoIterator<Item = (&'a Bundle, Status)>,
) -> Option<&'a Bundle> {
    candidates
        .into_iter()
        .filter(|(candidate, _)| {
            let MultisigAction::Cancel(cancel) = candidate.action() else {
                return false;
            };

            candidate.network() == network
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
    let last = authority.last_seqno;
    let first = last.checked_add(1).ok_or(SequenceError::Exhausted)?;
    check_seq_no(state, role, first)?;
    let limit = last.saturating_add(u64::from(state.max_seqno_gap));
    let mut highest = last;
    let mut reserved = BTreeSet::new();

    for bundle in held {
        let number = bundle.seq_no();

        if number <= last
            || bundle.network() != network
            || bundle.role() != role
            || bundle.is_expired(now)
            || bundle.current_signatures(authority).next().is_none()
        {
            continue;
        }

        highest = highest.max(number);

        if number <= limit {
            reserved.insert(number);
        }
    }

    if highest < limit {
        return Ok(highest + 1);
    }

    // Different actions may share a number. Only the ASM can use it up.
    Ok((first..=limit)
        .find(|number| !reserved.contains(number))
        .unwrap_or(first))
}
