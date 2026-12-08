use std::num::NonZeroU8;

use desktop_app::domain::action::{
    Action, EvenPubKey, MultisigUpdate, OperatorSetUpdate, SafeHarborDescriptor,
    SequencerKeyUpdate, VkUpdate,
};
use desktop_app::domain::authority::Authority;
use desktop_app::domain::signer_id::SignerId;
use desktop_app::infrastructure::action_codec;
use desktop_app::infrastructure::asm_proposal_state::ProposalState;
use desktop_app::infrastructure::network_env;
use desktop_app::infrastructure::node_config_store::NodeConfigState;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
#[serde(tag = "kind")]
pub enum DecodedAction {
    #[serde(rename = "multisig_update", rename_all = "camelCase")]
    /// `addKeys` and `removeKeys` are Admin IDs on the process network.
    MultisigUpdate {
        role: String,
        add_keys: Vec<String>,
        remove_keys: Vec<String>,
        new_threshold: u8,
    },
    #[serde(rename = "vk_update", rename_all = "camelCase")]
    VkUpdate {
        authority: String,
        type_id: u8,
        condition_hex: String,
    },
    /// Both forms of one destination: `addressHex` is the BOSD descriptor, which is what the
    /// device displays and therefore what a signer compares; `address` is the same value rendered
    /// for the process's active network, which is what an operator recognises.
    #[serde(rename = "safe_harbor_address_update", rename_all = "camelCase")]
    SafeHarborAddressUpdate {
        address_hex: String,
        address: String,
    },
    #[serde(rename = "defcon_1")]
    Defcon1,
    #[serde(rename = "defcon_3")]
    Defcon3,
    #[serde(rename = "cancel", rename_all = "camelCase")]
    Cancel {
        target_update_id: u32,
        target_action_hex: String,
    },
    #[serde(rename = "unknown", rename_all = "camelCase")]
    Unknown { raw_hex: String },
}

#[tauri::command]
pub fn decode_action_hex(action_hex: String) -> DecodedAction {
    let hex = action_hex
        .strip_prefix("0x")
        .unwrap_or(&action_hex)
        .to_string();
    // Tried first: a cancel hex fails `decode_hex` below (the domain `Action` has no `Cancel`
    // variant) and would otherwise land in the `Err(_) => Unknown` arm.
    if let Ok(Some((target_update_id, target_action_hex))) =
        action_codec::decode_cancel_target_hex(&hex)
    {
        return DecodedAction::Cancel {
            target_update_id,
            target_action_hex,
        };
    }
    match action_codec::decode_hex(&hex) {
        Ok(Action::MultisigUpdate(update)) => {
            // The signers are only witness programs: without the network there is no Admin ID to
            // show, and showing none would read as "no signers change".
            let Ok(network) = network_env::network_from_env() else {
                return DecodedAction::Unknown { raw_hex: hex };
            };
            let admin_ids =
                |signers: &[SignerId]| signers.iter().map(|s| s.admin_id(network)).collect();
            DecodedAction::MultisigUpdate {
                role: update.role.as_str().to_string(),
                add_keys: admin_ids(&update.add_signers),
                remove_keys: admin_ids(&update.remove_signers),
                new_threshold: update.new_threshold.get(),
            }
        }
        Ok(Action::VkUpdate(update)) => DecodedAction::VkUpdate {
            authority: update.authority.as_str().to_string(),
            type_id: update.type_id,
            condition_hex: hex::encode(&update.condition),
        },
        Ok(Action::SafeHarborAddressUpdate(destination)) => {
            // A network that cannot be resolved must not blank the destination: the hex is the
            // value the device shows, so it is rendered either way and only the address degrades.
            let address = network_env::network_from_env()
                .map(|network| destination.to_address(network))
                .unwrap_or_default();
            DecodedAction::SafeHarborAddressUpdate {
                address_hex: destination.to_bosd_hex(),
                address,
            }
        }
        Ok(Action::Defcon1) => DecodedAction::Defcon1,
        Ok(Action::Defcon3) => DecodedAction::Defcon3,
        // Still unregistered at this boundary, and unrelated to the council: both predate this
        // slice and both render through the raw-hex fallback today.
        Ok(Action::OperatorSetUpdate(_)) | Ok(Action::SequencerKeyUpdate(_)) | Err(_) => {
            DecodedAction::Unknown { raw_hex: hex }
        }
    }
}

/// `addKeys` and `removeKeys` are Admin IDs, which must be on the process network.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildAdminMultisigUpdateHexInput {
    pub role: String,
    pub add_keys: Vec<String>,
    pub remove_keys: Vec<String>,
    pub new_threshold: u8,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildActionHexResponse {
    pub action_hex: String,
}

fn respond(action: &Action) -> Result<BuildActionHexResponse, String> {
    let action_hex =
        action_codec::encode_hex(action).map_err(|e| format!("failed to encode action: {e}"))?;
    Ok(BuildActionHexResponse { action_hex })
}

#[tauri::command]
pub fn build_admin_multisig_update_hex(
    input: BuildAdminMultisigUpdateHexInput,
) -> Result<BuildActionHexResponse, String> {
    let authority = Authority::from_wire(input.role.trim())
        .map_err(|e| format!("invalid role `{}`: {e}", input.role))?;
    let new_threshold = NonZeroU8::new(input.new_threshold)
        .ok_or_else(|| "newThreshold must be > 0".to_string())?;

    let network = network_env::network_from_env().map_err(|e| e.to_string())?;
    let parse = |ids: &[String], what: &str| {
        ids.iter()
            .map(|id| {
                SignerId::parse_admin_id(id, network)
                    .map_err(|e| format!("invalid {what} signer `{}`: {e}", id.trim()))
            })
            .collect::<Result<Vec<_>, _>>()
    };
    let add_signers = parse(&input.add_keys, "add")?;
    let remove_signers = parse(&input.remove_keys, "remove")?;

    let action = Action::MultisigUpdate(MultisigUpdate {
        role: authority,
        add_signers,
        remove_signers,
        new_threshold,
    });

    respond(&action)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildVkUpdateHexInput {
    pub authority: String,
    pub type_id: u8,
    pub condition_hex: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildOperatorSetUpdateHexInput {
    pub add_operator_keys: Vec<String>,
    pub remove_operator_indices: Vec<u32>,
}

#[tauri::command]
pub fn build_operator_set_update_hex(
    input: BuildOperatorSetUpdateHexInput,
) -> Result<BuildActionHexResponse, String> {
    let add_members = input
        .add_operator_keys
        .iter()
        .map(|k| EvenPubKey::from_hex(k.trim()).map_err(|e| format!("invalid operator key: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let action = Action::OperatorSetUpdate(OperatorSetUpdate {
        add_members,
        remove_members: input.remove_operator_indices,
    });
    respond(&action)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildSequencerKeyUpdateHexInput {
    pub new_pub_key: String,
}

#[tauri::command]
pub fn build_sequencer_key_update_hex(
    input: BuildSequencerKeyUpdateHexInput,
) -> Result<BuildActionHexResponse, String> {
    let new_pub_key = EvenPubKey::from_hex(input.new_pub_key.trim())
        .map_err(|e| format!("invalid sequencer key: {e}"))?;
    let action = Action::SequencerKeyUpdate(SequencerKeyUpdate { new_pub_key });
    respond(&action)
}

/// Build the payload-less Defcon 1 action.
///
/// No input: the action carries nothing, and the sequence number is a field of the proposal
/// creation request, as it is for every other action type.
#[tauri::command]
pub fn build_defcon_1_action_hex() -> Result<BuildActionHexResponse, String> {
    respond(&Action::Defcon1)
}

/// Build the payload-less Defcon 3 action.
///
/// Shaped exactly like Defcon 1's: same authority, same empty payload, same sequence number on the
/// creation request. The delay is not encoded here — it is `confirmation_depths.defcon3`, resolved
/// live from the ASM, and this hex would be wrong the moment it carried a copy of it.
#[tauri::command]
pub fn build_defcon_3_action_hex() -> Result<BuildActionHexResponse, String> {
    respond(&Action::Defcon3)
}

#[tauri::command]
pub fn build_vk_update_hex(input: BuildVkUpdateHexInput) -> Result<BuildActionHexResponse, String> {
    let authority = Authority::from_wire(input.authority.trim())
        .map_err(|e| format!("invalid authority `{}`: {e}", input.authority))?;
    let condition = if input.condition_hex.trim().is_empty() {
        vec![]
    } else {
        hex::decode(input.condition_hex.trim())
            .map_err(|e| format!("invalid condition hex: {e}"))?
    };
    let action = Action::VkUpdate(VkUpdate {
        authority,
        type_id: input.type_id,
        condition,
    });
    respond(&action)
}

/// Input for [`build_safe_harbor_address_update_hex`].
///
/// The address, not the descriptor hex: an operator holds an address, and nobody distributes a
/// safe harbor as a BOSD string. The conversion is the application's, and the rendered signing
/// message is what exposes its result for the signer to check.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildSafeHarborAddressUpdateHexInput {
    pub address: String,
}

/// Build a safe harbor address update from a bech32m P2TR address.
///
/// The network is the process's, resolved once through `network_env` — the canonical resolution in
/// this repository, which deliberately does not live in `NodeConfig`.
#[tauri::command]
pub fn build_safe_harbor_address_update_hex(
    input: BuildSafeHarborAddressUpdateHexInput,
) -> Result<BuildActionHexResponse, String> {
    let network = network_env::network_from_env().map_err(|e| e.to_string())?;
    let destination =
        SafeHarborDescriptor::from_address(&input.address, network).map_err(|e| e.to_string())?;
    let action = Action::SafeHarborAddressUpdate(destination);
    respond(&action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_vk_update_roundtrip() {
        let input = BuildVkUpdateHexInput {
            authority: "alpen_admin".to_string(),
            type_id: 1,
            condition_hex: String::new(),
        };
        let hex = build_vk_update_hex(input)
            .expect("build should succeed")
            .action_hex;
        match decode_action_hex(hex) {
            DecodedAction::VkUpdate {
                authority,
                type_id,
                condition_hex,
            } => {
                assert_eq!(authority, "alpen_admin");
                assert_eq!(type_id, 1);
                assert_eq!(condition_hex, "");
            }
            other => panic!("expected VkUpdate, got {other:?}"),
        }
    }

    /// The proposal DTO's `actionType` and this command are the two IPC boundaries Phase 3
    /// parked on `Unknown`; both are closed schemas on the TypeScript side, so this asserts the
    /// Rust half emits the value `decodedActionSchema` was taught to accept.
    #[test]
    fn decode_defcon_1_names_the_action() {
        let hex = build_defcon_1_action_hex()
            .expect("build should succeed")
            .action_hex;
        assert!(matches!(decode_action_hex(hex), DecodedAction::Defcon1));
    }

    /// The same round trip for the timelocked lever. Phase 1 could only encode it from the codec
    /// because no builder existed; going through the command is what proves the flow a council
    /// signer actually takes ends up at `Defcon3` and not at its neighbour.
    #[test]
    fn decode_defcon_3_names_the_action() {
        let hex = build_defcon_3_action_hex()
            .expect("build should succeed")
            .action_hex;
        assert!(matches!(decode_action_hex(hex), DecodedAction::Defcon3));
    }

    /// The wire-level expression of the segregation invariant (AC 2): a council rotation names
    /// itself in `Action:` but names the administrator in `Authorized By:` — two distinct lines,
    /// never merged. Runs the path the device actually signs over, out of the builder rather than
    /// a hand-built `Action`, because the claim this side can make is that *our* mapping
    /// (`Authority::SecurityCouncil` -> `UpdateAction::StrataSecurityCouncilMultisig`, wired in
    /// `action_codec.rs`) lands on the variant upstream renders as tx 15. Upstream's own nine
    /// lines are already pinned byte-for-byte in `strata_security_council_multisig.rs`, and
    /// restating them here would only test upstream's test.
    ///
    /// Asserts on `message.lines()`, not `contains()` over the whole string: a renderer that
    /// joined the two lines with a space would still pass a `contains` check and still put the
    /// wrong words in front of a signer. Literals are pinned here — unlike the neighbouring
    /// Defcon tripwire (`signing.rs:453-458`, which explicitly declines to pin upstream's)
    /// — because the new coverage *is* the pair of lines naming two different roles, the
    /// wire-level shape of the segregation invariant. This test replaces
    /// `decode_council_signer_update_names_the_target_role`, which built the `Action` by hand and
    /// asserted a subset of what this asserts.
    /// AC 3: the signer field takes an Admin ID on the active network. A compressed key — the
    /// format it used to take — and an Admin ID for another network are both refused.
    #[test]
    fn signer_update_refuses_a_public_key_and_another_networks_admin_id() {
        let build = |id: &str| {
            build_admin_multisig_update_hex(BuildAdminMultisigUpdateHexInput {
                role: "strata_admin".to_string(),
                add_keys: vec![id.to_string()],
                remove_keys: vec![],
                new_threshold: 1,
            })
        };

        let err = build("02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5")
            .expect_err("a public key is not an Admin ID");
        assert!(err.contains("not a compressed public key"), "{err}");

        let err = build("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4")
            .expect_err("a mainnet Admin ID is not on regtest");
        assert!(err.contains("regtest"), "{err}");

        build("bcrt1qq6hag67dl53wl99vzg42z8eyzfz2xlkvwk6f7m").expect("a regtest Admin ID builds");
    }

    #[test]
    fn council_signer_update_signing_message_names_both_roles_on_separate_lines() {
        use desktop_app::infrastructure::signing::render_signing_message;

        // The Admin ID of 2·G on regtest, the network the tests run on.
        let admin_id = "bcrt1qq6hag67dl53wl99vzg42z8eyzfz2xlkvwk6f7m".to_string();
        let seqno = 7;

        let council_hex = build_admin_multisig_update_hex(BuildAdminMultisigUpdateHexInput {
            role: "security_council".to_string(),
            add_keys: vec![admin_id.clone()],
            remove_keys: vec![],
            new_threshold: 2,
        })
        .expect("build should succeed")
        .action_hex;

        let admin_hex = build_admin_multisig_update_hex(BuildAdminMultisigUpdateHexInput {
            role: "strata_admin".to_string(),
            add_keys: vec![admin_id.clone()],
            remove_keys: vec![],
            new_threshold: 2,
        })
        .expect("build should succeed")
        .action_hex;

        let council_message =
            render_signing_message(seqno, &council_hex, bitcoin::Network::Regtest)
                .expect("council message renders");
        let admin_message = render_signing_message(seqno, &admin_hex, bitcoin::Network::Regtest)
            .expect("administrator message renders");

        assert_eq!(
            council_message,
            format!(
                concat!(
                    "Strata ASM Administration v1\n",
                    "Network: regtest\n",
                    "Action: Strata Security Council Multisig Update\n",
                    "Authorized By: Strata Administrator\n",
                    "Sequence: {seqno}\n",
                    "Action Details:\n",
                    "  New Threshold: 2\n",
                    "  Members to Add: 1\n",
                    "  1. Add Member: {admin_id}\n",
                    "  Members to Remove: 0"
                ),
                seqno = seqno,
                admin_id = admin_id
            ),
            "the signer must see the exact canonical ten-line message"
        );

        assert_ne!(
            council_message, admin_message,
            "same seqno, same keys, same threshold — only the action differs, and the signer must see that"
        );
    }

    /// The claim upstream cannot make for us: that the address a signer typed reaches the variant
    /// that renders tx type 14, and that what the device shows is the **descriptor hex** rather
    /// than the address the signer entered. Run out of the builder rather than a hand-built
    /// `Action`, so it covers the mapping the device actually signs over.
    ///
    /// Asserts on `lines()`, not `contains()`: a renderer that joined two lines would still pass a
    /// `contains` check and still put the wrong thing in front of a signer.
    #[test]
    fn safe_harbor_signing_message_shows_the_descriptor_hex_not_the_address() {
        use desktop_app::infrastructure::signing::render_signing_message;

        // x-only key of the generator point G, the destination the local stack ships with.
        let descriptor_hex = "0479be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let network = network_env::network_from_env().expect("a valid network");
        let address = SafeHarborDescriptor::from_hex(descriptor_hex)
            .expect("valid descriptor")
            .to_address(network);
        let seqno = 17;

        let action_hex =
            build_safe_harbor_address_update_hex(BuildSafeHarborAddressUpdateHexInput {
                address: address.clone(),
            })
            .expect("build should succeed")
            .action_hex;

        let message = render_signing_message(seqno, &action_hex, bitcoin::Network::Regtest)
            .expect("message renders");
        let lines: Vec<&str> = message.lines().collect();

        assert_eq!(
            lines,
            vec![
                "Strata ASM Administration v1",
                "Network: regtest",
                "Action: Safe Harbor Address Update",
                "Authorized By: Strata Administrator",
                "Sequence: 17",
                "Action Details:",
                &format!("  New Safe Harbor Address: {descriptor_hex}"),
            ],
            "the signer must see the exact canonical seven-line message"
        );

        // The address is what the signer typed; it is deliberately *not* what they will be asked
        // to confirm. A surface that showed only the address would leave nothing to compare
        // against the device screen.
        assert!(
            !message.contains(&address),
            "the device shows the descriptor, never the address"
        );
    }

    /// The decode side of the same action, which is what every read surface renders from.
    #[test]
    fn decode_safe_harbor_update_carries_both_forms_of_the_destination() {
        let descriptor_hex = "0479be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let network = network_env::network_from_env().expect("a valid network");
        let address = SafeHarborDescriptor::from_hex(descriptor_hex)
            .expect("valid descriptor")
            .to_address(network);

        let action_hex =
            build_safe_harbor_address_update_hex(BuildSafeHarborAddressUpdateHexInput {
                address: address.clone(),
            })
            .expect("build should succeed")
            .action_hex;

        match decode_action_hex(action_hex) {
            DecodedAction::SafeHarborAddressUpdate {
                address_hex,
                address: rendered,
            } => {
                assert_eq!(address_hex, descriptor_hex);
                assert_eq!(rendered, address);
            }
            other => panic!("expected SafeHarborAddressUpdate, got {other:?}"),
        }
    }

    /// A destination that is not taproot never becomes an action: the form explains, the domain
    /// decides, and upstream refuses last. This pins the first of the three.
    #[test]
    fn build_safe_harbor_update_refuses_a_non_taproot_address() {
        let network = network_env::network_from_env().expect("a valid network");
        let mut raw = vec![0x00, 0x14];
        raw.extend_from_slice(&[0xAA; 20]);
        let p2wpkh =
            bitcoin::Address::from_script(bitcoin::ScriptBuf::from_bytes(raw).as_script(), network)
                .expect("a valid P2WPKH address");

        let err = build_safe_harbor_address_update_hex(BuildSafeHarborAddressUpdateHexInput {
            address: p2wpkh.to_string(),
        })
        .expect_err("a P2WPKH destination must be refused");
        assert!(
            err.contains("taproot"),
            "the error must name what was wrong, got: {err}"
        );
    }

    #[test]
    fn decode_vk_update_with_condition_hex() {
        let condition = "ab".repeat(32);
        let input = BuildVkUpdateHexInput {
            authority: "strata_admin".to_string(),
            type_id: 10,
            condition_hex: condition.clone(),
        };
        let hex = build_vk_update_hex(input)
            .expect("build should succeed")
            .action_hex;
        match decode_action_hex(hex) {
            DecodedAction::VkUpdate {
                authority,
                type_id,
                condition_hex,
            } => {
                assert_eq!(authority, "strata_admin");
                assert_eq!(type_id, 10);
                assert_eq!(condition_hex, condition);
            }
            other => panic!("expected VkUpdate, got {other:?}"),
        }
    }

    /// The exact gate `/manual` fails on today: a cancel hex must decode to `Cancel`, not fall
    /// through to `Unknown` because the domain `Action` has no `Cancel` variant.
    #[test]
    fn decode_cancel_names_the_action() {
        let target_hex = build_defcon_3_action_hex()
            .expect("build should succeed")
            .action_hex;
        let cancel_hex =
            action_codec::encode_cancel_hex_for_target(&target_hex, 7).expect("cancel encodes ok");
        match decode_action_hex(cancel_hex) {
            DecodedAction::Cancel {
                target_update_id,
                target_action_hex,
            } => {
                assert_eq!(target_update_id, 7);
                assert_eq!(target_action_hex, target_hex);
            }
            other => panic!("expected Cancel, got {other:?}"),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelHexResponse {
    action_hex: String,
    #[serde(serialize_with = "desktop_app::domain::sequence_number::serialize")]
    seq_no: u64,
}

#[tauri::command]
pub async fn build_cancel_action_hex(
    target_action_hex: String,
    target_seq_no: desktop_app::domain::sequence_number::SequenceNumberInput,
    node_config: tauri::State<'_, NodeConfigState>,
) -> Result<CancelHexResponse, String> {
    let rpc_url = super::asm_state::strata_rpc_url(&node_config)?;
    let observation = super::proposal_state::observe(
        &rpc_url,
        &target_action_hex,
        target_seq_no.parse()?,
        &Default::default(),
    )
    .await?;

    // If a cancel is created, then its target was queued in the same state that supplied its number.
    let (ProposalState::Queued { update_id }, Some(last_seqno)) =
        (observation.state, observation.last_seqno)
    else {
        return Err(if observation.state == ProposalState::Unknown {
            "The ASM could not answer."
        } else {
            "This update is no longer in the queue. Nothing to cancel."
        }
        .into());
    };
    let seq_no = last_seqno
        .checked_add(1)
        .ok_or("No sequence number remains for this role.")?;
    let action_hex =
        action_codec::encode_cancel_hex_for_target(&target_action_hex, u64::from(update_id))
            .map_err(|error| error.to_string())?;

    Ok(CancelHexResponse { action_hex, seq_no })
}
