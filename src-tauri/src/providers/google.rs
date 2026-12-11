use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::models::{
    Account, AppError, AppResult, Attendee, AttendeeStatus, Calendar, CalendarEvent,
    EventStatus, EventSyncState, MeetingProvider, ProviderType, Reminder, ReminderMethod,
};
use crate::providers::{
    build_hardened_http_client, detect_meeting_provider, encode_path_segment,
    map_http_status_error_with_retry, parse_retry_after_header, sanitize_for_log,
    sanitize_html_description, BoxFuture, CalendarProvider, RemoteDeltaResult, RemotePushResult,
};

const DEFAULT_GOOGLE_API_BASE: &str = "https://www.googleapis.com";

/// Google Calendar API v3 provider.
#[derive(Debug, Clone)]
pub struct GoogleCalendarProvider {
    http: reqwest::Client,
    base_url: String,
}

impl Default for GoogleCalendarProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GoogleCalendarProvider {
    /// Creates a provider targeting the production Google Calendar API v3 endpoint.
    pub fn new() -> Self {
        Self::with_base_url(DEFAULT_GOOGLE_API_BASE)
    }

    /// Creates a provider with a custom API base URL (useful for testing).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let http = build_hardened_http_client(&base_url);
        Self { http, base_url }
    }

    fn events_collection_url(&self, calendar_remote_id: &str) -> String {
        format!(
            "{}/calendar/v3/calendars/{}/events",
            self.base_url,
            encode_path_segment(calendar_remote_id)
        )
    }

    fn event_item_url(&self, calendar_remote_id: &str, event_remote_id: &str) -> String {
        format!(
            "{}/calendar/v3/calendars/{}/events/{}",
            self.base_url,
            encode_path_segment(calendar_remote_id),
            encode_path_segment(event_remote_id)
        )
    }

    fn event_instances_url(&self, calendar_remote_id: &str, master_remote_id: &str) -> String {
        format!(
            "{}/calendar/v3/calendars/{}/events/{}/instances",
            self.base_url,
            encode_path_segment(calendar_remote_id),
            encode_path_segment(master_remote_id)
        )
    }

    pub(crate) async fn resolve_google_instance_id(
        &self,
        cal_remote_id: &str,
        master_remote_id: &str,
        original_start_utc: &str,
        is_all_day: bool,
        access_token: &str,
    ) -> AppResult<String> {
        let (orig_dt, parsed_date_only) = parse_utc_datetime_or_date(original_start_utc)?;
        let effective_all_day = is_all_day || parsed_date_only;
        let orig_date = orig_dt.format("%Y-%m-%d").to_string();

        let time_min = (orig_dt - chrono::Duration::hours(12)).to_rfc3339();
        let time_max = (orig_dt + chrono::Duration::hours(36)).to_rfc3339();

        let mut url = Url::parse(&self.event_instances_url(cal_remote_id, master_remote_id))
            .map_err(|e| AppError::Sync(format!("Invalid Google instances URL: {e}")))?;
        url.query_pairs_mut()
            .append_pair("timeMin", &time_min)
            .append_pair("timeMax", &time_max);

        let response = self
            .http
            .get(url)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| AppError::Network(format!("Google instances lookup failed: {e}")))?;

        let status = response.status();
        let retry_after = parse_retry_after_header(response.headers());
        let body = response.text().await.map_err(|e| {
            AppError::Network(format!("Failed reading Google instances response: {e}"))
        })?;

        if !status.is_success() {
            return Err(map_http_status_error_with_retry(
                "Google",
                status,
                retry_after,
                &body,
            ));
        }

        let page: GoogleEventsListResponse = serde_json::from_str(&body)
            .map_err(|e| AppError::Sync(format!("Invalid Google instances JSON: {e}")))?;

        let mut observed_all_day = false;
        for item in page.items {
            let Some(ost) = item.original_start_time.as_ref().or(item.start.as_ref()) else {
                continue;
            };
            let Ok((inst_iso, inst_all_day)) = parse_google_datetime(ost) else {
                continue;
            };
            if inst_all_day {
                observed_all_day = true;
            }
            let Ok(inst_dt) =
                DateTime::parse_from_rfc3339(&inst_iso).map(|dt| dt.with_timezone(&Utc))
            else {
                continue;
            };

            let matches = if effective_all_day || inst_all_day {
                inst_dt.format("%Y-%m-%d").to_string() == orig_date
            } else {
                (inst_dt - orig_dt).num_seconds().abs() <= 60
            };

            if matches {
                return Ok(item.id);
            }
        }

        format_google_deterministic_instance_id(
            master_remote_id,
            original_start_utc,
            effective_all_day || observed_all_day,
        )
    }
}

impl CalendarProvider for GoogleCalendarProvider {
    fn provider_type(&self) -> ProviderType {
        ProviderType::Google
    }

    fn list_calendars<'a>(
        &'a self,
        account: &'a Account,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<Vec<Calendar>>> {
        Box::pin(async move {
            let mut calendars = Vec::new();
            let mut page_token: Option<String> = None;

            loop {
                let mut url = Url::parse(&format!(
                    "{}/calendar/v3/users/me/calendarList",
                    self.base_url
                ))
                .map_err(|e| AppError::Sync(format!("Invalid Google calendarList URL: {e}")))?;

                if let Some(ref token) = page_token {
                    url.query_pairs_mut().append_pair("pageToken", token);
                }

                let response = self
                    .http
                    .get(url)
                    .bearer_auth(access_token)
                    .send()
                    .await
                    .map_err(|e| AppError::Network(format!("Google list_calendars failed: {e}")))?;

                let status = response.status();
                let retry_after = parse_retry_after_header(response.headers());
                let body = response.text().await.map_err(|e| {
                    AppError::Network(format!("Failed reading Google calendarList body: {e}"))
                })?;

                if !status.is_success() {
                    return Err(map_http_status_error_with_retry(
                        "Google",
                        status,
                        retry_after,
                        &body,
                    ));
                }

                let page: GoogleCalendarListResponse = serde_json::from_str(&body)
                    .map_err(|e| AppError::Sync(format!("Invalid Google calendarList JSON: {e}")))?;

                for item in page.items {
                    calendars.push(map_google_calendar_item(&account.id, item));
                }

                match page.next_page_token {
                    Some(next) if !next.is_empty() => page_token = Some(next),
                    _ => break,
                }
            }

            Ok(calendars)
        })
    }

    fn pull_events<'a>(
        &'a self,
        account: &'a Account,
        calendar: &'a Calendar,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemoteDeltaResult>> {
        Box::pin(async move {
            let cal_remote_id = calendar.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Calendar {} has no remote_id", calendar.id))
            })?;

            let mut upserted_events = Vec::new();
            let mut deleted_remote_ids = Vec::new();
            let mut page_token: Option<String> = None;
            let mut next_sync_token: Option<String> = None;

            loop {
                let mut url = Url::parse(&self.events_collection_url(cal_remote_id))
                    .map_err(|e| AppError::Sync(format!("Invalid Google events URL: {e}")))?;

                {
                    let mut qp = url.query_pairs_mut();
                    qp.append_pair("singleEvents", "false");
                    qp.append_pair("showDeleted", "true");
                    qp.append_pair("maxResults", "250");
                    if let Some(ref sync_token) = calendar.sync_token {
                        qp.append_pair("syncToken", sync_token);
                    }
                    if let Some(ref pt) = page_token {
                        qp.append_pair("pageToken", pt);
                    }
                }

                let response = self
                    .http
                    .get(url)
                    .bearer_auth(access_token)
                    .send()
                    .await
                    .map_err(|e| AppError::Network(format!("Google pull_events failed: {e}")))?;

                let status = response.status();
                if status.as_u16() == 410 {
                    return Ok(RemoteDeltaResult {
                        upserted_events: Vec::new(),
                        deleted_remote_ids: Vec::new(),
                        next_sync_token: None,
                        full_resync_required: true,
                    });
                }

                let retry_after = parse_retry_after_header(response.headers());
                let body = response.text().await.map_err(|e| {
                    AppError::Network(format!("Failed reading Google events body: {e}"))
                })?;

                if !status.is_success() {
                    return Err(map_http_status_error_with_retry(
                        "Google",
                        status,
                        retry_after,
                        &body,
                    ));
                }

                let page: GoogleEventsListResponse = serde_json::from_str(&body)
                    .map_err(|e| AppError::Sync(format!("Invalid Google events JSON: {e}")))?;

                for item in page.items {
                    if item.status.as_deref() == Some("cancelled") {
                        deleted_remote_ids.push(item.id);
                        continue;
                    }
                    if let Some(mapped) = map_google_event_to_calendar_event(
                        &account.id,
                        &calendar.id,
                        calendar.timezone.as_deref(),
                        item,
                    )? {
                        upserted_events.push(mapped);
                    }
                }

                if let Some(st) = page.next_sync_token.filter(|s| !s.is_empty()) {
                    next_sync_token = Some(st);
                }

                match page.next_page_token {
                    Some(next) if !next.is_empty() => page_token = Some(next),
                    _ => break,
                }
            }

            Ok(RemoteDeltaResult {
                upserted_events,
                deleted_remote_ids,
                next_sync_token,
                full_resync_required: false,
            })
        })
    }

    fn push_create_event<'a>(
        &'a self,
        _account: &'a Account,
        calendar: &'a Calendar,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
        Box::pin(async move {
            let cal_remote_id = calendar.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Calendar {} has no remote_id", calendar.id))
            })?;
            let payload = build_google_event_payload(event);
            let mut request = self
                .http
                .post(self.events_collection_url(cal_remote_id))
                .bearer_auth(access_token)
                .json(&payload);
            if !payload.attendees.is_empty() {
                request = request.query(&[("sendUpdates", "all")]);
            }
            let response = request
                .send()
                .await
                .map_err(|e| AppError::Network(format!("Google create event failed: {e}")))?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!("Failed reading Google create response: {e}"))
            })?;

            if !status.is_success() {
                tracing::error!(
                    status = status.as_u16(),
                    calendar_id = %calendar.id,
                    detail = %sanitize_for_log(&body, 300),
                    "Google push_create_event failed"
                );
                return Err(map_http_status_error_with_retry(
                    "Google",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let created: GoogleEventItem = serde_json::from_str(&body)
                .map_err(|e| AppError::Sync(format!("Invalid Google event JSON: {e}")))?;
            Ok(extract_push_result(&created))
        })
    }

    fn push_update_event<'a>(
        &'a self,
        _account: &'a Account,
        calendar: &'a Calendar,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
        Box::pin(async move {
            let cal_remote_id = calendar.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Calendar {} has no remote_id", calendar.id))
            })?;
            let event_remote_id = event.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Event {} has no remote_id", event.id))
            })?;

            let payload = build_google_event_payload(event);
            let mut request = self
                .http
                .patch(self.event_item_url(cal_remote_id, event_remote_id))
                .bearer_auth(access_token)
                .json(&payload);
            if !payload.attendees.is_empty() {
                request = request.query(&[("sendUpdates", "all")]);
            }

            if let Some(ref etag) = event.etag {
                if !etag.trim().is_empty() {
                    request = request.header("If-Match", etag);
                }
            }

            let response = request
                .send()
                .await
                .map_err(|e| AppError::Network(format!("Google update event failed: {e}")))?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!("Failed reading Google update response: {e}"))
            })?;

            if !status.is_success() {
                tracing::error!(
                    status = status.as_u16(),
                    calendar_id = %calendar.id,
                    event_id = %event.id,
                    detail = %sanitize_for_log(&body, 300),
                    "Google push_update_event failed"
                );
                return Err(map_http_status_error_with_retry(
                    "Google",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let updated: GoogleEventItem = serde_json::from_str(&body)
                .map_err(|e| AppError::Sync(format!("Invalid Google event JSON: {e}")))?;
            Ok(extract_push_result(&updated))
        })
    }

    fn push_delete_event<'a>(
        &'a self,
        _account: &'a Account,
        calendar: &'a Calendar,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let cal_remote_id = calendar.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Calendar {} has no remote_id", calendar.id))
            })?;
            let Some(event_remote_id) = event.remote_id.as_deref() else {
                return Ok(());
            };

            let mut request = self
                .http
                .delete(self.event_item_url(cal_remote_id, event_remote_id))
                .bearer_auth(access_token);
            if !event.attendees.is_empty() {
                request = request.query(&[("sendUpdates", "all")]);
            }

            let response = request
                .send()
                .await
                .map_err(|e| AppError::Network(format!("Google delete event failed: {e}")))?;

            let status = response.status();
            if status.is_success() || status.as_u16() == 404 || status.as_u16() == 410 {
                return Ok(());
            }

            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.unwrap_or_default();
            tracing::error!(
                status = status.as_u16(),
                calendar_id = %calendar.id,
                event_id = %event.id,
                detail = %sanitize_for_log(&body, 300),
                "Google push_delete_event failed"
            );
            Err(map_http_status_error_with_retry(
                "Google",
                status,
                retry_after,
                &body,
            ))
        })
    }

    fn push_update_recurring_instance<'a>(
        &'a self,
        _account: &'a Account,
        calendar: &'a Calendar,
        master_remote_id: &'a str,
        original_start_utc: &'a str,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
        Box::pin(async move {
            let cal_remote_id = calendar.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Calendar {} has no remote_id", calendar.id))
            })?;

            let instance_id = match event
                .remote_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty() && *id != master_remote_id)
            {
                Some(existing) => existing.to_string(),
                None => {
                    self.resolve_google_instance_id(
                        cal_remote_id,
                        master_remote_id,
                        original_start_utc,
                        event.is_all_day,
                        access_token,
                    )
                    .await?
                }
            };

            let mut payload = build_google_event_payload(event);
            payload.recurrence = None;
            payload.status = "confirmed".to_string();

            let mut request = self
                .http
                .patch(self.event_item_url(cal_remote_id, &instance_id))
                .bearer_auth(access_token)
                .json(&payload);
            if !payload.attendees.is_empty() {
                request = request.query(&[("sendUpdates", "all")]);
            }

            let response = request
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Google update recurring instance failed: {e}"))
                })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!(
                    "Failed reading Google update recurring instance response: {e}"
                ))
            })?;

            if !status.is_success() {
                tracing::error!(
                    status = status.as_u16(),
                    calendar_id = %calendar.id,
                    instance_id = %instance_id,
                    detail = %sanitize_for_log(&body, 300),
                    "Google push_update_recurring_instance failed"
                );
                return Err(map_http_status_error_with_retry(
                    "Google",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let updated: GoogleEventItem = serde_json::from_str(&body)
                .map_err(|e| AppError::Sync(format!("Invalid Google event JSON: {e}")))?;
            Ok(extract_push_result(&updated))
        })
    }

    fn push_delete_recurring_instance<'a>(
        &'a self,
        _account: &'a Account,
        calendar: &'a Calendar,
        master_remote_id: &'a str,
        original_start_utc: &'a str,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let cal_remote_id = calendar.remote_id.as_deref().ok_or_else(|| {
                AppError::Validation(format!("Calendar {} has no remote_id", calendar.id))
            })?;

            let is_all_day = !original_start_utc.contains('T');
            let instance_id = self
                .resolve_google_instance_id(
                    cal_remote_id,
                    master_remote_id,
                    original_start_utc,
                    is_all_day,
                    access_token,
                )
                .await?;

            let response = self
                .http
                .delete(self.event_item_url(cal_remote_id, &instance_id))
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Google delete recurring instance failed: {e}"))
                })?;

            let status = response.status();
            if status.is_success() || status.as_u16() == 404 || status.as_u16() == 410 {
                return Ok(());
            }

            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.unwrap_or_default();
            Err(map_http_status_error_with_retry(
                "Google",
                status,
                retry_after,
                &body,
            ))
        })
    }
}

// ============================================================================
// Google Calendar JSON Models & Mapping
// ============================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleCalendarListResponse {
    #[serde(default)]
    items: Vec<GoogleCalendarItem>,
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleCalendarItem {
    pub id: String,
    pub summary: Option<String>,
    pub summary_override: Option<String>,
    pub background_color: Option<String>,
    pub selected: Option<bool>,
    pub primary: Option<bool>,
    pub access_role: Option<String>,
    pub time_zone: Option<String>,
    pub etag: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleEventsListResponse {
    #[serde(default)]
    items: Vec<GoogleEventItem>,
    next_page_token: Option<String>,
    next_sync_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleEventItem {
    pub id: String,
    pub status: Option<String>,
    pub etag: Option<String>,
    #[serde(rename = "iCalUID")]
    pub i_cal_uid: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub start: Option<GoogleEventDateTime>,
    pub end: Option<GoogleEventDateTime>,
    #[serde(default)]
    pub recurrence: Option<Vec<String>>,
    pub recurring_event_id: Option<String>,
    pub original_start_time: Option<GoogleEventDateTime>,
    pub hangout_link: Option<String>,
    pub conference_data: Option<GoogleConferenceData>,
    #[serde(default)]
    pub attendees: Vec<GoogleAttendee>,
    pub reminders: Option<GoogleReminders>,
    pub updated: Option<String>,
    pub created: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleEventDateTime {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleConferenceData {
    #[serde(default)]
    pub entry_points: Vec<GoogleConferenceEntryPoint>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleConferenceEntryPoint {
    pub entry_point_type: Option<String>,
    pub uri: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleAttendee {
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organizer: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleReminders {
    #[serde(default)]
    pub use_default: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<GoogleReminderOverride>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleReminderOverride {
    pub method: String,
    pub minutes: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleEventWritePayload {
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub start: GoogleEventDateTime,
    pub end: GoogleEventDateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<Vec<String>>,
    pub status: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attendees: Vec<GoogleAttendee>,
    pub reminders: GoogleReminders,
}

pub(crate) fn map_google_calendar_item(account_id: &str, item: GoogleCalendarItem) -> Calendar {
    let is_read_only = matches!(
        item.access_role.as_deref(),
        Some("reader") | Some("freeBusyReader")
    );
    let name = item
        .summary_override
        .filter(|s| !s.trim().is_empty())
        .or(item.summary)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Calendar".to_string());

    Calendar {
        id: format!("cal:{account_id}:{}", item.id),
        account_id: account_id.to_string(),
        provider: ProviderType::Google,
        remote_id: Some(item.id),
        name,
        color: item
            .background_color
            .filter(|c| !c.trim().is_empty())
            .unwrap_or_else(|| "#0A84FF".to_string()),
        is_visible: item.selected.unwrap_or(true),
        is_primary: item.primary.unwrap_or(false),
        is_read_only,
        timezone: item.time_zone,
        sync_token: None,
        etag: item.etag,
    }
}

pub(crate) fn map_google_event_to_calendar_event(
    account_id: &str,
    calendar_id: &str,
    calendar_timezone: Option<&str>,
    item: GoogleEventItem,
) -> AppResult<Option<CalendarEvent>> {
    let Some(start) = item.start.as_ref() else {
        return Ok(None);
    };
    let Some(end) = item.end.as_ref() else {
        return Ok(None);
    };

    let (start_utc, is_all_day) = parse_google_datetime(start)?;
    let (end_utc, _) = parse_google_datetime(end)?;

    let (rrule, exdates) = extract_google_recurrence(item.recurrence.as_deref());
    let recurrence_id = item
        .original_start_time
        .as_ref()
        .and_then(|o| parse_google_datetime(o).ok().map(|(dt, _)| dt))
        .or(item.recurring_event_id);

    let (meeting_url, meeting_provider) = extract_google_meeting(
        item.hangout_link.as_deref(),
        item.conference_data.as_ref(),
    );

    let status = match item.status.as_deref() {
        Some("tentative") => EventStatus::Tentative,
        Some("cancelled") => EventStatus::Cancelled,
        _ => EventStatus::Confirmed,
    };

    let attendees = item
        .attendees
        .into_iter()
        .map(|a| Attendee {
            email: a.email,
            name: a.display_name,
            response_status: match a.response_status.as_deref() {
                Some("accepted") => AttendeeStatus::Accepted,
                Some("declined") => AttendeeStatus::Declined,
                Some("tentative") => AttendeeStatus::Tentative,
                _ => AttendeeStatus::NeedsAction,
            },
            is_organizer: a.organizer.unwrap_or(false),
        })
        .collect();

    let reminders = item
        .reminders
        .map(|r| {
            r.overrides
                .into_iter()
                .map(|o| Reminder {
                    minutes_before: o.minutes,
                    method: match o.method.as_str() {
                        "email" => ReminderMethod::Email,
                        _ => ReminderMethod::Popup,
                    },
                })
                .collect()
        })
        .unwrap_or_default();

    let now = Utc::now().to_rfc3339();
    let remote_updated_at = item
        .updated
        .as_deref()
        .and_then(normalize_rfc3339_utc)
        .or_else(|| item.updated.clone());
    let created_at = item
        .created
        .as_deref()
        .and_then(normalize_rfc3339_utc)
        .unwrap_or_else(|| now.clone());

    Ok(Some(CalendarEvent {
        id: format!("evt:{account_id}:{}", item.id),
        calendar_id: calendar_id.to_string(),
        account_id: account_id.to_string(),
        remote_id: Some(item.id),
        ical_uid: item.i_cal_uid,
        etag: item.etag,
        title: item
            .summary
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "(No title)".to_string()),
        description: item
            .description
            .and_then(|raw| sanitize_html_description(&raw)),
        location: item.location.filter(|s| !s.is_empty()),
        start_utc,
        end_utc,
        original_timezone: start
            .time_zone
            .clone()
            .or_else(|| calendar_timezone.map(ToString::to_string)),
        is_all_day,
        rrule,
        recurrence_id,
        exdates,
        status,
        meeting_url,
        meeting_provider,
        attendees,
        reminders,
        color_override: None,
        linked_calendar_ids: vec![calendar_id.to_string()],
        sync_state: EventSyncState::Synced,
        local_updated_at: remote_updated_at.clone().unwrap_or_else(|| now.clone()),
        remote_updated_at,
        created_at,
    }))
}

fn parse_google_datetime(dt: &GoogleEventDateTime) -> AppResult<(String, bool)> {
    if let Some(ref date_time) = dt.date_time {
        let parsed = DateTime::parse_from_rfc3339(date_time).map_err(|e| {
            AppError::Sync(format!("Invalid Google RFC3339 dateTime '{date_time}': {e}"))
        })?;
        return Ok((parsed.with_timezone(&Utc).to_rfc3339(), false));
    }

    if let Some(ref date_str) = dt.date {
        let date = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").map_err(|e| {
            AppError::Sync(format!("Invalid Google all-day date '{date_str}': {e}"))
        })?;
        return Ok((format!("{}T00:00:00Z", date.format("%Y-%m-%d")), true));
    }

    Err(AppError::Sync(
        "Google event dateTime object had neither dateTime nor date".into(),
    ))
}

fn extract_google_recurrence(lines: Option<&[String]>) -> (Option<String>, Vec<String>) {
    let Some(lines) = lines else {
        return (None, Vec::new());
    };

    let mut rrule = None;
    let mut exdates = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("RRULE:") {
            rrule = Some(rest.to_string());
        } else if trimmed.starts_with("EXDATE") {
            if let Some((_, values)) = trimmed.split_once(':') {
                for val in values.split(',') {
                    let clean = val.trim();
                    if !clean.is_empty() {
                        exdates.push(clean.to_string());
                    }
                }
            }
        }
    }

    (rrule, exdates)
}

fn extract_google_meeting(
    hangout_link: Option<&str>,
    conference_data: Option<&GoogleConferenceData>,
) -> (Option<String>, Option<MeetingProvider>) {
    if let Some(link) = hangout_link.map(str::trim).filter(|s| !s.is_empty()) {
        let provider = detect_meeting_provider(link, MeetingProvider::GoogleMeet);
        return (Some(link.to_string()), Some(provider));
    }

    if let Some(conf) = conference_data {
        for entry in &conf.entry_points {
            if entry.entry_point_type.as_deref() == Some("video") {
                if let Some(uri) = entry.uri.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let provider = detect_meeting_provider(uri, MeetingProvider::GoogleMeet);
                    return (Some(uri.to_string()), Some(provider));
                }
            }
        }
    }

    (None, None)
}

fn extract_push_result(item: &GoogleEventItem) -> RemotePushResult {
    let (meeting_url, meeting_provider) = extract_google_meeting(
        item.hangout_link.as_deref(),
        item.conference_data.as_ref(),
    );
    RemotePushResult {
        remote_id: item.id.clone(),
        etag: item.etag.clone(),
        remote_updated_at: item
            .updated
            .as_deref()
            .and_then(normalize_rfc3339_utc)
            .or_else(|| item.updated.clone()),
        meeting_url,
        meeting_provider,
    }
}

pub(crate) fn build_google_event_payload(event: &CalendarEvent) -> GoogleEventWritePayload {
    let (start, end) = if event.is_all_day {
        let start_date = extract_iso_date(&event.start_utc)
            .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());
        let mut end_date = extract_iso_date(&event.end_utc).unwrap_or_else(|| start_date.clone());

        if let (Ok(s), Ok(e)) = (
            NaiveDate::parse_from_str(&start_date, "%Y-%m-%d"),
            NaiveDate::parse_from_str(&end_date, "%Y-%m-%d"),
        ) {
            if e <= s {
                if let Some(next) = s.succ_opt() {
                    end_date = next.format("%Y-%m-%d").to_string();
                }
            }
        }

        (
            GoogleEventDateTime {
                date: Some(start_date),
                date_time: None,
                time_zone: None,
            },
            GoogleEventDateTime {
                date: Some(end_date),
                date_time: None,
                time_zone: None,
            },
        )
    } else {
        let tz = event
            .original_timezone
            .clone()
            .unwrap_or_else(|| "UTC".to_string());
        (
            GoogleEventDateTime {
                date: None,
                date_time: Some(event.start_utc.clone()),
                time_zone: Some(tz.clone()),
            },
            GoogleEventDateTime {
                date: None,
                date_time: Some(event.end_utc.clone()),
                time_zone: Some(tz),
            },
        )
    };

    let recurrence = event
        .rrule
        .as_deref()
        .map(|r| {
            let trimmed = r.trim();
            trimmed.strip_prefix("RRULE:").unwrap_or(trimmed).trim()
        })
        .filter(|r| !r.is_empty())
        .map(|rule_body| {
            let mut lines = vec![format!("RRULE:{rule_body}")];
            if !event.exdates.is_empty() {
                lines.push(format!("EXDATE:{}", event.exdates.join(",")));
            }
            lines
        });

    let attendees = event
        .attendees
        .iter()
        .filter_map(|a| {
            let email = a.email.trim();
            if email.is_empty() {
                return None;
            }
            let display_name = a
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let response_status = match a.response_status {
                AttendeeStatus::NeedsAction => None,
                AttendeeStatus::Accepted => Some("accepted".to_string()),
                AttendeeStatus::Declined => Some("declined".to_string()),
                AttendeeStatus::Tentative => Some("tentative".to_string()),
            };
            Some(GoogleAttendee {
                email: email.to_string(),
                display_name,
                response_status,
                organizer: None,
            })
        })
        .collect();

    let mut sorted_reminders = event.reminders.clone();
    sorted_reminders.sort_by_key(|r| r.minutes_before);

    let mut seen: Vec<(ReminderMethod, i32)> = Vec::new();
    let overrides: Vec<GoogleReminderOverride> = sorted_reminders
        .into_iter()
        .filter(|r| {
            let key = (r.method, r.minutes_before);
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        })
        .take(5)
        .map(|r| GoogleReminderOverride {
            method: match r.method {
                ReminderMethod::Email => "email",
                ReminderMethod::Popup => "popup",
            }
            .to_string(),
            minutes: r.minutes_before,
        })
        .collect();

    let reminders = if overrides.is_empty() {
        GoogleReminders {
            use_default: true,
            overrides: Vec::new(),
        }
    } else {
        GoogleReminders {
            use_default: false,
            overrides,
        }
    };

    let status = match event.status {
        EventStatus::Confirmed => "confirmed",
        EventStatus::Tentative => "tentative",
        EventStatus::Cancelled => "cancelled",
    }
    .to_string();

    GoogleEventWritePayload {
        summary: event.title.clone(),
        description: event.description.clone(),
        location: event.location.clone(),
        start,
        end,
        recurrence,
        status,
        attendees,
        reminders,
    }
}

fn extract_iso_date(iso: &str) -> Option<String> {
    if iso.len() >= 10 {
        let candidate = &iso[..10];
        if NaiveDate::parse_from_str(candidate, "%Y-%m-%d").is_ok() {
            return Some(candidate.to_string());
        }
    }
    None
}

fn normalize_rfc3339_utc(raw: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc).to_rfc3339())
}

fn parse_utc_datetime_or_date(raw: &str) -> AppResult<(DateTime<Utc>, bool)> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok((dt.with_timezone(&Utc), false));
    }
    if trimmed.len() == 10 {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            return Ok((date.and_time(chrono::NaiveTime::MIN).and_utc(), true));
        }
    }
    Err(AppError::Validation(format!(
        "Invalid UTC timestamp for recurring instance: '{raw}'"
    )))
}

pub(crate) fn format_google_deterministic_instance_id(
    master_remote_id: &str,
    original_start_utc: &str,
    is_all_day: bool,
) -> AppResult<String> {
    let (orig_dt, parsed_date_only) = parse_utc_datetime_or_date(original_start_utc)?;
    if is_all_day || parsed_date_only {
        Ok(format!("{master_remote_id}_{}", orig_dt.format("%Y%m%d")))
    } else {
        Ok(format!(
            "{master_remote_id}_{}",
            orig_dt.format("%Y%m%dT%H%M%SZ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_google_event_with_hangout_link_and_rrule() {
        let raw_json = r#"{
            "id": "g-evt-1",
            "status": "confirmed",
            "etag": "\"etag-123\"",
            "iCalUID": "uid-1@google.com",
            "summary": "Product Review",
            "description": "Weekly review",
            "location": "Online",
            "start": { "dateTime": "2026-12-11T10:00:00-03:00", "timeZone": "America/Argentina/Buenos_Aires" },
            "end": { "dateTime": "2026-12-11T11:00:00-03:00", "timeZone": "America/Argentina/Buenos_Aires" },
            "recurrence": ["RRULE:FREQ=WEEKLY;BYDAY=FR", "EXDATE:20261225T130000Z"],
            "hangoutLink": "https://meet.google.com/abc-defg-hij",
            "attendees": [
                { "email": "alice@example.com", "displayName": "Alice", "responseStatus": "accepted", "organizer": true }
            ],
            "reminders": {
                "useDefault": false,
                "overrides": [{ "method": "popup", "minutes": 10 }]
            },
            "updated": "2026-12-10T18:00:00.000Z",
            "created": "2026-12-01T12:00:00.000Z"
        }"#;

        let item: GoogleEventItem = serde_json::from_str(raw_json).expect("parse google json");
        let mapped = map_google_event_to_calendar_event(
            "google:alice@example.com",
            "cal:google:primary",
            Some("UTC"),
            item,
        )
        .expect("map event")
        .expect("non-empty event");

        assert_eq!(mapped.remote_id.as_deref(), Some("g-evt-1"));
        assert_eq!(mapped.title, "Product Review");
        assert_eq!(mapped.start_utc, "2026-12-11T13:00:00+00:00");
        assert_eq!(mapped.end_utc, "2026-12-11T14:00:00+00:00");
        assert!(!mapped.is_all_day);
        assert_eq!(mapped.rrule.as_deref(), Some("FREQ=WEEKLY;BYDAY=FR"));
        assert_eq!(mapped.exdates, vec!["20261225T130000Z"]);
        assert_eq!(
            mapped.meeting_url.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(mapped.meeting_provider, Some(MeetingProvider::GoogleMeet));
        assert_eq!(mapped.attendees.len(), 1);
        assert_eq!(mapped.attendees[0].response_status, AttendeeStatus::Accepted);
        assert!(mapped.attendees[0].is_organizer);
        assert_eq!(mapped.reminders.len(), 1);
        assert_eq!(mapped.reminders[0].minutes_before, 10);
    }

    #[test]
    fn maps_google_conference_data_video_entry_point() {
        let raw_json = r#"{
            "id": "g-evt-2",
            "status": "confirmed",
            "summary": "All Day Holiday",
            "start": { "date": "2026-12-25" },
            "end": { "date": "2026-12-26" },
            "conferenceData": {
                "entryPoints": [
                    { "entryPointType": "phone", "uri": "tel:+1-555-0100" },
                    { "entryPointType": "video", "uri": "https://meet.google.com/xyz-1234-abc" }
                ]
            }
        }"#;

        let item: GoogleEventItem = serde_json::from_str(raw_json).expect("parse google json");
        let mapped =
            map_google_event_to_calendar_event("google:u@test", "cal-1", None, item)
                .expect("map")
                .expect("some");

        assert!(mapped.is_all_day);
        assert_eq!(mapped.start_utc, "2026-12-25T00:00:00Z");
        assert_eq!(mapped.end_utc, "2026-12-26T00:00:00Z");
        assert_eq!(
            mapped.meeting_url.as_deref(),
            Some("https://meet.google.com/xyz-1234-abc")
        );
        assert_eq!(mapped.meeting_provider, Some(MeetingProvider::GoogleMeet));
    }

    #[test]
    fn builds_google_payload_with_rrule_prefix_and_all_day_dates() {
        let event = CalendarEvent {
            id: "e1".into(),
            calendar_id: "c1".into(),
            account_id: "a1".into(),
            remote_id: None,
            ical_uid: None,
            etag: None,
            title: "Offsite".into(),
            description: Some("Annual".into()),
            location: None,
            start_utc: "2026-12-20T00:00:00Z".into(),
            end_utc: "2026-12-20T00:00:00Z".into(),
            original_timezone: None,
            is_all_day: true,
            rrule: Some("FREQ=YEARLY".into()),
            recurrence_id: None,
            exdates: vec![],
            status: EventStatus::Confirmed,
            meeting_url: None,
            meeting_provider: None,
            attendees: vec![],
            reminders: vec![],
            color_override: None,
            linked_calendar_ids: vec!["c1".into()],
            sync_state: EventSyncState::PendingCreate,
            local_updated_at: "2026-12-10T00:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };

        let payload = build_google_event_payload(&event);
        assert_eq!(payload.start.date.as_deref(), Some("2026-12-20"));
        assert_eq!(payload.end.date.as_deref(), Some("2026-12-21"));
        assert_eq!(payload.recurrence, Some(vec!["RRULE:FREQ=YEARLY".into()]));
    }

    #[test]
    fn google_deterministic_instance_id_and_empty_rrule_payload() {
        let timed_id = format_google_deterministic_instance_id(
            "master123",
            "2026-12-15T14:30:00+00:00",
            false,
        )
        .expect("timed id");
        assert_eq!(timed_id, "master123_20261215T143000Z");

        let all_day_id = format_google_deterministic_instance_id(
            "master123",
            "2026-12-15T00:00:00Z",
            true,
        )
        .expect("all day id");
        assert_eq!(all_day_id, "master123_20261215");

        let mut event = CalendarEvent {
            id: "e2".into(),
            calendar_id: "c1".into(),
            account_id: "a1".into(),
            remote_id: None,
            ical_uid: None,
            etag: None,
            title: "Single Instance".into(),
            description: None,
            location: None,
            start_utc: "2026-12-15T14:30:00Z".into(),
            end_utc: "2026-12-15T15:30:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: None,
            recurrence_id: Some("2026-12-15T14:30:00Z".into()),
            exdates: vec![],
            status: EventStatus::Confirmed,
            meeting_url: None,
            meeting_provider: None,
            attendees: vec![],
            reminders: vec![],
            color_override: None,
            linked_calendar_ids: vec!["c1".into()],
            sync_state: EventSyncState::PendingUpdate,
            local_updated_at: "2026-12-10T00:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };
        assert_eq!(build_google_event_payload(&event).recurrence, None);

        event.rrule = Some("   ".into());
        assert_eq!(build_google_event_payload(&event).recurrence, None);

        event.rrule = Some("RRULE:".into());
        assert_eq!(build_google_event_payload(&event).recurrence, None);
    }

    #[tokio::test]
    async fn google_resolves_and_patches_or_deletes_recurring_instance() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock google");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let server_task = tokio::spawn(async move {
            // 1) GET /instances -> returns matched instance
            // 2) PATCH /events/master-1_20261215T140000Z
            // 3) GET /instances -> empty items (falls back to deterministic ID)
            // 4) DELETE /events/master-1_20261222T140000Z -> 404 (accepted as Ok)
            for step in 0..4 {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");

                let (status_line, body) = match step {
                    0 => {
                        assert!(first_line.starts_with("GET /calendar/v3/calendars/primary/events/master-1/instances?"));
                        assert!(first_line.contains("timeMin="));
                        assert!(first_line.contains("timeMax="));
                        (
                            "200 OK",
                            r#"{
                                "items": [
                                    {
                                        "id": "master-1_20261215T140000Z",
                                        "originalStartTime": { "dateTime": "2026-12-15T14:00:00Z" },
                                        "start": { "dateTime": "2026-12-15T14:00:00Z" },
                                        "end": { "dateTime": "2026-12-15T15:00:00Z" }
                                    }
                                ]
                            }"#
                            .to_string(),
                        )
                    }
                    1 => {
                        assert!(first_line.starts_with("PATCH /calendar/v3/calendars/primary/events/master-1_20261215T140000Z "));
                        assert!(!req.contains("\"recurrence\""));
                        assert!(req.contains("\"status\":\"confirmed\""));
                        (
                            "200 OK",
                            r#"{
                                "id": "master-1_20261215T140000Z",
                                "etag": "\"etag-occ-1\"",
                                "status": "confirmed",
                                "summary": "Edited Instance",
                                "updated": "2026-12-11T10:00:00Z"
                            }"#
                            .to_string(),
                        )
                    }
                    2 => {
                        assert!(first_line.starts_with("GET /calendar/v3/calendars/primary/events/master-1/instances?"));
                        ("200 OK", r#"{"items": []}"#.to_string())
                    }
                    _ => {
                        assert!(first_line.starts_with("DELETE /calendar/v3/calendars/primary/events/master-1_20261222T140000Z "));
                        ("404 Not Found", r#"{"error":{"code":404}}"#.to_string())
                    }
                };

                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await.expect("write");
            }
        });

        let provider = GoogleCalendarProvider::with_base_url(&base_url);
        let account = Account {
            id: "google:u1".into(),
            provider: ProviderType::Google,
            email: "u1@gmail.com".into(),
            display_name: "U1".into(),
            avatar_url: None,
            status: crate::models::AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        };
        let calendar = Calendar {
            id: "cal:google:u1:primary".into(),
            account_id: account.id.clone(),
            provider: ProviderType::Google,
            remote_id: Some("primary".into()),
            name: "Primary".into(),
            color: "#0A84FF".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: Some("UTC".into()),
            sync_token: None,
            etag: None,
        };
        let inst_event = CalendarEvent {
            id: "evt-inst-1".into(),
            calendar_id: calendar.id.clone(),
            account_id: account.id.clone(),
            remote_id: None,
            ical_uid: None,
            etag: None,
            title: "Edited Instance".into(),
            description: None,
            location: None,
            start_utc: "2026-12-15T15:00:00Z".into(),
            end_utc: "2026-12-15T16:00:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: Some("FREQ=WEEKLY".into()),
            recurrence_id: Some("2026-12-15T14:00:00Z".into()),
            exdates: vec![],
            status: EventStatus::Cancelled,
            meeting_url: None,
            meeting_provider: None,
            attendees: vec![],
            reminders: vec![],
            color_override: None,
            linked_calendar_ids: vec![calendar.id.clone()],
            sync_state: EventSyncState::PendingUpdate,
            local_updated_at: "2026-12-11T10:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        };

        let pushed = provider
            .push_update_recurring_instance(
                &account,
                &calendar,
                "master-1",
                "2026-12-15T14:00:00Z",
                &inst_event,
                "tok",
            )
            .await
            .expect("push_update_recurring_instance");
        assert_eq!(pushed.remote_id, "master-1_20261215T140000Z");

        provider
            .push_delete_recurring_instance(
                &account,
                &calendar,
                "master-1",
                "2026-12-22T14:00:00Z",
                "tok",
            )
            .await
            .expect("push_delete_recurring_instance");

        server_task.await.expect("server done");
    }

    #[test]
    fn builds_google_payload_deduplicates_sorts_and_caps_reminders_at_five() {
        let base_event = CalendarEvent {
            id: "evt-rem".into(),
            calendar_id: "cal-1".into(),
            account_id: "acc-1".into(),
            remote_id: None,
            ical_uid: None,
            etag: None,
            title: "Reminder Cap Test".into(),
            description: None,
            location: None,
            start_utc: "2026-12-20T10:00:00Z".into(),
            end_utc: "2026-12-20T11:00:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: None,
            recurrence_id: None,
            exdates: vec![],
            status: EventStatus::Confirmed,
            meeting_url: None,
            meeting_provider: None,
            attendees: vec![],
            reminders: vec![
                Reminder {
                    minutes_before: 1440,
                    method: ReminderMethod::Email,
                },
                Reminder {
                    minutes_before: 15,
                    method: ReminderMethod::Popup,
                },
                Reminder {
                    minutes_before: 15,
                    method: ReminderMethod::Email,
                },
                Reminder {
                    minutes_before: 15,
                    method: ReminderMethod::Popup,
                },
                Reminder {
                    minutes_before: 60,
                    method: ReminderMethod::Popup,
                },
                Reminder {
                    minutes_before: 5,
                    method: ReminderMethod::Popup,
                },
                Reminder {
                    minutes_before: 30,
                    method: ReminderMethod::Email,
                },
                Reminder {
                    minutes_before: 60,
                    method: ReminderMethod::Popup,
                },
            ],
            color_override: None,
            linked_calendar_ids: vec!["cal-1".into()],
            sync_state: EventSyncState::PendingCreate,
            local_updated_at: "2026-12-10T00:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };

        let payload = build_google_event_payload(&base_event);
        assert!(!payload.reminders.use_default);
        assert_eq!(payload.reminders.overrides.len(), 5);
        let summary: Vec<(&str, i32)> = payload
            .reminders
            .overrides
            .iter()
            .map(|o| (o.method.as_str(), o.minutes))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("popup", 5),
                ("popup", 15),
                ("email", 15),
                ("email", 30),
                ("popup", 60),
            ]
        );

        let mut empty_event = base_event;
        empty_event.reminders = vec![];
        let empty_payload = build_google_event_payload(&empty_event);
        assert!(empty_payload.reminders.use_default);
        assert!(empty_payload.reminders.overrides.is_empty());
    }

    #[tokio::test]
    async fn push_create_event_with_attendees_sends_updates_all_and_sanitizes_payload() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock google create");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.expect("read");
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req.lines().next().unwrap_or("").to_string();
            assert!(
                first_line.contains("POST /calendar/v3/calendars/primary/events?sendUpdates=all"),
                "expected sendUpdates=all query, got {first_line}"
            );
            let body_part = req.split("\r\n\r\n").nth(1).unwrap_or("");
            assert!(body_part.contains("guest@example.com"));
            assert!(!body_part.contains("\"organizer\""));
            assert!(!body_part.contains("needsAction"));

            let resp_body = r#"{
                "id": "g-created-att-1",
                "status": "confirmed",
                "summary": "Reunión con invitados",
                "attendees": [{ "email": "guest@example.com", "responseStatus": "needsAction" }]
            }"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            socket.write_all(resp.as_bytes()).await.expect("write");
        });

        let provider = GoogleCalendarProvider::with_base_url(base_url);
        let account = Account {
            id: "google:me".into(),
            provider: ProviderType::Google,
            email: "me@gmail.com".into(),
            display_name: "Me".into(),
            avatar_url: None,
            status: crate::models::AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };
        let calendar = Calendar {
            id: "cal-g-1".into(),
            account_id: account.id.clone(),
            provider: ProviderType::Google,
            remote_id: Some("primary".into()),
            name: "Personal".into(),
            color: "#0A84FF".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: Some("UTC".into()),
            sync_token: None,
            etag: None,
        };
        let event = CalendarEvent {
            id: "evt-att-1".into(),
            calendar_id: calendar.id.clone(),
            account_id: account.id.clone(),
            remote_id: None,
            ical_uid: Some("uid-att-1@chronos".into()),
            etag: None,
            title: "Reunión con invitados".into(),
            description: None,
            location: None,
            start_utc: "2026-12-20T14:00:00Z".into(),
            end_utc: "2026-12-20T15:00:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: None,
            recurrence_id: None,
            exdates: vec![],
            status: EventStatus::Confirmed,
            meeting_url: None,
            meeting_provider: None,
            attendees: vec![
                Attendee {
                    email: "  guest@example.com  ".into(),
                    name: Some("   ".into()),
                    response_status: AttendeeStatus::NeedsAction,
                    is_organizer: true,
                },
                Attendee {
                    email: "   ".into(),
                    name: None,
                    response_status: AttendeeStatus::NeedsAction,
                    is_organizer: false,
                },
            ],
            reminders: vec![],
            color_override: None,
            linked_calendar_ids: vec![calendar.id.clone()],
            sync_state: EventSyncState::PendingCreate,
            local_updated_at: "2026-12-10T00:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };

        let res = provider
            .push_create_event(&account, &calendar, &event, "tok")
            .await
            .expect("push_create_event");
        assert_eq!(res.remote_id, "g-created-att-1");
        server_task.await.expect("server done");
    }
}
