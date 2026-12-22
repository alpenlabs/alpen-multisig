//! Keep one Observation per held bundle, in memory only.
use bitcoin::{hashes::sha256, Network};
use serde::Serialize;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::actions::MultisigAction;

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

#[derive(Clone, Debug)]
pub struct Observation {
    id: sha256::Hash,
    network: Network,
    height: u32,
    status: Status,
    activation: Option<u32>,
    harbor_active: bool,
    target_activation: Option<u32>,
}

impl Observation {
    pub fn status(&self) -> Status {
        self.status
    }

    fn outcome(&self, bundle: &Bundle, state: &AsmState) -> Result<Status, StateError> {
        if matches!(
            self.status,
            Enacted | Canceled | Superseded | OutcomeUnknown
        ) {
            return Ok(self.status);
        }

        if self
            .activation
            .is_some_and(|activation| state.height < activation)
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
            match change(
                bundle.action(),
                state,
                self.harbor_active,
                self.target_activation,
            )? {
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
    let activation = state
        .queued(bundle.action())
        .filter(|_| !unused)
        .map(|queued| queued.activation_height());
    let target_activation = match bundle.action() {
        MultisigAction::Cancel(cancel) => state
            .queue
            .iter()
            .find(|queued| queued.id() == cancel.target_id() && queued.action() == cancel.update())
            .map(|queued| queued.activation_height()),
        MultisigAction::Update(_) => None,
    };

    let status = if unused {
        if bundle.is_expired(now) {
            Expired
        } else if usize::from(authority.threshold) <= bundle.current_signatures(authority).count() {
            Approved
        } else {
            Pending
        }
    } else if activation.is_some() {
        AwaitingEnactment
    } else if let Some(seen) = previous {
        seen.outcome(bundle, state)?
    } else {
        OutcomeUnknown
    };

    Ok(Observation {
        id,
        network,
        height: state.height,
        status,
        activation,
        harbor_active: state.safe_harbor_active,
        target_activation,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum SequenceError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error("no higher sequence number fits in u64")]
    Exhausted,
    #[error(
        "sequence number {next} exceeds max_seqno_gap {gap} above the last used number {last}"
    )]
    Gap { next: u64, last: u64, gap: u8 },
}

pub fn next_seq_no<'a>(
    state: &AsmState,
    network: Network,
    role: Role,
    held: impl IntoIterator<Item = &'a Bundle>,
    now: u64,
) -> Result<u64, SequenceError> {
    let last = state.authority(role)?.last_seqno;
    // Above last, every unexpired bundle is either Pending or Approved.
    let highest = held
        .into_iter()
        .filter(|bundle| {
            bundle.network() == network && bundle.role() == role && !bundle.is_expired(now)
        })
        .map(Bundle::seq_no)
        .fold(last, u64::max);
    let next = highest.checked_add(1).ok_or(SequenceError::Exhausted)?;

    if u64::from(state.max_seqno_gap) < next - last {
        return Err(SequenceError::Gap {
            next,
            last,
            gap: state.max_seqno_gap,
        });
    }

    Ok(next)
}
