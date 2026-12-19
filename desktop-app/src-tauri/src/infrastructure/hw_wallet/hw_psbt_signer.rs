use std::any::Any;
use std::sync::Arc;

use crate::application::psbt_signer::PsbtSigner;
use crate::infrastructure::admin_wallet::wallet::admin_id_path;
use crate::infrastructure::hw_wallet::trezor::WalletKind;
use crate::infrastructure::hw_wallet::{ledger, trezor, AddressScriptType, HwWalletInfo};
use crate::infrastructure::signing::SignatureResult;
use bdk_wallet::bitcoin::psbt::Psbt;
use bdk_wallet::bitcoin::Network;

/// On-device PSBT signing operation, parameterized by the wallet's account xpub,
/// master fingerprint, and network. Wired to the concrete device adapter at
/// construction (by [`HwDeviceType`]); injectable in tests via [`HwPsbtSigner::with_device_sign`].
///
/// Runs on a blocking thread (the adapters open their own device session), so it is
/// `Send + Sync` and takes `&mut Psbt`.
pub type DeviceSignFn =
    Arc<dyn Fn(&mut Psbt, &str, u32, Network) -> Result<(), String> + Send + Sync>;

/// The path `connect` reads: the caller's, or the Admin ID path for the device on `network`.
fn resolve_connect_path(
    device: HwDeviceType,
    derivation_path: Option<String>,
    network: Network,
) -> String {
    derivation_path.unwrap_or_else(|| admin_id_path(device, network).to_string())
}

/// Hardware wallet PSBT signer — re-opens device by fingerprint at sign time.
/// Allowed on any network (mainnet, testnet, regtest).
pub struct HwPsbtSigner {
    pub master_fingerprint: u32,
    pub device_type: HwDeviceType,
    pub account_xpub: String,
    pub network: Network,
    device_sign: DeviceSignFn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwDeviceType {
    Trezor,
    Ledger,
}

impl HwDeviceType {
    pub fn as_str(&self) -> &'static str {
        match self {
            HwDeviceType::Trezor => "trezor",
            HwDeviceType::Ledger => "ledger",
        }
    }

    /// Maps an internal signer-kind label (as held by the wallet session) to a device,
    /// or `None` for a software / absent signer.
    pub fn from_signer_kind(raw: &str) -> Option<Self> {
        match raw {
            "trezor" => Some(HwDeviceType::Trezor),
            "ledger" => Some(HwDeviceType::Ledger),
            _ => None,
        }
    }

    /// The concrete adapter PSBT-signing function for this device.
    fn device_sign_fn(self) -> DeviceSignFn {
        match self {
            HwDeviceType::Trezor => Arc::new(trezor::sign_admin_wallet_psbt),
            HwDeviceType::Ledger => Arc::new(ledger::sign_admin_wallet_psbt),
        }
    }

    /// `kind` is Trezor-only. A Ledger's passphrase is a separate wallet unlocked by PIN on
    /// the device itself, with nothing for the host to select, so it ignores the argument.
    ///
    /// Without an explicit `derivation_path` the Admin ID path for `network` is read.
    pub fn connect(
        self,
        derivation_path: Option<String>,
        kind: WalletKind,
        network: Network,
    ) -> Result<HwWalletInfo, String> {
        let derivation_path = resolve_connect_path(self, derivation_path, network);
        match self {
            HwDeviceType::Trezor => trezor::connect(derivation_path, kind),
            HwDeviceType::Ledger => ledger::connect(derivation_path),
        }
    }

    /// Signs a human-readable message as a BIP-137 Bitcoin message on either device.
    ///
    /// It carried an SPS-65 name until G8 while already signing the session challenge and,
    /// now, the Admin ID Verification Certificate message — three different strings, one
    /// device call. The name said otherwise, which is the kind of thing that gets read as
    /// a guarantee about what the device is being asked to sign.
    pub fn sign_bitcoin_message(
        self,
        message: &str,
        derivation_path: &str,
    ) -> Result<SignatureResult, String> {
        match self {
            HwDeviceType::Trezor => trezor::sign_bitcoin_message(message, derivation_path),
            HwDeviceType::Ledger => ledger::sign_bitcoin_message(message, derivation_path),
        }
    }

    pub fn get_account_xpub(self, path: &str, network: Network) -> Result<String, String> {
        match self {
            HwDeviceType::Trezor => trezor::get_account_xpub(path, network),
            HwDeviceType::Ledger => ledger::get_account_xpub(path),
        }
    }

    pub fn get_master_fingerprint(self) -> Result<u32, String> {
        match self {
            HwDeviceType::Trezor => trezor::get_master_fingerprint(),
            HwDeviceType::Ledger => ledger::get_master_fingerprint(),
        }
    }

    /// Reads the account xpub and fingerprint atomically from one locked device connection.
    pub fn get_account_identity(
        self,
        path: &str,
        network: Network,
    ) -> Result<(String, u32), String> {
        match self {
            HwDeviceType::Trezor => trezor::get_account_identity(path, network),
            HwDeviceType::Ledger => ledger::get_account_identity(path),
        }
    }

    /// Renders the address at `derivation_path` on the device and returns the exact
    /// string the device displayed, so the caller can compare it with what the app shows.
    pub fn verify_address(
        self,
        derivation_path: String,
        script: AddressScriptType,
        network: Network,
    ) -> Result<String, String> {
        match self {
            HwDeviceType::Trezor => {
                trezor::verify_address_on_device(derivation_path, script, network)
            }
            HwDeviceType::Ledger => {
                ledger::verify_address_on_device(derivation_path, script, network)
            }
        }
    }
}

impl HwPsbtSigner {
    pub fn new(
        master_fingerprint: u32,
        device_type: HwDeviceType,
        account_xpub: String,
        network: Network,
    ) -> Self {
        let device_sign = device_type.device_sign_fn();
        Self {
            master_fingerprint,
            device_type,
            account_xpub,
            network,
            device_sign,
        }
    }

    /// The wired on-device signing operation (clone of the `Arc`), driven by
    /// [`WalletService::sign_and_finalize_psbt`] on a blocking thread.
    pub(crate) fn device_sign(&self) -> DeviceSignFn {
        Arc::clone(&self.device_sign)
    }

    /// Test-only constructor injecting a stub signing operation, so the dispatch
    /// seam and the "no broadcast on sign failure" guard can be exercised without
    /// a physical/emulated device.
    #[cfg(test)]
    pub(crate) fn with_device_sign(
        master_fingerprint: u32,
        device_type: HwDeviceType,
        account_xpub: String,
        network: Network,
        device_sign: DeviceSignFn,
    ) -> Self {
        Self {
            master_fingerprint,
            device_type,
            account_xpub,
            network,
            device_sign,
        }
    }
}

impl PsbtSigner for HwPsbtSigner {
    fn sign_psbt(&self, _wallet: &mut bdk_wallet::Wallet, _psbt: &mut Psbt) -> Result<(), String> {
        Err(
            "hardware PSBT signing must run on a blocking thread (see WalletService::build_and_sign_tx)"
                .to_string(),
        )
    }

    fn allowed_on(&self, _network: Network) -> bool {
        // Hardware wallets are allowed on all networks
        true
    }

    fn kind(&self) -> &str {
        self.device_type.as_str()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_path_defaults_to_the_admin_id_path_for_the_session_network() {
        let cases = [
            (HwDeviceType::Ledger, Network::Bitcoin, "m/84'/0'/73'/0/0"),
            (HwDeviceType::Ledger, Network::Regtest, "m/84'/1'/73'/0/0"),
            (HwDeviceType::Trezor, Network::Regtest, "m/84'/0'/73'/0/0"),
        ];
        for (device, network, expected) in cases {
            assert_eq!(
                resolve_connect_path(device, None, network),
                expected,
                "{device:?} on {network:?}"
            );
        }
    }

    #[test]
    fn connect_path_keeps_an_explicit_path() {
        let explicit = "m/84'/1'/0'/0/5".to_string();
        assert_eq!(
            resolve_connect_path(
                HwDeviceType::Ledger,
                Some(explicit.clone()),
                Network::Bitcoin
            ),
            explicit
        );
    }

    #[test]
    fn test_hw_psbt_signer_allowed_on_all_networks() {
        let signer = HwPsbtSigner::new(
            0xDEADBEEF,
            HwDeviceType::Trezor,
            "tpubTEST".to_string(),
            Network::Regtest,
        );
        assert!(signer.allowed_on(Network::Bitcoin));
        assert!(signer.allowed_on(Network::Regtest));
        assert!(signer.allowed_on(Network::Testnet));
        assert!(signer.allowed_on(Network::Signet));
    }
}
