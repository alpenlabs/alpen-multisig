#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use tauri::Manager;

fn main() {
    desktop_app::infrastructure::env_loader::load_dotenv_files();
    // On macOS, hidapi ties its device watcher to the run loop of the thread that first opens it
    // and keeps it for the life of the process. Ledger calls run on Tokio blocking threads, which
    // exit when idle; a watcher left on such a thread crashes the next USB access. Opening hidapi
    // here ties it to the main thread, which lives as long as the app.
    #[cfg(target_os = "macos")]
    let _ = ledger_transport_hid::hidapi::HidApi::new();
    commands::invoke::attach_invoke_handlers(tauri::Builder::default())
        .manage(commands::system::DroppedFilesState::default())
        // Native file drops carry the dropped paths; record them so `read_dropped_json` can
        // read back only what the user actually dropped (#606).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                window
                    .state::<commands::system::DroppedFilesState>()
                    .record(paths);
            }
        })
        .setup(|app| {
            use desktop_app::application::fee_estimation::FeeCacheState;
            use desktop_app::application::wallet_session::WalletSession;
            use desktop_app::infrastructure::admin_wallet::EnvelopeKeyCache;
            use desktop_app::infrastructure::node_config_store::{
                load_node_config, NodeConfigState,
            };
            use std::sync::{Arc, RwLock};

            let config = load_node_config(app.handle());
            let node_config_arc = Arc::new(RwLock::new(config));
            let wallet_session = WalletSession::with_node_config(Arc::clone(&node_config_arc));
            // Settle wallet sends, fee bumps and commits without a definitive answer.
            commands::admin_wallet::spawn_settle_loop(
                wallet_session.clone(),
                Arc::clone(&node_config_arc),
            );
            app.manage(
                desktop_app::application::payout_admin::PayoutAdminState::new(
                    node_config_arc.clone(),
                    wallet_session.clone(),
                    app.path().app_data_dir().ok(),
                ),
            );
            app.manage(NodeConfigState(node_config_arc));
            app.manage(wallet_session);
            // Fee cache (M2): survives across fee_rates_estimate calls; estimators
            // are rebuilt per call from the current node config.
            app.manage(FeeCacheState::default());
            // Ephemeral envelope keypairs cached per payload so the commit address the signer
            // confirms on a hardware wallet matches the app preview (issue #382).
            app.manage(EnvelopeKeyCache::default());
            // Long-lived arboard owner so Linux/X11 pastes survive without a clipboard
            // manager (Lubuntu/LXQt — issue #428).
            app.manage(commands::system::ClipboardState::default());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
