use bitcoin::{
    absolute::LockTime,
    hashes::Hash,
    key::UntweakedKeypair,
    secp256k1::{Message, Secp256k1, XOnlyPublicKey, SECP256K1},
    sighash::{Prevouts, SighashCache, TapSighashType},
    taproot::{LeafVersion, TaprootBuilder, TaprootSpendInfo},
    transaction::Version,
    Address, Amount, Network, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Witness,
};
use ssz::Decode;
use strata_asm_admin_threshold_sig::{IndexedSignature, SignatureSet};
use strata_asm_txs_admin::actions::MultisigAction;
use strata_asm_txs_admin::parser::SignedPayload;
use strata_asm_txs_admin::signing_message::SigningMessage;
use strata_crypto::keys::compressed::CompressedPublicKey;
use strata_l1_envelope_fmt::EnvelopeScriptBuilder;
use strata_l1_txfmt::{MagicBytes, ParseConfig};

use crate::domain::signer_id::SignerId;
use crate::domain::{fee_constants::COMMIT_DUST_SATS, fee_rate::FeeRate};
use crate::infrastructure::admin_wallet::wallet::{device_hrp_network, render_address_with_hrp};
use crate::infrastructure::hw_wallet::hw_psbt_signer::HwDeviceType;
pub use asm_admin_core::bundle::SignatureFile;

/// Build the `SignedPayload` envelope bytes to embed in the reveal envelope.
///
/// Converts stored hex signatures to `IndexedSignature`s using the canonical
/// ordered signer set from ASM (Admin IDs). Tries all four recovery IDs for 64-byte compact
/// signatures and rearranges 65-byte mnemonic-format signatures (r||s||recid → recid||r||s).
pub fn build_signed_payload_bytes(
    seq_no: u64,
    action_hex: &str,
    signatures: &[SignatureFile],
    canonical_admin_ids: &[String],
    sighash: &[u8; 32],
) -> Result<Vec<u8>, String> {
    let action_bytes = hex::decode(action_hex).map_err(|e| format!("invalid action hex: {e}"))?;
    let action = MultisigAction::from_ssz_bytes(&action_bytes)
        .map_err(|e| format!("invalid SSZ action: {e:?}"))?;

    let secp = Secp256k1::new();
    let msg = Message::from_digest_slice(sighash).map_err(|e| format!("invalid sighash: {e}"))?;

    let indexed: Vec<IndexedSignature> = signatures
        .iter()
        .map(|sig| {
            let signer = SignerId::from_pubkey_hex(&sig.signer_pubkey);
            let index = canonical_admin_ids
                .iter()
                .position(|id| signer.is_some() && SignerId::from_admin_id(id) == signer)
                .ok_or_else(|| {
                    format!(
                        "signer {} not found in canonical signer set",
                        sig.signer_pubkey
                    )
                })? as u8;

            let sig_bytes = hex::decode(&sig.signature_hex)
                .map_err(|e| format!("invalid signature hex: {e}"))?;

            let recoverable_65: [u8; 65] = match sig_bytes.len() {
                64 => {
                    let mut found: Option<[u8; 65]> = None;
                    for recid_byte in 0u8..4 {
                        let rec_id =
                            bitcoin::secp256k1::ecdsa::RecoveryId::from_i32(recid_byte as i32)
                                .map_err(|e| format!("invalid recovery id: {e}"))?;
                        if let Ok(rec_sig) =
                            bitcoin::secp256k1::ecdsa::RecoverableSignature::from_compact(
                                &sig_bytes, rec_id,
                            )
                        {
                            if let Ok(recovered) = secp.recover_ecdsa(&msg, &rec_sig) {
                                let candidate = CompressedPublicKey::from(recovered);
                                let expected = {
                                    let bytes = hex::decode(&sig.signer_pubkey)
                                        .map_err(|e| format!("bad pubkey hex: {e}"))?;
                                    let pk = bitcoin::secp256k1::PublicKey::from_slice(&bytes)
                                        .map_err(|e| format!("bad pubkey: {e}"))?;
                                    CompressedPublicKey::from(pk)
                                };
                                if candidate == expected {
                                    let mut buf = [0u8; 65];
                                    buf[0] = recid_byte;
                                    buf[1..65].copy_from_slice(&sig_bytes);
                                    found = Some(buf);
                                    break;
                                }
                            }
                        }
                    }
                    found.ok_or_else(|| {
                        format!(
                            "could not recover signature for signer {}",
                            sig.signer_pubkey
                        )
                    })?
                }
                65 => {
                    // r||s||recid (mnemonic format) → recid||r||s
                    let mut buf = [0u8; 65];
                    let recid_byte = sig_bytes[64];
                    buf[0] = recid_byte;
                    buf[1..65].copy_from_slice(&sig_bytes[..64]);
                    buf
                }
                n => {
                    return Err(format!(
                        "unexpected signature length {n} for signer {}",
                        sig.signer_pubkey
                    ))
                }
            };

            Ok(IndexedSignature::new(index, recoverable_65))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let sig_set = SignatureSet::new(indexed).map_err(|e| format!("invalid signature set: {e}"))?;

    let signed_payload = SignedPayload::new(seq_no, action, sig_set);
    // The envelope carries the action without its enum discriminant; the SPS-50 tag built from
    // the same action names its type.
    Ok(signed_payload.into_envelope_bytes())
}

/// Compute the SPS-65 sighash for a proposal's action and sequence number.
///
/// `network` is the chain's: the signed message names it, so a wrong one fails verification.
pub fn compute_sighash(
    seq_no: u64,
    action_hex: &str,
    network: bitcoin::Network,
) -> Result<[u8; 32], String> {
    let action_bytes = hex::decode(action_hex).map_err(|e| format!("invalid action hex: {e}"))?;
    let action = MultisigAction::from_ssz_bytes(&action_bytes)
        .map_err(|e| format!("invalid SSZ action: {e:?}"))?;
    Ok(SigningMessage::for_action(&action, seq_no, network)
        .compute_sighash()
        .0)
}

/// Derive the P2TR commit address for the given envelope keypair and envelope payload.
pub fn derive_commit_address(
    envelope_keypair: &UntweakedKeypair,
    payload: &[u8],
    network: Network,
) -> Result<(Address, ScriptBuf, TaprootSpendInfo), String> {
    let secp = Secp256k1::new();
    let (internal_key, _) = XOnlyPublicKey::from_keypair(envelope_keypair);

    let reveal_script = EnvelopeScriptBuilder::with_pubkey(&internal_key.serialize())
        .map_err(|e| format!("envelope builder error: {e:?}"))?
        .add_envelope(payload)
        .map_err(|e| format!("add_envelope error: {e:?}"))?
        .build_without_min_check()
        .map_err(|e| format!("build envelope script error: {e:?}"))?;

    let taproot_spend_info = TaprootBuilder::new()
        .add_leaf(0, reveal_script.clone())
        .map_err(|e| format!("taproot add_leaf: {e}"))?
        .finalize(&secp, internal_key)
        .map_err(|_| "taproot finalize failed".to_string())?;

    let address = Address::p2tr(
        &secp,
        internal_key,
        taproot_spend_info.merkle_root(),
        network,
    );

    Ok((address, reveal_script, taproot_spend_info))
}

/// Renders `address` as the **hardware wallet will display it**, so the signer can match the
/// app's "COMMIT TX PREVIEW" against the on-device address character-for-character (issue #382).
///
/// The commit output is external — it pays an ephemeral envelope key, so it carries no wallet
/// origin and the device renders it as a literal address under the coin it is signing with.
/// That coin follows the Admin Wallet account path, not the session network: Trezor holds the
/// account at coin `0'` on every network and shows `bc1p…` even on regtest, while Ledger uses
/// coin `1'` off mainnet and shows `tb1p…`. Rendering the preview from the network alone made
/// Trezor disagree with the app on every test network (issue #401), which is what the
/// character-for-character comparison exists to rule out.
///
/// Only the human-readable prefix and checksum change; the witness program is identical and the
/// transaction actually funded and broadcast still uses the real address for `network`.
/// `device` is `None` for a software signer, where no on-device value exists to match: the
/// pre-#401 rendering is kept so those previews do not shift.
pub fn device_facing_commit_address(
    address: &Address,
    network: Network,
    device: Option<HwDeviceType>,
) -> String {
    let hrp_network = match device {
        Some(device) => device_hrp_network(device, network),
        None if network == Network::Regtest => Network::Testnet,
        None => network,
    };
    render_address_with_hrp(address, hrp_network)
}

/// The outpoint and default Schnorr signature have fixed widths. Fill them in
/// after funding, so the exact same transaction determines the fee and is signed.
pub struct Reveal {
    pub commit_address: Address,
    transaction: Transaction,
}

impl Reveal {
    pub fn new(
        envelope_keypair: &UntweakedKeypair,
        payload: &[u8],
        network: Network,
        action_hex: &str,
        magic_bytes: MagicBytes,
        change_script: ScriptBuf,
    ) -> Result<Self, String> {
        let bytes = hex::decode(action_hex).map_err(|error| error.to_string())?;
        let action = MultisigAction::from_ssz_bytes(&bytes)
            .map_err(|error| format!("invalid SSZ action: {error:?}"))?;
        let tag = action.tag();
        let tag_script = ParseConfig::new(magic_bytes)
            .encode_script_buf(&tag.as_ref())
            .map_err(|error| format!("encode_script_buf: {error:?}"))?;
        let (commit_address, script, spend_info) =
            derive_commit_address(envelope_keypair, payload, network)?;
        let control_block = spend_info
            .control_block(&(script.clone(), LeafVersion::TapScript))
            .ok_or_else(|| "failed to create control block".to_string())?;
        let mut witness = Witness::new();
        witness.push([0; 64]);
        witness.push(script.as_bytes());
        witness.push(control_block.serialize());

        let transaction = Transaction {
            version: Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::null(),
                script_sig: ScriptBuf::new(),
                sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
                witness,
            }],
            output: vec![
                TxOut {
                    value: Amount::ZERO,
                    script_pubkey: tag_script,
                },
                TxOut {
                    value: Amount::from_sat(COMMIT_DUST_SATS),
                    script_pubkey: change_script,
                },
            ],
        };

        Ok(Self {
            commit_address,
            transaction,
        })
    }

    pub fn vbytes(&self) -> u64 {
        self.transaction.vsize() as u64
    }

    pub fn commit_amount(&self, rate: FeeRate) -> Result<u64, String> {
        let fee = rate
            .fee_sats(self.transaction.vsize() as u64)
            .map_err(|error| error.to_string())?;

        COMMIT_DUST_SATS
            .checked_add(fee)
            .ok_or_else(|| "commit amount exceeds the satoshi range".into())
    }

    pub fn sign(
        mut self,
        keypair: &UntweakedKeypair,
        commit: &Transaction,
    ) -> Result<Transaction, String> {
        let recipient = self.commit_address.script_pubkey();
        let (index, output) = commit
            .output
            .iter()
            .enumerate()
            .find(|(_, output)| output.script_pubkey == recipient)
            .ok_or_else(|| {
                "commit tx does not have an output for the expected commit address".to_string()
            })?;
        self.transaction.input[0].previous_output =
            OutPoint::new(commit.compute_txid(), index as u32);
        let witness = &self.transaction.input[0].witness;
        let script = bitcoin::Script::from_bytes(&witness[1]);
        let leaf_hash = bitcoin::TapLeafHash::from_script(script, LeafVersion::TapScript);
        let sighash = SighashCache::new(&self.transaction)
            .taproot_script_spend_signature_hash(
                0,
                &Prevouts::All(&[output]),
                leaf_hash,
                TapSighashType::Default,
            )
            .map_err(|error| format!("sighash computation: {error}"))?;
        let message = Message::from_digest(sighash.to_byte_array());
        let signature = SECP256K1.sign_schnorr(&message, keypair);
        self.transaction.input[0].witness =
            Witness::from_slice(&[signature.as_ref().as_slice(), &witness[1], &witness[2]]);

        Ok(self.transaction)
    }
}

/// Encode a Bitcoin transaction to hex.
pub fn tx_to_hex(tx: &Transaction) -> String {
    use bitcoin::consensus::Encodable;
    let mut buf = Vec::new();
    tx.consensus_encode(&mut buf)
        .expect("tx encode is infallible");
    hex::encode(buf)
}

#[cfg(test)]
mod build_reveal_tx_tests {
    use super::*;
    use bitcoin::{
        key::{rand::thread_rng, UntweakedKeypair},
        secp256k1::Secp256k1,
        Address, Network,
    };

    fn make_test_envelope_keypair() -> UntweakedKeypair {
        let secp = Secp256k1::new();
        UntweakedKeypair::new(&secp, &mut thread_rng())
    }

    /// The signer is told to compare this string to the device screen, so it has to be the
    /// string that device shows. Trezor derives the Admin Wallet at coin `0'` on every network
    /// and renders `bc1p…` even on regtest; Ledger uses coin `1'` off mainnet and renders
    /// `tb1p…`. Rendering from the network alone (pre-#401) made Trezor disagree with the app.
    #[test]
    fn device_facing_commit_address_uses_the_hrp_the_device_renders() {
        const PAYLOAD: &[u8] = &[0x61u8; 128];
        let keypair = make_test_envelope_keypair();
        let (regtest_addr, _, _) =
            derive_commit_address(&keypair, PAYLOAD, Network::Regtest).unwrap();
        assert!(
            regtest_addr.to_string().starts_with("bcrt1p"),
            "precondition: the real commit address is regtest"
        );

        for (device, expected_hrp) in [
            (Some(HwDeviceType::Trezor), "bc1p"),
            (Some(HwDeviceType::Ledger), "tb1p"),
            // No device: nothing on a screen to match, so the pre-#401 rendering stands.
            (None, "tb1p"),
        ] {
            let shown = device_facing_commit_address(&regtest_addr, Network::Regtest, device);
            assert!(
                shown.starts_with(expected_hrp),
                "{device:?} renders {expected_hrp}…, got {shown}"
            );

            // What actually matters for safety: only the prefix moved. The address still pays
            // the very script the funded transaction pays.
            let shown_addr = shown
                .parse::<Address<_>>()
                .expect("re-encoded address must parse")
                .assume_checked();
            assert_eq!(
                shown_addr.script_pubkey(),
                regtest_addr.script_pubkey(),
                "{device:?} preview must keep the commit witness program intact"
            );
        }
    }

    #[test]
    fn device_facing_commit_address_leaves_non_regtest_untouched() {
        const PAYLOAD: &[u8] = &[0x61u8; 128];
        let keypair = make_test_envelope_keypair();
        for network in [Network::Testnet, Network::Signet, Network::Bitcoin] {
            let (addr, _, _) = derive_commit_address(&keypair, PAYLOAD, network).unwrap();
            // A Ledger signs test nets under the Testnet coin and mainnet under Bitcoin —
            // either way its HRP already equals the app's, as it does with no device at all.
            for device in [Some(HwDeviceType::Ledger), None] {
                assert_eq!(
                    device_facing_commit_address(&addr, network, device),
                    addr.to_string(),
                    "app and {device:?} already agree on {network:?}; address must be unchanged"
                );
            }
        }
    }

    fn make_test_change_spk(network: Network) -> ScriptBuf {
        // Use a different keypair to produce a P2WPKH script — clearly distinct from P2TR
        let secp = Secp256k1::new();
        let kp = UntweakedKeypair::new(&secp, &mut thread_rng());
        let (xonly, _) = XOnlyPublicKey::from_keypair(&kp);
        // Use P2TR with a merkle root to make it clearly different from a bare P2TR(envelope_key, None)
        let addr = Address::p2tr(&secp, xonly, None, network);
        addr.script_pubkey()
    }

    fn build_minimal_commit_tx(commit_address_script: ScriptBuf) -> Transaction {
        Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: vec![],
            output: vec![TxOut {
                value: Amount::from_sat(10_000),
                script_pubkey: commit_address_script,
            }],
        }
    }

    #[test]
    fn change_output_uses_change_spk_not_envelope_keypair() {
        use crate::domain::action::{Action, MultisigUpdate};
        use crate::domain::authority::Authority;
        use crate::infrastructure::action_codec;
        use std::num::NonZeroU8;
        use strata_l1_txfmt::MagicBytes;

        let network = Network::Regtest;
        let envelope_keypair = make_test_envelope_keypair();
        let change_spk = make_test_change_spk(network);

        // Build a valid MultisigAction via the project's action codec.
        const SIGNER_HEX: &str =
            "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5";
        let pk = SignerId::from_pubkey_hex(SIGNER_HEX).unwrap();
        let action_domain = Action::MultisigUpdate(MultisigUpdate {
            role: Authority::StrataAdmin,
            add_signers: vec![pk],
            remove_signers: vec![],
            new_threshold: NonZeroU8::new(2).unwrap(),
        });
        let action_hex = action_codec::encode_hex(&action_domain).unwrap();

        // Payload must be >= 126 bytes (EnvelopeScriptBuilder minimum).
        const PAYLOAD: &[u8] = &[0x61u8; 128];

        let reveal = Reveal::new(
            &envelope_keypair,
            PAYLOAD,
            network,
            &action_hex,
            MagicBytes::new(*b"ALPN"),
            change_spk.clone(),
        )
        .unwrap();
        let commit_tx = build_minimal_commit_tx(reveal.commit_address.script_pubkey());
        let reveal_tx = reveal.sign(&envelope_keypair, &commit_tx).unwrap();

        assert_eq!(
            reveal_tx.output[1].script_pubkey, change_spk,
            "change output must use the provided change_spk"
        );

        let secp = Secp256k1::new();
        let (envelope_xonly, _) = XOnlyPublicKey::from_keypair(&envelope_keypair);
        let envelope_self_change = Address::p2tr(&secp, envelope_xonly, None, network);
        assert_ne!(
            reveal_tx.output[1].script_pubkey,
            envelope_self_change.script_pubkey(),
            "change output must NOT be the P2TR self-change from envelope keypair"
        );
    }

    /// Regression: reveal transaction input MUST signal RBF (BIP-125).
    ///
    /// `Sequence::ENABLE_RBF_NO_LOCKTIME` (0xFFFFFFFD) satisfies the BIP-125
    /// condition (`sequence < 0xFFFFFFFE`). If this test ever fails, a future
    /// BDK/bitcoin-crate change silently disabled RBF in the reveal path.
    #[test]
    fn reveal_tx_input_signals_rbf_bip125() {
        use crate::domain::action::{Action, MultisigUpdate};
        use crate::domain::authority::Authority;
        use crate::infrastructure::action_codec;
        use std::num::NonZeroU8;
        use strata_l1_txfmt::MagicBytes;

        let network = Network::Regtest;
        let envelope_keypair = make_test_envelope_keypair();
        let change_spk = make_test_change_spk(network);

        const SIGNER_HEX: &str =
            "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5";
        let pk = SignerId::from_pubkey_hex(SIGNER_HEX).unwrap();
        let action_domain = Action::MultisigUpdate(MultisigUpdate {
            role: Authority::StrataAdmin,
            add_signers: vec![pk],
            remove_signers: vec![],
            new_threshold: NonZeroU8::new(2).unwrap(),
        });
        let action_hex = action_codec::encode_hex(&action_domain).unwrap();

        const PAYLOAD: &[u8] = &[0x61u8; 128];
        let reveal = Reveal::new(
            &envelope_keypair,
            PAYLOAD,
            network,
            &action_hex,
            MagicBytes::new(*b"ALPN"),
            change_spk.clone(),
        )
        .unwrap();
        let commit_tx = build_minimal_commit_tx(reveal.commit_address.script_pubkey());
        let reveal_tx = reveal.sign(&envelope_keypair, &commit_tx).unwrap();

        for (i, input) in reveal_tx.input.iter().enumerate() {
            assert!(
                input.sequence.is_rbf(),
                "reveal tx input[{i}] sequence 0x{:08X} does not signal RBF (BIP-125)",
                input.sequence.to_consensus_u32()
            );
        }
    }
}

#[cfg(test)]
mod recovery_id_tests {
    use super::*;

    /// P-033: 65-byte r||s||recid is normalized to BIP-137 recid||r||s before IndexedSignature.
    #[test]
    fn accepts_mnemonic_format_65_byte_signature() {
        let sighash = [0u8; 32];
        let pk = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let mut sig_65 = vec![0u8; 65];
        sig_65[64] = 1;
        let sigs = vec![SignatureFile {
            signer_pubkey: pk.to_string(),
            signature_hex: hex::encode(&sig_65),
        }];
        let err =
            build_signed_payload_bytes(1, "00", &sigs, &[pk.to_string()], &sighash).unwrap_err();
        assert!(err.contains("invalid SSZ action") || err.contains("recover"));
    }

    /// The signature index is the signer's position in the ASM's set, which lists Admin IDs:
    /// the stored key is matched to its Admin ID by witness program.
    #[test]
    fn indexes_each_signature_by_its_admin_ids_position() {
        use bitcoin::secp256k1::SecretKey;

        use crate::domain::action::{Action, MultisigUpdate};
        use crate::domain::authority::Authority;
        use crate::infrastructure::action_codec;

        let action_hex = action_codec::encode_hex(&Action::MultisigUpdate(MultisigUpdate {
            role: Authority::StrataAdmin,
            add_signers: vec![],
            remove_signers: vec![],
            new_threshold: std::num::NonZeroU8::new(1).unwrap(),
        }))
        .unwrap();
        let sighash = compute_sighash(3, &action_hex, Network::Regtest).unwrap();

        // 2·G signs; the ASM lists G first and 2·G second.
        let mut secret = [0u8; 32];
        secret[31] = 2;
        let secret = SecretKey::from_slice(&secret).unwrap();
        let secp = Secp256k1::new();
        let pubkey = secret.public_key(&secp);
        let (recid, compact) = secp
            .sign_ecdsa_recoverable(&Message::from_digest(sighash), &secret)
            .serialize_compact();
        let mut mnemonic_format = compact.to_vec();
        mnemonic_format.push(recid.to_i32() as u8);
        let sigs = vec![SignatureFile {
            signer_pubkey: hex::encode(pubkey.serialize()),
            signature_hex: hex::encode(&mnemonic_format),
        }];
        let canonical = [
            "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080".to_string(),
            "bcrt1qq6hag67dl53wl99vzg42z8eyzfz2xlkvwk6f7m".to_string(),
        ];

        let payload = build_signed_payload_bytes(3, &action_hex, &sigs, &canonical, &sighash)
            .expect("the signer is in the set");

        let mut indexed = [0u8; 65];
        indexed[0] = recid.to_i32() as u8;
        indexed[1..].copy_from_slice(&compact);
        let action = MultisigAction::from_ssz_bytes(&hex::decode(&action_hex).unwrap()).unwrap();
        let expected = SignedPayload::new(
            3,
            action,
            SignatureSet::new(vec![IndexedSignature::new(1, indexed)]).unwrap(),
        )
        .into_envelope_bytes();
        assert_eq!(payload, expected);
    }
}
