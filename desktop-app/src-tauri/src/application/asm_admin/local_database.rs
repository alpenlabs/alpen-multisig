//! A database belongs to one network and role. Only checked bundles enter it.
//! Nothing here outlives the process.

use std::collections::BTreeMap;

use asm_admin_core::{
    bundle::{
        check_incoming, Bundle, BundleFile, Checked, SignatureFile, BUNDLE_TYPE, BUNDLE_VERSION,
    },
    state::{AsmState, Authority},
    status::{check_seq_no, matching_cancel, next_seq_no, observe, Observation, Outcome, Status},
};
use bitcoin::{secp256k1::PublicKey, Network};
use ssz::Encode;
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::actions::{CancelAction, MultisigAction};

use crate::domain::{
    auth::AuthRole, authority::Authority as SelectedAuthority, signer_id::SignerId,
};

use super::{old_states::LookedUp, ImportResult, OmittedSignature, OwnSend, PreparedCancel};

pub(super) const CHECKING: &str = "The Admin Wallet and Electrum have yet to check previous sends.";

pub(super) struct Held {
    pub bundle: Bundle,
    pub observation: Observation,
    /// The outcome that the coordinator found. For display only: sending, canceling, the next
    /// number and uploads ignore it.
    pub unverified: Option<Outcome>,
    pub check_error: Option<String>,
    pub own_sends: Vec<OwnSend>,
    pub queued: bool,
    pub looked_up: Option<LookedUp>,
}

impl Held {
    /// The status to show, its outcome and whether it is "unverified". The coordinator's outcome
    /// is used only if the app's own ASM node leaves the outcome unknown.
    pub fn shown(&self) -> (Status, Option<Outcome>, bool) {
        let own = self.observation.status();

        match self.unverified {
            Some(outcome) if own == Status::OutcomeUnknown && outcome.status.is_outcome() => {
                (outcome.status, Some(outcome), true)
            }
            _ => (own, self.observation.outcome(), false),
        }
    }
}

#[derive(Default)]
pub(super) struct LocalDatabase {
    pub held: BTreeMap<String, Held>,
}

/// All decisions for an action or poll use the same ASM read and clock.
pub(super) struct Refresh<'a> {
    pub network: Network,
    pub role: Role,
    pub signer: PublicKey,
    pub state: &'a AsmState,
    pub authority: &'a Authority,
    pub now: u64,
}

impl<'a> Refresh<'a> {
    pub fn new(
        network: Network,
        selected: SelectedAuthority,
        signer: PublicKey,
        state: &'a AsmState,
        now: u64,
    ) -> Result<Self, String> {
        let role = AuthRole::try_for_authority(selected)?.to_upstream_role();
        let authority = state.authority(role).map_err(|error| error.to_string())?;

        if !authority
            .signers
            .contains(&P2wpkhAddress::from_pubkey(&signer))
        {
            return Err(format!("The connected wallet is not a signer of {role}"));
        }

        Ok(Self {
            network,
            role,
            signer,
            state,
            authority,
            now,
        })
    }

    pub fn signers(&self) -> Vec<String> {
        self.authority
            .signers
            .iter()
            .map(|signer| SignerId::from_program(signer.to_byte_array()).admin_id(self.network))
            .collect()
    }

    pub fn check(&self, file: BundleFile) -> Result<Checked, String> {
        let checked = check_incoming(file, self.network, self.now, &self.state.authorities)
            .map_err(|error| error.to_string())?;

        if checked.bundle.role() != self.role {
            return Err("Bundle belongs to another role".into());
        }

        Ok(checked)
    }

    fn signed(&self, mut file: BundleFile, mut signature: SignatureFile) -> Result<Bundle, String> {
        if !self
            .signer
            .to_string()
            .eq_ignore_ascii_case(&signature.signer_pubkey)
        {
            return Err("The signer does not match the connected wallet".into());
        }

        // Wallets can append a recovery ID. Files always carry compact signatures.
        let bytes = hex::decode(&signature.signature_hex).map_err(|error| error.to_string())?;

        if bytes.len() == 65 {
            if 3 < bytes[64] {
                return Err("Invalid signature recovery ID".into());
            }

            signature.signature_hex = hex::encode(&bytes[..64]);
        }

        file.signatures = vec![signature];
        let checked = self.check(file)?;

        if let Some(omitted) = checked.left_out.first() {
            return Err(omitted.reason.into());
        }

        Ok(checked.bundle)
    }

    pub fn current_file(&self, bundle: &Bundle) -> BundleFile {
        let mut file = bundle.to_file();
        file.signatures = bundle
            .current_signatures(self.authority)
            .map(|(key, signature)| SignatureFile {
                signer_pubkey: key.to_string(),
                signature_hex: hex::encode(signature),
            })
            .collect();

        file
    }

    /// Compare checked copies of the same bundle by signer, regardless of signature bytes.
    pub fn covers(&self, coordinator: &Bundle, held: &Bundle) -> bool {
        held.created_at() <= coordinator.created_at() && self.covers_entries(coordinator, held)
    }

    pub fn covers_entries(&self, coordinator: &Bundle, held: &Bundle) -> bool {
        held.sent_reveals().is_subset(coordinator.sent_reveals())
            && held.current_signatures(self.authority).all(|(key, _)| {
                coordinator
                    .current_signatures(self.authority)
                    .any(|(other, _)| key == other)
            })
    }

    pub fn check_number(&self, number: u64) -> Result<(), String> {
        check_seq_no(self.state, self.role, number).map_err(|error| error.to_string())
    }
}

impl LocalDatabase {
    pub fn get(&self, id: &str) -> Result<&Held, String> {
        self.held.get(id).ok_or_else(|| "Bundle not found".into())
    }

    pub fn refresh(&mut self, read: &Refresh<'_>) -> Result<(), String> {
        // Do not advance any observation if this anchor lacks a fact we need.
        let observations = self
            .held
            .values()
            .map(|held| observe(Some(&held.observation), &held.bundle, read.state, read.now))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;

        for (held, observation) in self.held.values_mut().zip(observations) {
            held.observation = observation;
        }

        Ok(())
    }

    pub fn merge(
        &mut self,
        read: &Refresh<'_>,
        incoming: Bundle,
        local: bool,
    ) -> Result<String, String> {
        let id = incoming.id().to_string();
        let previous = self.held.get(&id);
        let (bundle, queued) = if let Some(held) = previous {
            let mut merged = held.bundle.clone();
            merged.merge(&incoming).map_err(|error| error.to_string())?;
            let queued = local || !read.covers(&incoming, &merged);

            (merged, queued)
        } else {
            (incoming, local)
        };
        let observation = observe(
            previous.map(|held| &held.observation),
            &bundle,
            read.state,
            read.now,
        )
        .map_err(|error| error.to_string())?;

        if let Some(held) = self.held.get_mut(&id) {
            held.queued = queued;

            // If the bundle is Approved, then another sender must not interrupt an approval.
            if observation.status() != Status::Approved
                && held.bundle.sent_reveals() != bundle.sent_reveals()
            {
                held.check_error = Some(CHECKING.into());
            }

            held.bundle = bundle;
            held.observation = observation;
        } else {
            self.held.insert(
                id.clone(),
                Held {
                    check_error: (!bundle.sent_reveals().is_empty()).then(|| CHECKING.into()),
                    bundle,
                    observation,
                    unverified: None,
                    queued,
                    own_sends: vec![],
                    looked_up: None,
                },
            );
        }

        Ok(id)
    }

    pub fn import(&mut self, read: &Refresh<'_>, text: &str) -> Result<ImportResult, String> {
        let file = BundleFile::from_json(text).map_err(|error| error.to_string())?;
        let checked = read.check(file)?;
        let bundle_id = self.merge(read, checked.bundle, true)?;
        let left_out = checked
            .left_out
            .into_iter()
            .map(|omitted| OmittedSignature {
                bundle_id: bundle_id.clone(),
                signer_pubkey: omitted.signer_pubkey,
                reason: omitted.reason,
            })
            .collect();

        Ok(ImportResult {
            bundle_id,
            left_out,
        })
    }

    pub fn next_number(&self, read: &Refresh<'_>) -> Result<u64, String> {
        next_seq_no(
            read.state,
            read.network,
            read.role,
            self.held.values().map(|held| &held.bundle),
            read.now,
        )
        .map_err(|error| error.to_string())
    }

    pub fn create(
        &mut self,
        read: &Refresh<'_>,
        target_id: Option<&str>,
        number: u64,
        action_hex: String,
        signature: SignatureFile,
    ) -> Result<String, String> {
        read.check_number(number)?;
        let file = BundleFile {
            bundle_type: BUNDLE_TYPE.into(),
            version: BUNDLE_VERSION,
            network: read.network,
            created_at_unix_seconds: read.now,
            seq_no: number,
            action_hex,
            sent_reveals: vec![],
            signatures: vec![],
        };
        let bundle = read.signed(file, signature)?;

        if let Some(target_id) = target_id {
            let expected = self.cancel_action(read, self.get(target_id)?)?;

            if bundle.action() != &expected {
                return Err("Cancel does not match the queued update".into());
            }
        } else if matches!(bundle.action(), MultisigAction::Cancel(_)) {
            return Err("Select the queued update to cancel".into());
        }

        self.merge(read, bundle, true)
    }

    pub fn sign(
        &mut self,
        read: &Refresh<'_>,
        id: &str,
        signature: SignatureFile,
    ) -> Result<String, String> {
        let held = self.get(id)?;

        if !matches!(
            held.observation.status(),
            Status::Pending | Status::Approved
        ) {
            return Err("Only Pending or Approved bundles can be signed".into());
        }

        if held
            .bundle
            .current_signatures(read.authority)
            .any(|(key, _)| key == &read.signer)
        {
            return Err("This signer already signed the bundle".into());
        }

        let signed = read.signed(held.bundle.to_file(), signature)?;

        self.merge(read, signed, true)
    }

    pub fn candidates(&self) -> impl Iterator<Item = (&Bundle, Status)> {
        self.held
            .values()
            .map(|held| (&held.bundle, held.observation.status()))
    }

    pub fn cancel_action(
        &self,
        read: &Refresh<'_>,
        target: &Held,
    ) -> Result<MultisigAction, String> {
        let update = target
            .observation
            .update()
            .filter(|_| target.observation.status() == Status::AwaitingEnactment)
            .ok_or("Target is no longer queued")?;
        let entry = read
            .state
            .queued(target.bundle.action(), Some(update.update_id))
            .ok_or("Target is no longer queued")?;
        let active = self.candidates().filter(|(candidate, status)| {
            matches!(status, Status::Pending | Status::Approved)
                && candidate
                    .current_signatures(read.authority)
                    .next()
                    .is_some()
        });

        if let Some(cancel) = matching_cancel(&target.bundle, update.update_id, active) {
            return Err(format!(
                "Cancel #{} already exists for this update",
                cancel.seq_no()
            ));
        }

        Ok(MultisigAction::Cancel(CancelAction::new(
            update.update_id,
            entry.action().clone(),
        )))
    }

    pub fn prepare_cancel(&self, read: &Refresh<'_>, id: &str) -> Result<PreparedCancel, String> {
        let action = self.cancel_action(read, self.get(id)?)?;

        Ok(PreparedCancel {
            seq_no: self.next_number(read)?.to_string(),
            action_hex: hex::encode(action.as_ssz_bytes()),
        })
    }

    pub fn approved(&self, read: &Refresh<'_>, id: &str) -> Result<BundleFile, String> {
        let held = self.get(id)?;
        read.check_number(held.bundle.seq_no())?;

        if held.observation.status() != Status::Approved {
            return Err("Only Approved bundles can be sent".into());
        }

        if let MultisigAction::Cancel(cancel) = held.bundle.action() {
            if read.state.queued_target(cancel).is_none() {
                return Err("Target is no longer queued".into());
            }
        }

        Ok(read.current_file(&held.bundle))
    }
}
