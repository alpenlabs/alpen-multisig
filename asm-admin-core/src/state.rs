//! Facts from one strata_asm_getStatus result. Network I/O belongs to the caller.
use std::collections::{BTreeMap, HashMap};

use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_admin_types::{Role, UpdateTxType};
use strata_asm_common::{AnchorState, SectionStateExt, Subprotocol};
use strata_asm_proto_administration::{
    AdministrationSubprotoState, AdministrationSubprotocol, QueuedUpdate,
};
use strata_asm_proto_bridge::BridgeSubprotoV1;
use strata_asm_proto_checkpoint::CheckpointSubprotocol;
use strata_asm_txs_admin::actions::{CancelAction, MultisigAction, UpdateAction};
use strata_crypto::EvenPublicKey;
use strata_identifiers::Buf32;
use strata_predicate::PredicateKey;

#[derive(Clone, Debug)]
pub struct Authority {
    pub signers: Vec<P2wpkhAddress>,
    pub threshold: u8,
    pub last_seqno: u64,
}

pub type Authorities = BTreeMap<Role, Authority>;

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("invalid ASM cur_state: {0}")]
    Anchor(#[from] serde_json::Error),
    #[error("missing ASM {0} section")]
    MissingSection(&'static str),
    #[error("cannot decode ASM {0} section: {1}")]
    Section(&'static str, String),
    #[error("ASM has no authority for {0}")]
    MissingAuthority(Role),
}

pub fn decode_anchor(status: &serde_json::Value) -> Result<AnchorState, StateError> {
    Ok(serde::Deserialize::deserialize(&status["cur_state"])?)
}

pub fn decode_admin(anchor: &AnchorState) -> Result<AdministrationSubprotoState, StateError> {
    anchor
        .find_section(AdministrationSubprotocol::ID)
        .ok_or(StateError::MissingSection("administration"))?
        .try_to_state::<AdministrationSubprotocol>()
        .map_err(|error| StateError::Section("administration", format!("{error:?}")))
}

/// The coordinator only needs the administration section.
pub fn authorities(admin: &AdministrationSubprotoState) -> Authorities {
    [
        Role::StrataAdministrator,
        Role::StrataSequencerManager,
        Role::AlpenAdministrator,
        Role::StrataSecurityCouncil,
    ]
    .into_iter()
    .filter_map(|role| {
        let authority = admin
            .authority(role)
            .filter(|authority| authority.role() == role)?;
        let config = authority.config();

        Some((
            role,
            Authority {
                signers: config.signers().to_vec(),
                threshold: config.threshold(),
                last_seqno: authority.last_seqno(),
            },
        ))
    })
    .collect()
}

#[derive(Clone, Debug)]
pub struct AsmState {
    pub height: u32,
    pub authorities: Authorities,
    pub max_seqno_gap: u8,
    pub waiting_times: HashMap<UpdateTxType, u16>,
    pub queue: Vec<QueuedUpdate>,
    pub safe_harbor_active: bool,
    pub safe_harbor_address: Vec<u8>,
    pub operators: BTreeMap<u32, EvenPublicKey>,
    pub sequencer_key: Buf32,
    /// Active predicate followed by pending transitions.
    pub checkpoint_predicates: Vec<PredicateKey>,
}

impl AsmState {
    pub fn from_anchor(anchor: &AnchorState) -> Result<Self, StateError> {
        let admin = decode_admin(anchor)?;
        let bridge = anchor
            .find_section(BridgeSubprotoV1::ID)
            .ok_or(StateError::MissingSection("bridge"))?
            .try_to_state::<BridgeSubprotoV1>()
            .map_err(|error| StateError::Section("bridge", format!("{error:?}")))?;
        let checkpoint = anchor
            .find_section(CheckpointSubprotocol::ID)
            .ok_or(StateError::MissingSection("checkpoint"))?
            .try_to_state::<CheckpointSubprotocol>()
            .map_err(|error| StateError::Section("checkpoint", format!("{error:?}")))?;
        // is_in_current_multisig requires a current entry in the script history.
        let operators = bridge.operators();

        if operators.historical_nn_scripts().next().is_none() {
            return Err(StateError::Section(
                "bridge",
                "missing operator history".into(),
            ));
        }

        // The ASM defines the mapping from SPS-50 bytes to update types and depths.
        let waiting_times = (0..=u8::MAX)
            .filter_map(|byte| UpdateTxType::try_from(byte).ok())
            .filter_map(|kind| Some((kind, admin.confirmation_depth(kind)?)))
            .collect();

        Ok(Self {
            height: anchor.last_processed_block().height(),
            authorities: authorities(&admin),
            max_seqno_gap: admin.max_seqno_gap().get(),
            waiting_times,
            queue: admin.queued().to_vec(),
            safe_harbor_active: bridge.safe_harbor().is_activated(),
            safe_harbor_address: bridge.safe_harbor().address().as_descriptor().to_bytes(),
            operators: operators
                .operators()
                .iter()
                .filter(|operator| operators.is_in_current_multisig(operator.idx()))
                .map(|operator| (operator.idx(), *operator.musig2_pk()))
                .collect(),
            sequencer_key: *checkpoint.sequencer_key(),
            checkpoint_predicates: std::iter::once(checkpoint.checkpoint_predicate())
                .chain(
                    checkpoint
                        .pending_transitions()
                        .iter()
                        .map(|transition| transition.predicate()),
                )
                .cloned()
                .collect(),
        })
    }

    pub fn authority(&self, role: Role) -> Result<&Authority, StateError> {
        self.authorities
            .get(&role)
            .ok_or(StateError::MissingAuthority(role))
    }

    pub fn waiting_time(&self, action: &MultisigAction) -> u16 {
        match action {
            MultisigAction::Cancel(_) => 0,
            MultisigAction::Update(update) => self
                .waiting_times
                .get(&update.update_tx_type())
                .copied()
                .unwrap_or(0),
        }
    }

    pub fn queued(&self, action: &MultisigAction, update_id: Option<u32>) -> Option<&QueuedUpdate> {
        let MultisigAction::Update(update) = action else {
            return None;
        };

        self.find_update(update, update_id)
    }

    pub fn queued_target(&self, cancel: &CancelAction) -> Option<&QueuedUpdate> {
        self.find_update(cancel.update(), Some(*cancel.target_id()))
    }

    fn find_update(&self, update: &UpdateAction, update_id: Option<u32>) -> Option<&QueuedUpdate> {
        self.queue.iter().find(|queued| {
            update_id.is_none_or(|id| id == *queued.id()) && queued.action() == update
        })
    }
}
