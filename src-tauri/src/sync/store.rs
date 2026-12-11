use crate::models::*;

/// Storage abstraction used by OAuth and the bidirectional sync coordinator.
///
/// Implementations live in the persistence layer (`crate::db`) and in test mocks.
pub trait SyncStore: Send + Sync {
    /// Lists all configured accounts (including local).
    fn list_accounts(&self) -> AppResult<Vec<Account>>;

    /// Fetches a single account by ID.
    fn get_account(&self, account_id: &str) -> AppResult<Option<Account>>;

    /// Inserts or updates an account record.
    fn upsert_account(&self, account: &Account) -> AppResult<()>;

    /// Updates account sync status, last sync timestamp, and optional error message.
    fn update_account_status(
        &self,
        account_id: &str,
        status: AccountStatus,
        last_sync_at: Option<String>,
        last_error: Option<String>,
    ) -> AppResult<()>;

    /// Lists all calendars belonging to a specific account.
    fn list_calendars_for_account(&self, account_id: &str) -> AppResult<Vec<Calendar>>;

    /// Inserts or updates a remote calendar while preserving local visibility preferences.
    fn upsert_remote_calendar(&self, calendar: &Calendar) -> AppResult<Calendar>;

    /// Persists the incremental sync token (or delta link) and ETag for a calendar.
    fn update_calendar_sync_token(
        &self,
        calendar_id: &str,
        sync_token: Option<String>,
        etag: Option<String>,
    ) -> AppResult<()>;

    /// Fetches a single event by its local ID.
    fn get_event(&self, event_id: &str) -> AppResult<Option<CalendarEvent>>;

    /// Finds an event by `(account_id, remote_id)`.
    fn find_event_by_remote_id(
        &self,
        account_id: &str,
        remote_id: &str,
    ) -> AppResult<Option<CalendarEvent>>;

    /// Inserts or updates an event pulled from a remote provider.
    fn upsert_remote_event(&self, event: &CalendarEvent) -> AppResult<CalendarEvent>;

    /// Marks an event as `Synced` and records its remote metadata.
    fn mark_event_synced(
        &self,
        event_id: &str,
        remote_id: Option<String>,
        etag: Option<String>,
        remote_updated_at: Option<String>,
    ) -> AppResult<()>;

    /// Clears a stale or malformed `remote_id`/`etag` on an event so sync can recreate it.
    fn clear_event_remote_id(&self, event_id: &str) -> AppResult<()>;

    /// Soft-deletes a local event matching `(account_id, remote_id)` and returns its local ID.
    fn soft_delete_by_remote_id(
        &self,
        account_id: &str,
        remote_id: &str,
    ) -> AppResult<Option<String>>;

    /// Lists pending outbox mutations, optionally filtered by account ID.
    fn list_pending_outbox(&self, account_id: Option<&str>) -> AppResult<Vec<SyncOutboxItem>>;

    /// Counts remaining pending items in the sync outbox.
    fn count_pending_outbox(&self) -> AppResult<usize>;

    /// Removes or marks an outbox item as completed after a successful push.
    fn mark_outbox_done(&self, outbox_id: &str) -> AppResult<()>;

    /// Records a transient failure on an outbox item and schedules its next retry.
    fn mark_outbox_retry(
        &self,
        outbox_id: &str,
        error: &str,
        next_retry_at: &str,
    ) -> AppResult<()>;

    /// Reads application settings including conflict resolution strategy and sync interval.
    fn get_settings(&self) -> AppResult<AppSettings>;
}

/// Event emitter abstraction for notifying the UI of sync and auth state changes.
pub trait SyncEventEmitter: Send + Sync {
    /// Emits `events-updated` when remote changes are applied locally.
    fn emit_events_updated(&self, payload: EventsUpdatedPayload);

    /// Emits `sync-status-changed` on sync state transitions.
    fn emit_sync_status(&self, payload: SyncStatusChangedPayload);

    /// Emits `auth-completed` when an OAuth2 PKCE flow finishes.
    fn emit_auth_completed(&self, payload: AuthCompletedPayload);
}

/// No-op emitter useful for headless contexts and unit tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopSyncEventEmitter;

impl SyncEventEmitter for NoopSyncEventEmitter {
    fn emit_events_updated(&self, _payload: EventsUpdatedPayload) {}

    fn emit_sync_status(&self, _payload: SyncStatusChangedPayload) {}

    fn emit_auth_completed(&self, _payload: AuthCompletedPayload) {}
}
