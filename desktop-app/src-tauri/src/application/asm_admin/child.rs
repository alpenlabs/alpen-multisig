//! The child pays for the waiting ancestors and can be replaced without their keys.
use super::{pairs::Sources, AsmAdminState, Authority, Delivery, OwnSend};
use crate::domain::fee_rate::FALLBACK_MIN_RELAY_SAT_PER_KVB;
use std::sync::Arc;

use bdk_wallet::{miniscript::psbt::PsbtExt, KeychainKind, Wallet};
use bitcoin::{
    absolute,
    transaction::{self, predict_weight, InputWeightPrediction},
    Amount, OutPoint, Psbt, Sequence, Transaction, TxIn, TxOut,
};
use serde::{Deserialize, Serialize};

use crate::{
    application::wallet_service::{spendable_coins, WalletService},
    domain::{fee_constants::COMMIT_DUST_SATS, fee_rate::FeeRate},
};

pub(crate) fn child_vbytes(inputs: usize) -> u64 {
    predict_weight(
        std::iter::repeat_n(InputWeightPrediction::P2TR_KEY_DEFAULT_SIGHASH, inputs),
        [34],
    )
    .to_vbytes_ceil()
}

pub(crate) fn initial_fee(rate: FeeRate, reveal_vbytes: u64) -> Result<u64, String> {
    let combined = reveal_vbytes
        .checked_add(child_vbytes(2))
        .ok_or("Transaction size overflow")?;

    Ok(rate.fee_sats(combined)?.saturating_sub(reveal_vbytes))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RaisePreview {
    pub bundle_id: String,
    pub reveal_txid: String,
    pub previous_child_txid: Option<String>,
    pub fee_rate_sat_per_kvb: u64,
    pub previous_fee_sats: u64,
    pub minimum_fee_sats: u64,
    pub child_fee_sats: u64,
    pub child_vbytes: u64,
    pub input_count: usize,
    pub adds_coins: bool,
    pub output_sats: u64,
    pub commit_mined: bool,
}

pub(super) struct Child {
    pub preview: RaisePreview,
    inputs: Vec<(OutPoint, TxOut)>,
    fixed_inputs: usize,
    previous_output: Option<bitcoin::ScriptBuf>,
}

pub(super) struct Parents<'a> {
    pub commit: &'a Transaction,
    pub reveal: &'a Transaction,
    pub commit_mined: bool,
    pub old_child: Option<&'a Transaction>,
}

impl Parents<'_> {
    pub fn plan(
        &self,
        wallet: &Wallet,
        reserved: Vec<OutPoint>,
        id: &str,
        rate: FeeRate,
        initial: bool,
    ) -> Result<Child, String> {
        let commit = self.commit;
        let reveal = self.reveal;
        let reveal_coin = OutPoint::new(reveal.compute_txid(), 1);
        let change = OutPoint::new(commit.compute_txid(), 1);
        let mut inputs = vec![(
            reveal_coin,
            reveal.output.get(1).ok_or("Missing reveal output")?.clone(),
        )];
        let mut parent_size = reveal.vsize() as u64;
        let mut parent_fee = parent_size;

        if !self.commit_mined && !initial {
            parent_size += commit.vsize() as u64;
            let commit_fee = wallet
                .calculate_fee(commit)
                .map_err(|error| error.to_string())?
                .to_sat();
            parent_fee = parent_fee
                .checked_add(commit_fee)
                .ok_or("Parent fee overflow")?;
        }

        if let Some(old) = self.old_child {
            inputs.clear();

            for input in &old.input {
                let outpoint = input.previous_output;
                // If relay was uncertain, then the signed parents may be absent from BDK.
                let output = if outpoint == reveal_coin {
                    reveal.output.get(1)
                } else if outpoint == change {
                    commit.output.get(1)
                } else {
                    wallet.tx_graph().get_txout(outpoint)
                };
                inputs.push((outpoint, output.ok_or("Missing child input")?.clone()));
            }
        } else if initial || wallet.get_utxo(change).is_some() {
            inputs.push((
                change,
                commit.output.get(1).ok_or("Missing commit change")?.clone(),
            ));
        }

        let fixed_inputs = inputs.len();
        let mut total = inputs
            .iter()
            .try_fold(0_u64, |sum, (_, output)| {
                sum.checked_add(output.value.to_sat())
            })
            .ok_or("Input amount overflow")?;
        let previous_fee_sats = match self.old_child {
            Some(old) => old
                .output
                .iter()
                .try_fold(total, |remaining, output| {
                    remaining.checked_sub(output.value.to_sat())
                })
                .ok_or("Invalid child fee")?,
            None => 0,
        };
        let mut coins = spendable_coins(wallet, &reserved)
            .into_iter()
            .filter(|coin| {
                coin.chain_position.is_confirmed()
                    && coin.outpoint != change
                    && coin.outpoint != reveal_coin
            });

        loop {
            let child_vbytes = child_vbytes(inputs.len());
            // If replacing a child, then cover its fee plus 1 sat/vB for the replacement.
            let mut minimum_fee_sats = previous_fee_sats
                .checked_add(child_vbytes)
                .ok_or("Fee overflow")?;

            if let Some(old) = self.old_child {
                // If the child grows, then its own rate must still strictly increase.
                // Two u64 factors fit in u128. Even an empty transaction has nonzero size.
                let at_old_rate =
                    u128::from(previous_fee_sats) * u128::from(child_vbytes) / old.vsize() as u128;
                minimum_fee_sats = minimum_fee_sats
                    .max(u64::try_from(at_old_rate + 1).map_err(|_| "Fee overflow")?);
            }

            let child_fee_sats = rate
                .fee_sats(parent_size + child_vbytes)?
                .saturating_sub(parent_fee)
                .max(minimum_fee_sats);

            if let Some(output_sats) = total
                .checked_sub(child_fee_sats)
                .filter(|value| COMMIT_DUST_SATS <= *value)
            {
                let preview = RaisePreview {
                    bundle_id: id.into(),
                    reveal_txid: reveal_coin.txid.to_string(),
                    previous_child_txid: self
                        .old_child
                        .map(|child| child.compute_txid().to_string()),
                    fee_rate_sat_per_kvb: rate.sat_per_kvb(),
                    previous_fee_sats,
                    minimum_fee_sats,
                    child_fee_sats,
                    child_vbytes,
                    input_count: inputs.len(),
                    adds_coins: fixed_inputs < inputs.len(),
                    output_sats,
                    commit_mined: self.commit_mined,
                };

                return Ok(Child {
                    preview,
                    inputs,
                    fixed_inputs,
                    previous_output: self
                        .old_child
                        .and_then(|child| child.output.first())
                        .map(|output| output.script_pubkey.clone()),
                });
            }

            if initial {
                return Err("Commit change cannot pay for the child".into());
            }

            let coin = coins
                .next()
                .ok_or("Add confirmed funds to the Admin Wallet to raise the fee")?;
            total = total
                .checked_add(coin.txout.value.to_sat())
                .ok_or("Input amount overflow")?;
            inputs.push((coin.outpoint, coin.txout));
        }
    }
}

impl Child {
    // The parents need not be broadcast. Give the device the spent outputs and
    // the same derivation paths BDK uses for wallet transactions.
    fn psbt(&self, wallet: &mut Wallet) -> Result<Psbt, String> {
        // If a child is replaced, then reuse its destination across all raises.
        let script_pubkey = self.previous_output.clone().unwrap_or_else(|| {
            wallet
                .next_unused_address(KeychainKind::Internal)
                .address
                .script_pubkey()
        });
        let Some((KeychainKind::Internal, index)) = wallet.derivation_of_spk(script_pubkey.clone())
        else {
            return Err("Child change does not belong to this wallet".into());
        };
        let transaction = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: self
                .inputs
                .iter()
                .map(|(outpoint, _)| TxIn {
                    previous_output: *outpoint,
                    sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
                    ..Default::default()
                })
                .collect(),
            output: vec![TxOut {
                value: Amount::from_sat(self.preview.output_sats),
                script_pubkey,
            }],
        };
        let mut psbt = Psbt::from_unsigned_tx(transaction).map_err(|error| error.to_string())?;

        for (index, (_, output)) in self.inputs.iter().enumerate() {
            let (keychain, derivation) = wallet
                .derivation_of_spk(output.script_pubkey.clone())
                .ok_or("Child input does not belong to this wallet")?;
            let descriptor = wallet
                .public_descriptor(keychain)
                .at_derivation_index(derivation)
                .map_err(|error| error.to_string())?;
            psbt.inputs[index].witness_utxo = Some(output.clone());
            psbt.update_input_with_descriptor(index, &descriptor)
                .map_err(|error| error.to_string())?;
        }

        let descriptor = wallet
            .public_descriptor(KeychainKind::Internal)
            .at_derivation_index(index)
            .map_err(|error| error.to_string())?;
        psbt.update_output_with_descriptor(0, &descriptor)
            .map_err(|error| error.to_string())?;

        Ok(psbt)
    }

    pub async fn sign(self, service: &WalletService) -> Result<Transaction, String> {
        let psbt = {
            let mut wallet = service.wallet.lock().await;
            let reserved = service.reserved_outpoints(&wallet);

            // If a raise adds inputs, then each is still confirmed and available
            // under the same wallet lock that reserves it for signing.
            for (coin, _) in &self.inputs[self.fixed_inputs..] {
                if reserved.contains(coin)
                    || !wallet
                        .get_utxo(*coin)
                        .is_some_and(|output| output.chain_position.is_confirmed())
                {
                    return Err("Funds changed. Review the fee again.".into());
                }
            }

            let psbt = self.psbt(&mut wallet)?;
            service.reserve_inputs(&psbt.unsigned_tx);

            psbt
        };
        let expected = psbt.unsigned_tx.compute_txid();
        let signed = service
            .sign_reserved_psbt(psbt)
            .await
            .map_err(|error| error.to_string())?;

        if signed.compute_txid() != expected
            || signed.vsize() as u64 != self.preview.child_vbytes
            || signed
                .input
                .iter()
                .any(|input| input.witness.len() != 1 || input.witness[0].len() != 64)
        {
            service.release_reservation(expected);

            return Err("Signed child does not match the preview".into());
        }

        Ok(signed)
    }
}

impl AsmAdminState {
    async fn replacement(
        &self,
        authority: Authority,
        id: &str,
        reveal_id: &str,
        fee_rate: u64,
    ) -> Result<(Arc<WalletService>, OwnSend, Child), String> {
        let rate = FeeRate::new(fee_rate, FALLBACK_MIN_RELAY_SAT_PER_KVB)
            .map_err(|error| error.to_string())?;
        let service = self
            .wallet
            .current()
            .filter(|wallet| wallet.can_sign() && wallet.network() == self.network)
            .ok_or("Connect the Admin Wallet")?;
        self.check_pairs(Some((authority, id))).await?;

        if !self
            .wallet
            .current()
            .is_some_and(|active| Arc::ptr_eq(&service, &active))
        {
            return Err("The Admin Wallet changed".into());
        }

        let send = self
            .local(authority, |database, read| {
                database.approved(read, id)?;
                let held = database.get(id)?;
                held.own_sends
                    .iter()
                    .find(|send| {
                        send.reveal_txid == reveal_id
                            && send.can_raise
                            && held.check_error.is_none()
                    })
                    .cloned()
                    .ok_or("No open pair for this wallet".into())
            })
            .await?;
        let child = {
            let wallet = service.wallet.lock().await;
            let parents = Parents {
                commit: &send.commit_tx,
                reveal: &send.reveal_tx,
                commit_mined: matches!(send.commit, Delivery::Mined { .. }),
                old_child: send.child_tx.as_deref().filter(|_| !send.child.refused()),
            };

            parents.plan(
                &wallet,
                service.reserved_outpoints(&wallet),
                id,
                rate,
                false,
            )?
        };

        Ok((service, send, child))
    }

    pub async fn prepare_raise_fee(
        &self,
        authority: Authority,
        id: &str,
        reveal_id: &str,
        fee_rate: u64,
    ) -> Result<RaisePreview, String> {
        let _guard = self.delivery.lock().await;
        let (_, _, child) = self.replacement(authority, id, reveal_id, fee_rate).await?;

        Ok(child.preview)
    }

    pub async fn raise_fee(
        &self,
        authority: Authority,
        preview: RaisePreview,
    ) -> Result<OwnSend, String> {
        let _guard = self.delivery.lock().await;
        let id = &preview.bundle_id;
        let (service, mut send, child) = self
            .replacement(
                authority,
                id,
                &preview.reveal_txid,
                preview.fee_rate_sat_per_kvb,
            )
            .await?;

        if preview != child.preview {
            return Err("The fee preview changed. Review the new amounts.".into());
        }

        let sources = Sources::new(&self.config()?);
        let signed = child.sign(&service).await?;
        let child_id = signed.compute_txid();
        self.local(authority, |database, read| {
            if database.get(id)?.own_send(&send.reveal_tx).is_none() {
                return Err("The signer changed".into());
            }

            database.approved(read, id)
        })
        .await
        .inspect_err(|_| service.release_reservation(child_id))?;
        send.save_bundle = false;
        let previous = send.clone();
        send.child_tx = Some(Arc::new(signed));
        send.child_txid = Some(child_id.to_string());
        send.child = Delivery::Missing;
        send.deliver(&service, &sources, true).await;

        // If the node refused this raise, then the previous child may still be live.
        // Report the refusal once, but do not store it as a failure of the previous child.
        // If no previous child can be live, then a refused package makes the bundle offer Send too.
        let refusal = send.child.refused().then(|| send.failure.take()).flatten();

        if refusal.is_some() {
            let replaces = previous.child_tx.is_some() && !previous.child.refused();
            send = OwnSend {
                package_refused: previous.package_refused || (send.package_refused && !replaces),
                unchecked_inputs: send.unchecked_inputs,
                ..previous
            };
        }

        let result = self.remember(authority, id, send).await;
        service.release_reservation(child_id);

        result.map(|send| OwnSend {
            failure: refusal.or(send.failure),
            ..send
        })
    }
}
