//! Only a checked Bundle can be merged, counted or observed.
use std::collections::{BTreeMap, BTreeSet};

use bitcoin::{
    consensus,
    hashes::{sha256, Hash, HashEngine},
    secp256k1::{ecdsa::Signature, Message, PublicKey, SECP256K1},
    Network, Transaction,
};
use serde::{Deserialize, Serialize};
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::{
    actions::MultisigAction, parser::EnvelopeAction, signing_message::SigningMessage,
};

use crate::{
    action_bytes,
    state::{Authorities, Authority},
};

pub const BUNDLE_TYPE: &str = "strata-asm-proposal-bundle";
pub const BUNDLE_VERSION: u32 = 1;
pub const LIFETIME_SECONDS: u64 = 7 * 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundleFile {
    #[serde(rename = "type")]
    pub bundle_type: String,
    pub version: u32,
    pub network: Network,
    pub created_at_unix_seconds: u64,
    pub seq_no: u64,
    pub action_hex: String,
    pub sent_reveals: Vec<String>,
    pub signatures: Vec<SignatureFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignatureFile {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

impl BundleFile {
    pub fn from_json(text: &str) -> Result<Self, BundleError> {
        let mut reader = serde_json::Deserializer::from_str(text);
        let file = serde_path_to_error::deserialize(&mut reader)
            .map_err(|error| BundleError::File(error.to_string()))?;
        reader
            .end()
            .map_err(|error| BundleError::File(error.to_string()))?;

        Ok(file)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a bundle file serializes")
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BundleError {
    #[error("invalid bundle file: {0}")]
    File(String),
    #[error("expected bundle type {BUNDLE_TYPE}")]
    WrongType,
    #[error("unsupported bundle version {0}, expected {BUNDLE_VERSION}")]
    Version(u32),
    #[error("bundle network is {found}, expected {expected}")]
    Network { expected: Network, found: Network },
    #[error("invalid actionHex: {0}")]
    Action(String),
    #[error("no ASM signer list for {0}")]
    MissingSigners(Role),
    #[error("cannot merge different actions, sequence numbers or networks")]
    DifferentBundles,
}

/// An invalid database row is a server error, even when the upload is valid.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StoredBundleError {
    #[error("stored bundle does not match the checked upload")]
    Mismatch,
    #[error("invalid stored signature: {0}")]
    Signature(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    network: Network,
    created_at: u64,
    seq_no: u64,
    action: MultisigAction,
    sent_reveals: BTreeSet<Transaction>,
    signatures: BTreeMap<PublicKey, [u8; 64]>,
}

#[derive(Debug)]
pub struct Checked {
    pub bundle: Bundle,
    pub left_out: Vec<LeftOut>,
}

#[derive(Debug)]
pub struct LeftOut {
    pub signer_pubkey: String,
    pub reason: &'static str,
}

fn verify(
    entry: &SignatureFile,
    message: &Message,
    authority: Option<&Authority>,
) -> Result<(PublicKey, [u8; 64]), &'static str> {
    let mut compressed = [0; 33];
    hex::decode_to_slice(&entry.signer_pubkey, &mut compressed)
        .map_err(|_| "expected a compressed public key")?;
    let key = PublicKey::from_slice(&compressed).map_err(|_| "invalid signer public key")?;

    if authority.is_some_and(|current| !current.signers.contains(&P2wpkhAddress::from_pubkey(&key)))
    {
        return Err("not a current signer of this role");
    }

    let mut bytes = [0; 64];
    hex::decode_to_slice(&entry.signature_hex, &mut bytes)
        .map_err(|_| "expected a 64-byte compact signature")?;
    let signature = Signature::from_compact(&bytes).map_err(|_| "invalid compact signature")?;
    SECP256K1
        .verify_ecdsa(message, &signature, &key)
        .map_err(|_| "signature does not verify")?;

    Ok((key, bytes))
}

/// Use for imports, downloads, uploads and local signatures. Times are Unix seconds.
pub fn check_incoming(
    file: BundleFile,
    network: Network,
    now: u64,
    authorities: &Authorities,
) -> Result<Checked, BundleError> {
    if file.bundle_type != BUNDLE_TYPE {
        return Err(BundleError::WrongType);
    }

    if file.version != BUNDLE_VERSION {
        return Err(BundleError::Version(file.version));
    }

    if file.network != network {
        return Err(BundleError::Network {
            expected: network,
            found: file.network,
        });
    }

    let bytes =
        hex::decode(file.action_hex).map_err(|error| BundleError::Action(error.to_string()))?;
    let action = action_bytes::decode(&bytes)
        .map_err(|error| BundleError::Action(format!("invalid SSZ: {error:?}")))?;

    if action_bytes::encode(&action) != bytes {
        return Err(BundleError::Action("noncanonical SSZ".into()));
    }

    // If the ASM would ignore an update, then refuse the bundle. The target of a cancel is already queued.
    if let MultisigAction::Update(update) = &action {
        update
            .validate()
            .map_err(|error| BundleError::Action(error.to_string()))?;
    }

    let role = action.required_role();
    let authority = authorities
        .get(&role)
        .ok_or(BundleError::MissingSigners(role))?;
    let digest = SigningMessage::for_action(&action, file.seq_no, network).compute_sighash();
    let message = Message::from_digest(digest.0);
    let mut bundle = Bundle {
        network,
        created_at: file.created_at_unix_seconds.min(now),
        seq_no: file.seq_no,
        action,
        signatures: BTreeMap::new(),
        sent_reveals: BTreeSet::new(),
    };
    bundle.read_reveals(file.sent_reveals);
    let mut left_out = Vec::new();

    for entry in file.signatures {
        let reason = match verify(&entry, &message, Some(authority)) {
            Ok((key, signature)) => {
                if !bundle.insert(key, signature) {
                    continue;
                }

                "duplicate signer"
            }
            Err(reason) => reason,
        };
        left_out.push(LeftOut {
            signer_pubkey: entry.signer_pubkey,
            reason,
        });
    }

    Ok(Checked { bundle, left_out })
}

impl Bundle {
    pub fn sent_reveals(&self) -> &BTreeSet<Transaction> {
        &self.sent_reveals
    }

    /// If we keep a reveal, then its first input carries this action and number.
    /// For a cancel, the chain carries only the target ID.
    /// The tag selects the action type. Embedded signatures never count.
    pub fn add_reveal(&mut self, reveal: Transaction) -> bool {
        let Ok((_, tag)) = strata_l1_txfmt::extract_tx_magic_and_tag(&reveal) else {
            return false;
        };

        if tag.to_owned() != self.action.tag() {
            return false;
        }

        let input = strata_asm_common::TxInputRef::new(&reveal, tag);
        let Some(payload) = strata_asm_txs_admin::parser::parse_tx(&input) else {
            return false;
        };

        payload.seqno == self.seq_no
            && payload.action == EnvelopeAction::from(self.action.clone())
            && self.sent_reveals.insert(reveal)
    }

    fn read_reveals(&mut self, entries: Vec<String>) {
        for entry in entries {
            if let Some(reveal) = hex::decode(entry)
                .ok()
                .and_then(|bytes| consensus::deserialize(&bytes).ok())
            {
                self.add_reveal(reveal);
            }
        }
    }

    /// Returns whether this signer was already present.
    fn insert(&mut self, key: PublicKey, signature: [u8; 64]) -> bool {
        use std::collections::btree_map::Entry;

        match self.signatures.entry(key) {
            Entry::Occupied(mut entry) => {
                *entry.get_mut() = signature.min(*entry.get());

                true
            }
            Entry::Vacant(entry) => {
                entry.insert(signature);

                false
            }
        }
    }

    pub fn merge(&mut self, incoming: &Bundle) -> Result<(), BundleError> {
        if self.network != incoming.network
            || self.seq_no != incoming.seq_no
            || self.action != incoming.action
        {
            return Err(BundleError::DifferentBundles);
        }

        for (&key, &signature) in &incoming.signatures {
            self.insert(key, signature);
        }
        self.sent_reveals
            .extend(incoming.sent_reveals.iter().cloned());
        self.created_at = self.created_at.max(incoming.created_at);

        Ok(())
    }

    /// Coordinator only. The locked database row was checked at admission.
    /// Preserve its timestamp and previously accepted signatures through signer
    /// rotations. Return a file so no caller can count an unchecked signature.
    pub fn merge_into_stored(&self, stored: BundleFile) -> Result<BundleFile, StoredBundleError> {
        if stored.bundle_type != BUNDLE_TYPE
            || stored.version != BUNDLE_VERSION
            || stored.network != self.network
            || stored.seq_no != self.seq_no
            || stored.action_hex != hex::encode(action_bytes::encode(&self.action))
        {
            return Err(StoredBundleError::Mismatch);
        }

        let digest =
            SigningMessage::for_action(&self.action, self.seq_no, self.network).compute_sighash();
        let message = Message::from_digest(digest.0);
        let mut merged = self.clone();
        merged.created_at = merged.created_at.max(stored.created_at_unix_seconds);

        merged.read_reveals(stored.sent_reveals);

        for entry in stored.signatures {
            let (key, signature) =
                verify(&entry, &message, None).map_err(StoredBundleError::Signature)?;
            merged.insert(key, signature);
        }

        Ok(merged.to_file())
    }

    /// The existing action ID. The network scopes storage separately.
    pub fn id(&self) -> sha256::Hash {
        let mut engine = sha256::Hash::engine();
        engine.input(&self.seq_no.to_be_bytes());
        engine.input(&action_bytes::encode(&self.action));

        sha256::Hash::from_engine(engine)
    }

    pub fn network(&self) -> Network {
        self.network
    }

    pub fn seq_no(&self) -> u64 {
        self.seq_no
    }

    pub fn action(&self) -> &MultisigAction {
        &self.action
    }

    pub fn role(&self) -> Role {
        self.action.required_role()
    }

    pub fn created_at(&self) -> u64 {
        self.created_at
    }

    pub fn is_expired(&self, now: u64) -> bool {
        LIFETIME_SECONDS <= now.saturating_sub(self.created_at)
    }

    /// Only these signatures count toward the threshold or go into a reveal.
    pub fn current_signatures<'a>(
        &'a self,
        authority: &'a Authority,
    ) -> impl Iterator<Item = (&'a PublicKey, &'a [u8; 64])> {
        self.signatures
            .iter()
            .filter(|(key, _)| authority.signers.contains(&P2wpkhAddress::from_pubkey(key)))
    }

    pub fn to_file(&self) -> BundleFile {
        BundleFile {
            bundle_type: BUNDLE_TYPE.into(),
            version: BUNDLE_VERSION,
            network: self.network,
            created_at_unix_seconds: self.created_at,
            seq_no: self.seq_no,
            action_hex: hex::encode(action_bytes::encode(&self.action)),
            sent_reveals: self
                .sent_reveals
                .iter()
                .map(consensus::encode::serialize_hex)
                .collect(),
            signatures: self
                .signatures
                .iter()
                .map(|(key, signature)| SignatureFile {
                    signer_pubkey: key.to_string(),
                    signature_hex: hex::encode(signature),
                })
                .collect(),
        }
    }
}
