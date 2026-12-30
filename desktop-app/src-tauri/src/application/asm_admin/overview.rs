use asm_admin_core::{
    bundle::{Bundle, LIFETIME_SECONDS},
    status::{matching_cancel, Status},
};
use serde::Serialize;
use ssz::Encode;
use strata_asm_txs_admin::actions::{MultisigAction, UpdateAction};

use super::{
    local_database::{LocalDatabase, Refresh},
    OwnSend,
};
use crate::domain::authority::Authority;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub asm_height: u32,
    pub signers: Vec<String>,
    pub bundles: Vec<BundleView>,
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
    /// The status is an outcome from the coordinator. Every screen must say so.
    pub unverified: bool,
    /// How many more blocks make the outcome final. `None` if it is final or there is no outcome.
    pub final_in: Option<u32>,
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
    pub update_id: u32,
    pub action_hex: String,
    pub queued: bool,
}

fn describe(bundle: &Bundle) -> (&'static str, String) {
    use UpdateAction::*;

    let number = bundle.seq_no();
    let MultisigAction::Update(update) = bundle.action() else {
        return ("cancel", format!("Cancel #{number}"));
    };
    let (kind, name) = match update {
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
    };

    (kind, format!("Proposal #{number} - {name}"))
}

impl LocalDatabase {
    pub fn overview(&self, read: &Refresh<'_>, authority: Authority) -> Overview {
        let mut bundles = Vec::with_capacity(self.held.len());

        for (id, held) in &self.held {
            let bundle = &held.bundle;
            let (status, outcome, unverified) = held.shown();
            let update = held.observation.update();
            let cancel = update
                .and_then(|entry| matching_cancel(bundle, entry.update_id, self.candidates()));
            let target = match bundle.action() {
                MultisigAction::Update(_) => None,
                MultisigAction::Cancel(cancel) => Some(Target {
                    update_id: *cancel.target_id(),
                    action_hex: hex::encode(
                        MultisigAction::Update(cancel.update().clone()).as_ssz_bytes(),
                    ),
                    queued: read.state.queued_target(cancel).is_some(),
                }),
            };
            let (action_type, title) = describe(bundle);
            let approved = held.check_error.is_none() && self.approved(read, id).is_ok();

            bundles.push(BundleView {
                bundle_id: id.clone(),
                authority,
                seq_no: bundle.seq_no().to_string(),
                action_hex: hex::encode(bundle.action().as_ssz_bytes()),
                action_type,
                title,
                status,
                unverified,
                final_in: outcome
                    .map(|outcome| outcome.final_in(read.state.height))
                    .filter(|blocks| 0 < *blocks),
                signed_by: bundle
                    .current_signatures(read.authority)
                    .map(|(key, _)| key.to_string())
                    .collect(),
                threshold: read.authority.threshold,
                created_at_unix_seconds: bundle.created_at(),
                expires_at_unix_seconds: bundle.created_at().saturating_add(LIFETIME_SECONDS),
                activation_height: update.map(|entry| entry.activation_height),
                update_id_in_queue: update.map(|entry| entry.update_id),
                is_cancelable: self.cancel_action(read, held).is_ok(),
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

        Overview {
            asm_height: read.state.height,
            signers: read.signers(),
            bundles,
        }
    }
}
