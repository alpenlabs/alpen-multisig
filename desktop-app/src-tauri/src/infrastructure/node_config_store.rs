use std::sync::{Arc, RwLock};

use bdk_electrum::electrum_client::{Client, ConfigBuilder, Error as ElectrumError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::config::{
    LOCAL_BTC_RPC_PASS, LOCAL_BTC_RPC_URL, LOCAL_BTC_RPC_USER, LOCAL_ELECTRUM_URL,
    LOCAL_STRATA_RPC_URL, TRUSTED_BTC_RPC_URL, TRUSTED_ELECTRUM_URL, TRUSTED_STRATA_RPC_URL,
};

const CONFIG_FILE: &str = "node-config.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionMode {
    #[default]
    Local,
    Trusted,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NodeConfig {
    #[serde(default)]
    pub mode: ConnectionMode,
    pub custom_strata_rpc_url: Option<String>,
    pub custom_btc_rpc_url: Option<String>,
    pub custom_btc_rpc_user: Option<String>,
    pub custom_btc_rpc_pass: Option<String>,
    /// Electrum indexer URL for wallet sync (R2.3). `#[serde(default)]` keeps
    /// pre-R2.3 `node-config.json` files loading without error.
    #[serde(default)]
    pub custom_electrum_url: Option<String>,
    /// Orchestrator backend URL override, applied by the frontend on top of
    /// `VITE_ORCHESTRATOR_BASE_URL`. Not used by any Rust-side resolution.
    #[serde(default)]
    pub custom_orchestrator_url: Option<String>,
    #[serde(default)]
    pub payout_signers_path: Option<std::path::PathBuf>,
}

impl NodeConfig {
    pub fn strata_rpc_url(&self) -> &str {
        match &self.mode {
            ConnectionMode::Local => LOCAL_STRATA_RPC_URL,
            ConnectionMode::Trusted => TRUSTED_STRATA_RPC_URL,
            ConnectionMode::Custom => self
                .custom_strata_rpc_url
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(LOCAL_STRATA_RPC_URL),
        }
    }

    /// The Custom Bitcoin RPC URL, or `None` when left empty — Custom then means the local node.
    fn custom_btc_rpc_url(&self) -> Option<&str> {
        self.custom_btc_rpc_url.as_deref().filter(|s| !s.is_empty())
    }

    pub fn btc_rpc_url(&self) -> &str {
        match &self.mode {
            ConnectionMode::Local => LOCAL_BTC_RPC_URL,
            ConnectionMode::Trusted => TRUSTED_BTC_RPC_URL,
            ConnectionMode::Custom => self.custom_btc_rpc_url().unwrap_or(LOCAL_BTC_RPC_URL),
        }
    }

    /// Electrum indexer URL for the Admin Wallet sync read path (R2.3) — same
    /// Local / Trusted / Custom resolution as `btc_rpc_url`.
    pub fn electrum_url(&self) -> &str {
        match &self.mode {
            ConnectionMode::Local => LOCAL_ELECTRUM_URL,
            ConnectionMode::Trusted => TRUSTED_ELECTRUM_URL,
            ConnectionMode::Custom => self
                .custom_electrum_url
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(LOCAL_ELECTRUM_URL),
        }
    }

    // Credentials follow the URL (#632): a Custom config without a Bitcoin RPC URL talks to the
    // local node, so it authenticates as the local node does. A custom node only ever gets its own.
    pub fn btc_rpc_user(&self) -> &str {
        match &self.mode {
            ConnectionMode::Local => LOCAL_BTC_RPC_USER,
            ConnectionMode::Trusted => "",
            ConnectionMode::Custom if self.custom_btc_rpc_url().is_none() => LOCAL_BTC_RPC_USER,
            ConnectionMode::Custom => self.custom_btc_rpc_user.as_deref().unwrap_or_default(),
        }
    }

    pub fn btc_rpc_pass(&self) -> &str {
        match &self.mode {
            ConnectionMode::Local => LOCAL_BTC_RPC_PASS,
            ConnectionMode::Trusted => "",
            ConnectionMode::Custom if self.custom_btc_rpc_url().is_none() => LOCAL_BTC_RPC_PASS,
            ConnectionMode::Custom => self.custom_btc_rpc_pass.as_deref().unwrap_or_default(),
        }
    }
}

/// Validate the original authority supplied to the Electrum client and return its socket address.
pub fn validate_electrum_url(url: &str) -> Result<&str, &'static str> {
    const INVALID_URL: &str =
        "Invalid Electrum URL. Use ssl://host:port for remote servers or tcp://host:port for loopback.";

    let (scheme, address) = url.split_once("://").ok_or(INVALID_URL)?;
    let (host, port) = address.rsplit_once(':').ok_or(INVALID_URL)?;

    if !port.bytes().all(|digit| digit.is_ascii_digit()) || port.parse::<u16>().is_err() {
        return Err(INVALID_URL);
    }

    let loopback =
        matches!(host, "127.0.0.1" | "::1" | "[::1]") || host.eq_ignore_ascii_case("localhost");
    let hostname = host.strip_suffix('.').unwrap_or(host);
    let valid_hostname = hostname.len() <= 253
        && hostname.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });

    match scheme {
        "tcp" if loopback => Ok(address),
        "ssl"
            if loopback || valid_hostname || address.parse::<std::net::SocketAddrV6>().is_ok() =>
        {
            Ok(address)
        }
        _ => Err(INVALID_URL),
    }
}

pub(crate) fn connect_electrum(url: &str) -> Result<Client, ElectrumError> {
    validate_electrum_url(url).map_err(|message| ElectrumError::Message(message.to_owned()))?;

    let config = ConfigBuilder::new()
        .timeout(Some(std::time::Duration::from_secs(30)))
        .retry(0)
        .build();

    Client::from_config(url, config)
}

pub struct NodeConfigState(pub Arc<RwLock<NodeConfig>>);

pub fn load_node_config(app: &AppHandle) -> NodeConfig {
    let config_dir = match app.path().app_config_dir() {
        Ok(dir) => dir,
        Err(_) => return NodeConfig::default(),
    };
    let path = config_dir.join(CONFIG_FILE);
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return NodeConfig::default();
    };
    serde_json::from_str(&contents).unwrap_or_default()
}

pub fn save_node_config(app: &AppHandle, config: &NodeConfig) -> Result<(), String> {
    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("failed to resolve app config dir: {e}"))?;
    std::fs::create_dir_all(&config_dir)
        .map_err(|e| format!("failed to create config dir: {e}"))?;
    let path = config_dir.join(CONFIG_FILE);
    let json = serde_json::to_string_pretty(config)
        .map_err(|e| format!("failed to serialize config: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("failed to write config: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn electrum_transport_accepts_loopback_tcp_and_remote_tls() {
        const ALLOWED: &[&str] = &[
            LOCAL_ELECTRUM_URL,
            "tcp://::1:50001",
            "tcp://[::1]:50001",
            "tcp://LOCALHOST:50001",
            TRUSTED_ELECTRUM_URL,
            "ssl://[2001:db8::1]:50002",
        ];

        for url in ALLOWED {
            assert!(validate_electrum_url(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn electrum_transport_rejects_remote_tcp_and_malformed_urls() {
        const REJECTED: &[&str] = &[
            "",
            "garbage",
            "http://localhost:50001",
            "tcp://my-electrs:50001",
            "tcp://localhost.example:50001",
            "tcp://127.0.0.2:50001",
            "tcp://[::2]:50001",
            "ssl://:50002",
            "ssl://server",
            "ssl://server:",
            "ssl://server:65536",
            "ssl://[::1:50002",
            "ssl://server:50002/path",
            "ssl://user@server:50002",
        ];

        for url in REJECTED {
            assert!(
                validate_electrum_url(url).unwrap_err().contains("ssl://"),
                "{url}"
            );
        }
    }

    #[test]
    fn old_payout_settings_preserve_the_signer_file_and_rpc() {
        let config: NodeConfig = serde_json::from_value(serde_json::json!({
            "mode": "custom",
            "customStrataRpcUrl": "http://localhost:8081",
            "payoutParamsPath": "params.toml",
            "payoutSignersPath": "signers.toml"
        }))
        .unwrap();
        assert_eq!(config.strata_rpc_url(), "http://localhost:8081");
        assert_eq!(
            config.payout_signers_path.as_deref(),
            Some(std::path::Path::new("signers.toml"))
        );
    }

    #[test]
    fn local_mode_returns_localhost_urls_and_credentials() {
        let cfg = NodeConfig::default();
        assert_eq!(cfg.strata_rpc_url(), LOCAL_STRATA_RPC_URL);
        assert_eq!(cfg.btc_rpc_url(), LOCAL_BTC_RPC_URL);
        assert_eq!(cfg.btc_rpc_user(), LOCAL_BTC_RPC_USER);
        assert_eq!(cfg.btc_rpc_pass(), LOCAL_BTC_RPC_PASS);
        assert_eq!(cfg.electrum_url(), LOCAL_ELECTRUM_URL);
    }

    #[test]
    fn trusted_mode_returns_stratabtc_urls() {
        let cfg = NodeConfig {
            mode: ConnectionMode::Trusted,
            ..Default::default()
        };
        assert_eq!(cfg.strata_rpc_url(), TRUSTED_STRATA_RPC_URL);
        assert_eq!(cfg.btc_rpc_url(), TRUSTED_BTC_RPC_URL);
        assert_eq!(cfg.electrum_url(), TRUSTED_ELECTRUM_URL);
    }

    #[test]
    fn custom_mode_returns_custom_urls() {
        let cfg = NodeConfig {
            mode: ConnectionMode::Custom,
            custom_strata_rpc_url: Some("http://my-strata:9090".to_string()),
            custom_btc_rpc_url: Some("http://my-btc:8080".to_string()),
            custom_electrum_url: Some("ssl://my-electrs:50001".to_string()),
            ..Default::default()
        };
        assert_eq!(cfg.strata_rpc_url(), "http://my-strata:9090");
        assert_eq!(cfg.btc_rpc_url(), "http://my-btc:8080");
        assert_eq!(cfg.electrum_url(), "ssl://my-electrs:50001");
    }

    #[test]
    fn custom_mode_falls_back_to_local_when_urls_empty() {
        let cfg = NodeConfig {
            mode: ConnectionMode::Custom,
            ..Default::default()
        };
        assert_eq!(cfg.strata_rpc_url(), LOCAL_STRATA_RPC_URL);
        assert_eq!(cfg.btc_rpc_url(), LOCAL_BTC_RPC_URL);
        assert_eq!(cfg.electrum_url(), LOCAL_ELECTRUM_URL);
    }

    #[test]
    fn custom_mode_without_btc_url_uses_local_credentials() {
        // #632: an empty Custom config targeted the local node with empty credentials → 401.
        for empty in [None, Some(String::new())] {
            let cfg = NodeConfig {
                mode: ConnectionMode::Custom,
                custom_btc_rpc_url: empty.clone(),
                custom_btc_rpc_user: empty.clone(),
                custom_btc_rpc_pass: empty,
                ..Default::default()
            };
            assert_eq!(cfg.btc_rpc_url(), LOCAL_BTC_RPC_URL);
            assert_eq!(cfg.btc_rpc_user(), LOCAL_BTC_RPC_USER);
            assert_eq!(cfg.btc_rpc_pass(), LOCAL_BTC_RPC_PASS);
        }
    }

    #[test]
    fn custom_mode_with_btc_url_uses_its_own_credentials() {
        let cfg = NodeConfig {
            mode: ConnectionMode::Custom,
            custom_btc_rpc_url: Some("http://my-btc:8080".to_string()),
            custom_btc_rpc_user: Some("u".to_string()),
            custom_btc_rpc_pass: Some("p".to_string()),
            ..Default::default()
        };
        assert_eq!(cfg.btc_rpc_user(), "u");
        assert_eq!(cfg.btc_rpc_pass(), "p");

        // A custom node is never sent the local node's credentials, even when its own are blank.
        let without_credentials = NodeConfig {
            custom_btc_rpc_user: None,
            custom_btc_rpc_pass: None,
            ..cfg
        };
        assert_eq!(without_credentials.btc_rpc_user(), "");
        assert_eq!(without_credentials.btc_rpc_pass(), "");
    }

    #[test]
    fn pre_r2_3_node_config_json_loads_without_electrum_field() {
        // Persisted node-config.json written before R2.3 has no customElectrumUrl key.
        let legacy_json = r#"{
            "mode": "custom",
            "customStrataRpcUrl": "http://my-strata:9090",
            "customBtcRpcUrl": "http://my-btc:8080",
            "customBtcRpcUser": "u",
            "customBtcRpcPass": "p"
        }"#;
        let cfg: NodeConfig = serde_json::from_str(legacy_json).expect("legacy config must load");
        assert_eq!(cfg.custom_electrum_url, None);
        assert_eq!(
            cfg.electrum_url(),
            LOCAL_ELECTRUM_URL,
            "custom mode without an Electrum URL must fall back to the local electrs"
        );
    }
}
