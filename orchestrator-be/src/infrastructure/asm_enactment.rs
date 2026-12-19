//! Coordination hygiene: detect when ASM canonical state reflects a proposal's governance change.
//!
//! This does not re-validate signatures or queue semantics. Concurrent overlapping updates may
//! produce ambiguous post-condition matches (same class of risk as threshold snapshot checks).

use strata_asm_admin_threshold_sig::{P2wpkhAddress, ThresholdConfigUpdate};
use strata_asm_admin_types::Role;
use strata_asm_proto_bridge_state::operator::OperatorTable;
use strata_asm_txs_admin::actions::{MultisigAction, UpdateAction};
use strata_predicate::PredicateKey;

use crate::domain::authority::Authority;
use crate::error::AppError;
use crate::infrastructure::{action_codec, asm_role_membership, asm_rpc};

#[cfg(any(test, feature = "dev-mocks"))]
use crate::infrastructure::asm_role_membership::MOCK_MEMBERSHIP_URL;
#[cfg(any(test, feature = "dev-mocks"))]
pub(crate) const MOCK_ENACTED_URL: &str = "mock://asm-enacted";
/// Enacts *and* stands past the proposal's seqno: the fixture that proves enactment is decided
/// before supersession.
#[cfg(any(test, feature = "dev-mocks"))]
pub(crate) const MOCK_ENACTED_AHEAD_URL: &str = "mock://asm-enacted-ahead";
/// A chain whose role sequence number has moved past the proposals under test: nothing enacts, and
/// `last_seqno` answers 5. The fixture for supersession.
#[cfg(any(test, feature = "dev-mocks"))]
pub(crate) const MOCK_SEQNO_AHEAD_URL: &str = "mock://asm-seqno-ahead";

/// Returns true when live ASM canonical state satisfies the post-conditions of `action_hex`.
///
/// `activation_height` and `bitcoin_tip` are only read by the Defcon 3 arm. Other variants ignore
/// them. Missing values there are inconclusive (`Err`), not "not enacted" — `Ok(false)` would fall
/// through to supersession.
pub(crate) async fn is_proposal_enacted_on_asm(
    rpc_url: &str,
    authority: Authority,
    seq_no: u64,
    action_hex: &str,
    activation_height: Option<u64>,
    bitcoin_tip: Option<u64>,
) -> Result<bool, AppError> {
    if let Some(enacted) = mock_is_enacted(rpc_url) {
        return Ok(enacted);
    }

    let action =
        action_codec::decode_multisig_action_hex(action_hex).map_err(AppError::BadRequest)?;

    let anchor = asm_rpc::fetch_anchor_state(rpc_url)
        .await
        .map_err(AppError::BadRequest)?;

    match &action {
        MultisigAction::Update(UpdateAction::OlStfVk(update)) => {
            // Enactment queues the rotation; it takes effect when the verified checkpoint tip
            // passes the enactment height. Either place means the admin applied it.
            let checkpoint =
                asm_rpc::decode_checkpoint_state(&anchor).map_err(AppError::BadRequest)?;
            Ok(
                predicate_keys_match(update.key(), checkpoint.checkpoint_predicate())
                    || checkpoint
                        .pending_transitions()
                        .iter()
                        .any(|t| predicate_keys_match(update.key(), t.predicate())),
            )
        }
        MultisigAction::Update(UpdateAction::EeStfVk(update)) => {
            if authority != Authority::AlpenAdmin {
                return Err(AppError::BadRequest(
                    "EeStfVk proposal requires AlpenAdmin authority".to_string(),
                ));
            }
            let admin = asm_rpc::decode_admin_state(&anchor).map_err(AppError::BadRequest)?;
            let alpen = admin
                .authority(Role::AlpenAdministrator)
                .ok_or_else(|| asm_rpc::missing_authority(Role::AlpenAdministrator))?;
            let target = UpdateAction::EeStfVk(update.clone());
            let still_queued = admin.queued().iter().any(|q| q.action() == &target);
            Ok(ee_stf_vk_enacted(alpen.last_seqno(), seq_no, still_queued))
        }
        MultisigAction::Update(UpdateAction::Sequencer(update)) => {
            // SequencerUpdate carries a Buf32 (raw 32-byte Schnorr key). The checkpoint
            // subprotocol stores it as-is in `sequencer_key`, distinct from the
            // `checkpoint_predicate` that OlStfVk rotates.
            let checkpoint =
                asm_rpc::decode_checkpoint_state(&anchor).map_err(AppError::BadRequest)?;
            Ok(checkpoint.sequencer_key() == update.pub_key())
        }
        MultisigAction::Update(UpdateAction::OperatorSet(update)) => {
            let bridge = asm_rpc::decode_bridge_state(&anchor).map_err(AppError::BadRequest)?;
            let (add_members, remove_members) = update.clone().into_inner();
            Ok(operator_set_post_conditions_met(
                bridge.operators(),
                &add_members,
                &remove_members,
            ))
        }
        // Security Council actions. Explicit arms rather than a catch-all: without them these
        // would fall through to the multisig-config branch, which returns `Ok(false)` for an
        // unrecognized variant — a Defcon proposal would silently never reach `Enacted`. All
        // four have post-conditions now. See docs/specs/security-council.md §3.2.
        MultisigAction::Update(UpdateAction::Defcon1(_)) => {
            let bridge = asm_rpc::decode_bridge_state(&anchor).map_err(AppError::BadRequest)?;
            let admin = asm_rpc::decode_admin_state(&anchor).map_err(AppError::BadRequest)?;
            let safe_harbor_activated = bridge.safe_harbor().is_activated();
            let defcon1_queued = admin
                .queued()
                .iter()
                .any(|q| matches!(q.action(), UpdateAction::Defcon1(_)));
            // The role is named literally: an arm that matches one action variant knows its role.
            let council = admin
                .authority(Role::StrataSecurityCouncil)
                .ok_or_else(|| asm_rpc::missing_authority(Role::StrataSecurityCouncil))?;
            Ok(defcon1_enacted(
                safe_harbor_activated,
                defcon1_queued,
                council.last_seqno(),
                seq_no,
            ))
        }
        MultisigAction::Update(UpdateAction::Defcon3(_)) => {
            let (activation_height, bitcoin_tip) =
                defcon3_observations(activation_height, bitcoin_tip)?;
            let bridge = asm_rpc::decode_bridge_state(&anchor).map_err(AppError::BadRequest)?;
            let admin = asm_rpc::decode_admin_state(&anchor).map_err(AppError::BadRequest)?;
            // Payload is empty, so this is the same question as equality against `this` action —
            // two in-flight Defcon 3s share queue state (contract edge case). Same shape as Defcon 1.
            let still_queued = admin
                .queued()
                .iter()
                .any(|q| matches!(q.action(), UpdateAction::Defcon3(_)));
            let council = admin
                .authority(Role::StrataSecurityCouncil)
                .ok_or_else(|| asm_rpc::missing_authority(Role::StrataSecurityCouncil))?;
            Ok(defcon3_enacted(
                council.last_seqno(),
                seq_no,
                still_queued,
                bridge.safe_harbor().is_activated(),
                bitcoin_tip,
                activation_height,
            ))
        }
        MultisigAction::Update(UpdateAction::SafeHarborAddress(update)) => {
            let bridge = asm_rpc::decode_bridge_state(&anchor).map_err(AppError::BadRequest)?;
            let admin = asm_rpc::decode_admin_state(&anchor).map_err(AppError::BadRequest)?;
            let target = UpdateAction::SafeHarborAddress(update.clone());
            let still_queued = admin.queued().iter().any(|q| q.action() == &target);
            // The role is named literally: an arm that matches one action variant knows its role,
            // and for tx type 14 upstream's `authorized_role()` is the administrator — the council
            // sweeps to the safe harbor but must not also pick where the funds land.
            let administrator = admin
                .authority(Role::StrataAdministrator)
                .ok_or_else(|| asm_rpc::missing_authority(Role::StrataAdministrator))?;
            Ok(safe_harbor_address_enacted(
                administrator.last_seqno(),
                seq_no,
                still_queued,
                &bridge.safe_harbor().address().as_descriptor().to_bytes(),
                &update.address().as_descriptor().to_bytes(),
            ))
        }
        MultisigAction::Update(
            update @ (UpdateAction::StrataAdminMultisig(_)
            | UpdateAction::StrataSeqManagerMultisig(_)
            | UpdateAction::AlpenAdminMultisig(_)
            | UpdateAction::StrataSecurityCouncilMultisig(_)
            | UpdateAction::AsmStfVk(_)),
        ) => {
            // The target lookup runs before the authorization guard: reversed, an `AsmStfVk`
            // under a non-administrator authority would go from `Ok(false)` to `Err`, and
            // `reconcile_one` turns every `Err` into a per-proposal warning that never resolves.
            let Some((target_role, config_update)) = multisig_config_update_target(&action) else {
                return Ok(false);
            };
            asm_role_membership::require_authorized_for_action(authority, &action)?;
            let authorizing_role = update.required_role();
            let admin = asm_rpc::decode_admin_state(&anchor).map_err(AppError::BadRequest)?;

            multisig_update_enacted(
                target_role,
                authorizing_role,
                seq_no,
                config_update,
                |role| {
                    let authority_config = admin.authority(role)?;
                    Some(AuthoritySnapshot {
                        signers: authority_config.config().signers().to_vec(),
                        threshold: authority_config.config().threshold(),
                        last_seqno: authority_config.last_seqno(),
                    })
                },
            )
            .map_err(AppError::BadRequest)
        }
        MultisigAction::Cancel(cancel) => {
            let admin = asm_rpc::decode_admin_state(&anchor).map_err(AppError::BadRequest)?;
            Ok(admin.find_queued(cancel.target_id()).is_none())
        }
    }
}

fn predicate_keys_match(proposed: &PredicateKey, current: &PredicateKey) -> bool {
    proposed.id() == current.id() && proposed.condition() == current.condition()
}

/// EE STF VK updates emit an `EePredicateKeyUpdate` manifest log (no checkpoint field).
/// Treat as enacted once the reveal consumed the seqno and the update left the admin queue.
fn ee_stf_vk_enacted(last_seqno: u64, seq_no: u64, still_queued: bool) -> bool {
    last_seqno >= seq_no && !still_queued
}

/// Defcon 1 executes at depth 0: it activates the safe harbor in the reveal block and never
/// enters the admin queue. A queued Defcon 1 means upstream changed that depth, not that this
/// proposal enacted.
///
/// The seqno term is what makes the answer this proposal's: `safe_harbor().is_activated()` is
/// never reset, so the other two terms hold for every Defcon 1 once any of them has enacted.
///
/// It is an equality, not `>=`, and this arm is the only one in the module that needs it.
/// `update_last_seqno` jumps to whatever seqno upstream accepted, for any action of the role, so
/// `>=` asks "has the role moved past this point" — a question another proposal can answer. `==`
/// asks whether the role is standing exactly where this proposal would have left it. The
/// config-carrying arms keep `>=` because their remaining terms name the keys, threshold or VK the
/// action was supposed to install, which a jumped seqno does not supply.
///
/// See docs/specs/proposal-lifecycle-seqno-truth.md §3.1 and §4.1, including what stays ambiguous.
fn defcon1_enacted(
    safe_harbor_activated: bool,
    defcon1_queued: bool,
    last_seqno: u64,
    seq_no: u64,
) -> bool {
    last_seqno == seq_no && safe_harbor_activated && !defcon1_queued
}

/// Defcon 3 matures after `activation_height` blocks. A cancel removes the queue entry before that
/// height; the tip term is what separates "matured" from "taken out early".
///
/// Uses `>=` on the seqno, not `==`: upstream consumes the seqno at reveal acceptance, and a
/// later council action may jump `last_seqno` past this proposal before it matures. Equality would
/// leave a successfully enacted Defcon 3 marked `Superseded`. See Constraint 2 in
/// docs/specs/security-council-defcon-3.md.
fn defcon3_enacted(
    last_seqno: u64,
    seq_no: u64,
    still_queued: bool,
    safe_harbor_activated: bool,
    bitcoin_tip: u64,
    activation_height: u64,
) -> bool {
    last_seqno >= seq_no
        && !still_queued
        && safe_harbor_activated
        && bitcoin_tip >= activation_height
}

/// A safe harbor rotation is enacted when the destination the bridge actually holds is the one
/// the action proposed — never on the strength of the sequence number alone.
///
/// That distinction is the whole point. `SafeHarbor::update_address` refuses the change while the
/// harbor is activated, and the bridge subprotocol **discards** the boolean it returns: no log, no
/// error, and by then the signature has verified, the seqno is consumed and the queue entry is
/// drained. Such a rotation is accepted on chain and changes nothing, so the address term is what
/// keeps it out of `Enacted` — it resolves as `Superseded` instead. See Constraint 1 in
/// docs/specs/security-council-safe-harbor-address.md.
///
/// Takes bytes rather than `SafeHarborAddress` so this crate names no protocol type for it: the
/// caller reads the installed destination through inherent methods, and the truth table below can
/// be written without a chain.
///
/// `>=` on the seqno, not `==`, for the reason Defcon 3 states: the action carries a non-zero
/// depth, so a later administrator action may jump `last_seqno` past this proposal before it
/// matures, and equality would mark a successfully enacted rotation `Superseded`.
fn safe_harbor_address_enacted(
    last_seqno: u64,
    seq_no: u64,
    still_queued: bool,
    current_descriptor: &[u8],
    proposed_descriptor: &[u8],
) -> bool {
    last_seqno >= seq_no && !still_queued && current_descriptor == proposed_descriptor
}

/// Missing height or tip is inconclusive: the caller must not treat that as `not enacted`.
///
/// `Conflict`, not `BadRequest`: nothing about the request is wrong — the answer is not available
/// yet. The reconciliation cycle logs any `Err` and retries; the broadcast endpoint already answers
/// a not-yet-enacted proposal with the same status.
fn defcon3_observations(
    activation_height: Option<u64>,
    bitcoin_tip: Option<u64>,
) -> Result<(u64, u64), AppError> {
    let activation_height = activation_height.ok_or_else(|| {
        AppError::Conflict(
            "Defcon 3 enactment is inconclusive: activation_height is missing".to_string(),
        )
    })?;
    let bitcoin_tip = bitcoin_tip.ok_or_else(|| {
        AppError::Conflict(
            "Defcon 3 enactment is inconclusive: bitcoin tip is unavailable".to_string(),
        )
    })?;
    Ok((activation_height, bitcoin_tip))
}

/// Defcon 3 is the only arm that compares against chain tip. Other actions must not pay that RPC.
pub(crate) fn action_needs_chain_tip(action_hex: &str) -> bool {
    matches!(
        action_codec::decode_multisig_action_hex(action_hex),
        Ok(MultisigAction::Update(UpdateAction::Defcon3(_)))
    )
}

/// The role a multisig-config update *modifies*, and the config it installs.
///
/// The target belongs to the action variant and to nothing else — see Constraint 2. Upstream
/// applies tx type 15 to `Role::StrataSecurityCouncil` (`handler.rs:145-147`) while authorizing it
/// with `Role::StrataAdministrator` (`updates.rs:64`); for the three self-rotating updates the two
/// coincide.
///
/// `None` for every action that is not a multisig config update — the caller answers `Ok(false)`,
/// which is what `AsmStfVk` has always relied on.
fn multisig_config_update_target(
    action: &MultisigAction,
) -> Option<(Role, &ThresholdConfigUpdate)> {
    let MultisigAction::Update(update) = action else {
        return None;
    };
    match update {
        UpdateAction::StrataAdminMultisig(update) => {
            Some((Role::StrataAdministrator, update.config()))
        }
        UpdateAction::StrataSeqManagerMultisig(update) => {
            Some((Role::StrataSequencerManager, update.config()))
        }
        UpdateAction::AlpenAdminMultisig(update) => {
            Some((Role::AlpenAdministrator, update.config()))
        }
        UpdateAction::StrataSecurityCouncilMultisig(update) => {
            Some((Role::StrataSecurityCouncil, update.config()))
        }
        UpdateAction::OperatorSet(_)
        | UpdateAction::Sequencer(_)
        | UpdateAction::OlStfVk(_)
        | UpdateAction::AsmStfVk(_)
        | UpdateAction::EeStfVk(_)
        | UpdateAction::Defcon1(_)
        | UpdateAction::Defcon3(_)
        | UpdateAction::SafeHarborAddress(_) => None,
    }
}

/// The three terms an enactment check reads off one role, at one instant.
///
/// `signers` are P2WPKH witness programs, the same type the update carries. Not x-only keys: the
/// `OperatorSet` arm next door compares 32-byte x-only hex, and the two are not interchangeable.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthoritySnapshot {
    signers: Vec<P2wpkhAddress>,
    threshold: u8,
    last_seqno: u64,
}

/// `signers` and `threshold` come from the **target** role; `last_seqno` from the **authorizing**
/// role. Neither term is derived from the other, and collapsing the two roles into one is the
/// regression AC 7a exists to catch.
///
/// `snapshot_of` is a parameter for the same reason `depth_for_action` takes its lookup: it is the
/// only seam at which the two-role wiring is observable without a chain.
///
/// A role the state does not carry is `Err`, never `Ok(false)` — see §6.
fn multisig_update_enacted(
    target_role: Role,
    authorizing_role: Role,
    seq_no: u64,
    config: &ThresholdConfigUpdate,
    snapshot_of: impl Fn(Role) -> Option<AuthoritySnapshot>,
) -> Result<bool, String> {
    let target = snapshot_of(target_role)
        .ok_or_else(|| format!("admin state missing authority for role `{target_role:?}`"))?;
    let authorizing = snapshot_of(authorizing_role)
        .ok_or_else(|| format!("admin state missing authority for role `{authorizing_role:?}`"))?;

    Ok(multisig_update_post_conditions_met(
        &target.signers,
        target.threshold,
        authorizing.last_seqno,
        seq_no,
        config,
    ))
}

fn multisig_update_post_conditions_met(
    canonical_signers: &[P2wpkhAddress],
    threshold: u8,
    last_seqno: u64,
    seq_no: u64,
    config: &ThresholdConfigUpdate,
) -> bool {
    if last_seqno < seq_no {
        return false;
    }
    if threshold != config.new_threshold().get() {
        return false;
    }
    config
        .add_members()
        .iter()
        .all(|signer| canonical_signers.contains(signer))
        && !config
            .remove_members()
            .iter()
            .any(|signer| canonical_signers.contains(signer))
}

/// Checks whether the live operator table satisfies the post-conditions of an operator set
/// update action.
///
/// Upstream never deletes an operator entry: `OperatorTable::apply_membership_changes` clears a
/// removed operator's bit in the current N/N membership and gives an added key a fresh index
/// marked active. The entry list only ever grows, so both terms are read from the current
/// membership, not from the list of every operator ever registered:
///
/// - every added key belongs to an operator that is active now;
/// - no removed index is active now.
///
/// An update that adds nothing and removes nothing is vacuously enacted.
fn operator_set_post_conditions_met(
    operators: &OperatorTable,
    add_members: &[strata_crypto::EvenPublicKey],
    remove_members: &[u32],
) -> bool {
    let added_are_active = add_members.iter().all(|key| {
        operators
            .operators()
            .iter()
            .any(|entry| entry.musig2_pk() == key && operators.is_in_current_multisig(entry.idx()))
    });
    let removed_are_inactive = remove_members
        .iter()
        .all(|&idx| !operators.is_in_current_multisig(idx));

    added_are_active && removed_are_inactive
}

// In-process ASM enactment mock — compiled only under `cfg(test)` or `dev-mocks`.
// In production builds this is an inert stub returning `None`, so a `mock://` URL
// never short-circuits the real enactment post-condition check.
//
// Keyed on the URL, never on the action: unlike `mock_lock_period`, which resolves a table and so
// can delegate to the real lookup, enactment is a fact about chain state that no in-process mock
// can derive. Every action — Defcon 1 included — enacts vacuously under `mock://asm-enacted`.
#[cfg(any(test, feature = "dev-mocks"))]
fn mock_is_enacted(rpc_url: &str) -> Option<bool> {
    match rpc_url {
        MOCK_ENACTED_URL | MOCK_ENACTED_AHEAD_URL => Some(true),
        MOCK_MEMBERSHIP_URL | MOCK_SEQNO_AHEAD_URL => Some(false),
        _ => None,
    }
}

#[cfg(not(any(test, feature = "dev-mocks")))]
fn mock_is_enacted(_rpc_url: &str) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU8;

    fn signer(byte: u8) -> P2wpkhAddress {
        P2wpkhAddress::from_byte_array([byte; 20])
    }

    /// Generate a valid x-only public key for testing by using small scalar multiples of G.
    /// These are known valid points on secp256k1.
    fn even_pubkey_from_scalar(n: u64) -> strata_crypto::EvenPublicKey {
        use bitcoin::secp256k1::{Secp256k1, SecretKey};
        let secp = Secp256k1::new();
        let mut scalar_bytes = [0u8; 32];
        scalar_bytes[24..32].copy_from_slice(&n.to_be_bytes());
        let secret = SecretKey::from_slice(&scalar_bytes).unwrap();
        let pubkey = secret.public_key(&secp);
        let (x_only, _parity) = pubkey.x_only_public_key();
        strata_crypto::EvenPublicKey::from(x_only)
    }

    /// A `snapshot_of` for exactly two roles — the simplest lookup that still lets a test say
    /// "this role is present, that one isn't".
    fn snapshot_of_two(
        role_a: Role,
        snap_a: AuthoritySnapshot,
        role_b: Role,
        snap_b: AuthoritySnapshot,
    ) -> impl Fn(Role) -> Option<AuthoritySnapshot> {
        move |role| {
            if role == role_a {
                Some(snap_a.clone())
            } else if role == role_b {
                Some(snap_b.clone())
            } else {
                None
            }
        }
    }

    #[test]
    fn post_conditions_require_last_seqno_at_least_proposal_seq() {
        let config =
            ThresholdConfigUpdate::try_new(vec![], vec![], NonZeroU8::new(2).unwrap()).unwrap();
        let signers = vec![signer(1), signer(2)];
        assert!(!multisig_update_post_conditions_met(
            &signers, 2, 0, 1, &config
        ));
        assert!(multisig_update_post_conditions_met(
            &signers, 2, 1, 1, &config
        ));
    }

    #[test]
    fn post_conditions_require_added_keys_present_and_removed_absent() {
        let added = signer(3);
        let removed = signer(2);
        let config =
            ThresholdConfigUpdate::try_new(vec![added], vec![removed], NonZeroU8::new(2).unwrap())
                .unwrap();

        let before = vec![signer(1), signer(2)];
        assert!(!multisig_update_post_conditions_met(
            &before, 2, 1, 1, &config
        ));

        let after = vec![signer(1), signer(3)];
        assert!(multisig_update_post_conditions_met(
            &after, 2, 1, 1, &config
        ));
    }

    /// The live operator table the ASM would hold after bootstrapping with keys `1..=count`.
    fn operator_table(count: u64) -> OperatorTable {
        let keys: Vec<_> = (1..=count).map(even_pubkey_from_scalar).collect();
        OperatorTable::from_operator_list(&keys)
    }

    #[test]
    fn operator_set_add_only_enacted_when_keys_present() {
        let mut table = operator_table(2);
        let added = even_pubkey_from_scalar(3);
        assert!(!operator_set_post_conditions_met(&table, &[added], &[]));
        table.apply_membership_changes(&[added], &[]);
        assert!(operator_set_post_conditions_met(&table, &[added], &[]));
    }

    #[test]
    fn operator_set_add_only_not_enacted_when_keys_missing() {
        let table = operator_table(2);
        let pk = even_pubkey_from_scalar(3);
        assert!(!operator_set_post_conditions_met(&table, &[pk], &[]));
    }

    /// Upstream deactivates a removed operator and keeps its entry, so the table never shrinks.
    /// The removal must be read from the current membership, wherever the index sits.
    #[test]
    fn operator_set_remove_only_enacted_once_the_operator_is_deactivated() {
        for removed in [0, 1, 2] {
            let mut table = operator_table(3);
            assert!(!operator_set_post_conditions_met(&table, &[], &[removed]));
            table.apply_membership_changes(&[], &[removed]);
            assert_eq!(
                table.operators().len(),
                3,
                "upstream keeps the removed entry"
            );
            assert!(
                operator_set_post_conditions_met(&table, &[], &[removed]),
                "removal of operator {removed} was applied upstream"
            );
        }
    }

    #[test]
    fn operator_set_mixed_update_needs_both_the_add_and_the_removal() {
        let mut table = operator_table(3);
        let added = even_pubkey_from_scalar(4);
        table.apply_membership_changes(&[added], &[]);
        // The key is in, but operator 1 is still active: the update has not been applied.
        assert!(!operator_set_post_conditions_met(&table, &[added], &[1]));
        table.apply_membership_changes(&[], &[1]);
        assert!(operator_set_post_conditions_met(&table, &[added], &[1]));
    }

    /// Re-adding the key of a removed operator is a no-op upstream (duplicates are skipped), so
    /// the key's presence in the table alone does not show the update applied.
    #[test]
    fn operator_set_add_of_an_inactive_key_is_not_enacted() {
        let mut table = operator_table(3);
        table.apply_membership_changes(&[], &[1]);
        let readded = even_pubkey_from_scalar(2);
        table.apply_membership_changes(&[readded], &[]);
        assert!(!operator_set_post_conditions_met(&table, &[readded], &[]));
    }

    #[test]
    fn operator_set_no_op_is_vacuously_enacted() {
        let table = operator_table(1);
        assert!(operator_set_post_conditions_met(&table, &[], &[]));
    }

    /// The seqno term is what makes the answer per proposal: `safe_harbor().is_activated()` is
    /// never reset, so without it every later Defcon 1 reads as enacted on the strength of the
    /// first one's activation.
    #[test]
    fn defcon1_enacted_requires_this_proposals_seqno_consumed() {
        assert!(!defcon1_enacted(true, false, 1, 2));
        assert!(defcon1_enacted(true, false, 2, 2));
    }

    /// Upstream jumps `last_seqno` to whatever it accepted, so a role standing past this
    /// proposal's seqno is another action's doing, not this one's. Equality is the whole
    /// difference between "the role moved on" and "this proposal moved it".
    #[test]
    fn defcon1_not_enacted_when_a_later_action_consumed_the_seqno() {
        assert!(!defcon1_enacted(true, false, 2, 1));
    }

    #[test]
    fn defcon1_enacted_requires_safe_harbor_active_and_queue_clear() {
        assert!(!defcon1_enacted(false, false, 2, 2));
        assert!(!defcon1_enacted(true, true, 2, 2));
    }

    #[test]
    fn ee_stf_vk_enacted_requires_seqno_consumed_and_not_queued() {
        assert!(!ee_stf_vk_enacted(2, 3, false));
        assert!(!ee_stf_vk_enacted(3, 3, true));
        assert!(ee_stf_vk_enacted(3, 3, false));
    }

    // ─── Safe harbor address update (tx type 14) ───────────────────────────

    /// BOSD descriptors for two different destinations: `04` plus an x-only key.
    const HARBOR_A: &[u8] = &[0x04; 33];
    const HARBOR_B: &[u8] = &[0x05; 33];

    /// The defect this whole slice turns on. `SafeHarbor::update_address` refuses the change once
    /// the harbor is activated and the bridge subprotocol drops the `false` it returns — so the
    /// transaction is accepted, the seqno is consumed, the queue entry drains, and the destination
    /// is exactly what it was. Answering from the seqno alone would report that as `Enacted`.
    #[test]
    fn safe_harbor_not_enacted_when_the_seqno_advanced_but_the_address_did_not() {
        assert!(!safe_harbor_address_enacted(
            5, 5, false, HARBOR_A, HARBOR_B
        ));
    }

    /// The mirror image: the destination matches, but this proposal's sequence number has not been
    /// consumed. Somebody else installed that address, and this proposal has not enacted.
    #[test]
    fn safe_harbor_not_enacted_when_the_address_matches_but_the_seqno_has_not_reached_it() {
        assert!(!safe_harbor_address_enacted(
            4, 5, false, HARBOR_A, HARBOR_A
        ));
    }

    #[test]
    fn safe_harbor_enacted_when_the_address_is_installed_and_the_seqno_consumed() {
        assert!(safe_harbor_address_enacted(5, 5, false, HARBOR_A, HARBOR_A));
    }

    /// Still in the queue is still pending, whatever the bridge currently holds.
    #[test]
    fn safe_harbor_not_enacted_while_still_queued() {
        assert!(!safe_harbor_address_enacted(5, 5, true, HARBOR_A, HARBOR_A));
    }

    /// A later administrator action may jump `last_seqno` past this proposal before it matures.
    /// `==` would mark a rotation that did install its destination as `Superseded`.
    #[test]
    fn safe_harbor_enacted_when_a_later_action_consumed_the_seqno() {
        assert!(safe_harbor_address_enacted(9, 5, false, HARBOR_A, HARBOR_A));
    }

    /// Each row flips one term of the conjunction against the enacted baseline
    /// `(2, 2, false, true, 100, 100)`.
    ///
    /// The seqno term is `>=`: Defcon 1 answers "a later action consumed the seqno" with `==` and
    /// says "not enacted" — which for a Defcon 3 would end in `Superseded`. The tip term is what
    /// separates "matured" from "taken out of the queue early by a cancel".
    #[test]
    fn defcon3_enacted_needs_every_term() {
        #[rustfmt::skip]
        let cases = [
            // (last_seqno, seq_no, queued, harbor_on, tip, activation, enacted, why)
            (2, 2, false, true, 100, 100, true,  "enacted at exact activation height"),
            (5, 2, false, true, 120, 100, true,  "a later action consumed the seqno"),
            (1, 2, false, true, 120, 100, false, "seqno still below"),
            (2, 2, true,  true, 120, 100, false, "still queued"),
            (2, 2, false, false, 120, 100, false, "harbor off"),
            (2, 2, false, true, 99, 100, false,  "before activation height"),
        ];
        for (last, seq, queued, harbor, tip, activation, enacted, why) in cases {
            assert_eq!(
                defcon3_enacted(last, seq, queued, harbor, tip, activation),
                enacted,
                "{why}"
            );
        }
        assert!(
            !defcon1_enacted(true, false, 5, 2),
            "Defcon 1 answers the same seqno observation the other way"
        );
    }

    #[test]
    fn defcon3_missing_observations_are_inconclusive() {
        assert!(defcon3_observations(None, Some(100)).is_err());
        assert!(defcon3_observations(Some(100), None).is_err());
        assert!(defcon3_observations(Some(100), Some(120)).is_ok());
    }

    #[test]
    fn only_defcon_3_needs_chain_tip() {
        assert!(action_needs_chain_tip(
            &crate::infrastructure::action_codec::test_fixture_defcon_3_action_hex()
        ));
        assert!(!action_needs_chain_tip(
            &crate::infrastructure::action_codec::test_fixture_defcon_1_action_hex()
        ));
        assert!(!action_needs_chain_tip("deadbeef"));
    }

    /// `UpdateAction::OlStfVk` enactment compares the proposed predicate against the active and
    /// the queued checkpoint predicates, by type and condition.
    #[test]
    fn predicate_keys_match_compares_type_and_condition() {
        use strata_predicate::PredicateTypeId;

        let matching =
            PredicateKey::try_new(PredicateTypeId::Bip340Schnorr, vec![0x03u8; 32]).unwrap();
        let different =
            PredicateKey::try_new(PredicateTypeId::Bip340Schnorr, vec![0x04u8; 32]).unwrap();

        assert!(predicate_keys_match(&matching, &matching));
        assert!(!predicate_keys_match(&matching, &different));
    }

    /// AC 7 — the happy path, and nothing else.
    ///
    /// Both snapshots satisfy every term deliberately: the administrator's keys and threshold
    /// agree with `config`, and both roles stand at the same `last_seqno`. So this test answers
    /// `true` under the real wiring *and* under either role substitution, which is what makes it a
    /// control rather than a second copy of the two that follow. A fixture where the two roles
    /// happen to disagree would let this one test catch both swaps, and the named tests below
    /// would then be asserting something already proven — see this phase's spec §8.
    #[test]
    fn council_rotation_targets_the_council_and_the_administrator_authorizes_it() {
        let added = signer(3);
        let config =
            ThresholdConfigUpdate::try_new(vec![added], vec![], NonZeroU8::new(3).unwrap())
                .unwrap();

        let council = AuthoritySnapshot {
            signers: vec![signer(1), signer(3)],
            threshold: 3,
            last_seqno: 1,
        };
        let administrator = AuthoritySnapshot {
            signers: vec![signer(1), signer(3)],
            threshold: 3,
            last_seqno: 1,
        };
        let snapshot_of = snapshot_of_two(
            Role::StrataSecurityCouncil,
            council,
            Role::StrataAdministrator,
            administrator,
        );

        assert_eq!(
            multisig_update_enacted(
                Role::StrataSecurityCouncil,
                Role::StrataAdministrator,
                1,
                &config,
                snapshot_of,
            ),
            Ok(true)
        );
    }

    /// AC 7a, half one — and the **only** test that goes red if `signers` and `threshold` are ever
    /// read off the authorizing role. The administrator's set disagrees with `config` on both
    /// terms, so the swap answers `false` where `true` is expected.
    ///
    /// Both roles stand at the same `last_seqno` on purpose: that is the term the other half owns,
    /// and leaving it able to fail here would make the two tests fail together and stop telling a
    /// reader which substitution happened.
    #[test]
    fn council_rotation_ignores_the_administrators_signer_set() {
        let added = signer(3);
        let config =
            ThresholdConfigUpdate::try_new(vec![added], vec![], NonZeroU8::new(3).unwrap())
                .unwrap();

        let council = AuthoritySnapshot {
            signers: vec![signer(1), signer(3)],
            threshold: 3,
            last_seqno: 1,
        };
        let administrator = AuthoritySnapshot {
            signers: vec![signer(5)],
            threshold: 7,
            last_seqno: 1,
        };
        let snapshot_of = snapshot_of_two(
            Role::StrataSecurityCouncil,
            council,
            Role::StrataAdministrator,
            administrator,
        );

        assert_eq!(
            multisig_update_enacted(
                Role::StrataSecurityCouncil,
                Role::StrataAdministrator,
                1,
                &config,
                snapshot_of,
            ),
            Ok(true)
        );
    }

    /// AC 7a, half two — and the test that fails if a future refactor collapses the two roles
    /// back into one, which is the shape the code had before this phase. The council's own
    /// `last_seqno` races ahead of `seq_no`; only the administrator's `last_seqno` may decide
    /// whether the rotation was authorized.
    #[test]
    fn council_rotation_ignores_the_councils_own_seqno() {
        let added = signer(3);
        let config =
            ThresholdConfigUpdate::try_new(vec![added], vec![], NonZeroU8::new(3).unwrap())
                .unwrap();

        let council = AuthoritySnapshot {
            signers: vec![signer(1), signer(3)],
            threshold: 3,
            last_seqno: 100,
        };
        let administrator = AuthoritySnapshot {
            signers: vec![signer(2)],
            threshold: 1,
            last_seqno: 1,
        };
        let snapshot_of = snapshot_of_two(
            Role::StrataSecurityCouncil,
            council,
            Role::StrataAdministrator,
            administrator,
        );

        assert_eq!(
            multisig_update_enacted(
                Role::StrataSecurityCouncil,
                Role::StrataAdministrator,
                5,
                &config,
                snapshot_of,
            ),
            Ok(false)
        );
    }

    /// The three self-rotating authorities: target and authorizing role coincide,
    /// so reading both from one role must answer exactly as it always did.
    #[test]
    fn an_administrator_signer_update_reads_one_role_for_all_three_terms() {
        let added = signer(3);
        let config =
            ThresholdConfigUpdate::try_new(vec![added], vec![], NonZeroU8::new(2).unwrap())
                .unwrap();

        let administrator = AuthoritySnapshot {
            signers: vec![signer(1), signer(3)],
            threshold: 2,
            last_seqno: 1,
        };
        let snapshot_of =
            move |role: Role| (role == Role::StrataAdministrator).then(|| administrator.clone());

        assert_eq!(
            multisig_update_enacted(
                Role::StrataAdministrator,
                Role::StrataAdministrator,
                1,
                &config,
                snapshot_of,
            ),
            Ok(true)
        );
    }

    /// §6: a role the state does not carry is an absence, never a negative answer — `Ok(false)`
    /// here would tell `reconcile_one` to supersede a rotation that may still be live.
    #[test]
    fn a_missing_target_authority_is_an_error_not_a_negative_answer() {
        let config =
            ThresholdConfigUpdate::try_new(vec![], vec![], NonZeroU8::new(2).unwrap()).unwrap();
        let administrator = AuthoritySnapshot {
            signers: vec![signer(1)],
            threshold: 1,
            last_seqno: 1,
        };
        // The council — the target — is absent; the administrator — the authorizer — is present.
        let snapshot_of =
            move |role: Role| (role == Role::StrataAdministrator).then(|| administrator.clone());

        let result = multisig_update_enacted(
            Role::StrataSecurityCouncil,
            Role::StrataAdministrator,
            1,
            &config,
            snapshot_of,
        );
        assert!(result.is_err());
    }

    /// `AsmStfVk` rides in the multisig arm by inheritance but has no config to target — the
    /// caller must keep answering `Ok(false)` for it, not fall into this lookup.
    #[test]
    fn asm_stf_vk_is_not_a_multisig_config_update() {
        use strata_asm_txs_admin::actions::updates::AsmStfVkUpdate;
        use strata_predicate::{PredicateKey, PredicateTypeId};

        let action = MultisigAction::Update(UpdateAction::AsmStfVk(AsmStfVkUpdate::new(
            PredicateKey::try_new(PredicateTypeId::Bip340Schnorr, vec![0u8; 32]).unwrap(),
        )));
        assert_eq!(multisig_config_update_target(&action), None);
    }

    /// Not restating the enum: a codec with two arms crossed would still round-trip, so this
    /// pins the role each variant names, council included, rather than merely that four exist.
    #[test]
    fn every_multisig_variant_names_its_own_target_role() {
        use strata_asm_txs_admin::actions::updates::{
            AlpenAdminMultisigUpdate, StrataAdminMultisigUpdate,
            StrataSecurityCouncilMultisigUpdate, StrataSeqManagerMultisigUpdate,
        };

        let config =
            || ThresholdConfigUpdate::try_new(vec![], vec![], NonZeroU8::new(2).unwrap()).unwrap();

        let cases = [
            (
                MultisigAction::Update(UpdateAction::StrataAdminMultisig(
                    StrataAdminMultisigUpdate::new(config()),
                )),
                Role::StrataAdministrator,
            ),
            (
                MultisigAction::Update(UpdateAction::StrataSeqManagerMultisig(
                    StrataSeqManagerMultisigUpdate::new(config()),
                )),
                Role::StrataSequencerManager,
            ),
            (
                MultisigAction::Update(UpdateAction::AlpenAdminMultisig(
                    AlpenAdminMultisigUpdate::new(config()),
                )),
                Role::AlpenAdministrator,
            ),
            (
                MultisigAction::Update(UpdateAction::StrataSecurityCouncilMultisig(
                    StrataSecurityCouncilMultisigUpdate::new(config()),
                )),
                Role::StrataSecurityCouncil,
            ),
        ];

        for (action, expected_role) in &cases {
            let (role, _) = multisig_config_update_target(action).expect("multisig config update");
            assert_eq!(role, *expected_role);
        }
    }
}
