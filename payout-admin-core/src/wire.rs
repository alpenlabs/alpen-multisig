//! HTTP contract. JSON uses camelCase; all times are epoch seconds.
//! Except challenge and verify, routes require `Authorization: Bearer <sessionToken>`.
//! Route placeholders use Axum 0.7 syntax. Transaction IDs are hex, PSBTs base64,
//! raw transactions hex, and signature text is `txid:input:xonly:sig64` per line.
use bitcoin::XOnlyPublicKey;
use serde::{Deserialize, Serialize};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The locally configured coordinator origin binds this sign-in to its intended server.
pub fn sign_in_message(origin: &str, nonce: &str) -> String {
    format!("Alpen payout admin sign-in\nCoordinator: {origin}\nNonce: {nonce}")
}

pub mod unix_seconds {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn seconds(time: SystemTime) -> Result<u64, std::time::SystemTimeError> {
        Ok(time.duration_since(UNIX_EPOCH)?.as_secs())
    }

    pub fn moment(seconds: u64) -> Result<SystemTime, &'static str> {
        UNIX_EPOCH
            .checked_add(Duration::from_secs(seconds))
            .ok_or("time out of range")
    }

    pub fn serialize<S: Serializer>(time: &SystemTime, serializer: S) -> Result<S::Ok, S::Error> {
        seconds(*time)
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<SystemTime, D::Error> {
        moment(u64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }

    pub mod optional {
        use super::*;

        pub fn serialize<S: Serializer>(
            time: &Option<SystemTime>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            time.map(seconds)
                .transpose()
                .map_err(serde::ser::Error::custom)?
                .serialize(serializer)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<SystemTime>, D::Error> {
            Option::<u64>::deserialize(deserializer)?
                .map(moment)
                .transpose()
                .map_err(serde::de::Error::custom)
        }
    }
}

mod token_hex {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(token: &[u8; 32], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(token))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
        let mut token = [0; 32];
        hex::decode_to_slice(String::deserialize(deserializer)?, &mut token)
            .map_err(serde::de::Error::custom)?;

        Ok(token)
    }
}

/// POST, no body -> ChallengeResponse. Nonces are single-use and expire.
pub const CHALLENGE: &str = "/api/v1/payout-admin/challenge";
/// POST VerifyRequest -> VerifyResponse. Recover the admin key via BIP-137.
pub const VERIFY: &str = "/api/v1/payout-admin/verify";
/// GET -> Vec<BundleFile>: every bundle the coordinator holds, for the app's 15-second poll.
/// The coordinator deletes a bundle once it ended ([`crate::bundle::bundle_ended`]) and moves its
/// final transactions to [`PAST`]. An upload leaves existing Past entries in place.
/// POST BundleFile -> BundleFile: the coordinator takes the upload in with
/// [`crate::bundle::check_incoming`], persists the result and returns its merged copy.
/// The app checks every bundle it gets back with the same function before it takes it in.
/// An upload that the coordinator cannot check because its Electrum server is unreachable or does
/// not know an input yet ([`crate::bundle::BundleError::ChainUnavailable`],
/// [`crate::bundle::BundleError::UnknownInput`]) is retried by the app on its next poll.
pub const BUNDLES: &str = "/api/v1/payout-admin/bundles";

/// GET -> Vec<PastTransaction>: the coordinator's Past list, kept forever: every block payouts
/// transaction with [`crate::bundle::FINAL_CONFIRMATIONS`] whose bundle the coordinator deleted.
/// The app takes an entry only if it holds no bundle with that transaction and does not have it
/// in Past yet, and only after its own Electrum server found it confirmed.
pub const PAST: &str = "/api/v1/payout-admin/past";

pub use crate::bundle::BundleFile;
pub use crate::past::PastTransaction;

/// The coordinator's single-use sign-in challenge and its deadline.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChallengeResponse {
    /// Sign this exact text as a Bitcoin message.
    pub nonce: String,
    /// Challenge deadline in epoch seconds.
    #[serde(with = "unix_seconds", rename = "expiresAtUnixSeconds")]
    pub expires_at: SystemTime,
}

/// Proof of control of an admin key for a previously issued challenge.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyRequest {
    pub nonce: String,
    /// Base64 compact BIP-137 Bitcoin signed-message signature of the nonce verbatim.
    pub signature: String,
}

/// The authenticated admin key and the credentials for subsequent coordinator requests.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyResponse {
    /// Bearer credential for authenticated payout routes.
    #[serde(with = "token_hex")]
    pub session_token: [u8; 32],
    /// Session deadline in epoch seconds.
    #[serde(with = "unix_seconds", rename = "expiresAtUnixSeconds")]
    pub expires_at: SystemTime,
    /// X-only deployment key recovered from the challenge signature.
    pub admin_key: XOnlyPublicKey,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_time_before_epoch() {
        let before_epoch = UNIX_EPOCH.checked_sub(Duration::from_secs(1)).unwrap();
        assert!(unix_seconds::seconds(before_epoch).is_err());
    }

    #[test]
    fn rejects_short_session_token() {
        let response = serde_json::json!({
            "sessionToken": "07".repeat(31),
            "expiresAtUnixSeconds": 123,
            "adminKey": "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
        });
        assert!(serde_json::from_value::<VerifyResponse>(response).is_err());
    }

    #[test]
    fn json_contract_uses_camel_case() {
        let key = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let auth = serde_json::to_value(VerifyResponse {
            session_token: [7; 32],
            expires_at: unix_seconds::moment(123).unwrap(),
            admin_key: key.parse().unwrap(),
        })
        .unwrap();
        assert_eq!(auth["sessionToken"], "07".repeat(32));
        assert_eq!(auth["adminKey"], key);
        assert_eq!(auth["expiresAtUnixSeconds"], 123);
    }
}
