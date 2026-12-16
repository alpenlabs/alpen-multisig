//! Load `.env` at startup.
//!
//! Every build loads the first `.env` found in the working directory or its parent folders
//! (`npm run tauri dev` starts in `desktop-app/src-tauri`, so it finds `desktop-app/.env`).
//! Do not look up `.env` by a compile-time path such as `CARGO_MANIFEST_DIR`: it embeds the
//! build folder in the binary and breaks reproducible builds (see
//! docs/external/reproducible-builds.md).

/// Load the first `.env` found in the process CWD or its parent folders.
pub fn load_dotenv_files() {
    let _ = dotenvy::dotenv();
}

#[cfg(test)]
mod tests {
    // Use the shared env lock from broadcast_env to prevent concurrent env-var races.
    use crate::infrastructure::broadcast_env::ENV_TEST_LOCK;

    fn restore_var(key: &str, previous: Option<String>) {
        match previous {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }

    /// Variables already set (for example `LEDGER_SPECULOS_URL` from the shell) win over `.env`.
    #[test]
    fn dotenvy_does_not_overwrite_existing_vars() {
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("alpen-env-loader-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tempdir");
        let first = dir.join("first.env");
        let second = dir.join("second.env");
        std::fs::write(
            &first,
            "ALPEN_ENV_LOADER_FOO=first\nALPEN_ENV_LOADER_BAR=first\n",
        )
        .expect("write first");
        std::fs::write(&second, "ALPEN_ENV_LOADER_FOO=second\n").expect("write second");

        let foo_prev = std::env::var("ALPEN_ENV_LOADER_FOO").ok();
        let bar_prev = std::env::var("ALPEN_ENV_LOADER_BAR").ok();
        std::env::remove_var("ALPEN_ENV_LOADER_FOO");
        std::env::remove_var("ALPEN_ENV_LOADER_BAR");

        let _ = dotenvy::from_path(&first);
        let _ = dotenvy::from_path(&second);

        assert_eq!(std::env::var("ALPEN_ENV_LOADER_FOO").expect("foo"), "first");
        assert_eq!(std::env::var("ALPEN_ENV_LOADER_BAR").expect("bar"), "first");

        restore_var("ALPEN_ENV_LOADER_FOO", foo_prev);
        restore_var("ALPEN_ENV_LOADER_BAR", bar_prev);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Verifies `desktop-app/.env` (when present) supplies broadcast configuration.
    #[test]
    fn project_dotenv_supports_broadcast_env_load() {
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = match manifest_dir.parent().map(|parent| parent.join(".env")) {
            Some(p) if p.is_file() => p,
            _ => return,
        };

        const TEST_MNEMONIC: &str =
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

        let keys = ["BITCOIN_NETWORK", "BITCOIN_MAGIC_BYTES_HEX"];
        let saved: Vec<_> = keys.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for key in keys {
            std::env::remove_var(key);
        }

        let _ = dotenvy::from_path(&path);

        let session = crate::application::wallet_session::WalletSession::empty();
        tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(session.init_from_mnemonic(
                TEST_MNEMONIC,
                None,
                bdk_wallet::bitcoin::Network::Regtest,
            ))
            .expect("session init for broadcast env smoke test");
        let node_config = crate::infrastructure::node_config_store::NodeConfig::default();
        let result =
            crate::infrastructure::broadcast_env::load_broadcast_env(&session, &node_config);

        for (key, prev) in saved {
            restore_var(key, prev);
        }

        assert!(
            result.is_ok(),
            "load_broadcast_env failed after loading {}: {}",
            path.display(),
            result.err().map(|e| e.to_string()).unwrap_or_default()
        );
    }
}
