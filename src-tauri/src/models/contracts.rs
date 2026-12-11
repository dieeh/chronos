use serde::{Deserialize, Serialize};
use thiserror::Error;

// ============================================================================
// Tauri Event Names (Single Source of Truth)
// ============================================================================

pub const EVENT_EVENTS_UPDATED: &str = "events-updated";
pub const EVENT_SYNC_STATUS_CHANGED: &str = "sync-status-changed";
pub const EVENT_AUTH_COMPLETED: &str = "auth-completed";
pub const EVENT_TRAY_QUICK_ADD: &str = "tray-quick-add";

// ============================================================================
// Application Error
// ============================================================================

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Database error: {0}")]
    Database(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Validation error: {0}")]
    Validation(String),
    #[error("Authentication error: {0}")]
    Auth(String),
    #[error("Network error: {0}")]
    Network(String),
    #[error("Sync error: {0}")]
    Sync(String),
    #[error("iCalendar error: {0}")]
    Ics(String),
    #[error("Credential storage error: {0}")]
    Keyring(String),
    #[error("OS integration error: {0}")]
    Os(String),
    #[error("Not implemented: {0}")]
    NotImplemented(String),
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Database(_) => "database",
            Self::NotFound(_) => "not_found",
            Self::Validation(_) => "validation",
            Self::Auth(_) => "auth",
            Self::Network(_) => "network",
            Self::Sync(_) => "sync",
            Self::Ics(_) => "ics",
            Self::Keyring(_) => "keyring",
            Self::Os(_) => "os",
            Self::NotImplemented(_) => "not_implemented",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SerializedAppError<'a> {
    code: &'a str,
    message: String,
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        SerializedAppError {
            code: self.code(),
            message: self.to_string(),
        }
        .serialize(serializer)
    }
}

pub type AppResult<T> = Result<T, AppError>;

// ============================================================================
// Core Enums
// ============================================================================

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProviderType {
    Google,
    Microsoft,
    Local,
}

impl ProviderType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Microsoft => "microsoft",
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AccountStatus {
    Connected,
    Syncing,
    AuthRequired,
    Error,
    Offline,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EventStatus {
    Confirmed,
    Tentative,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MeetingProvider {
    GoogleMeet,
    MicrosoftTeams,
    Zoom,
    Other,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EventSyncState {
    Synced,
    PendingCreate,
    PendingUpdate,
    PendingDelete,
    Conflict,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AttendeeStatus {
    NeedsAction,
    Accepted,
    Declined,
    Tentative,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ReminderMethod {
    Popup,
    Email,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OutboxOperation {
    Create,
    Update,
    Delete,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SyncStateKind {
    Idle,
    Syncing,
    Error,
    Offline,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConflictResolutionStrategy {
    LastWriteWins,
    PreferLocal,
    PreferRemote,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum DateFormat {
    #[default]
    #[serde(rename = "DD/MM/YYYY")]
    DdMmYyyy,
    #[serde(rename = "MM/DD/YYYY")]
    MmDdYyyy,
    #[serde(rename = "YYYY-MM-DD")]
    YyyyMmDd,
}

impl DateFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DdMmYyyy => "DD/MM/YYYY",
            Self::MmDdYyyy => "MM/DD/YYYY",
            Self::YyyyMmDd => "YYYY-MM-DD",
        }
    }
}

// ============================================================================
// Domain Models
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub provider: ProviderType,
    pub email: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub status: AccountStatus,
    pub last_sync_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    pub id: String,
    pub account_id: String,
    pub provider: ProviderType,
    pub remote_id: Option<String>,
    pub name: String,
    pub color: String,
    pub is_visible: bool,
    pub is_primary: bool,
    pub is_read_only: bool,
    pub timezone: Option<String>,
    pub sync_token: Option<String>,
    pub etag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Attendee {
    pub email: String,
    pub name: Option<String>,
    pub response_status: AttendeeStatus,
    pub is_organizer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub minutes_before: i32,
    pub method: ReminderMethod,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub calendar_id: String,
    pub account_id: String,
    pub remote_id: Option<String>,
    pub ical_uid: Option<String>,
    pub etag: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub start_utc: String,
    pub end_utc: String,
    pub original_timezone: Option<String>,
    pub is_all_day: bool,
    pub rrule: Option<String>,
    pub recurrence_id: Option<String>,
    pub exdates: Vec<String>,
    pub status: EventStatus,
    pub meeting_url: Option<String>,
    pub meeting_provider: Option<MeetingProvider>,
    pub attendees: Vec<Attendee>,
    pub reminders: Vec<Reminder>,
    pub color_override: Option<String>,
    #[serde(default)]
    pub linked_calendar_ids: Vec<String>,
    pub sync_state: EventSyncState,
    pub local_updated_at: String,
    pub remote_updated_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EventInput {
    pub calendar_id: String,
    #[serde(default)]
    pub target_calendar_ids: Vec<String>,
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub start_utc: String,
    pub end_utc: String,
    pub original_timezone: Option<String>,
    pub is_all_day: bool,
    pub rrule: Option<String>,
    pub meeting_url: Option<String>,
    pub attendees: Vec<Attendee>,
    pub reminders: Vec<Reminder>,
    pub color_override: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutboxItem {
    pub id: String,
    pub account_id: String,
    pub calendar_id: String,
    pub event_id: String,
    #[serde(default)]
    pub remote_id: Option<String>,
    pub operation: OutboxOperation,
    pub payload_json: String,
    pub attempts: i32,
    pub max_attempts: i32,
    pub last_error: Option<String>,
    pub next_retry_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub state: SyncStateKind,
    pub pending_outbox_count: usize,
    pub last_sync_at: Option<String>,
    pub active_account_id: Option<String>,
    pub message: Option<String>,
}

impl Default for SyncStatus {
    fn default() -> Self {
        Self {
            state: SyncStateKind::Idle,
            pending_outbox_count: 0,
            last_sync_at: None,
            active_account_id: None,
            message: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub conflict_strategy: ConflictResolutionStrategy,
    pub autostart_enabled: bool,
    pub default_calendar_id: Option<String>,
    pub sync_interval_secs: u64,
    pub default_reminder_minutes: i32,
    pub week_starts_on: u8,
    pub use_24h_time: bool,
    #[serde(default)]
    pub date_format: DateFormat,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            conflict_strategy: ConflictResolutionStrategy::LastWriteWins,
            autostart_enabled: false,
            default_calendar_id: Some("cal-local-personal".to_string()),
            sync_interval_secs: 300,
            default_reminder_minutes: 15,
            week_starts_on: 1,
            use_24h_time: true,
            date_format: DateFormat::DdMmYyyy,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarUpdateInput {
    pub name: Option<String>,
    pub color: Option<String>,
    pub is_visible: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateLocalCalendarInput {
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IcsImportResult {
    pub imported_count: usize,
    pub skipped_count: usize,
    pub calendar_id: String,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStartResult {
    pub provider: ProviderType,
    pub auth_url: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchEventsQuery {
    pub query: String,
    pub calendar_ids: Option<Vec<String>>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecurrenceScope {
    SingleOccurrence,
    ThisAndFollowing,
    AllEvents,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceMutationResult {
    pub primary_event: Option<CalendarEvent>,
    pub created_event_ids: Vec<String>,
    pub modified_event_ids: Vec<String>,
    pub previous_snapshots: Vec<CalendarEvent>,
    pub affected_calendar_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecurringInstanceAction {
    UpdateInstance,
    DeleteInstance,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutboxInstancePayload {
    pub instance_action: RecurringInstanceAction,
    pub master_remote_id: String,
    pub original_start_utc: String,
    pub calendar_id: String,
    pub event_id: String,
    pub event: Option<CalendarEvent>,
}

// ============================================================================
// Tauri Event Payloads
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EventsUpdatedPayload {
    pub calendar_ids: Vec<String>,
    pub affected_event_ids: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusChangedPayload {
    pub status: SyncStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthCompletedPayload {
    pub success: bool,
    pub account: Option<Account>,
    pub provider: ProviderType,
    pub error: Option<String>,
}

// ============================================================================
// Contract Serialization Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contracts_serialize_to_camel_case_and_roundtrip() {
        let account = Account {
            id: "acc-1".into(),
            provider: ProviderType::Microsoft,
            email: "diego@contoso.com".into(),
            display_name: "Diego".into(),
            avatar_url: None,
            status: AccountStatus::AuthRequired,
            last_sync_at: Some("2026-12-10T23:00:00Z".into()),
            last_error: None,
            created_at: "2026-12-10T20:00:00Z".into(),
        };

        let account_json = serde_json::to_string(&account).expect("serialize account");
        assert!(account_json.contains("\"displayName\":\"Diego\""));
        assert!(account_json.contains("\"provider\":\"microsoft\""));
        assert!(account_json.contains("\"status\":\"authRequired\""));
        let decoded_account: Account =
            serde_json::from_str(&account_json).expect("deserialize account");
        assert_eq!(decoded_account, account);

        let event = CalendarEvent {
            id: "evt-1".into(),
            calendar_id: "cal-1".into(),
            account_id: "acc-1".into(),
            remote_id: Some("remote-1".into()),
            ical_uid: Some("uid-1@chronos".into()),
            etag: Some("W/\"123\"".into()),
            title: "Daily Standup".into(),
            description: Some("Sync".into()),
            location: Some("Teams".into()),
            start_utc: "2026-12-11T12:00:00Z".into(),
            end_utc: "2026-12-11T12:30:00Z".into(),
            original_timezone: Some("America/Argentina/Buenos_Aires".into()),
            is_all_day: false,
            rrule: Some("FREQ=WEEKLY;BYDAY=MO,WE,FR".into()),
            recurrence_id: None,
            exdates: vec!["2026-12-25T12:00:00Z".into()],
            status: EventStatus::Confirmed,
            meeting_url: Some("https://teams.microsoft.com/l/meetup-join/123".into()),
            meeting_provider: Some(MeetingProvider::MicrosoftTeams),
            attendees: vec![Attendee {
                email: "peer@contoso.com".into(),
                name: Some("Peer".into()),
                response_status: AttendeeStatus::NeedsAction,
                is_organizer: false,
            }],
            reminders: vec![Reminder {
                minutes_before: 10,
                method: ReminderMethod::Popup,
            }],
            color_override: None,
            linked_calendar_ids: vec!["cal-1".into(), "cal-2".into()],
            sync_state: EventSyncState::PendingUpdate,
            local_updated_at: "2026-12-10T20:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-10T19:00:00Z".into(),
        };

        let event_json = serde_json::to_string(&event).expect("serialize event");
        assert!(event_json.contains("\"meetingProvider\":\"microsoftTeams\""));
        assert!(event_json.contains("\"syncState\":\"pendingUpdate\""));
        assert!(event_json.contains("\"responseStatus\":\"needsAction\""));
        assert!(event_json.contains("\"linkedCalendarIds\":[\"cal-1\",\"cal-2\"]"));
        let decoded_event: CalendarEvent =
            serde_json::from_str(&event_json).expect("deserialize event");
        assert_eq!(decoded_event, event);

        let payload = EventsUpdatedPayload {
            calendar_ids: vec!["cal-1".into()],
            affected_event_ids: vec!["evt-1".into()],
            reason: "sync".into(),
        };
        let payload_json = serde_json::to_string(&payload).expect("serialize payload");
        let decoded_payload: EventsUpdatedPayload =
            serde_json::from_str(&payload_json).expect("deserialize payload");
        assert_eq!(decoded_payload, payload);
    }

    #[test]
    fn app_error_serializes_with_code_and_message() {
        let err = AppError::NotImplemented("sync".into());
        let json = serde_json::to_string(&err).expect("serialize error");
        assert!(json.contains("\"code\":\"not_implemented\""));
        assert!(json.contains("\"message\":\"Not implemented: sync\""));
    }

    #[test]
    fn app_settings_date_format_defaults_and_roundtrips() {
        let legacy_json = r#"{
            "conflictStrategy": "lastWriteWins",
            "autostartEnabled": false,
            "defaultCalendarId": "cal-local-personal",
            "syncIntervalSecs": 300,
            "defaultReminderMinutes": 15,
            "weekStartsOn": 1,
            "use24hTime": true
        }"#;
        let decoded: AppSettings =
            serde_json::from_str(legacy_json).expect("deserialize legacy settings");
        assert_eq!(decoded.date_format, DateFormat::DdMmYyyy);

        let mut custom = decoded;
        custom.date_format = DateFormat::MmDdYyyy;
        let json = serde_json::to_string(&custom).expect("serialize custom settings");
        assert!(json.contains("\"dateFormat\":\"MM/DD/YYYY\""));
        let roundtrip: AppSettings = serde_json::from_str(&json).expect("roundtrip settings");
        assert_eq!(roundtrip.date_format, DateFormat::MmDdYyyy);
    }
}
