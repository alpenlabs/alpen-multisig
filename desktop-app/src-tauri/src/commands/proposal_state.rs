use desktop_app::domain::signer_id::SignerId;
use desktop_app::infrastructure::{
    asm_proposal_state::{proposal_state, ProposalState, SigningRoleState},
    asm_status_rpc,
    node_config_store::NodeConfigState,
};
use serde::Deserialize;
use ssz::Decode;
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_txs_admin::actions::MultisigAction;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectedSigners {
    pub signer_keys: Vec<String>,
    pub required_signatures: Option<u32>,
}

pub struct Observation {
    pub state: ProposalState,
    pub last_seqno: Option<u64>,
    has_quorum: bool,
}

pub async fn observe(
    rpc_url: &str,
    action_hex: &str,
    seq_no: u64,
    collected: &CollectedSigners,
) -> Result<Observation, String> {
    let admin = asm_status_rpc::fetch_admin_state(rpc_url).await.ok();

    from_admin(admin.as_ref(), action_hex, seq_no, collected)
}

pub fn from_admin(
    admin: Option<&strata_asm_proto_administration::AdministrationSubprotoState>,
    action_hex: &str,
    seq_no: u64,
    collected: &CollectedSigners,
) -> Result<Observation, String> {
    let bytes = hex::decode(action_hex.strip_prefix("0x").unwrap_or(action_hex))
        .map_err(|error| error.to_string())?;
    let action = MultisigAction::from_ssz_bytes(&bytes).map_err(|error| error.to_string())?;
    let signers = collected
        .signer_keys
        .iter()
        .map(|key| {
            SignerId::from_pubkey_hex(key)
                .map(|signer| P2wpkhAddress::from_byte_array(signer.program()))
                .ok_or_else(|| "Invalid signer public key.".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let role = admin.and_then(|state| SigningRoleState::for_action(state, &action));
    let state = proposal_state(
        &action,
        seq_no,
        &signers,
        collected.required_signatures,
        role.as_ref(),
    );

    let unique = signers
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    let has_quorum = role
        .as_ref()
        .is_some_and(|role| usize::from(role.threshold) <= unique.len());

    Ok(Observation {
        state,
        last_seqno: role.map(|role| role.last_seqno),
        has_quorum,
    })
}

#[tauri::command]
pub async fn get_proposal_state(
    action_hex: String,
    seq_no: desktop_app::domain::sequence_number::SequenceNumberInput,
    collected: CollectedSigners,
    node_config: tauri::State<'_, NodeConfigState>,
) -> Result<ProposalState, String> {
    let rpc_url = super::asm_state::strata_rpc_url(&node_config)?;

    Ok(observe(&rpc_url, &action_hex, seq_no.parse()?, &collected)
        .await?
        .state)
}

pub enum Operation {
    Sign,
    Send,
}

pub async fn require(
    rpc_url: &str,
    action_hex: &str,
    seq_no: u64,
    collected: &CollectedSigners,
    operation: Operation,
) -> Result<(), String> {
    // If the app signs or sends, then the command doing so reads the ASM and requires an allowed state.
    // If the ASM cannot answer, then only Copy and Download bundle remain available.
    let observation = observe(rpc_url, action_hex, seq_no, collected).await?;
    match observation.state {
        ProposalState::Open if matches!(operation, Operation::Send) && !observation.has_quorum => {
            Err("More signatures are needed to send.".into())
        }
        ProposalState::Open => Ok(()),
        ProposalState::TooEarly if matches!(operation, Operation::Sign) => Ok(()),
        ProposalState::TooEarly => Err("This sequence number is too early to send.".into()),
        ProposalState::Unknown => Err("The ASM could not answer.".into()),
        ProposalState::StaleSignatures => {
            Err("The signer set or threshold changed. Create a new proposal.".into())
        }
        ProposalState::SequenceNumberUsed => Err("Sequence number used.".into()),
        ProposalState::Queued { .. } => Err("Awaiting enactment.".into()),
        ProposalState::TargetNotQueued => {
            Err("This update is no longer in the queue. Nothing to cancel.".into())
        }
    }
}
