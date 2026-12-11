use std::sync::Arc;

use crate::db::CalendarRepository;
use crate::providers::keyring_store::KeyringTokenStore;
use crate::providers::oauth::OAuthManager;
use crate::sync::store::{SyncEventEmitter, SyncStore};
use crate::sync::SyncCoordinator;

/// Shared Tauri application state accessed by commands and background workers.
pub struct AppState {
    pub repo: Arc<CalendarRepository>,
    pub sync_store: Arc<dyn SyncStore>,
    pub token_store: Arc<KeyringTokenStore>,
    pub oauth_manager: Arc<OAuthManager>,
    pub sync_coordinator: Arc<SyncCoordinator>,
    pub emitter: Arc<dyn SyncEventEmitter>,
}
