use std::sync::Arc;

use tauri::Emitter;

use crate::db::CalendarRepository;
use crate::models::{
    Account, AccountStatus, AppResult, AppSettings, AuthCompletedPayload, Calendar, CalendarEvent,
    EventsUpdatedPayload, SyncOutboxItem, SyncStatusChangedPayload, EVENT_AUTH_COMPLETED,
    EVENT_EVENTS_UPDATED, EVENT_SYNC_STATUS_CHANGED,
};
use crate::sync::store::{SyncEventEmitter, SyncStore};

/// Bridges `CalendarRepository` to the `SyncStore` trait required by OAuth and `SyncCoordinator`.
pub struct RepoSyncStore {
    repo: Arc<CalendarRepository>,
}

impl RepoSyncStore {
    pub fn new(repo: Arc<CalendarRepository>) -> Self {
        Self { repo }
    }
}

impl SyncStore for RepoSyncStore {
    fn list_accounts(&self) -> AppResult<Vec<Account>> {
        self.repo.list_accounts()
    }

    fn get_account(&self, account_id: &str) -> AppResult<Option<Account>> {
        self.repo.get_account(account_id)
    }

    fn upsert_account(&self, account: &Account) -> AppResult<()> {
        self.repo.upsert_account(account)
    }

    fn update_account_status(
        &self,
        account_id: &str,
        status: AccountStatus,
        last_sync_at: Option<String>,
        last_error: Option<String>,
    ) -> AppResult<()> {
        self.repo
            .update_account_status(account_id, status, last_sync_at, last_error)
    }

    fn list_calendars_for_account(&self, account_id: &str) -> AppResult<Vec<Calendar>> {
        self.repo.list_calendars_for_account(account_id)
    }

    fn upsert_remote_calendar(&self, calendar: &Calendar) -> AppResult<Calendar> {
        self.repo.upsert_remote_calendar(calendar)
    }

    fn update_calendar_sync_token(
        &self,
        calendar_id: &str,
        sync_token: Option<String>,
        etag: Option<String>,
    ) -> AppResult<()> {
        self.repo
            .update_calendar_sync_token(calendar_id, sync_token, etag)
    }

    fn get_event(&self, event_id: &str) -> AppResult<Option<CalendarEvent>> {
        self.repo.get_event(event_id)
    }

    fn find_event_by_remote_id(
        &self,
        account_id: &str,
        remote_id: &str,
    ) -> AppResult<Option<CalendarEvent>> {
        self.repo.find_event_by_remote_id(account_id, remote_id)
    }

    fn upsert_remote_event(&self, event: &CalendarEvent) -> AppResult<CalendarEvent> {
        self.repo.upsert_remote_event(event)
    }

    fn mark_event_synced(
        &self,
        event_id: &str,
        remote_id: Option<String>,
        etag: Option<String>,
        remote_updated_at: Option<String>,
    ) -> AppResult<()> {
        self.repo
            .mark_event_synced(event_id, remote_id, etag, remote_updated_at)
    }

    fn clear_event_remote_id(&self, event_id: &str) -> AppResult<()> {
        self.repo.clear_event_remote_id(event_id)
    }

    fn soft_delete_by_remote_id(
        &self,
        account_id: &str,
        remote_id: &str,
    ) -> AppResult<Option<String>> {
        self.repo.soft_delete_by_remote_id(account_id, remote_id)
    }

    fn list_pending_outbox(&self, account_id: Option<&str>) -> AppResult<Vec<SyncOutboxItem>> {
        self.repo.list_pending_outbox(account_id)
    }

    fn count_pending_outbox(&self) -> AppResult<usize> {
        self.repo.count_pending_outbox()
    }

    fn mark_outbox_done(&self, outbox_id: &str) -> AppResult<()> {
        self.repo.mark_outbox_done(outbox_id)
    }

    fn mark_outbox_retry(
        &self,
        outbox_id: &str,
        error: &str,
        next_retry_at: &str,
    ) -> AppResult<()> {
        self.repo.mark_outbox_retry(outbox_id, error, next_retry_at)
    }

    fn get_settings(&self) -> AppResult<AppSettings> {
        self.repo.get_settings()
    }
}

/// Bridges `tauri::AppHandle` to `SyncEventEmitter` so background sync & auth notify the React UI.
pub struct TauriSyncEventEmitter {
    app: tauri::AppHandle,
}

impl TauriSyncEventEmitter {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl SyncEventEmitter for TauriSyncEventEmitter {
    fn emit_events_updated(&self, payload: EventsUpdatedPayload) {
        if let Err(err) = self.app.emit(EVENT_EVENTS_UPDATED, payload) {
            tracing::warn!(error = %err, "Failed to emit events-updated");
        }
    }

    fn emit_sync_status(&self, payload: SyncStatusChangedPayload) {
        if let Err(err) = self.app.emit(EVENT_SYNC_STATUS_CHANGED, payload) {
            tracing::warn!(error = %err, "Failed to emit sync-status-changed");
        }
    }

    fn emit_auth_completed(&self, payload: AuthCompletedPayload) {
        if let Err(err) = self.app.emit(EVENT_AUTH_COMPLETED, payload) {
            tracing::warn!(error = %err, "Failed to emit auth-completed");
        }
    }
}
