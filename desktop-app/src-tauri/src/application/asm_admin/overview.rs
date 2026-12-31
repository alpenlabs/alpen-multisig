use asm_admin_core::{
    bundle::LIFETIME_SECONDS,
    status::{matching_cancel, Status},
};
use serde::Serialize;
use ssz::Encode;
use strata_asm_txs_admin::actions::{MultisigAction, UpdateAction};

use super::{
    local_database::{update_hex, LocalDatabase, Refresh},
    OwnSend,
};
use crate::domain::authority::Authority;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub asm_height: u32,
    pub signers: Vec<String>,
    pub bundles: Vec<BundleView>,
    pub unknown_updates: Vec<UnknownUpdate>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnknownUpdate {
    pub update_id: u32,
    pub action_hex: String,
    pub action_type: &'static str,
    pub title: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    pub activation_height: u32,
    pub cancel_bundle_id: Option<String>,
    pub is_cancelable: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleView {
    pub bundle_id: String,
    pub authority: Authority,
    pub seq_no: String,
    pub action_hex: String,
    pub action_type: &'static str,
    pub title: String,
    pub status: Status,
    pub signed_by: Vec<String>,
    pub threshold: u8,
    pub created_at_unix_seconds: u64,
    pub expires_at_unix_seconds: u64,
    pub activation_height: Option<u32>,
    pub update_id_in_queue: Option<u32>,
    pub is_cancelable: bool,
    pub cancel_bundle_id: Option<String>,
    pub target: Option<Target>,
    pub can_send: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_unavailable: Option<String>,
    pub own_sends: Vec<OwnSend>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub title: &'static str,
    pub update_id: u32,
    pub action_hex: String,
    pub queued: bool,
}

fn describe(update: &UpdateAction) -> (&'static str, &'static str) {
    use UpdateAction::*;

    match update {
        StrataAdminMultisig(_) | AlpenAdminMultisig(_) => ("multisig_update", "Signer update"),
        StrataSeqManagerMultisig(_) => ("multisig_update", "Sequencer update"),
        StrataSecurityCouncilMultisig(_) => {
            ("council_signer_update", "Security Council signer update")
        }
        OlStfVk(_) | AsmStfVk(_) | EeStfVk(_) => ("vk_update", "Verification key update"),
        OperatorSet(_) => ("operator_set_update", "Operator set update"),
        Sequencer(_) => ("sequencer_key_update", "Sequencer key update"),
        SafeHarborAddress(_) => ("safe_harbor_address_update", "Safe Harbor address update"),
        Defcon1(_) => ("defcon_1", "Defcon 1"),
        Defcon3(_) => ("defcon_3", "Defcon 3"),
    }
}

/// These updates have only a raw payload in the desktop action decoder.
fn queue_details(update: &UpdateAction) -> Option<String> {
    match update {
        UpdateAction::Sequencer(change) => {
            Some(format!("New sequencer key {:x}", change.pub_key()))
        }
        UpdateAction::AsmStfVk(change) => Some(format!(
            "ASM predicate type {}\n{}",
            change.key().id(),
            hex::encode(change.key().condition())
        )),
        UpdateAction::OperatorSet(change) => {
            let additions = change
                .add_members()
                .iter()
                .map(|key| format!("Add operator {}", key.x_only_public_key().0));
            let removals = change
                .remove_members()
                .iter()
                .map(|index| format!("Remove operator #{index}"));

            Some(additions.chain(removals).collect::<Vec<_>>().join("\n"))
        }
        _ => None,
    }
}

impl LocalDatabase {
    pub fn overview(&self, read: &Refresh<'_>, authority: Authority) -> Overview {
        let mut bundles = Vec::with_capacity(self.held.len());

        for (id, held) in &self.held {
            let bundle = &held.bundle;
            let update = held.observation.update();
            let number = bundle.seq_no();
            let (action_type, title, target, cancel) = match bundle.action() {
                MultisigAction::Update(action) => {
                    let (kind, name) = describe(action);
                    let cancel = update.and_then(|entry| {
                        matching_cancel(read.network, action, entry.update_id, self.candidates())
                    });

                    (kind, format!("Proposal #{number} - {name}"), None, cancel)
                }
                MultisigAction::Cancel(cancel) => {
                    let target = Target {
                        title: describe(cancel.update()).1,
                        update_id: *cancel.target_id(),
                        action_hex: update_hex(cancel.update()),
                        queued: read.state.queued_target(cancel).is_some(),
                    };

                    ("cancel", format!("Cancel #{number}"), Some(target), None)
                }
            };
            let is_cancelable = held.observation.status() == Status::AwaitingEnactment
                && update
                    .and_then(|entry| read.state.queued(bundle.action(), Some(entry.update_id)))
                    .is_some_and(|entry| self.active_cancel(read, entry).is_none());
            let approved = held.check_error.is_none() && self.approved(read, id).is_ok();

            bundles.push(BundleView {
                bundle_id: id.clone(),
                authority,
                seq_no: bundle.seq_no().to_string(),
                action_hex: hex::encode(bundle.action().as_ssz_bytes()),
                action_type,
                title,
                status: held.observation.status(),
                signed_by: bundle
                    .current_signatures(read.authority)
                    .map(|(key, _)| key.to_string())
                    .collect(),
                threshold: read.authority.threshold,
                created_at_unix_seconds: bundle.created_at(),
                expires_at_unix_seconds: bundle.created_at().saturating_add(LIFETIME_SECONDS),
                activation_height: update.map(|entry| entry.activation_height),
                update_id_in_queue: update.map(|entry| entry.update_id),
                is_cancelable,
                cancel_bundle_id: cancel.map(|bundle| bundle.id().to_string()),
                target,
                can_send: approved && held.can_send(read.state.height),
                send_unavailable: held
                    .check_error
                    .clone()
                    .filter(|_| held.observation.status() == Status::Approved),
                own_sends: held
                    .own_sends
                    .iter()
                    .cloned()
                    .map(|mut send| {
                        send.actions(approved);

                        send
                    })
                    .collect(),
            });
        }

        let unknown_updates = read
            .state
            .queue
            .iter()
            .filter(|entry| entry.action().required_role() == read.role)
            .filter(|entry| {
                !bundles.iter().any(|bundle| {
                    bundle.status == Status::AwaitingEnactment
                        && bundle.update_id_in_queue == Some(*entry.id())
                })
            })
            .map(|entry| {
                let (action_type, title) = describe(entry.action());
                let active = self.active_cancel(read, entry);
                let cancel = active.or_else(|| {
                    matching_cancel(read.network, entry.action(), *entry.id(), self.candidates())
                });

                UnknownUpdate {
                    update_id: *entry.id(),
                    action_hex: update_hex(entry.action()),
                    action_type,
                    title,
                    details: queue_details(entry.action()),
                    activation_height: entry.activation_height(),
                    cancel_bundle_id: cancel.map(|bundle| bundle.id().to_string()),
                    is_cancelable: active.is_none(),
                }
            })
            .collect();

        Overview {
            asm_height: read.state.height,
            signers: read.signers(),
            bundles,
            unknown_updates,
        }
    }
}
