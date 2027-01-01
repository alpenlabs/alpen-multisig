//! A database belongs to one network and role. Only checked bundles enter it.
//! Nothing here outlives the process.

use std::collections::BTreeMap;

use asm_admin_core::{
    action_bytes,
    bundle::{
        check_incoming, Bundle, BundleFile, Checked, SignatureFile, BUNDLE_TYPE, BUNDLE_VERSION,
    },
    state::{AsmState, Authority},
    status::{check_seq_no, matching_cancel, next_seq_no, observe, Observation, Status},
};
use bitcoin::{secp256k1::PublicKey, Network};
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_admin_types::Role;
use strata_asm_proto_administration::QueuedUpdate;
use strata_asm_txs_admin::actions::{CancelAction, MultisigAction, UpdateAction};

use crate::domain::{
    auth::AuthRole, authority::Authority as SelectedAuthority, signer_id::SignerId,
};

use super::{CancelTarget, ImportResult, OmittedSignature, OwnSend, PreparedCancel};

pub(super) const CHECKING: &str = "The Admin Wallet and Electrum have yet to check previous sends.";

pub(super) struct Held {
    pub bundle: Bundle,
    pub observation: Observation,
    pub check_error: Option<String>,
    pub own_sends: Vec<OwnSend>,
    pub queued: bool,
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

    fn check_cancel_target(&self, action: &MultisigAction) -> Result<(), String> {
        if let MultisigAction::Cancel(cancel) = action {
            if self.state.queued_target(cancel).is_none() {
                return Err("Target is no longer queued".into());
            }
        }

        Ok(())
    }

    pub fn check_number(&self, number: u64) -> Result<(), String> {
        check_seq_no(self.state, self.role, number).map_err(|error| error.to_string())
    }
}

pub(super) fn update_hex(update: &UpdateAction) -> String {
    hex::encode(action_bytes::encode(&MultisigAction::Update(
        update.clone(),
    )))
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
                    queued,
                    own_sends: vec![],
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
        target: Option<&CancelTarget>,
        number: u64,
        action_hex: String,
        signature: SignatureFile,
    ) -> Result<String, String> {
        // If the update left the queue, then its number is often used, too. Name the real reason.
        let expected = target
            .map(|target| self.cancel_action(read, target))
            .transpose()?;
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

        if let Some(expected) = expected {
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

        read.check_cancel_target(held.bundle.action())?;
        let signed = read.signed(held.bundle.to_file(), signature)?;

        self.merge(read, signed, true)
    }

    pub fn candidates(&self) -> impl Iterator<Item = (&Bundle, Status)> {
        self.held
            .values()
            .map(|held| (&held.bundle, held.observation.status()))
    }

    /// The cancel that signers can complete and send. A cancel with a number that the ASM refuses
    /// must not block another one.
    pub fn active_cancel(&self, read: &Refresh<'_>, entry: &QueuedUpdate) -> Option<&Bundle> {
        let active = self.candidates().filter(|(candidate, status)| {
            matches!(status, Status::Pending | Status::Approved)
                && read.check_number(candidate.seq_no()).is_ok()
                && candidate
                    .current_signatures(read.authority)
                    .next()
                    .is_some()
        });

        matching_cancel(read.network, entry.action(), *entry.id(), active)
    }

    fn cancel_action(
        &self,
        read: &Refresh<'_>,
        target: &CancelTarget,
    ) -> Result<MultisigAction, String> {
        let entry = read
            .state
            .queue
            .iter()
            .find(|entry| {
                *entry.id() == target.update_id
                    && entry.action().required_role() == read.role
                    && update_hex(entry.action()) == target.action_hex
            })
            .ok_or("Target is no longer queued")?;

        if let Some(cancel) = self.active_cancel(read, entry) {
            return Err(format!(
                "Cancel #{} already exists for this update",
                cancel.seq_no()
            ));
        }

        Ok(MultisigAction::Cancel(CancelAction::new(
            *entry.id(),
            entry.action().clone(),
        )))
    }

    pub fn prepare_cancel(
        &self,
        read: &Refresh<'_>,
        target: &CancelTarget,
    ) -> Result<PreparedCancel, String> {
        let action = self.cancel_action(read, target)?;

        Ok(PreparedCancel {
            seq_no: self.next_number(read)?.to_string(),
            action_hex: hex::encode(action_bytes::encode(&action)),
        })
    }

    pub fn approved(&self, read: &Refresh<'_>, id: &str) -> Result<BundleFile, String> {
        let held = self.get(id)?;
        read.check_number(held.bundle.seq_no())?;

        if held.observation.status() != Status::Approved {
            return Err("Only Approved bundles can be sent".into());
        }

        read.check_cancel_target(held.bundle.action())?;

        Ok(read.current_file(&held.bundle))
    }
}
