pub(super) mod electrum;

pub use electrum::Broadcast;

use std::{
    process::{Child, Command},
    sync::{Arc, RwLock},
    time::Duration,
};

use alpen_multisig_e2e_tests::test_harness::AsmTestHarness;
use axum::{routing::post, Json, Router};
use desktop_app::infrastructure::node_config_store::{ConnectionMode, NodeConfig};
use serde_json::{json, Value};
use strata_asm_worker::AnchorStateStore;
use tokio::net::TcpListener;

pub async fn nodes(
    harness: &AsmTestHarness,
) -> (
    Arc<RwLock<NodeConfig>>,
    tokio::sync::mpsc::UnboundedReceiver<Broadcast>,
) {
    let context = harness.context.clone();
    let router = Router::new().route(
        "/",
        post(move |Json(request): Json<Value>| {
            assert_eq!(request["method"], "strata_asm_getStatus");
            let anchor = context.get_latest_anchor_state().unwrap().unwrap();

            async move {
                Json(json!({"jsonrpc":"2.0", "id":request["id"], "result":{"cur_state":anchor}}))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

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
        custom_strata_rpc_url: Some(format!("http://{address}")),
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
