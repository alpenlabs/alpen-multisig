//! Software signer for the regtest tester kit. The invocation name selects the wallet.
use anyhow::{bail, ensure, Context, Result};
use bitcoin::{
    bip32::{Xpriv, Xpub},
    hashes::Hash,
    key::TapTweak,
    psbt::Psbt,
    secp256k1::{schnorr, Message, Secp256k1},
    sighash::{Prevouts, SighashCache},
    taproot::Signature,
    Network,
};
use payout_admin_core::{bundle::BundleFile, deployment::account_path};
use rand::{rngs::OsRng, RngCore};
use std::{
    env,
    fmt::Write as _,
    fs,
    io::{self, Read},
    path::Path,
};

fn master_key(path: &Path, create: bool) -> Result<Xpriv> {
    if create && !path.try_exists()? {
        let directory = path.parent().context("missing key directory")?;
        fs::create_dir_all(directory)?;
        let mut seed = [0; 32];
        OsRng.try_fill_bytes(&mut seed)?;
        let master = Xpriv::new_master(Network::Regtest, &seed)?;
        fs::write(path, format!("{master}\n"))?;
    }

    Ok(fs::read_to_string(path)
        .with_context(|| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();

            format!("Run ./{name} first.")
        })?
        .trim()
        .parse()?)
}

fn sign_psbt(master: &Xpriv, command: &str, psbt: &mut Psbt, lines: &mut String) -> Result<()> {
    let secp = Secp256k1::new();
    let fingerprint = master.fingerprint(&secp);
    let transaction_id = psbt.unsigned_tx.compute_txid();
    let mut cache = SighashCache::new(&psbt.unsigned_tx);
    let outputs = psbt
        .inputs
        .iter()
        .map(|input| input.witness_utxo.clone().context("missing witness UTXO"))
        .collect::<Result<Vec<_>>>()?;
    let prevouts = Prevouts::All(&outputs);
    let paste_lines = matches!(command, "sign" | "sign-bad");
    let mut signed = false;

    for (index, input) in psbt.inputs.iter_mut().enumerate() {
        let sighash_type = input.taproot_hash_ty()?;

        for (public_key, (leaves, (origin, path))) in &input.tap_key_origins {
            if origin != &fingerprint {
                continue;
            }

            let keypair = master.derive_priv(&secp, path)?.to_keypair(&secp);

            if keypair.x_only_public_key().0 != *public_key {
                continue;
            }

            let signature = |digest, signing_key: &_| -> Result<Signature> {
                let mut signature = secp.sign_schnorr(&Message::from_digest(digest), signing_key);

                if matches!(command, "sign-bad" | "add-sig-bad") {
                    let mut bytes = signature.serialize();
                    bytes[0] ^= 1;
                    signature = schnorr::Signature::from_slice(&bytes)?;
                }

                Ok(Signature {
                    signature,
                    sighash_type,
                })
            };

            if !paste_lines && leaves.is_empty() && input.tap_internal_key == Some(*public_key) {
                let hash =
                    cache.taproot_key_spend_signature_hash(index, &prevouts, sighash_type)?;
                input.tap_key_sig = Some(signature(
                    hash.to_byte_array(),
                    &keypair.tap_tweak(&secp, input.tap_merkle_root).to_keypair(),
                )?);
                signed = true;
            }

            for leaf in leaves {
                let hash = cache.taproot_script_spend_signature_hash(
                    index,
                    &prevouts,
                    *leaf,
                    sighash_type,
                )?;
                let signature = signature(hash.to_byte_array(), &keypair)?;
                input
                    .tap_script_sigs
                    .insert((*public_key, *leaf), signature);
                signed = true;

                if paste_lines {
                    writeln!(
                        lines,
                        "{transaction_id}:{index}:{public_key}:{}",
                        signature.signature
                    )?;
                }
            }
        }
    }

    ensure!(signed, "No matching inputs to sign.");

    Ok(())
}

fn sign_bundle(master: &Xpriv, command: &str, mut file: BundleFile) -> Result<String> {
    ensure!(!file.psbts.is_empty(), "The bundle has no transactions.");
    let paste_lines = matches!(command, "sign" | "sign-bad");
    let mut lines = String::new();

    for encoded in &mut file.psbts {
        let mut psbt = encoded.parse()?;
        sign_psbt(master, command, &mut psbt, &mut lines)?;

        if !paste_lines {
            *encoded = psbt.to_string();
        }
    }

    if paste_lines {
        return Ok(lines);
    }

    Ok(file.to_json())
}

fn main() -> Result<()> {
    let arguments: Vec<_> = env::args().collect();
    let name = Path::new(&arguments[0])
        .file_name()
        .and_then(|name| name.to_str())
        .context("missing signer name")?;
    let path = Path::new("/tmp/payout-signers").join(format!("{name}.tprv"));

    match &arguments[1..] {
        [] => {
            let master = master_key(&path, true)?;
            let secp = Secp256k1::new();
            let account = master.derive_priv(&secp, &account_path(Network::Regtest))?;
            println!("Name: {name}");
            println!("Fingerprint: {}", master.fingerprint(&secp));
            println!("Account xpub: {}", Xpub::from_priv(&secp, &account));
            eprintln!("Master tprv: {master}");
        }
        [command]
            if matches!(
                command.as_str(),
                "sign" | "sign-bad" | "add-sig" | "add-sig-bad"
            ) =>
        {
            let master = master_key(&path, false)?;
            let mut text = String::new();
            io::stdin().read_to_string(&mut text)?;
            println!(
                "{}",
                sign_bundle(&master, command, BundleFile::from_json(&text)?)?.trim_end()
            );
        }
        _ => bail!("Usage: {name} [sign|sign-bad|add-sig|add-sig-bad]"),
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use payout_admin_core::{
        block_payouts_tx::{self, ConnectorRef},
        bundle::{check_incoming, Bundle},
        test_support::{change, fee_coin, Fixture},
    };

    #[test]
    fn signing_commands_match_paste_and_import() -> Result<()> {
        const CLAIM_VARIANTS: [&[u32]; 2] = [&[1, 2], &[3]];
        let admin2 = Xpriv::new_master(Network::Regtest, &[42; 32])?;
        let admin3 = Xpriv::new_master(Network::Regtest, &[43; 32])?;
        let mut fixture = Fixture::new(3, 2);
        fixture.replace_admin_master(1, admin2);
        fixture.replace_admin_master(2, admin3);
        let deployment = fixture.deployment();
        let mut outputs = std::collections::HashMap::new();
        let mut transactions = Vec::new();

        for (index, claims) in CLAIM_VARIANTS.into_iter().enumerate() {
            let claims: Vec<_> = claims
                .iter()
                .map(|variant| ConnectorRef::new(fixture.game(&deployment, *variant).claim_txid()))
                .collect();
            let psbt = block_payouts_tx::build_psbt(
                &deployment,
                &claims,
                &[fee_coin(&fixture, 2, index.try_into()?, 50_000)],
                &change(&fixture, 49_000),
            )?;

            for (input, metadata) in psbt.unsigned_tx.input.iter().zip(&psbt.inputs) {
                outputs.insert(
                    input.previous_output,
                    metadata.witness_utxo.clone().unwrap(),
                );
            }

            transactions.push(psbt);
        }

        let now = std::time::SystemTime::now();
        let base = Bundle::create(&deployment, now, transactions, &mut outputs)?;
        let lines = sign_bundle(&admin2, "sign", base.to_file())?;
        let mut pasted = base.clone();
        assert_eq!(lines.lines().count(), 3);

        for (txid, psbt) in base.psbts() {
            let prefix = format!("{txid}:");
            let selected: Vec<_> = lines
                .lines()
                .filter(|line| line.starts_with(&prefix))
                .collect();
            let result = pasted.paste_signatures(&deployment, txid, &selected.join("\n"))?;
            assert_eq!(result.added().len(), psbt.inputs.len() - 1);
            assert!(result.into_invalid().is_empty());
        }

        for (command, valid) in [("add-sig", true), ("add-sig-bad", false)] {
            let encoded = sign_bundle(&admin3, command, pasted.to_file())?;
            let file = BundleFile::from_json(&encoded)?;
            assert_eq!(file.created_at, base.created_at());
            let received = check_incoming(&deployment, file, now, &mut outputs, |_| {
                Some(pasted.clone())
            })?;
            assert!(received.was_known);
            assert_eq!(received.added_signatures, if valid { 5 } else { 0 });

            for analysis in received.bundle.analyses(&deployment)?.into_values() {
                assert!(analysis.signed_by(1));
                assert_eq!(analysis.signed_by(2), valid);
                assert_eq!(analysis.fee_inputs()[0].signed(), valid);
            }
        }

        let unrelated = Xpriv::new_master(Network::Regtest, &[44; 32])?;
        assert!(sign_bundle(&unrelated, "sign", base.to_file()).is_err());

        Ok(())
    }
}
