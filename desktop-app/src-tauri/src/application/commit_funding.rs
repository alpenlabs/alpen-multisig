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
pub(crate) fn check_pair(
    commit: &Transaction,
    commit_fee: u64,
    reveal: &Transaction,
    rate: FeeRate,
) -> Result<(), String> {
    if commit.input.is_empty()
        || commit.input.iter().any(|input| {
            input.sequence != bitcoin::Sequence::MAX
                || input.witness.len() != 1
                || input.witness[0].len() != 64
        })
    {
        return Err("Commit must have inputs without a replace signal".into());
    }

    if commit_fee != rate.fee_sats(commit.vsize() as u64)? {
        return Err("Commit fee does not match the signed transaction size".into());
    }

    let [input] = reveal.input.as_slice() else {
        return Err("Reveal must spend exactly one commit output".into());
    };
    let [funding, change] = commit.output.as_slice() else {
        return Err("Missing commit change".into());
    };
    let [tag, returned] = reveal.output.as_slice() else {
        return Err("Missing reveal output".into());
    };
    let size = reveal.vsize() as u64;

    if [commit, reveal].iter().any(|transaction| {
        transaction.version != bitcoin::transaction::Version::TWO
            || transaction.lock_time != bitcoin::absolute::LockTime::ZERO
    }) || input.sequence != bitcoin::Sequence::MAX
        || input.previous_output != bitcoin::OutPoint::new(commit.compute_txid(), 0)
        || input.witness.len() != 3
        || input.witness[0].len() != 64
        || !tag.script_pubkey.is_op_return()
        || tag.value != bitcoin::Amount::ZERO
        || returned.value.to_sat() != COMMIT_DUST_SATS
        || funding.value.to_sat() != COMMIT_DUST_SATS + size
        || change.value.to_sat() < super::asm_admin::child::initial_fee(rate, size)?
    {
        return Err("Invalid commit or reveal structure, change or fee".into());
    }

    Ok(())
}

pub(crate) async fn build_pair(
    funding: &dyn CommitFunding,
    reveal: Reveal,
    keypair: &bitcoin::key::UntweakedKeypair,
    rate: FeeRate,
) -> Result<(Transaction, Transaction, u64), String> {
    let amount = reveal.commit_amount(rate)?;
    let (commit, paid) = funding
        .build_signed_commit(&reveal.commit_address, amount, rate)
        .await
        .map_err(|error| error.to_string())?;
    let signed = reveal.sign(keypair, &commit).inspect_err(|_| {
        funding.release(commit.compute_txid());
    })?;

    Ok((commit, signed, paid))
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
            (520, 2_530, vec![1_500, 1_400]),
            (1_024, 10_000_000, vec![12_000_000]),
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
            assert!(service
                .reserved_outpoints(&*service.wallet.lock().await)
                .is_empty());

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
            assert!(service
                .reserved_outpoints(&*service.wallet.lock().await)
                .is_empty());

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
            assert_eq!(preview.reveal_fee_sats, signed.vsize() as u64);
            assert_eq!(preview.commit_amount_sats, 330 + preview.reveal_fee_sats);
            assert_eq!(signed.output[1].value.to_sat(), 330);
            assert_eq!(
                commit.output[signed.input[0].previous_output.vout as usize].script_pubkey,
                address.script_pubkey()
            );
            assert!(check_pair(&commit, paid + 1, &signed, rate).is_err());
            let mut underpaid = signed.clone();
            underpaid.output[1].value += Amount::ONE_SAT;
            assert!(check_pair(&commit, paid, &underpaid, rate).is_err());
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
