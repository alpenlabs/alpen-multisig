//! Only a checked Bundle can be merged, counted or observed.
use std::collections::BTreeMap;

use bitcoin::{
    hashes::{sha256, Hash, HashEngine},
    secp256k1::{ecdsa::Signature, Message, PublicKey, SECP256K1},
    Network,
};
use serde::{Deserialize, Serialize};
use ssz::{Decode, Encode};
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::{actions::MultisigAction, signing_message::SigningMessage};

use crate::state::{Authorities, Authority};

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
    #[serde(deserialize_with = "signature_objects")]
    pub signatures: Vec<SignatureFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignatureFile {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

// Serde also accepts positional arrays for named structs. Require the field names
// without going through a JSON value, which would discard duplicate fields.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }

        reader.deserialize_map(ObjectVisitor(std::marker::PhantomData))
    }
}

fn signature_objects<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Vec<SignatureFile>, D::Error> {
    let objects = Vec::<Object<SignatureFile>>::deserialize(reader)?;

    Ok(objects.into_iter().map(|object| object.0).collect())
}

impl BundleFile {
    pub fn from_json(text: &str) -> Result<Self, BundleError> {
        let mut reader = serde_json::Deserializer::from_str(text);
        let Object(file) = serde_path_to_error::deserialize(&mut reader)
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
    let mut bundle = file.unsigned_bundle(network, now)?;
    let role = bundle.role();
    let authority = authorities
        .get(&role)
        .ok_or(BundleError::MissingSigners(role))?;
    let message = bundle.message();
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

impl BundleFile {
    fn unsigned_bundle(&self, network: Network, now: u64) -> Result<Bundle, BundleError> {
        if self.bundle_type != BUNDLE_TYPE {
            return Err(BundleError::WrongType);
        }

        if self.version != BUNDLE_VERSION {
            return Err(BundleError::Version(self.version));
        }

        if self.network != network {
            return Err(BundleError::Network {
                expected: network,
                found: self.network,
            });
        }

        let bytes = hex::decode(&self.action_hex)
            .map_err(|error| BundleError::Action(error.to_string()))?;
        let action = MultisigAction::from_ssz_bytes(&bytes)
            .map_err(|error| BundleError::Action(format!("invalid SSZ: {error:?}")))?;

        if action.as_ssz_bytes() != bytes {
            return Err(BundleError::Action("noncanonical SSZ".into()));
        }

        Ok(Bundle {
            network,
            created_at: self.created_at_unix_seconds.min(now),
            seq_no: self.seq_no,
            action,
            signatures: BTreeMap::new(),
        })
    }

    /// Coordinator reads must not expose another role's file, even if a row is damaged.
    /// Check the stored signatures without applying today's signer list or clock.
    pub fn validate_stored(
        &self,
        network: Network,
        role: Role,
        id: &str,
    ) -> Result<(), StoredBundleError> {
        let bundle = self
            .unsigned_bundle(network, self.created_at_unix_seconds)
            .map_err(|_| StoredBundleError::Mismatch)?;

        if bundle.role() != role
            || bundle.id().to_string() != id
            || bundle.merge_into_stored(self.clone())? != *self
        {
            return Err(StoredBundleError::Mismatch);
        }

        Ok(())
    }
}

impl Bundle {
    fn message(&self) -> Message {
        let digest =
            SigningMessage::for_action(&self.action, self.seq_no, self.network).compute_sighash();

        Message::from_digest(digest.0)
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
            || stored.action_hex != hex::encode(self.action.as_ssz_bytes())
        {
            return Err(StoredBundleError::Mismatch);
        }

        let message = self.message();
        let mut merged = self.clone();
        merged.created_at = merged.created_at.max(stored.created_at_unix_seconds);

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
        engine.input(&self.action.as_ssz_bytes());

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
            action_hex: hex::encode(self.action.as_ssz_bytes()),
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
