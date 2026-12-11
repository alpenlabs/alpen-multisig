//! Payout Administrator logic shared by the desktop app and the coordinator (`orchestrator-be`).
//!
//! The Payout Administrators hold the admin multisig of the strata-bridge: every claim transaction
//! has an *admin payout connector* (claim output 1) whose single tap leaf is
//! `multi_a(threshold, admin keys…)`. Spending that connector through the leaf is an
//! *Admin Block Payouts* transaction: it stops the operator's payout for a claim the admins have
//! proven false.
//!
//! The optional `electrum` feature adds chain lookups. The core covers:
//!
//! - [`deployment`]: the signer roster, threshold and verified ASM N/N key history.
//! - [`report`]: false claim reports and their verification against mined transactions.
//! - [`block_payouts_tx`]: building, inspecting, signing and finalizing Admin Block Payouts
//!   transactions (PSBT), the signature copy/paste format, and the exact size model.
//! - [`bundler`]: bundling verified claims into as few transactions as the size limit allows and
//!   funding them from the Admin Wallet.
//! - [`bundle`]: bundles of block payouts transactions, their file format, the input check
//!   against Bitcoin, merging copies, expiry, and Pending or Past from chain facts.
//! - [`past`]: ending bundles: the deletion rule, the move to Past and the confirmation checks
//!   of one refresh.
//! - [`verification`]: the claims covered by false-claim reports this app checked.
//! - [`policy`]: the Ledger (BIP-388) wallet policies the admins sign with.
//!
//! The connector itself is built with the bridge's own code (`strata-bridge-connectors`), so its
//! script, internal key and witness layout are the bridge's, byte for byte.

pub mod block_payouts_tx;
pub mod bundle;
pub mod bundler;
pub mod deployment;
#[cfg(feature = "electrum")]
pub mod electrum;
pub mod fees;
pub mod past;
pub mod policy;
pub mod report;
pub mod verification;

#[cfg(any(test, feature = "test-support"))]
#[path = "test_support.rs"]
mod fixtures;

/// Deterministic fixtures for this crate's tests and for the coordinator's and desktop's tests
/// (feature `test-support`). Never enable it in a release build: the keys are public.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::collections::HashMap;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use bitcoin::{psbt::Psbt, OutPoint, TxOut};

    use crate::block_payouts_tx::{build_psbt, ConnectorRef, FeeInput};
    pub use crate::fixtures::*;
    use crate::Deployment;

    pub const CREATED_SECONDS: u64 = 1_765_000_000;

    pub struct Setup {
        pub fixture: Fixture,
        pub deployment: Deployment,
        pub games: Vec<GameTxs>,
        /// Two claims and one fee coin.
        pub pair: Psbt,
        /// One claim and another fee coin.
        pub single: Psbt,
        pub chain: HashMap<OutPoint, TxOut>,
        pub created_at: SystemTime,
    }

    pub fn psbt_for(
        fixture: &Fixture,
        deployment: &Deployment,
        games: &[&GameTxs],
        coin: &FeeInput,
    ) -> Psbt {
        let connectors: Vec<_> = games
            .iter()
            .map(|game| ConnectorRef::new(game.claim_txid()))
            .collect();

        build_psbt(
            deployment,
            &connectors,
            std::slice::from_ref(coin),
            &change(fixture, 49_000),
        )
        .unwrap()
    }

    /// What Bitcoin reports for every input of the given PSBTs: exactly what they carry.
    pub fn chain_of(psbts: &[&Psbt]) -> HashMap<OutPoint, TxOut> {
        psbts
            .iter()
            .flat_map(|psbt| {
                psbt.unsigned_tx
                    .input
                    .iter()
                    .zip(&psbt.inputs)
                    .map(|(input, metadata)| {
                        (
                            input.previous_output,
                            metadata.witness_utxo.clone().unwrap(),
                        )
                    })
            })
            .collect()
    }

    pub fn setup() -> Setup {
        let fixture = Fixture::new(3, 2);
        let deployment = fixture.deployment();
        let games: Vec<_> = (0..3).map(|i| fixture.game(&deployment, i)).collect();
        let pair = psbt_for(
            &fixture,
            &deployment,
            &[&games[0], &games[1]],
            &fee_coin(&fixture, 0, 0, 50_000),
        );
        let single = psbt_for(
            &fixture,
            &deployment,
            &[&games[2]],
            &fee_coin(&fixture, 0, 1, 50_000),
        );
        let chain = chain_of(&[&pair, &single]);

        Setup {
            fixture,
            deployment,
            games,
            pair,
            single,
            chain,
            created_at: UNIX_EPOCH + Duration::from_secs(CREATED_SECONDS),
        }
    }
}

pub use deployment::{AdminSigner, Covenant, Deployment, DeploymentError, SignerRoster};

pub mod wire;
