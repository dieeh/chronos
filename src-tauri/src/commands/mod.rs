use std::io::Read;
use std::path::{Component, Path};

use tauri::{AppHandle, State};

use crate::ics;
use crate::models::{
    Account, AppError, AppResult, AppSettings, Calendar, CalendarEvent, CalendarUpdateInput,
    CreateLocalCalendarInput, EventInput, EventsUpdatedPayload, IcsImportResult, OAuthStartResult,
    ProviderType, RecurrenceMutationResult, RecurrenceScope, SearchEventsQuery, SyncOutboxItem,
    SyncStatus,
};
use crate::os;
use crate::providers::keyring_store::TokenStore;
use crate::state::AppState;

const MAX_ICS_BYTES: usize = 10 * 1024 * 1024;
const MAX_URL_LEN: usize = 2048;
const MAX_ID_LEN: usize = 256;
const MAX_SEARCH_QUERY_LEN: usize = 512;
const MAX_RESTORE_BATCH: usize = 200;

fn validate_id(field: &str, value: &str) -> AppResult<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(format!("{field} must not be empty")));
    }
    if trimmed.len() > MAX_ID_LEN {
        return Err(AppError::Validation(format!(
            "{field} exceeds maximum length ({MAX_ID_LEN})"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(AppError::Validation(format!(
            "{field} contains invalid control characters"
        )));
    }
    Ok(())
}

fn validate_hex_color(color: &str) -> AppResult<()> {
    let trimmed = color.trim();
    let Some(hex) = trimmed.strip_prefix('#') else {
        return Err(AppError::Validation(
            "Color must be a #RGB or #RRGGBB hex value".into(),
        ));
    };
    if !(hex.len() == 3 || hex.len() == 6) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::Validation(
            "Color must be a #RGB or #RRGGBB hex value".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_external_url(raw: &str) -> AppResult<url::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("URL must not be empty".into()));
    }
    if trimmed.len() > MAX_URL_LEN {
        return Err(AppError::Validation(format!(
            "URL exceeds maximum length ({MAX_URL_LEN})"
        )));
    }
    if raw.chars().any(char::is_control) {
        return Err(AppError::Validation(
            "URL contains invalid control characters".into(),
        ));
    }
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return Err(AppError::Validation(
            "UNC and protocol-relative paths are not allowed".into(),
        ));
    }

    let parsed = url::Url::parse(trimmed)
        .map_err(|_| AppError::Validation("Invalid external URL".into()))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(AppError::Validation(format!(
                "Unsupported URL scheme '{other}'"
            )));
        }
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::Validation(
            "Embedded URL credentials are not allowed".into(),
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Err(AppError::Validation("URL must include a valid host".into()));
    };
    if host.is_empty() || host.contains('\\') {
        return Err(AppError::Validation("URL contains an invalid host".into()));
    }

    Ok(parsed)
}

pub(crate) fn validate_and_read_ics_file(raw_path: &str) -> AppResult<String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("File path must not be empty".into()));
    }
    if raw_path.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(AppError::Validation(
            "File path contains invalid control characters".into(),
        ));
    }
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return Err(AppError::Validation(
            "UNC and Windows device paths are not allowed for .ics import".into(),
        ));
    }

    let path = Path::new(trimmed);
    if path
        .components()
        .any(|comp| matches!(comp, Component::ParentDir))
    {
        return Err(AppError::Validation(
            "Path traversal ('..') is not allowed in .ics file path".into(),
        ));
    }

    let is_ics_ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ics"));
    if !is_ics_ext {
        return Err(AppError::Validation(
            "Only .ics calendar files can be imported".into(),
        ));
    }

    let canonical = std::fs::canonicalize(path)
        .map_err(|err| AppError::Ics(format!("Failed to resolve .ics file path: {err}")))?;
    let metadata = std::fs::metadata(&canonical)
        .map_err(|err| AppError::Ics(format!("Failed to inspect .ics file: {err}")))?;
    if !metadata.is_file() {
        return Err(AppError::Validation(
            "Import target must be a regular .ics file".into(),
        ));
    }
    if metadata.len() > MAX_ICS_BYTES as u64 {
        return Err(AppError::Validation(format!(
            ".ics file exceeds maximum size of {} MB",
            MAX_ICS_BYTES / (1024 * 1024)
        )));
    }

    let file = std::fs::File::open(&canonical)
        .map_err(|err| AppError::Ics(format!("Failed to open .ics file: {err}")))?;
    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_ICS_BYTES as u64) as usize);
    file.take((MAX_ICS_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| AppError::Ics(format!("Failed to read .ics file: {err}")))?;

    if bytes.len() > MAX_ICS_BYTES {
        return Err(AppError::Validation(format!(
            ".ics file exceeds maximum size of {} MB",
            MAX_ICS_BYTES / (1024 * 1024)
        )));
    }

    String::from_utf8(bytes)
        .map_err(|_| AppError::Ics("Invalid UTF-8 encoding in .ics file".into()))
}

fn validate_event_input(input: &EventInput) -> AppResult<()> {
    if !input.calendar_id.trim().is_empty() {
        validate_id("calendarId", &input.calendar_id)?;
    }
    if input.target_calendar_ids.len() > 50 {
        return Err(AppError::Validation(
            "Too many target calendars selected (max 50)".into(),
        ));
    }
    for cal_id in &input.target_calendar_ids {
        validate_id("targetCalendarIds", cal_id)?;
    }
    if input.target_calendar_ids.is_empty() && input.calendar_id.trim().is_empty() {
        return Err(AppError::Validation(
            "At least one target calendarId is required".into(),
        ));
    }

    if input.title.len() > 500 || input.title.chars().any(char::is_control) {
        return Err(AppError::Validation(
            "Event title is invalid or exceeds 500 bytes".into(),
        ));
    }
    if let Some(ref desc) = input.description {
        if desc.len() > 65_536 || desc.contains('\0') {
            return Err(AppError::Validation(
                "Event description is invalid or exceeds 64 KB".into(),
            ));
        }
    }
    if let Some(ref loc) = input.location {
        if loc.len() > 1_000 || loc.chars().any(char::is_control) {
            return Err(AppError::Validation(
                "Event location is invalid or exceeds 1000 bytes".into(),
            ));
        }
    }
    if let Some(ref rrule) = input.rrule {
        let trimmed = rrule.trim();
        if !trimmed.is_empty() && (trimmed.len() > 512 || trimmed.chars().any(char::is_control)) {
            return Err(AppError::Validation(
                "Event recurrence rule is invalid or exceeds 512 bytes".into(),
            ));
        }
    }
    if let Some(ref meeting_url) = input.meeting_url {
        if !meeting_url.trim().is_empty() {
            validate_external_url(meeting_url)?;
        }
    }
    if input.attendees.len() > 200 {
        return Err(AppError::Validation(
            "Too many attendees on a single event (max 200)".into(),
        ));
    }
    for att in &input.attendees {
        let email = att.email.trim();
        if email.is_empty() || email.len() > 320 || att.email.chars().any(char::is_control) {
            return Err(AppError::Validation("Invalid attendee email".into()));
        }
    }
    if input.reminders.len() > 10 {
        return Err(AppError::Validation(
            "Too many reminders on a single event (max 10)".into(),
        ));
    }
    for rem in &input.reminders {
        if !(0..=40_320).contains(&rem.minutes_before) {
            return Err(AppError::Validation(
                "Reminder minutes_before must be between 0 and 40320".into(),
            ));
        }
    }
    if let Some(ref color) = input.color_override {
        if !color.trim().is_empty() {
            validate_hex_color(color)?;
        }
    }
    Ok(())
}

fn validate_app_settings(settings: &AppSettings) -> AppResult<()> {
    if !(30..=86_400).contains(&settings.sync_interval_secs) {
        return Err(AppError::Validation(
            "syncIntervalSecs must be between 30 and 86400".into(),
        ));
    }
    if !(0..=40_320).contains(&settings.default_reminder_minutes) {
        return Err(AppError::Validation(
            "defaultReminderMinutes must be between 0 and 40320".into(),
        ));
    }
    if settings.week_starts_on > 6 {
        return Err(AppError::Validation(
            "weekStartsOn must be between 0 and 6".into(),
        ));
    }
    if let Some(ref cal_id) = settings.default_calendar_id {
        if !cal_id.trim().is_empty() {
            validate_id("defaultCalendarId", cal_id)?;
        }
    }
    Ok(())
}

fn validate_search_query(query: &SearchEventsQuery) -> AppResult<()> {
    if query.query.len() > MAX_SEARCH_QUERY_LEN || query.query.chars().any(|c| c == '\0') {
        return Err(AppError::Validation(
            "Search query is invalid or exceeds maximum length".into(),
        ));
    }
    if let Some(ref ids) = query.calendar_ids {
        if ids.len() > 100 {
            return Err(AppError::Validation(
                "Too many calendarIds in search query".into(),
            ));
        }
        for id in ids {
            validate_id("calendarIds", id)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn list_accounts(state: State<'_, AppState>) -> AppResult<Vec<Account>> {
    state.repo.list_accounts()
}

#[tauri::command]
pub async fn start_oauth_flow(
    state: State<'_, AppState>,
    provider: ProviderType,
) -> AppResult<OAuthStartResult> {
    state
        .oauth_manager
        .start_flow(
            provider,
            state.sync_store.clone(),
            state.token_store.clone(),
            state.emitter.clone(),
            Some(state.sync_coordinator.clone()),
        )
        .await
}

#[tauri::command]
pub async fn disconnect_account(
    state: State<'_, AppState>,
    account_id: String,
) -> AppResult<()> {
    validate_id("accountId", &account_id)?;
    let account = state.repo.get_account(&account_id)?;
    let affected_calendar_ids: Vec<String> = state
        .repo
        .list_calendars_for_account(&account_id)?
        .into_iter()
        .map(|cal| cal.id)
        .collect();

    if let Err(err) = state.token_store.delete_tokens(&account_id) {
        tracing::warn!(
            account_id = %account_id,
            error = %err,
            "Failed to delete OAuth tokens from keyring during disconnect"
        );
    }

    state.repo.delete_account(&account_id)?;

    if account.is_some() {
        state.emitter.emit_events_updated(EventsUpdatedPayload {
            calendar_ids: affected_calendar_ids,
            affected_event_ids: Vec::new(),
            reason: "account_disconnected".into(),
        });
    }

    Ok(())
}

#[tauri::command]
pub async fn list_calendars(state: State<'_, AppState>) -> AppResult<Vec<Calendar>> {
    state.repo.list_calendars()
}

#[tauri::command]
pub async fn create_local_calendar(
    state: State<'_, AppState>,
    input: CreateLocalCalendarInput,
) -> AppResult<Calendar> {
    if input.name.len() > 200 || input.name.chars().any(char::is_control) {
        return Err(AppError::Validation(
            "Calendar name is invalid or exceeds 200 bytes".into(),
        ));
    }
    if !input.color.trim().is_empty() {
        validate_hex_color(&input.color)?;
    }
    state.repo.create_local_calendar(input)
}

#[tauri::command]
pub async fn update_calendar(
    state: State<'_, AppState>,
    calendar_id: String,
    input: CalendarUpdateInput,
) -> AppResult<Calendar> {
    validate_id("calendarId", &calendar_id)?;
    if let Some(ref name) = input.name {
        if name.len() > 200 || name.chars().any(char::is_control) {
            return Err(AppError::Validation(
                "Calendar name is invalid or exceeds 200 bytes".into(),
            ));
        }
    }
    if let Some(ref color) = input.color {
        if !color.trim().is_empty() {
            validate_hex_color(color)?;
        }
    }
    state.repo.update_calendar(&calendar_id, input)
}

#[tauri::command]
pub async fn delete_local_calendar(
    state: State<'_, AppState>,
    calendar_id: String,
) -> AppResult<()> {
    validate_id("calendarId", &calendar_id)?;
    state.repo.delete_local_calendar(&calendar_id)?;
    state.emitter.emit_events_updated(EventsUpdatedPayload {
        calendar_ids: vec![calendar_id],
        affected_event_ids: Vec::new(),
        reason: "calendar_deleted".into(),
    });
    Ok(())
}

#[tauri::command]
pub async fn list_events_in_range(
    state: State<'_, AppState>,
    start_utc: String,
    end_utc: String,
    calendar_ids: Option<Vec<String>>,
) -> AppResult<Vec<CalendarEvent>> {
    if let Some(ref ids) = calendar_ids {
        if ids.len() > 100 {
            return Err(AppError::Validation(
                "Too many calendarIds requested".into(),
            ));
        }
        for id in ids {
            validate_id("calendarIds", id)?;
        }
    }
    state
        .repo
        .list_events_in_range(&start_utc, &end_utc, calendar_ids.as_deref())
}

#[tauri::command]
pub async fn get_event(
    state: State<'_, AppState>,
    event_id: String,
) -> AppResult<CalendarEvent> {
    validate_id("eventId", &event_id)?;
    state
        .repo
        .get_event(&event_id)?
        .ok_or_else(|| AppError::NotFound(format!("Event {event_id} not found")))
}

#[tauri::command]
pub async fn create_event(
    state: State<'_, AppState>,
    input: EventInput,
) -> AppResult<CalendarEvent> {
    validate_event_input(&input)?;
    upsert_event_across_calendars_impl(&state, None, input, "event_created")
}

#[tauri::command]
pub async fn update_event(
    state: State<'_, AppState>,
    event_id: String,
    input: EventInput,
) -> AppResult<CalendarEvent> {
    validate_id("eventId", &event_id)?;
    validate_event_input(&input)?;
    upsert_event_across_calendars_impl(&state, Some(&event_id), input, "event_updated")
}

#[tauri::command]
pub async fn upsert_event_across_calendars(
    state: State<'_, AppState>,
    event_id: Option<String>,
    input: EventInput,
) -> AppResult<CalendarEvent> {
    if let Some(ref id) = event_id {
        validate_id("eventId", id)?;
    }
    validate_event_input(&input)?;
    let reason = if event_id.is_some() {
        "event_updated"
    } else {
        "event_created"
    };
    upsert_event_across_calendars_impl(&state, event_id.as_deref(), input, reason)
}

#[tauri::command]
pub async fn update_recurring_event(
    state: State<'_, AppState>,
    event_id: String,
    occurrence_start_utc: String,
    scope: RecurrenceScope,
    input: EventInput,
) -> AppResult<RecurrenceMutationResult> {
    validate_id("eventId", &event_id)?;
    validate_event_input(&input)?;
    let result = state.repo.update_recurring_event(
        &event_id,
        &occurrence_start_utc,
        scope,
        input,
    )?;
    let mut affected_event_ids = result.created_event_ids.clone();
    affected_event_ids.extend(result.modified_event_ids.iter().cloned());
    if !affected_event_ids.contains(&event_id) {
        affected_event_ids.push(event_id);
    }
    state.emitter.emit_events_updated(EventsUpdatedPayload {
        calendar_ids: result.affected_calendar_ids.clone(),
        affected_event_ids,
        reason: "recurring_event_updated".into(),
    });
    spawn_accounts_sync_if_remote(&state, &result.affected_calendar_ids);
    Ok(result)
}

#[tauri::command]
pub async fn delete_recurring_event(
    state: State<'_, AppState>,
    event_id: String,
    occurrence_start_utc: String,
    scope: RecurrenceScope,
) -> AppResult<RecurrenceMutationResult> {
    validate_id("eventId", &event_id)?;
    let result =
        state
            .repo
            .delete_recurring_event(&event_id, &occurrence_start_utc, scope)?;
    let mut affected_event_ids = result.modified_event_ids.clone();
    if !affected_event_ids.contains(&event_id) {
        affected_event_ids.push(event_id);
    }
    state.emitter.emit_events_updated(EventsUpdatedPayload {
        calendar_ids: result.affected_calendar_ids.clone(),
        affected_event_ids,
        reason: "recurring_event_deleted".into(),
    });
    spawn_accounts_sync_if_remote(&state, &result.affected_calendar_ids);
    Ok(result)
}

#[tauri::command]
pub async fn restore_events_snapshot(
    state: State<'_, AppState>,
    snapshots: Vec<CalendarEvent>,
    delete_event_ids: Vec<String>,
) -> AppResult<()> {
    if snapshots.len() > MAX_RESTORE_BATCH || delete_event_ids.len() > MAX_RESTORE_BATCH {
        return Err(AppError::Validation(format!(
            "Restore batch size exceeds maximum ({MAX_RESTORE_BATCH})"
        )));
    }
    for snap in &snapshots {
        validate_id("snapshot.id", &snap.id)?;
        validate_id("snapshot.calendarId", &snap.calendar_id)?;
    }
    for id in &delete_event_ids {
        validate_id("deleteEventIds", id)?;
    }

    let mut affected_event_ids: Vec<String> =
        snapshots.iter().map(|ev| ev.id.clone()).collect();
    for id in &delete_event_ids {
        if !affected_event_ids.contains(id) {
            affected_event_ids.push(id.clone());
        }
    }
    let affected_calendar_ids = state
        .repo
        .restore_events_snapshot(snapshots, delete_event_ids)?;
    state.emitter.emit_events_updated(EventsUpdatedPayload {
        calendar_ids: affected_calendar_ids.clone(),
        affected_event_ids,
        reason: "events_restored".into(),
    });
    spawn_accounts_sync_if_remote(&state, &affected_calendar_ids);
    Ok(())
}

#[tauri::command]
pub async fn delete_event(
    state: State<'_, AppState>,
    event_id: String,
) -> AppResult<()> {
    validate_id("eventId", &event_id)?;
    let affected_calendar_ids = state.repo.delete_event_group(&event_id)?;
    state.emitter.emit_events_updated(EventsUpdatedPayload {
        calendar_ids: affected_calendar_ids.clone(),
        affected_event_ids: vec![event_id],
        reason: "event_deleted".into(),
    });
    spawn_accounts_sync_if_remote(&state, &affected_calendar_ids);
    Ok(())
}

#[tauri::command]
pub async fn search_events(
    state: State<'_, AppState>,
    query: SearchEventsQuery,
) -> AppResult<Vec<CalendarEvent>> {
    validate_search_query(&query)?;
    state.repo.search_events(&query)
}

#[tauri::command]
pub async fn get_sync_status(state: State<'_, AppState>) -> AppResult<SyncStatus> {
    Ok(state.sync_coordinator.get_status())
}

#[tauri::command]
pub async fn trigger_sync(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> AppResult<SyncStatus> {
    if let Some(ref id) = account_id {
        validate_id("accountId", id)?;
    }
    state.sync_coordinator.sync_now(account_id).await
}

#[tauri::command]
pub async fn list_sync_outbox(state: State<'_, AppState>) -> AppResult<Vec<SyncOutboxItem>> {
    state.repo.list_all_outbox()
}

#[tauri::command]
pub async fn import_ics_file(
    state: State<'_, AppState>,
    file_path: String,
    calendar_id: String,
) -> AppResult<IcsImportResult> {
    validate_id("calendarId", &calendar_id)?;
    let content = validate_and_read_ics_file(&file_path)?;
    import_ics_into_calendar(&state, &content, &calendar_id)
}

#[tauri::command]
pub async fn import_ics_content(
    state: State<'_, AppState>,
    ics_content: String,
    calendar_id: String,
) -> AppResult<IcsImportResult> {
    validate_id("calendarId", &calendar_id)?;
    if ics_content.len() > MAX_ICS_BYTES {
        return Err(AppError::Validation(format!(
            ".ics content exceeds maximum size of {} MB",
            MAX_ICS_BYTES / (1024 * 1024)
        )));
    }
    import_ics_into_calendar(&state, &ics_content, &calendar_id)
}

#[tauri::command]
pub async fn export_calendar_ics(
    state: State<'_, AppState>,
    calendar_id: String,
) -> AppResult<String> {
    validate_id("calendarId", &calendar_id)?;
    let calendar = state
        .repo
        .get_calendar(&calendar_id)?
        .ok_or_else(|| AppError::NotFound(format!("Calendar {calendar_id} not found")))?;
    let events = state.repo.list_events_for_calendar(&calendar_id)?;
    ics::export_events_to_ics(&calendar.name, &events)
}

#[tauri::command]
pub async fn export_event_ics(
    state: State<'_, AppState>,
    event_id: String,
) -> AppResult<String> {
    validate_id("eventId", &event_id)?;
    let event = state
        .repo
        .get_event(&event_id)?
        .ok_or_else(|| AppError::NotFound(format!("Event {event_id} not found")))?;
    let calendar_name = state
        .repo
        .get_calendar(&event.calendar_id)?
        .map(|cal| cal.name)
        .unwrap_or_else(|| "Chronos".to_string());
    ics::export_events_to_ics(&calendar_name, &[event])
}

#[tauri::command]
pub async fn get_app_settings(state: State<'_, AppState>) -> AppResult<AppSettings> {
    state.repo.get_settings()
}

#[tauri::command]
pub async fn update_app_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: AppSettings,
) -> AppResult<AppSettings> {
    validate_app_settings(&settings)?;
    let saved = state.repo.save_settings(&settings)?;
    if let Err(err) = os::set_autostart(&app, saved.autostart_enabled) {
        tracing::warn!(
            enabled = saved.autostart_enabled,
            error = %err,
            "Failed to update OS autostart setting"
        );
    }
    Ok(saved)
}

#[tauri::command]
pub async fn open_external_url(url: String) -> AppResult<()> {
    let parsed = validate_external_url(&url)?;
    tauri_plugin_opener::open_url(parsed.as_str(), None::<&str>)
        .map_err(|err| AppError::Os(err.to_string()))
}

fn import_ics_into_calendar(
    state: &AppState,
    ics_content: &str,
    calendar_id: &str,
) -> AppResult<IcsImportResult> {
    let calendar = state
        .repo
        .get_calendar(calendar_id)?
        .ok_or_else(|| AppError::NotFound(format!("Calendar {calendar_id} not found")))?;

    if calendar.is_read_only {
        return Err(AppError::Validation(
            "Cannot import events into a read-only calendar".into(),
        ));
    }

    let (parsed_events, mut errors) =
        ics::parse_ics(ics_content, &calendar.id, &calendar.account_id)?;

    let mut imported_count = 0usize;
    let mut skipped_count = 0usize;
    let mut imported_ids = Vec::new();

    for ev in parsed_events {
        let input = EventInput {
            calendar_id: calendar.id.clone(),
            target_calendar_ids: vec![calendar.id.clone()],
            title: ev.title,
            description: ev.description,
            location: ev.location,
            start_utc: ev.start_utc,
            end_utc: ev.end_utc,
            original_timezone: ev.original_timezone,
            is_all_day: ev.is_all_day,
            rrule: ev.rrule,
            meeting_url: ev.meeting_url,
            attendees: ev.attendees,
            reminders: ev.reminders,
            color_override: ev.color_override,
        };

        match state.repo.create_event(input) {
            Ok(created) => {
                imported_count += 1;
                imported_ids.push(created.id);
            }
            Err(err) => {
                skipped_count += 1;
                errors.push(err.to_string());
            }
        }
    }

    if imported_count > 0 {
        state.emitter.emit_events_updated(EventsUpdatedPayload {
            calendar_ids: vec![calendar.id.clone()],
            affected_event_ids: imported_ids,
            reason: "ics_imported".into(),
        });
        spawn_account_sync_if_remote(state, &calendar.id);
    }

    Ok(IcsImportResult {
        imported_count,
        skipped_count,
        calendar_id: calendar.id,
        errors,
    })
}

fn upsert_event_across_calendars_impl(
    state: &AppState,
    event_id: Option<&str>,
    input: EventInput,
    reason: &str,
) -> AppResult<CalendarEvent> {
    let result = state.repo.upsert_event_across_calendars(event_id, input)?;
    state.emitter.emit_events_updated(EventsUpdatedPayload {
        calendar_ids: result.affected_calendar_ids.clone(),
        affected_event_ids: result.affected_event_ids.clone(),
        reason: reason.into(),
    });
    spawn_accounts_sync_if_remote(state, &result.affected_calendar_ids);
    Ok(result.primary_event)
}

fn spawn_account_sync_if_remote(state: &AppState, calendar_id: &str) {
    spawn_accounts_sync_if_remote(state, &[calendar_id.to_string()]);
}

fn spawn_accounts_sync_if_remote(state: &AppState, calendar_ids: &[String]) {
    let mut remote_account_ids: Vec<String> = Vec::new();
    for calendar_id in calendar_ids {
        if let Ok(Some(calendar)) = state.repo.get_calendar(calendar_id) {
            if calendar.provider != ProviderType::Local
                && !remote_account_ids.contains(&calendar.account_id)
            {
                remote_account_ids.push(calendar.account_id);
            }
        }
    }

    if remote_account_ids.is_empty() {
        return;
    }

    let coordinator = state.sync_coordinator.clone();
    tauri::async_runtime::spawn(async move {
        for account_id in remote_account_ids {
            if let Err(err) = coordinator.sync_now(Some(account_id)).await {
                tracing::debug!(error = %err, "Background push sync skipped or deferred");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_url_validation_accepts_only_http_and_https() {
        let valid_https =
            validate_external_url("https://meet.google.com/abc-defg-hij").expect("valid https");
        assert_eq!(valid_https.scheme(), "https");

        let valid_http = validate_external_url("http://localhost:8080/test").expect("valid http");
        assert_eq!(valid_http.scheme(), "http");

        for rejected in [
            "",
            "   ",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "cmd:/c calc",
            "powershell:-Command calc",
            "mailto:user@example.com",
            "msteams://teams.microsoft.com/l/meetup-join/123",
            "\\\\server\\share\\file.ics",
            "//server/share",
            "https://user:pass@example.com/",
            "https://example.com/\nX-Inject: 1",
        ] {
            assert!(
                validate_external_url(rejected).is_err(),
                "Expected URL to be rejected: {rejected}"
            );
        }
    }

    #[test]
    fn ics_file_validation_blocks_traversal_unc_and_non_ics_extensions() {
        for bad_path in [
            "",
            "   ",
            "../secret.ics",
            "C:\\Users\\test\\..\\secret.ics",
            "\\\\server\\share\\calendar.ics",
            "\\\\?\\C:\\calendar.ics",
            "C:\\calendar.txt",
            "C:\\calendar.exe",
            "C:\\bad\0path.ics",
        ] {
            assert!(
                validate_and_read_ics_file(bad_path).is_err(),
                "Expected path to be rejected: {bad_path}"
            );
        }

        let temp_file = std::env::temp_dir().join(format!(
            "chronos_cmd_test_{}.ics",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&temp_file, "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n")
            .expect("write temp ics");
        let loaded = validate_and_read_ics_file(&temp_file.to_string_lossy())
            .expect("valid temp ics file should read");
        assert!(loaded.contains("BEGIN:VCALENDAR"));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[test]
    fn hex_color_validation_accepts_rgb_and_rrggbb_only() {
        assert!(validate_hex_color("#0A84FF").is_ok());
        assert!(validate_hex_color("#abc").is_ok());
        for bad in ["red", "#12345", "#gggggg", "rgb(0,0,0)", "#000000;background:url(x)"] {
            assert!(
                validate_hex_color(bad).is_err(),
                "Expected hex color to be rejected: {bad}"
            );
        }
    }
}
