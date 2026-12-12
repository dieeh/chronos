#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod commands;
pub mod db;
pub mod ics;
pub mod models;
pub mod os;
pub mod providers;
pub mod state;
pub mod sync;
pub mod sync_adapter;

use std::sync::Arc;

use tauri::Manager;
use tracing_subscriber::EnvFilter;

use crate::db::CalendarRepository;
use crate::providers::keyring_store::KeyringTokenStore;
use crate::providers::oauth::OAuthManager;
use crate::state::AppState;
use crate::sync::store::{SyncEventEmitter, SyncStore};
use crate::sync::SyncCoordinator;
use crate::sync_adapter::{RepoSyncStore, TauriSyncEventEmitter};

fn load_dotenv_files() {
    let _ = dotenvy::dotenv();

    let has_google = std::env::var("GOOGLE_CLIENT_ID")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_microsoft = std::env::var("MICROSOFT_CLIENT_ID")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);

    if !has_google && !has_microsoft {
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(exe_dir) = exe_path.parent() {
                let exe_env = exe_dir.join(".env");
                if exe_env.is_file() {
                    let _ = dotenvy::from_path(exe_env);
                }
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    load_dotenv_files();

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("calendar_x86_lib=info,warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .try_init();

    let google_configured = std::env::var("GOOGLE_CLIENT_ID")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let microsoft_configured = std::env::var("MICROSOFT_CLIENT_ID")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    tracing::info!(
        google_configured,
        microsoft_configured,
        "Chronos OAuth configuration status"
    );

    if let Err(err) = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            os::show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("chronos"));
            std::fs::create_dir_all(&app_data_dir)?;
            let db_path = app_data_dir.join("chronos.db");

            let repo = Arc::new(
                CalendarRepository::open(&db_path)
                    .map_err(|err| std::io::Error::other(err.to_string()))?,
            );
            os::restrict_data_dir_permissions(&app_data_dir);
            let sync_store: Arc<dyn SyncStore> = Arc::new(RepoSyncStore::new(repo.clone()));
            let token_store = Arc::new(KeyringTokenStore::new());
            let oauth_manager = Arc::new(OAuthManager::from_env());
            let emitter: Arc<dyn SyncEventEmitter> =
                Arc::new(TauriSyncEventEmitter::new(app.handle().clone()));
            let sync_coordinator = Arc::new(SyncCoordinator::new(
                sync_store.clone(),
                token_store.clone(),
                oauth_manager.clone(),
                emitter.clone(),
            ));

            app.manage(AppState {
                repo: repo.clone(),
                sync_store,
                token_store,
                oauth_manager,
                sync_coordinator: sync_coordinator.clone(),
                emitter,
            });

            if let Some(main_window) = app.get_webview_window("main") {
                os::apply_window_effects(&main_window);
                os::setup_close_to_tray(&main_window);

                let start_minimized = std::env::args().any(|arg| arg == "--minimized");
                if start_minimized {
                    let _ = main_window.hide();
                }
            }

            let tray_coordinator = sync_coordinator.clone();
            if let Err(err) = os::setup_system_tray(app.handle(), move || {
                let coordinator = tray_coordinator.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(sync_err) = coordinator.sync_now(None).await {
                        tracing::warn!(error = %sync_err, "Tray-triggered sync failed");
                    }
                });
            }) {
                tracing::warn!(error = %err, "Failed to initialize system tray");
            }

            if let Ok(settings) = repo.get_settings() {
                os::sync_autostart_on_startup(app.handle(), settings.autostart_enabled);
            }

            os::spawn_reminder_worker(app.handle().clone(), repo);
            crate::sync::spawn_periodic_sync(sync_coordinator);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_accounts,
            commands::start_oauth_flow,
            commands::disconnect_account,
            commands::list_calendars,
            commands::create_local_calendar,
            commands::update_calendar,
            commands::delete_local_calendar,
            commands::list_events_in_range,
            commands::get_event,
            commands::create_event,
            commands::update_event,
            commands::upsert_event_across_calendars,
            commands::update_recurring_event,
            commands::delete_recurring_event,
            commands::restore_events_snapshot,
            commands::delete_event,
            commands::search_events,
            commands::get_sync_status,
            commands::trigger_sync,
            commands::list_sync_outbox,
            commands::import_ics_file,
            commands::import_ics_content,
            commands::export_calendar_ics,
            commands::export_event_ics,
            commands::get_app_settings,
            commands::update_app_settings,
            commands::open_external_url,
        ])
        .run(tauri::generate_context!())
    {
        tracing::error!(error = %err, "Error while running Chronos Tauri application");
    }
}
