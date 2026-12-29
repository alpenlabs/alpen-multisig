//! [`TxBroadcaster`] implementation backed by the Bitcoin node JSON-RPC (M3).

use std::sync::Arc;

use async_trait::async_trait;

use crate::application::tx_broadcaster::{
    is_already_known, FailureKind, TxBroadcastError, TxBroadcaster,
};
use crate::infrastructure::bitcoin_rpc::{BitcoinRpcClient, RpcError, RpcFailureKind};

const SOURCE: &str = "Bitcoin node";

/// A single-tx call's failure (#516): the node's JSON-RPC error answer is a rejection.
fn tx_failure(e: RpcError) -> TxBroadcastError {
    let kind = match e.kind {
        RpcFailureKind::Answered => FailureKind::Rejected,
        RpcFailureKind::NotConnected => FailureKind::NotDelivered,
        RpcFailureKind::Unknown => FailureKind::Ambiguous,
    };

    TxBroadcastError {
        source_name: SOURCE,
        message: e.message,
        kind,
    }
}

/// `TxBroadcaster` that uses the Bitcoin node RPC.
pub struct NodeBroadcaster {
    rpc: Arc<dyn BitcoinRpcClient>,
}

impl NodeBroadcaster {
    pub fn new(rpc: Arc<dyn BitcoinRpcClient>) -> Self {
        Self { rpc }
    }
}

#[async_trait]
impl TxBroadcaster for NodeBroadcaster {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn broadcast_one(&self, hex: &str) -> Result<(), TxBroadcastError> {
        match self.rpc.send_raw_transaction(hex).await {
            Ok(_) => Ok(()),
            Err(e) if e.code == Some(-27) || is_already_known(&e.message) => Ok(()),
            Err(e) => Err(tx_failure(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    struct StubRpc(Result<(), RpcError>);

    #[async_trait]
    impl BitcoinRpcClient for StubRpc {
        async fn send_raw_transaction(&self, _: &str) -> Result<String, RpcError> {
            self.0.clone().map(|_| "txid".to_string())
        }

        async fn submit_package(&self, _: &[String]) -> Result<(), RpcError> {
            unimplemented!()
        }

        async fn estimate_smart_fee_sat_per_kvb(&self, _: u16) -> Result<u64, String> {
            unimplemented!()
        }
        async fn min_relay_sat_per_kvb(&self) -> Result<u64, String> {
            unimplemented!()
        }
        async fn get_transaction_depth(
            &self,
            _: &str,
        ) -> Result<u32, crate::infrastructure::bitcoin_rpc::RpcError> {
            unimplemented!()
        }
    }

    fn node(rpc: StubRpc) -> NodeBroadcaster {
        NodeBroadcaster::new(Arc::new(rpc))
    }

    #[tokio::test]
    async fn broadcast_one_treats_already_known_as_success() {
        node(StubRpc(Err(RpcError::answered(Some(-27), "Confirmed"))))
            .broadcast_one("aa")
            .await
            .unwrap();
    }

    /// #516: a JSON-RPC error answer is a rejection; a connection that never opened delivered
    /// nothing; anything else (timeout, dropped connection) may have landed.
    #[tokio::test]
    async fn single_tx_failures_are_classified_from_the_rpc_error() {
        let cases = [
            (
                RpcError::answered(Some(-26), "insufficient fee"),
                FailureKind::Rejected,
            ),
            (
                RpcError::not_connected("bitcoin rpc send failed: tcp connect error"),
                FailureKind::NotDelivered,
            ),
            (
                RpcError::unknown("bitcoin rpc send failed: operation timed out"),
                FailureKind::Ambiguous,
            ),
        ];
        for (rpc_error, expected) in cases {
            let message = rpc_error.message.clone();
            let e = node(StubRpc(Err(rpc_error)))
                .broadcast_one("aa")
                .await
                .unwrap_err();
            assert_eq!((e.source_name, e.kind), (SOURCE, expected), "{message}");
            assert_eq!(e.message, message);
        }
    }
}
