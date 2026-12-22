//! Commit funding via the Admin Wallet (BDK).
//!
//! `AdminWalletCommitFunding` is the sole implementor of `CommitFunding`.
//! The legacy `BitcoindSendToAddress` path and the `COMMIT_FUNDING` env-var toggle
//! were removed in Phase 3.6 — the Admin Wallet is the only commit funder.

use std::sync::Arc;

use crate::domain::{fee_constants::COMMIT_DUST_SATS, fee_rate::FeeRate};
use crate::infrastructure::broadcast_tx::{device_facing_commit_address, Reveal};
use crate::infrastructure::hw_wallet::hw_psbt_signer::HwDeviceType;
use async_trait::async_trait;
use bitcoin::{Address, Transaction};

use crate::application::wallet_service::WalletService;

#[derive(Debug, thiserror::Error)]
pub enum CommitFundingError {
    #[error("admin wallet error: {0}")]
    AdminWallet(String),
}

/// Abstraction seam for commit funding. Phase 7 HW signing will plug in at the `WalletService`
/// level; this trait's single implementor remains `AdminWalletCommitFunding`.
#[async_trait]
pub trait CommitFunding: Send + Sync {
    async fn build_signed_commit(
        &self,
        commit_address: &Address,
        amount_sats: u64,
        fee_rate: FeeRate,
    ) -> Result<(Transaction, u64), CommitFundingError>;

    /// The signed commit is not, and will not be, on the network — never broadcast, or
    /// rejected by every source that answered: return its inputs to the spendable pool.
    fn release(&self, _commit_txid: bitcoin::Txid) {}

    /// Keep the commit reserved until a wallet sync or the ordinary send checks settle it.
    fn track_unsettled(&self, commit: &Transaction);

    /// A transaction of the bundle was accepted by a broadcaster: record it in the wallet so its
    /// inputs stay spent even if no sync ever sees it (#516).
    async fn record_broadcast(&self, _tx: &bitcoin::Transaction) {}
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairPreview {
    pub commit_address: String,
    pub commit_amount_sats: u64,
    pub commit_fee_sats: u64,
    pub reveal_fee_sats: u64,
    pub fee_rate_sat_per_kvb: u64,
}

impl PairPreview {
    pub fn new(
        address: &Address,
        amount_sats: u64,
        commit_fee_sats: u64,
        rate: FeeRate,
        network: bitcoin::Network,
        device: Option<HwDeviceType>,
    ) -> Result<Self, CommitFundingError> {
        let reveal_fee_sats = amount_sats.checked_sub(COMMIT_DUST_SATS).ok_or_else(|| {
            CommitFundingError::AdminWallet("commit amount below protocol minimum".into())
        })?;

        Ok(Self {
            commit_address: device_facing_commit_address(address, network, device),
            commit_amount_sats: amount_sats,
            commit_fee_sats,
            reveal_fee_sats,
            fee_rate_sat_per_kvb: rate.sat_per_kvb(),
        })
    }
}

pub struct AdminWalletCommitFunding {
    pub wallet_service: Arc<WalletService>,
    pub preview: PairPreview,
    pub device: Option<HwDeviceType>,
}

#[async_trait]
impl CommitFunding for AdminWalletCommitFunding {
    async fn build_signed_commit(
        &self,
        commit_address: &Address,
        amount_sats: u64,
        fee_rate: FeeRate,
    ) -> Result<(Transaction, u64), CommitFundingError> {
        let expected = PairPreview::new(
            commit_address,
            amount_sats,
            self.preview.commit_fee_sats,
            fee_rate,
            self.wallet_service.network(),
            self.device,
        )?;

        if self.preview != expected {
            return Err(CommitFundingError::AdminWallet(
                "Commit address or amount changed. Review the new preview before sending.".into(),
            ));
        }

        self.wallet_service
            .build_signed_commit(
                &commit_address.to_string(),
                amount_sats,
                fee_rate,
                self.preview.commit_fee_sats,
            )
            .await
            .map_err(|error| CommitFundingError::AdminWallet(error.to_string()))
    }

    fn release(&self, commit_txid: bitcoin::Txid) {
        self.wallet_service.release_reservation(commit_txid);
    }

    fn track_unsettled(&self, commit: &Transaction) {
        self.wallet_service.track_unsettled(commit);
    }

    async fn record_broadcast(&self, transaction: &Transaction) {
        self.wallet_service.record_broadcast(transaction).await;
    }
}

/// Check the signed transactions before either can leave the app.
fn check_pair(
    commit: &Transaction,
    commit_fee: u64,
    reveal: &Transaction,
    rate: FeeRate,
) -> Result<(), String> {
    if commit.input.is_empty() || commit.input.iter().any(|input| input.sequence.is_rbf()) {
        return Err("Commit must have inputs without a replace signal".into());
    }

    if commit_fee != rate.fee_sats(commit.vsize() as u64)? {
        return Err("Commit fee does not match the signed transaction size".into());
    }

    let [input] = reveal.input.as_slice() else {
        return Err("Reveal must spend exactly one commit output".into());
    };
    let outpoint = input.previous_output;
    let funding = commit
        .output
        .get(outpoint.vout as usize)
        .filter(|_| outpoint.txid == commit.compute_txid())
        .ok_or("Reveal does not spend the commit")?;
    let paid = reveal
        .output
        .iter()
        .try_fold(funding.value.to_sat(), |remaining, output| {
            remaining.checked_sub(output.value.to_sat())
        });
    let fee = rate.fee_sats(reveal.vsize() as u64)?;

    if paid != Some(fee) || funding.value.to_sat().checked_sub(fee) != Some(COMMIT_DUST_SATS) {
        return Err(
            "Reveal fee or commit amount does not match the signed transaction size".into(),
        );
    }

    Ok(())
}

/// Once both transactions exist, every failure must let the admin copy both.
pub(crate) fn pair_failure(message: &str, commit: &Transaction, reveal: &Transaction) -> String {
    use crate::infrastructure::broadcast_tx::tx_to_hex;

    serde_json::json!({
        "code": "broadcast_failed",
        "message": message,
        "commitTxHex": tx_to_hex(commit),
        "revealTxHex": tx_to_hex(reveal),
    })
    .to_string()
}

pub async fn build_pair(
    funding: &dyn CommitFunding,
    reveal: Reveal,
    keypair: &bitcoin::key::UntweakedKeypair,
    rate: FeeRate,
) -> Result<(Transaction, Transaction), String> {
    let amount = reveal.commit_amount(rate)?;
    let (commit, paid) = funding
        .build_signed_commit(&reveal.commit_address, amount, rate)
        .await
        .map_err(|error| error.to_string())?;
    let signed = reveal.sign(keypair, &commit).and_then(|signed| {
        check_pair(&commit, paid, &signed, rate)
            .map_err(|error| pair_failure(&format!("Pair not sent. {error}"), &commit, &signed))?;

        Ok(signed)
    });

    if signed.is_err() {
        funding.release(commit.compute_txid());
    }

    Ok((commit, signed?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::psbt_signer::MnemonicPsbtSigner;
    use crate::domain::action::Action;
    use crate::infrastructure::{action_codec, admin_wallet::load_admin_wallet};
    use bdk_wallet::chain::BlockId;
    use bdk_wallet::test_utils::{insert_checkpoint, receive_output_in_latest_block};
    use bitcoin::{
        hashes::Hash, key::UntweakedKeypair, secp256k1::SECP256K1, Amount, BlockHash, Network,
    };
    use strata_l1_txfmt::MagicBytes;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[tokio::test]
    async fn preview_matches_both_signed_fees_and_rejects_changes() {
        let keypair = UntweakedKeypair::new(SECP256K1, &mut bitcoin::key::rand::thread_rng());
        let action = action_codec::encode_hex(&Action::Defcon1).unwrap();
        let magic = MagicBytes::new(*b"ALPN");

        for (size, sat_per_kvb, coins) in [
            (128, 1_001, vec![100_000]),
            (520, 2_530, vec![2_500, 2_000]),
            (1_024, 10_000_000, vec![10_000_000]),
        ] {
            let rate = FeeRate::new(sat_per_kvb, 1_000).unwrap();
            let mut wallet = load_admin_wallet(MNEMONIC, Network::Regtest).unwrap();
            insert_checkpoint(
                &mut wallet,
                BlockId {
                    height: 1_000,
                    hash: BlockHash::all_zeros(),
                },
            );

            for value in &coins {
                receive_output_in_latest_block(&mut wallet, Amount::from_sat(*value));
            }

            let service = Arc::new(WalletService::with_signer(
                wallet,
                Arc::new(MnemonicPsbtSigner::new()),
                Default::default(),
            ));
            let payload = vec![0x61; size];
            let preview = Reveal::new(
                &keypair,
                &payload,
                Network::Regtest,
                &action,
                magic,
                service.preview_change_script().await,
            )
            .unwrap();
            let amount = preview.commit_amount(rate).unwrap();
            let fee = service
                .preview_commit_fee(&preview.commit_address, amount, rate)
                .await
                .unwrap();
            let preview = PairPreview::new(
                &preview.commit_address,
                amount,
                fee,
                rate,
                Network::Regtest,
                None,
            )
            .unwrap();
            assert!(service.reserved_outpoints().is_empty());

            let change = service
                .reveal_change_address()
                .await
                .unwrap()
                .script_pubkey();
            let reveal =
                Reveal::new(&keypair, &payload, Network::Regtest, &action, magic, change).unwrap();
            let address = reveal.commit_address.clone();
            let funding = AdminWalletCommitFunding {
                wallet_service: Arc::clone(&service),
                preview: preview.clone(),
                device: None,
            };
            let error = funding
                .build_signed_commit(&address, amount + 1, rate)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("changed"));

            assert!(service
                .build_and_sign_tx(address.clone(), amount, rate, fee + 1)
                .await
                .is_err());
            assert!(service.reserved_outpoints().is_empty());

            let (mut commit, paid) = service
                .build_and_sign_tx(address.clone(), amount, rate, fee)
                .await
                .unwrap();
            let mut signed = reveal.sign(&keypair, &commit).unwrap();
            check_pair(&commit, paid, &signed, rate).unwrap();
            assert_eq!(commit.input.len(), coins.len());
            assert_eq!(
                preview.commit_fee_sats,
                coins.iter().sum::<u64>()
                    - commit
                        .output
                        .iter()
                        .map(|output| output.value.to_sat())
                        .sum::<u64>()
            );
            assert_eq!(
                preview.commit_fee_sats,
                (sat_per_kvb * commit.vsize() as u64).div_ceil(1_000)
            );
            assert_eq!(
                preview.reveal_fee_sats,
                (sat_per_kvb * signed.vsize() as u64).div_ceil(1_000)
            );
            assert_eq!(preview.commit_amount_sats, 1_500 + preview.reveal_fee_sats);
            assert_eq!(signed.output[1].value.to_sat(), 1_500);
            assert_eq!(
                commit.output[signed.input[0].previous_output.vout as usize].script_pubkey,
                address.script_pubkey()
            );
            assert!(check_pair(&commit, paid + 1, &signed, rate).is_err());
            signed.input[0].witness.push([0; 8]);
            assert!(check_pair(&commit, paid, &signed, rate).is_err());
            commit.input[0].sequence = bitcoin::Sequence::ENABLE_RBF_NO_LOCKTIME;
            signed.input[0].previous_output.txid = commit.compute_txid();
            assert!(check_pair(&commit, paid, &signed, rate)
                .unwrap_err()
                .contains("replace signal"));
        }
    }
}
