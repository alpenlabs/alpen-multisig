pub(super) mod electrum;

pub use electrum::Broadcast;

use std::{
    process::{Child, Command},
    sync::{Arc, RwLock},
    time::Duration,
};

use alpen_multisig_e2e_tests::test_harness::AsmTestHarness;
use axum::{routing::post, Json, Router};
use bitcoind_async_client::traits::Reader;
use desktop_app::infrastructure::node_config_store::{ConnectionMode, NodeConfig};
use serde_json::{json, Value};
use strata_asm_worker::AnchorStateStore;
use strata_btc_types::BlockHashExt;
use strata_identifiers::L1BlockCommitment;
use tokio::net::TcpListener;

/// Serve the worker's states. Without old states, `strata_asm_getAnchorState` always answers
/// `null`, like a node whose operator deleted them.
pub async fn asm_node(harness: &AsmTestHarness, keeps_old_states: bool) -> String {
    let context = harness.context.clone();
    let router = Router::new().route(
        "/",
        post(move |Json(request): Json<Value>| {
            let context = context.clone();

            async move {
                let result = match request["method"].as_str().unwrap() {
                    "strata_asm_getStatus" => {
                        json!({"cur_state":context.get_latest_anchor_state().unwrap()})
                    }
                    "strata_asm_getAnchorState" if !keeps_old_states => Value::Null,
                    "strata_asm_getAnchorState" => {
                        let hash = serde_json::from_value(request["params"][0].clone()).unwrap();
                        let height = context.client.get_block_height(&hash).await.unwrap();
                        let block = L1BlockCommitment::new(
                            height.try_into().unwrap(),
                            hash.to_l1_block_id(),
                        );

                        json!(context.get_anchor_state(&block).ok())
                    }
                    method => panic!("unexpected {method}"),
                };

                Json(json!({"jsonrpc":"2.0", "id":request["id"], "result":result}))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    format!("http://{address}")
}

pub async fn nodes(
    harness: &AsmTestHarness,
) -> (
    Arc<RwLock<NodeConfig>>,
    tokio::sync::mpsc::UnboundedReceiver<Broadcast>,
) {
    let cookie = harness
        .bitcoind
        .params
        .get_cookie_values()
        .unwrap()
        .unwrap();
    let (electrum, broadcasts) =
        electrum::start(harness.client.clone(), harness.genesis_height).await;

    let config = Arc::new(RwLock::new(NodeConfig {
        mode: ConnectionMode::Custom,
        custom_strata_rpc_url: Some(asm_node(harness, true).await),
        custom_electrum_url: Some(electrum),
        custom_btc_rpc_url: Some(harness.bitcoind.rpc_url()),
        custom_btc_rpc_user: Some(cookie.user),
        custom_btc_rpc_pass: Some(cookie.password),
        ..Default::default()
    }));

    (config, broadcasts)
}

pub struct Coordinator {
    process: Child,
    pub url: String,
}

impl Coordinator {
    pub async fn start(config: &RwLock<NodeConfig>, database: &str) -> Self {
        let address = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let executable = std::env::current_exe().unwrap();
        let process = Command::new(
            executable
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("server"),
        )
        .env("SERVER_HOST", "127.0.0.1")
        .env("SERVER_PORT", address.port().to_string())
        .env("BITCOIN_NETWORK", "regtest")
        .env(
            "STRATA_ADMIN_STATE_RPC_URL",
            config.read().unwrap().strata_rpc_url(),
        )
        .env("PAYOUT_ELECTRUM_URL", config.read().unwrap().electrum_url())
        .env("PAYOUT_SIGNERS_PATH", "")
        .env("DATABASE_URL", database)
        .env("RUST_LOG", "error")
        .current_dir(std::env::temp_dir())
        .spawn()
        .expect("build the coordinator with cargo build -p orchestrator-be");
        let mut server = Self {
            process,
            url: format!("http://{address}/api/v1"),
        };

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                assert!(
                    server.process.try_wait().unwrap().is_none(),
                    "coordinator exited"
                );

                if reqwest::get(format!("{}/ready", server.url))
                    .await
                    .is_ok_and(|response| response.status().is_success())
                {
                    break;
                }

                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("coordinator failed to start");

        server
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
