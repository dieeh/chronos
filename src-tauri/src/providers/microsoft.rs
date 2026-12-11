use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Utc};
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

const DEFAULT_GRAPH_API_BASE: &str = "https://graph.microsoft.com/v1.0";
const GRAPH_PREFER_HEADER: &str = "outlook.timezone=\"UTC\", outlook.body-content-type=\"text\"";
const INITIAL_SYNC_WINDOW_DAYS: i64 = 365;

fn log_graph_error(context: &str, detail: &str) {
    let preview = sanitize_for_log(detail, 300);
    tracing::error!(context, detail = %preview, "Microsoft Graph error");
}

/// Microsoft Graph Calendar API v1.0 provider.
#[derive(Debug, Clone)]
pub struct MicrosoftGraphProvider {
    http: reqwest::Client,
    base_url: String,
}

impl Default for MicrosoftGraphProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl MicrosoftGraphProvider {
    /// Creates a provider targeting the production Microsoft Graph v1.0 endpoint.
    pub fn new() -> Self {
        Self::with_base_url(DEFAULT_GRAPH_API_BASE)
    }

    /// Creates a provider with a custom Graph API base URL (useful for testing).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let http = build_hardened_http_client(&base_url);
        Self { http, base_url }
    }

    fn calendar_events_url(&self, calendar_remote_id: &str) -> String {
        format!(
            "{}/me/calendars/{}/events",
            self.base_url,
            encode_path_segment(calendar_remote_id)
        )
    }

    fn calendar_view_url(
        &self,
        calendar_remote_id: &str,
        start_utc: DateTime<Utc>,
        end_utc: DateTime<Utc>,
    ) -> AppResult<String> {
        let base = format!(
            "{}/me/calendars/{}/calendarView",
            self.base_url,
            encode_path_segment(calendar_remote_id)
        );
        let start_iso = start_utc.to_rfc3339();
        let end_iso = end_utc.to_rfc3339();
        let url = Url::parse_with_params(
            &base,
            &[("startDateTime", start_iso.as_str()), ("endDateTime", end_iso.as_str())],
        )
        .map_err(|e| AppError::Sync(format!("Failed to build Microsoft calendarView URL: {e}")))?;
        Ok(url.into())
    }

    fn calendar_events_delta_url(&self, calendar_remote_id: &str) -> String {
        format!(
            "{}/me/calendars/{}/events/delta",
            self.base_url,
            encode_path_segment(calendar_remote_id)
        )
    }

    async fn fetch_calendar_view_pages(
        &self,
        account: &Account,
        calendar: &Calendar,
        initial_url: String,
        access_token: &str,
    ) -> AppResult<Vec<CalendarEvent>> {
        let mut events = Vec::new();
        let mut seen_remote_ids = HashSet::new();
        let mut next_url = Some(initial_url);

        while let Some(url) = next_url {
            let response = self
                .http
                .get(&url)
                .bearer_auth(access_token)
                .header("Prefer", GRAPH_PREFER_HEADER)
                .send()
                .await
                .map_err(|e| {
                    log_graph_error("calendarView request failed", &e.to_string());
                    AppError::Network(format!("Microsoft calendarView failed: {e}"))
                })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                log_graph_error("calendarView body read failed", &e.to_string());
                AppError::Network(format!("Failed reading Microsoft calendarView body: {e}"))
            })?;

            if !status.is_success() {
                log_graph_error(
                    &format!("calendarView HTTP {} for calendar {}", status.as_u16(), calendar.name),
                    &body,
                );
                return Err(map_http_status_error_with_retry(
                    "Microsoft Graph",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let page: GraphEventsDeltaResponse = serde_json::from_str(&body).map_err(|e| {
                log_graph_error(
                    &format!("calendarView JSON parse error ({e})"),
                    &body,
                );
                AppError::Sync(format!("Invalid Microsoft calendarView JSON: {e}"))
            })?;

            for item in page.value {
                if item.removed.is_some() {
                    continue;
                }
                if !seen_remote_ids.insert(item.id.clone()) {
                    continue;
                }
                match map_graph_event_to_calendar_event(
                    &account.id,
                    &calendar.id,
                    calendar.timezone.as_deref(),
                    item,
                ) {
                    Ok(Some(mapped)) => events.push(mapped),
                    Ok(None) => {}
                    Err(err) => {
                        log_graph_error("calendarView event mapping skipped", &err.to_string());
                    }
                }
            }

            next_url = page.odata_next_link.filter(|s| !s.is_empty());
        }

        Ok(events)
    }

    async fn fetch_delta_pages(
        &self,
        account: &Account,
        calendar: &Calendar,
        initial_url: String,
        access_token: &str,
        collect_events: bool,
    ) -> AppResult<RemoteDeltaResult> {
        let mut upserted_events = Vec::new();
        let mut deleted_remote_ids = Vec::new();
        let mut next_delta_link: Option<String> = None;
        let mut next_url = Some(initial_url);

        while let Some(url) = next_url {
            let response = self
                .http
                .get(&url)
                .bearer_auth(access_token)
                .header("Prefer", GRAPH_PREFER_HEADER)
                .send()
                .await
                .map_err(|e| {
                    log_graph_error("events/delta request failed", &e.to_string());
                    AppError::Network(format!("Microsoft pull_events failed: {e}"))
                })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                log_graph_error("events/delta body read failed", &e.to_string());
                AppError::Network(format!("Failed reading Microsoft delta body: {e}"))
            })?;

            if status.as_u16() == 410
                || (status.as_u16() == 400
                    && (body.contains("SyncStateNotFound")
                        || body.contains("resyncRequired")
                        || body.contains("SyncStateInvalid")))
            {
                return Ok(RemoteDeltaResult {
                    upserted_events: Vec::new(),
                    deleted_remote_ids: Vec::new(),
                    next_sync_token: None,
                    full_resync_required: true,
                });
            }

            if !status.is_success() {
                log_graph_error(
                    &format!("events/delta HTTP {} for calendar {}", status.as_u16(), calendar.name),
                    &body,
                );
                return Err(map_http_status_error_with_retry(
                    "Microsoft Graph",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let page: GraphEventsDeltaResponse = serde_json::from_str(&body).map_err(|e| {
                log_graph_error(&format!("events/delta JSON parse error ({e})"), &body);
                AppError::Sync(format!("Invalid Microsoft delta JSON: {e}"))
            })?;

            if collect_events {
                let cal_remote_id = calendar.remote_id.as_deref().unwrap_or("");
                for item in page.value {
                    if item.removed.is_some() {
                        deleted_remote_ids.push(item.id);
                        continue;
                    }

                    let hydrated_item = if (item.subject.is_none()
                        || item.start.is_none()
                        || item.end.is_none())
                        && !cal_remote_id.is_empty()
                    {
                        match self
                            .fetch_full_event(cal_remote_id, &item.id, access_token)
                            .await
                        {
                            Ok(Some(full)) => full,
                            Ok(None) => {
                                deleted_remote_ids.push(item.id);
                                continue;
                            }
                            Err(AppError::Auth(msg)) => return Err(AppError::Auth(msg)),
                            Err(err) => {
                                log_graph_error(
                                    &format!("delta partial hydration failed for {}", item.id),
                                    &err.to_string(),
                                );
                                item
                            }
                        }
                    } else {
                        item
                    };

                    match map_graph_event_to_calendar_event(
                        &account.id,
                        &calendar.id,
                        calendar.timezone.as_deref(),
                        hydrated_item,
                    ) {
                        Ok(Some(mapped)) => upserted_events.push(mapped),
                        Ok(None) => {}
                        Err(err) => {
                            log_graph_error("events/delta event mapping skipped", &err.to_string());
                        }
                    }
                }
            }

            if let Some(delta) = page.odata_delta_link.filter(|s| !s.is_empty()) {
                next_delta_link = Some(delta);
            }

            next_url = page.odata_next_link.filter(|s| !s.is_empty());
        }

        Ok(RemoteDeltaResult {
            upserted_events,
            deleted_remote_ids,
            next_sync_token: next_delta_link,
            full_resync_required: false,
        })
    }

    async fn fetch_full_event(
        &self,
        calendar_remote_id: &str,
        event_remote_id: &str,
        access_token: &str,
    ) -> AppResult<Option<GraphEventItem>> {
        let response = self
            .http
            .get(self.event_item_url(calendar_remote_id, event_remote_id))
            .bearer_auth(access_token)
            .header("Prefer", GRAPH_PREFER_HEADER)
            .send()
            .await
            .map_err(|e| AppError::Network(format!("Microsoft fetch_full_event failed: {e}")))?;

        let status = response.status();
        if status.as_u16() == 404 || status.as_u16() == 410 {
            return Ok(None);
        }

        let retry_after = parse_retry_after_header(response.headers());
        let body = response.text().await.map_err(|e| {
            AppError::Network(format!("Failed reading Microsoft full event body: {e}"))
        })?;

        if !status.is_success() {
            log_graph_error(
                &format!(
                    "fetch_full_event HTTP {} for {}",
                    status.as_u16(),
                    event_remote_id
                ),
                &body,
            );
            return Err(map_http_status_error_with_retry(
                "Microsoft Graph",
                status,
                retry_after,
                &body,
            ));
        }

        let item: GraphEventItem = serde_json::from_str(&body).map_err(|e| {
            log_graph_error(&format!("fetch_full_event JSON parse error ({e})"), &body);
            AppError::Sync(format!("Invalid Microsoft full event JSON: {e}"))
        })?;
        Ok(Some(item))
    }

    fn event_item_url(&self, calendar_remote_id: &str, event_remote_id: &str) -> String {
        format!(
            "{}/me/calendars/{}/events/{}",
            self.base_url,
            encode_path_segment(calendar_remote_id),
            encode_path_segment(event_remote_id)
        )
    }

    fn event_instances_url(
        &self,
        calendar_remote_id: &str,
        master_remote_id: &str,
        start_utc: DateTime<Utc>,
        end_utc: DateTime<Utc>,
    ) -> AppResult<String> {
        let base = format!(
            "{}/me/calendars/{}/events/{}/instances",
            self.base_url,
            encode_path_segment(calendar_remote_id),
            encode_path_segment(master_remote_id)
        );
        let start_iso = start_utc.to_rfc3339();
        let end_iso = end_utc.to_rfc3339();
        let url = Url::parse_with_params(
            &base,
            &[
                ("startDateTime", start_iso.as_str()),
                ("endDateTime", end_iso.as_str()),
            ],
        )
        .map_err(|e| AppError::Sync(format!("Failed to build Microsoft instances URL: {e}")))?;
        Ok(url.into())
    }

    pub(crate) async fn resolve_graph_instance_id(
        &self,
        cal_remote_id: &str,
        master_remote_id: &str,
        original_start_utc: &str,
        access_token: &str,
    ) -> AppResult<Option<String>> {
        let orig_dt = parse_utc_timestamp(original_start_utc)?;
        let orig_date = orig_dt.format("%Y-%m-%d").to_string();
        let start_window = orig_dt - chrono::Duration::hours(24);
        let end_window = orig_dt + chrono::Duration::hours(48);

        let mut next_url = Some(self.event_instances_url(
            cal_remote_id,
            master_remote_id,
            start_window,
            end_window,
        )?);
        let mut date_fallback: Option<String> = None;

        while let Some(url) = next_url {
            let response = self
                .http
                .get(&url)
                .bearer_auth(access_token)
                .header("Prefer", "outlook.timezone=\"UTC\"")
                .send()
                .await
                .map_err(|e| {
                    log_graph_error("event instances request failed", &e.to_string());
                    AppError::Network(format!("Microsoft instances lookup failed: {e}"))
                })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!("Failed reading Microsoft instances body: {e}"))
            })?;

            if status.as_u16() == 404 || status.as_u16() == 410 {
                return Ok(None);
            }

            if !status.is_success() {
                log_graph_error(
                    &format!("instances HTTP {} for master {}", status.as_u16(), master_remote_id),
                    &body,
                );
                return Err(map_http_status_error_with_retry(
                    "Microsoft Graph",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let page: GraphEventsDeltaResponse = serde_json::from_str(&body).map_err(|e| {
                log_graph_error(&format!("instances JSON parse error ({e})"), &body);
                AppError::Sync(format!("Invalid Microsoft instances JSON: {e}"))
            })?;

            for item in page.value {
                if item.removed.is_some() {
                    continue;
                }
                let candidates = extract_graph_occurrence_timestamps(&item);
                if candidates
                    .iter()
                    .any(|cand| (*cand - orig_dt).num_seconds().abs() <= 60)
                {
                    return Ok(Some(item.id));
                }
                if date_fallback.is_none()
                    && candidates
                        .iter()
                        .any(|cand| cand.format("%Y-%m-%d").to_string() == orig_date)
                {
                    date_fallback = Some(item.id);
                }
            }

            next_url = page.odata_next_link.filter(|s| !s.is_empty());
        }

        Ok(date_fallback)
    }
}

impl CalendarProvider for MicrosoftGraphProvider {
    fn provider_type(&self) -> ProviderType {
        ProviderType::Microsoft
    }

    fn list_calendars<'a>(
        &'a self,
        account: &'a Account,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<Vec<Calendar>>> {
        Box::pin(async move {
            let mut calendars = Vec::new();
            let mut next_url = Some(format!("{}/me/calendars", self.base_url));

            while let Some(url) = next_url {
                let response = self
                    .http
                    .get(&url)
                    .bearer_auth(access_token)
                    .send()
                    .await
                    .map_err(|e| {
                        AppError::Network(format!("Microsoft list_calendars failed: {e}"))
                    })?;

                let status = response.status();
                let retry_after = parse_retry_after_header(response.headers());
                let body = response.text().await.map_err(|e| {
                    AppError::Network(format!("Failed reading Microsoft calendars body: {e}"))
                })?;

                if !status.is_success() {
                    log_graph_error(
                        &format!("list_calendars HTTP {}", status.as_u16()),
                        &body,
                    );
                    return Err(map_http_status_error_with_retry(
                        "Microsoft Graph",
                        status,
                        retry_after,
                        &body,
                    ));
                }

                let page: GraphCalendarsResponse = serde_json::from_str(&body).map_err(|e| {
                    log_graph_error(&format!("list_calendars JSON parse error ({e})"), &body);
                    AppError::Sync(format!("Invalid Microsoft calendars JSON: {e}"))
                })?;

                for item in page.value {
                    calendars.push(map_graph_calendar_item(&account.id, item));
                }

                next_url = page.odata_next_link.filter(|s| !s.is_empty());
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

            if let Some(delta_link) = calendar.sync_token.as_ref().filter(|s| !s.is_empty()) {
                return self
                    .fetch_delta_pages(account, calendar, delta_link.clone(), access_token, true)
                    .await;
            }

            // Initial sync: load past and future events across [-365d, +365d] via calendarView,
            // then request /events/delta to obtain a deltaLink for incremental syncs.
            let now = Utc::now();
            let window_start = now - chrono::Duration::days(INITIAL_SYNC_WINDOW_DAYS);
            let window_end = now + chrono::Duration::days(INITIAL_SYNC_WINDOW_DAYS);
            let view_url = self.calendar_view_url(cal_remote_id, window_start, window_end)?;
            let upserted_events = self
                .fetch_calendar_view_pages(account, calendar, view_url, access_token)
                .await?;

            let delta_url = self.calendar_events_delta_url(cal_remote_id);
            let next_sync_token = match self
                .fetch_delta_pages(account, calendar, delta_url, access_token, false)
                .await
            {
                Ok(delta_res) => delta_res.next_sync_token,
                Err(AppError::Auth(msg)) => return Err(AppError::Auth(msg)),
                Err(err) => {
                    log_graph_error(
                        &format!(
                            "Initial events/delta seed skipped for calendar '{}' (calendarView events preserved)",
                            calendar.name
                        ),
                        &err.to_string(),
                    );
                    None
                }
            };

            Ok(RemoteDeltaResult {
                upserted_events,
                deleted_remote_ids: Vec::new(),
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
            let payload = build_graph_event_payload(event);

            let response = self
                .http
                .post(self.calendar_events_url(cal_remote_id))
                .bearer_auth(access_token)
                .header("Prefer", GRAPH_PREFER_HEADER)
                .json(&payload)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Microsoft create event failed: {e}"))
                })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!("Failed reading Microsoft create response: {e}"))
            })?;

            if !status.is_success() {
                log_graph_error(
                    &format!("push_create_event HTTP {}", status.as_u16()),
                    &body,
                );
                return Err(map_http_status_error_with_retry(
                    "Microsoft Graph",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let created: GraphEventItem = serde_json::from_str(&body).map_err(|e| {
                log_graph_error(&format!("push_create_event JSON parse error ({e})"), &body);
                AppError::Sync(format!("Invalid Microsoft created event JSON: {e}"))
            })?;
            Ok(extract_graph_push_result(&created))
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
            let payload = build_graph_event_payload(event);

            let mut request = self
                .http
                .patch(self.event_item_url(cal_remote_id, event_remote_id))
                .bearer_auth(access_token)
                .header("Prefer", GRAPH_PREFER_HEADER)
                .json(&payload);

            if let Some(ref etag) = event.etag {
                let trimmed = etag.trim();
                if trimmed.starts_with("W/\"") || trimmed.starts_with('"') {
                    request = request.header("If-Match", trimmed);
                }
            }

            let response = request.send().await.map_err(|e| {
                AppError::Network(format!("Microsoft update event failed: {e}"))
            })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!("Failed reading Microsoft update response: {e}"))
            })?;

            if !status.is_success() {
                log_graph_error(
                    &format!("push_update_event HTTP {}", status.as_u16()),
                    &body,
                );
                return Err(map_http_status_error_with_retry(
                    "Microsoft Graph",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let updated: GraphEventItem = serde_json::from_str(&body).map_err(|e| {
                log_graph_error(&format!("push_update_event JSON parse error ({e})"), &body);
                AppError::Sync(format!("Invalid Microsoft updated event JSON: {e}"))
            })?;
            Ok(extract_graph_push_result(&updated))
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

            let response = self
                .http
                .delete(self.event_item_url(cal_remote_id, event_remote_id))
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Microsoft delete event failed: {e}"))
                })?;

            let status = response.status();
            if status.is_success() || status.as_u16() == 404 || status.as_u16() == 410 {
                return Ok(());
            }

            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.unwrap_or_default();
            log_graph_error(
                &format!("push_delete_event HTTP {}", status.as_u16()),
                &body,
            );
            Err(map_http_status_error_with_retry(
                "Microsoft Graph",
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

            let occurrence_id = match event
                .remote_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty() && *id != master_remote_id)
            {
                Some(existing) => existing.to_string(),
                None => self
                    .resolve_graph_instance_id(
                        cal_remote_id,
                        master_remote_id,
                        original_start_utc,
                        access_token,
                    )
                    .await?
                    .ok_or_else(|| {
                        AppError::NotFound(format!(
                            "Microsoft Graph occurrence not found for master '{master_remote_id}' at '{original_start_utc}'"
                        ))
                    })?,
            };

            let mut payload = build_graph_event_payload(event);
            payload.recurrence = None;

            let response = self
                .http
                .patch(self.event_item_url(cal_remote_id, &occurrence_id))
                .bearer_auth(access_token)
                .header("Prefer", GRAPH_PREFER_HEADER)
                .json(&payload)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Microsoft update recurring instance failed: {e}"))
                })?;

            let status = response.status();
            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.map_err(|e| {
                AppError::Network(format!(
                    "Failed reading Microsoft update recurring instance response: {e}"
                ))
            })?;

            if !status.is_success() {
                log_graph_error(
                    &format!("push_update_recurring_instance HTTP {}", status.as_u16()),
                    &body,
                );
                return Err(map_http_status_error_with_retry(
                    "Microsoft Graph",
                    status,
                    retry_after,
                    &body,
                ));
            }

            let updated: GraphEventItem = serde_json::from_str(&body).map_err(|e| {
                log_graph_error(
                    &format!("push_update_recurring_instance JSON parse error ({e})"),
                    &body,
                );
                AppError::Sync(format!("Invalid Microsoft updated occurrence JSON: {e}"))
            })?;
            Ok(extract_graph_push_result(&updated))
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

            let Some(occurrence_id) = self
                .resolve_graph_instance_id(
                    cal_remote_id,
                    master_remote_id,
                    original_start_utc,
                    access_token,
                )
                .await?
            else {
                return Ok(());
            };

            let response = self
                .http
                .delete(self.event_item_url(cal_remote_id, &occurrence_id))
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Microsoft delete recurring instance failed: {e}"))
                })?;

            let status = response.status();
            if status.is_success() || status.as_u16() == 404 || status.as_u16() == 410 {
                return Ok(());
            }

            let retry_after = parse_retry_after_header(response.headers());
            let body = response.text().await.unwrap_or_default();
            log_graph_error(
                &format!("push_delete_recurring_instance HTTP {}", status.as_u16()),
                &body,
            );
            Err(map_http_status_error_with_retry(
                "Microsoft Graph",
                status,
                retry_after,
                &body,
            ))
        })
    }
}

// ============================================================================
// Microsoft Graph JSON Models & Mapping
// ============================================================================

#[derive(Debug, Deserialize)]
struct GraphCalendarsResponse {
    #[serde(default)]
    value: Vec<GraphCalendarItem>,
    #[serde(default, rename = "@odata.nextLink")]
    odata_next_link: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphCalendarItem {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub hex_color: Option<String>,
    #[serde(default)]
    pub is_default_calendar: Option<bool>,
    #[serde(default)]
    pub can_edit: Option<bool>,
    #[serde(default)]
    pub owner: Option<GraphEmailAddress>,
}

#[derive(Debug, Deserialize)]
struct GraphEventsDeltaResponse {
    #[serde(default)]
    value: Vec<GraphEventItem>,
    #[serde(default, rename = "@odata.nextLink")]
    odata_next_link: Option<String>,
    #[serde(default, rename = "@odata.deltaLink")]
    odata_delta_link: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphEventItem {
    pub id: String,
    #[serde(default, rename = "@odata.etag")]
    pub odata_etag: Option<String>,
    #[serde(default, rename = "@removed")]
    pub removed: Option<serde_json::Value>,
    #[serde(default)]
    pub change_key: Option<String>,
    #[serde(default)]
    pub i_cal_u_id: Option<String>,
    #[serde(default, rename = "iCalUID")]
    pub i_cal_uid_alt: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub body: Option<GraphItemBody>,
    #[serde(default)]
    pub body_preview: Option<String>,
    #[serde(default)]
    pub location: Option<GraphLocation>,
    #[serde(default)]
    pub start: Option<GraphDateTimeTimeZone>,
    #[serde(default)]
    pub end: Option<GraphDateTimeTimeZone>,
    #[serde(default)]
    pub original_start: Option<String>,
    #[serde(default)]
    pub original_start_time_zone: Option<String>,
    #[serde(default)]
    pub is_all_day: Option<bool>,
    #[serde(default)]
    pub is_cancelled: Option<bool>,
    #[serde(default)]
    pub show_as: Option<String>,
    #[serde(default)]
    pub recurrence: Option<GraphRecurrence>,
    #[serde(default)]
    pub series_master_id: Option<String>,
    #[serde(default, rename = "type")]
    pub event_type: Option<String>,
    #[serde(default)]
    pub online_meeting_provider: Option<String>,
    #[serde(default)]
    pub online_meeting_url: Option<String>,
    #[serde(default)]
    pub online_meeting: Option<GraphOnlineMeetingInfo>,
    #[serde(default)]
    pub organizer: Option<GraphOrganizer>,
    #[serde(default)]
    pub attendees: Option<Vec<GraphAttendee>>,
    #[serde(default)]
    pub is_reminder_on: Option<bool>,
    #[serde(default)]
    pub reminder_minutes_before_start: Option<i32>,
    #[serde(default)]
    pub last_modified_date_time: Option<String>,
    #[serde(default)]
    pub created_date_time: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphItemBody {
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphLocation {
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphDateTimeTimeZone {
    #[serde(default)]
    pub date_time: Option<String>,
    #[serde(default)]
    pub time_zone: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphOnlineMeetingInfo {
    #[serde(default)]
    pub join_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphOrganizer {
    #[serde(default)]
    pub email_address: Option<GraphEmailAddress>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphAttendee {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_address: Option<GraphEmailAddress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<GraphResponseStatus>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub attendee_type: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphEmailAddress {
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphResponseStatus {
    #[serde(default)]
    pub response: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphRecurrence {
    #[serde(default)]
    pub pattern: Option<GraphRecurrencePattern>,
    #[serde(default)]
    pub range: Option<GraphRecurrenceRange>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphRecurrencePattern {
    #[serde(default, rename = "type")]
    pub pattern_type: Option<String>,
    #[serde(default)]
    pub interval: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_of_month: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_of_week: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_day_of_week: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphRecurrenceRange {
    #[serde(default, rename = "type")]
    pub range_type: Option<String>,
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_of_occurrences: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphEventWritePayload {
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<GraphItemBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<GraphLocation>,
    pub start: GraphDateTimeTimeZone,
    pub end: GraphDateTimeTimeZone,
    pub is_all_day: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<GraphRecurrence>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attendees: Vec<GraphAttendee>,
    pub is_reminder_on: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reminder_minutes_before_start: Option<i32>,
    pub show_as: String,
}

pub(crate) fn map_graph_calendar_item(account_id: &str, item: GraphCalendarItem) -> Calendar {
    let color = item
        .hex_color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| map_graph_named_color(item.color.as_deref()).to_string());

    let fallback_name = item
        .owner
        .as_ref()
        .and_then(|o| o.name.as_deref().or(o.address.as_deref()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| "Calendar".to_string());

    Calendar {
        id: format!("cal:{account_id}:{}", item.id),
        account_id: account_id.to_string(),
        provider: ProviderType::Microsoft,
        remote_id: Some(item.id),
        name: item
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_name),
        color,
        is_visible: true,
        is_primary: item.is_default_calendar.unwrap_or(false),
        is_read_only: !item.can_edit.unwrap_or(true),
        timezone: None,
        sync_token: None,
        etag: None,
    }
}

fn map_graph_named_color(name: Option<&str>) -> &'static str {
    match name {
        Some("lightBlue") => "#0A84FF",
        Some("lightGreen") => "#30D158",
        Some("lightOrange") => "#FF9F0A",
        Some("lightGray") => "#8E8E93",
        Some("lightYellow") => "#FFD60A",
        Some("lightTeal") => "#64D2FF",
        Some("lightPink") => "#FF375F",
        Some("lightBrown") => "#AC8E68",
        Some("lightRed") => "#FF453A",
        _ => "#0A84FF",
    }
}

pub(crate) fn map_graph_event_to_calendar_event(
    account_id: &str,
    calendar_id: &str,
    calendar_timezone: Option<&str>,
    item: GraphEventItem,
) -> AppResult<Option<CalendarEvent>> {
    let Some(start) = item.start.as_ref() else {
        return Ok(None);
    };
    let Some(end) = item.end.as_ref() else {
        return Ok(None);
    };
    let Some(start_raw) = start.date_time.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let Some(end_raw) = end.date_time.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };

    let is_all_day = item.is_all_day.unwrap_or(false);
    let start_utc = parse_graph_datetime(start_raw, start.time_zone.as_deref(), is_all_day)?;
    let end_utc = parse_graph_datetime(end_raw, end.time_zone.as_deref(), is_all_day)?;

    let rrule = item
        .recurrence
        .as_ref()
        .and_then(graph_recurrence_to_rrule);

    let (meeting_url, meeting_provider) = extract_graph_meeting(
        item.online_meeting.as_ref().and_then(|m| m.join_url.as_deref()),
        item.online_meeting_url.as_deref(),
        item.online_meeting_provider.as_deref(),
    );

    let status = if item.is_cancelled == Some(true) {
        EventStatus::Cancelled
    } else if item.show_as.as_deref() == Some("tentative") {
        EventStatus::Tentative
    } else {
        EventStatus::Confirmed
    };

    let description = item
        .body
        .and_then(|b| b.content)
        .and_then(|raw| sanitize_html_description(&raw))
        .or_else(|| {
            item.body_preview
                .and_then(|raw| sanitize_html_description(&raw))
        });

    let location = item
        .location
        .and_then(|l| l.display_name)
        .filter(|s| !s.trim().is_empty());

    let organizer_email = item
        .organizer
        .as_ref()
        .and_then(|o| o.email_address.as_ref())
        .and_then(|ea| ea.address.as_deref())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let attendees = item
        .attendees
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| {
            let ea = a.email_address?;
            let email = ea.address?.trim().to_string();
            if email.is_empty() {
                return None;
            }
            let resp_raw = a.status.and_then(|s| s.response);
            let is_organizer = resp_raw.as_deref() == Some("organizer")
                || organizer_email
                    .as_deref()
                    .map(|org| org == email.to_ascii_lowercase())
                    .unwrap_or(false);
            let response_status = match resp_raw.as_deref() {
                Some("accepted") | Some("organizer") => AttendeeStatus::Accepted,
                Some("declined") => AttendeeStatus::Declined,
                Some("tentativelyAccepted") => AttendeeStatus::Tentative,
                _ => AttendeeStatus::NeedsAction,
            };
            Some(Attendee {
                email,
                name: ea.name,
                response_status,
                is_organizer,
            })
        })
        .collect();

    let reminders = match (
        item.is_reminder_on.unwrap_or(false),
        item.reminder_minutes_before_start,
    ) {
        (true, Some(minutes)) => vec![Reminder {
            minutes_before: minutes,
            method: ReminderMethod::Popup,
        }],
        _ => Vec::new(),
    };

    let now = Utc::now().to_rfc3339();
    let remote_updated_at = item
        .last_modified_date_time
        .as_deref()
        .and_then(normalize_rfc3339_utc)
        .or(item.last_modified_date_time);
    let created_at = item
        .created_date_time
        .as_deref()
        .and_then(normalize_rfc3339_utc)
        .unwrap_or_else(|| now.clone());

    let etag = item.odata_etag.or(item.change_key);

    let normalized_original_start = item
        .original_start
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| {
            normalize_rfc3339_utc(raw).or_else(|| {
                parse_graph_datetime(
                    raw,
                    item.original_start_time_zone
                        .as_deref()
                        .or(start.time_zone.as_deref()),
                    is_all_day,
                )
                .ok()
            })
        });

    let recurrence_id = if item.event_type.as_deref() == Some("exception")
        || normalized_original_start.is_some()
    {
        normalized_original_start.or(item.series_master_id)
    } else {
        item.series_master_id
    };

    Ok(Some(CalendarEvent {
        id: format!("evt:{account_id}:{}", item.id),
        calendar_id: calendar_id.to_string(),
        account_id: account_id.to_string(),
        remote_id: Some(item.id),
        ical_uid: item.i_cal_u_id.or(item.i_cal_uid_alt),
        etag,
        title: item
            .subject
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "(No title)".to_string()),
        description,
        location,
        start_utc,
        end_utc,
        original_timezone: item
            .original_start_time_zone
            .or_else(|| start.time_zone.clone())
            .or_else(|| calendar_timezone.map(ToString::to_string)),
        is_all_day,
        rrule,
        recurrence_id,
        exdates: Vec::new(),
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

fn extract_graph_meeting(
    join_url: Option<&str>,
    online_meeting_url: Option<&str>,
    provider_hint: Option<&str>,
) -> (Option<String>, Option<MeetingProvider>) {
    let url = join_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| online_meeting_url.map(str::trim).filter(|s| !s.is_empty()));

    let Some(url) = url else {
        return (None, None);
    };

    let fallback = match provider_hint {
        Some("teamsForBusiness") | Some("skypeForBusiness") | Some("skypeForConsumer") => {
            MeetingProvider::MicrosoftTeams
        }
        _ => MeetingProvider::Other,
    };

    let provider = detect_meeting_provider(url, fallback);
    (Some(url.to_string()), Some(provider))
}

fn extract_graph_push_result(item: &GraphEventItem) -> RemotePushResult {
    let (meeting_url, meeting_provider) = extract_graph_meeting(
        item.online_meeting.as_ref().and_then(|m| m.join_url.as_deref()),
        item.online_meeting_url.as_deref(),
        item.online_meeting_provider.as_deref(),
    );
    RemotePushResult {
        remote_id: item.id.clone(),
        etag: item.odata_etag.clone().or_else(|| item.change_key.clone()),
        remote_updated_at: item
            .last_modified_date_time
            .as_deref()
            .and_then(normalize_rfc3339_utc)
            .or_else(|| item.last_modified_date_time.clone()),
        meeting_url,
        meeting_provider,
    }
}

pub(crate) fn parse_graph_datetime(
    dt_str: &str,
    tz_str: Option<&str>,
    is_all_day: bool,
) -> AppResult<String> {
    if is_all_day && dt_str.len() >= 10 {
        let date_part = &dt_str[..10];
        if NaiveDate::parse_from_str(date_part, "%Y-%m-%d").is_ok() {
            return Ok(format!("{date_part}T00:00:00Z"));
        }
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(dt_str) {
        return Ok(dt.with_timezone(&Utc).to_rfc3339());
    }

    let ndt = NaiveDateTime::parse_from_str(dt_str, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(dt_str, "%Y-%m-%dT%H:%M:%S"))
        .map_err(|e| {
            AppError::Sync(format!("Invalid Microsoft Graph datetime '{dt_str}': {e}"))
        })?;

    let tz_name = tz_str.unwrap_or("UTC").trim();
    if tz_name.is_empty()
        || tz_name.eq_ignore_ascii_case("UTC")
        || tz_name.eq_ignore_ascii_case("Etc/UTC")
    {
        return Ok(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc).to_rfc3339());
    }

    let iana_name = windows_tz_to_iana(tz_name).unwrap_or(tz_name);
    if let Ok(tz) = iana_name.parse::<chrono_tz::Tz>() {
        if let Some(local_dt) = tz.from_local_datetime(&ndt).earliest() {
            return Ok(local_dt.with_timezone(&Utc).to_rfc3339());
        }
    }

    Ok(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc).to_rfc3339())
}

fn windows_tz_to_iana(name: &str) -> Option<&'static str> {
    match name {
        "Pacific Standard Time" => Some("America/Los_Angeles"),
        "Mountain Standard Time" => Some("America/Denver"),
        "Central Standard Time" => Some("America/Chicago"),
        "Eastern Standard Time" => Some("America/New_York"),
        "Argentina Standard Time" => Some("America/Argentina/Buenos_Aires"),
        "GMT Standard Time" => Some("Europe/London"),
        "W. Europe Standard Time" => Some("Europe/Berlin"),
        "Romance Standard Time" => Some("Europe/Paris"),
        "Tokyo Standard Time" => Some("Asia/Tokyo"),
        _ => None,
    }
}

/// Converts a Microsoft Graph `patternedRecurrence` into an RFC 5545 `RRULE` string (without `RRULE:` prefix).
pub(crate) fn graph_recurrence_to_rrule(rec: &GraphRecurrence) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let p = rec.pattern.as_ref()?;
    let pattern_type = p.pattern_type.as_deref()?;

    match pattern_type {
        "daily" => {
            parts.push("FREQ=DAILY".into());
        }
        "weekly" => {
            parts.push("FREQ=WEEKLY".into());
        }
        "absoluteMonthly" | "relativeMonthly" => {
            parts.push("FREQ=MONTHLY".into());
        }
        "absoluteYearly" | "relativeYearly" => {
            parts.push("FREQ=YEARLY".into());
        }
        _ => return None,
    }

    if p.interval.unwrap_or(1) > 1 {
        parts.push(format!("INTERVAL={}", p.interval.unwrap_or(1)));
    }

    if let Some(month) = p.month {
        if matches!(pattern_type, "absoluteYearly" | "relativeYearly") {
            parts.push(format!("BYMONTH={month}"));
        }
    }

    if let Some(dom) = p.day_of_month {
        if matches!(pattern_type, "absoluteMonthly" | "absoluteYearly") {
            parts.push(format!("BYMONTHDAY={dom}"));
        }
    }

    if let Some(ref days) = p.days_of_week {
        if !days.is_empty() {
            let ord = match pattern_type {
                "relativeMonthly" | "relativeYearly" => {
                    p.index.as_deref().and_then(graph_index_to_rrule_ord)
                }
                _ => None,
            };
            let mapped_days: Vec<String> = days
                .iter()
                .filter_map(|d| graph_day_to_rrule(d))
                .map(|code| match ord {
                    Some(o) => format!("{o}{code}"),
                    None => code.to_string(),
                })
                .collect();
            if !mapped_days.is_empty() {
                parts.push(format!("BYDAY={}", mapped_days.join(",")));
            }
        }
    }

    if pattern_type == "weekly" {
        if let Some(wkst) = p.first_day_of_week.as_deref().and_then(graph_day_to_rrule) {
            if wkst != "MO" {
                parts.push(format!("WKST={wkst}"));
            }
        }
    }

    if let Some(range) = rec.range.as_ref() {
        match range.range_type.as_deref() {
            Some("numbered") => {
                if let Some(count) = range.number_of_occurrences {
                    parts.push(format!("COUNT={count}"));
                }
            }
            Some("endDate") => {
                if let Some(ref end_date) = range.end_date {
                    let compact = end_date.replace('-', "");
                    if compact.len() == 8 {
                        parts.push(format!("UNTIL={compact}T235959Z"));
                    }
                }
            }
            _ => {}
        }
    }

    Some(parts.join(";"))
}

/// Converts an RFC 5545 `RRULE` string into a Microsoft Graph `patternedRecurrence`.
pub(crate) fn rrule_to_graph_recurrence(rrule: &str, start_utc: &str) -> Option<GraphRecurrence> {
    let cleaned = rrule.trim().strip_prefix("RRULE:").unwrap_or(rrule.trim());
    let mut kv: HashMap<String, String> = HashMap::new();
    for segment in cleaned.split(';') {
        if let Some((k, v)) = segment.split_once('=') {
            kv.insert(k.trim().to_uppercase(), v.trim().to_string());
        }
    }

    let freq = kv.get("FREQ")?.to_uppercase();
    let interval = kv
        .get("INTERVAL")
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|&i| i >= 1)
        .unwrap_or(1);

    let start_date_str = if start_utc.len() >= 10 {
        start_utc[..10].to_string()
    } else {
        Utc::now().format("%Y-%m-%d").to_string()
    };
    let parsed_start_date = NaiveDate::parse_from_str(&start_date_str, "%Y-%m-%d").ok();

    let byday_raw = kv.get("BYDAY").cloned();
    let bysetpos = kv
        .get("BYSETPOS")
        .and_then(|v| v.parse::<i32>().ok());
    let bymonthday = kv
        .get("BYMONTHDAY")
        .and_then(|v| v.split(',').next())
        .and_then(|v| v.parse::<u32>().ok());
    let bymonth = kv
        .get("BYMONTH")
        .and_then(|v| v.split(',').next())
        .and_then(|v| v.parse::<u32>().ok());
    let wkst = kv
        .get("WKST")
        .and_then(|v| rrule_day_to_graph(v))
        .map(ToString::to_string);

    let pattern = match freq.as_str() {
        "DAILY" => GraphRecurrencePattern {
            pattern_type: Some("daily".into()),
            interval: Some(interval),
            month: None,
            day_of_month: None,
            days_of_week: None,
            first_day_of_week: None,
            index: None,
        },
        "WEEKLY" => {
            let days: Vec<String> = byday_raw
                .as_deref()
                .map(parse_rrule_byday_list)
                .map(|list| list.into_iter().map(|(_, d)| d.to_string()).collect())
                .unwrap_or_default();
            GraphRecurrencePattern {
                pattern_type: Some("weekly".into()),
                interval: Some(interval),
                month: None,
                day_of_month: None,
                days_of_week: if days.is_empty() { None } else { Some(days) },
                first_day_of_week: wkst,
                index: None,
            }
        }
        "MONTHLY" => {
            if let Some(ref raw) = byday_raw {
                let parsed = parse_rrule_byday_list(raw);
                let ord = parsed
                    .first()
                    .and_then(|(o, _)| *o)
                    .or(bysetpos)
                    .and_then(rrule_ord_to_graph_index)
                    .unwrap_or("first");
                let days: Vec<String> = parsed.into_iter().map(|(_, d)| d.to_string()).collect();
                GraphRecurrencePattern {
                    pattern_type: Some("relativeMonthly".into()),
                    interval: Some(interval),
                    month: None,
                    day_of_month: None,
                    days_of_week: if days.is_empty() { None } else { Some(days) },
                    first_day_of_week: None,
                    index: Some(ord.to_string()),
                }
            } else {
                let dom = bymonthday
                    .or_else(|| parsed_start_date.map(|d| d.day()))
                    .unwrap_or(1);
                GraphRecurrencePattern {
                    pattern_type: Some("absoluteMonthly".into()),
                    interval: Some(interval),
                    month: None,
                    day_of_month: Some(dom),
                    days_of_week: None,
                    first_day_of_week: None,
                    index: None,
                }
            }
        }
        "YEARLY" => {
            let month = bymonth
                .or_else(|| parsed_start_date.map(|d| d.month()))
                .unwrap_or(1);
            if let Some(ref raw) = byday_raw {
                let parsed = parse_rrule_byday_list(raw);
                let ord = parsed
                    .first()
                    .and_then(|(o, _)| *o)
                    .or(bysetpos)
                    .and_then(rrule_ord_to_graph_index)
                    .unwrap_or("first");
                let days: Vec<String> = parsed.into_iter().map(|(_, d)| d.to_string()).collect();
                GraphRecurrencePattern {
                    pattern_type: Some("relativeYearly".into()),
                    interval: Some(interval),
                    month: Some(month),
                    day_of_month: None,
                    days_of_week: if days.is_empty() { None } else { Some(days) },
                    first_day_of_week: None,
                    index: Some(ord.to_string()),
                }
            } else {
                let dom = bymonthday
                    .or_else(|| parsed_start_date.map(|d| d.day()))
                    .unwrap_or(1);
                GraphRecurrencePattern {
                    pattern_type: Some("absoluteYearly".into()),
                    interval: Some(interval),
                    month: Some(month),
                    day_of_month: Some(dom),
                    days_of_week: None,
                    first_day_of_week: None,
                    index: None,
                }
            }
        }
        _ => return None,
    };

    let range = if let Some(count) = kv.get("COUNT").and_then(|v| v.parse::<u32>().ok()) {
        GraphRecurrenceRange {
            range_type: Some("numbered".into()),
            start_date: Some(start_date_str),
            end_date: None,
            number_of_occurrences: Some(count),
        }
    } else if let Some(until) = kv.get("UNTIL") {
        let digits: String = until.chars().take_while(|c| c.is_ascii_digit()).collect();
        let end_date = if digits.len() >= 8 {
            Some(format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8]))
        } else {
            None
        };
        if let Some(end_date) = end_date {
            GraphRecurrenceRange {
                range_type: Some("endDate".into()),
                start_date: Some(start_date_str),
                end_date: Some(end_date),
                number_of_occurrences: None,
            }
        } else {
            GraphRecurrenceRange {
                range_type: Some("noEnd".into()),
                start_date: Some(start_date_str),
                end_date: None,
                number_of_occurrences: None,
            }
        }
    } else {
        GraphRecurrenceRange {
            range_type: Some("noEnd".into()),
            start_date: Some(start_date_str),
            end_date: None,
            number_of_occurrences: None,
        }
    };

    Some(GraphRecurrence {
        pattern: Some(pattern),
        range: Some(range),
    })
}

fn parse_rrule_byday_list(raw: &str) -> Vec<(Option<i32>, &'static str)> {
    raw.split(',')
        .filter_map(|token| {
            let trimmed = token.trim().to_uppercase();
            if trimmed.len() < 2 {
                return None;
            }
            let split_at = trimmed.len() - 2;
            let ord_str = &trimmed[..split_at];
            let day_str = &trimmed[split_at..];
            let day = rrule_day_to_graph(day_str)?;
            let ord = if ord_str.is_empty() {
                None
            } else {
                ord_str.parse::<i32>().ok()
            };
            Some((ord, day))
        })
        .collect()
}

fn graph_day_to_rrule(day: &str) -> Option<&'static str> {
    match day.to_lowercase().as_str() {
        "monday" => Some("MO"),
        "tuesday" => Some("TU"),
        "wednesday" => Some("WE"),
        "thursday" => Some("TH"),
        "friday" => Some("FR"),
        "saturday" => Some("SA"),
        "sunday" => Some("SU"),
        _ => None,
    }
}

fn rrule_day_to_graph(code: &str) -> Option<&'static str> {
    match code.to_uppercase().as_str() {
        "MO" => Some("monday"),
        "TU" => Some("tuesday"),
        "WE" => Some("wednesday"),
        "TH" => Some("thursday"),
        "FR" => Some("friday"),
        "SA" => Some("saturday"),
        "SU" => Some("sunday"),
        _ => None,
    }
}

fn graph_index_to_rrule_ord(idx: &str) -> Option<&'static str> {
    match idx {
        "first" => Some("1"),
        "second" => Some("2"),
        "third" => Some("3"),
        "fourth" => Some("4"),
        "last" => Some("-1"),
        _ => None,
    }
}

fn rrule_ord_to_graph_index(ord: i32) -> Option<&'static str> {
    match ord {
        1 => Some("first"),
        2 => Some("second"),
        3 => Some("third"),
        4 => Some("fourth"),
        -1 => Some("last"),
        _ => None,
    }
}

pub(crate) fn build_graph_event_payload(event: &CalendarEvent) -> GraphEventWritePayload {
    let body = event.description.as_ref().map(|text| GraphItemBody {
        content_type: Some("text".into()),
        content: Some(text.clone()),
    });

    let location = event.location.as_ref().map(|loc| GraphLocation {
        display_name: Some(loc.clone()),
    });

    let (start, end) = if event.is_all_day {
        let start_date = format_graph_all_day_iso(&event.start_utc);
        let mut end_date = format_graph_all_day_iso(&event.end_utc);
        if end_date <= start_date {
            if let Ok(d) = NaiveDate::parse_from_str(&start_date[..10], "%Y-%m-%d") {
                if let Some(next) = d.succ_opt() {
                    end_date = format!("{}T00:00:00", next.format("%Y-%m-%d"));
                }
            }
        }
        (
            GraphDateTimeTimeZone {
                date_time: Some(start_date),
                time_zone: Some("UTC".into()),
            },
            GraphDateTimeTimeZone {
                date_time: Some(end_date),
                time_zone: Some("UTC".into()),
            },
        )
    } else {
        (
            GraphDateTimeTimeZone {
                date_time: Some(event.start_utc.trim_end_matches('Z').to_string()),
                time_zone: Some("UTC".into()),
            },
            GraphDateTimeTimeZone {
                date_time: Some(event.end_utc.trim_end_matches('Z').to_string()),
                time_zone: Some("UTC".into()),
            },
        )
    };

    let recurrence = event
        .rrule
        .as_deref()
        .and_then(|r| rrule_to_graph_recurrence(r, &event.start_utc));

    let attendees = event
        .attendees
        .iter()
        .filter_map(|a| {
            let email = a.email.trim();
            if email.is_empty() {
                return None;
            }
            let name = a
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(email)
                .to_string();
            Some(GraphAttendee {
                email_address: Some(GraphEmailAddress {
                    address: Some(email.to_string()),
                    name: Some(name),
                }),
                status: None,
                attendee_type: Some("required".into()),
            })
        })
        .collect();

    // Microsoft Graph supports only 1 reminder per event; pick the reminder closest to start.
    let (is_reminder_on, reminder_minutes_before_start) = match event
        .reminders
        .iter()
        .min_by_key(|r| r.minutes_before)
    {
        Some(r) => (true, Some(r.minutes_before)),
        None => (false, None),
    };

    let show_as = match event.status {
        EventStatus::Tentative => "tentative",
        _ => "busy",
    }
    .to_string();

    GraphEventWritePayload {
        subject: event.title.clone(),
        body,
        location,
        start,
        end,
        is_all_day: event.is_all_day,
        recurrence,
        attendees,
        is_reminder_on,
        reminder_minutes_before_start,
        show_as,
    }
}

fn format_graph_all_day_iso(iso: &str) -> String {
    if iso.len() >= 10 && NaiveDate::parse_from_str(&iso[..10], "%Y-%m-%d").is_ok() {
        format!("{}T00:00:00", &iso[..10])
    } else {
        format!("{}T00:00:00", Utc::now().format("%Y-%m-%d"))
    }
}

fn normalize_rfc3339_utc(raw: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc).to_rfc3339())
}

fn parse_utc_timestamp(raw: &str) -> AppResult<DateTime<Utc>> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    if trimmed.len() == 10 {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            return Ok(date.and_time(chrono::NaiveTime::MIN).and_utc());
        }
    }
    Err(AppError::Validation(format!(
        "Invalid UTC timestamp for Graph occurrence lookup: '{raw}'"
    )))
}

fn extract_graph_occurrence_timestamps(item: &GraphEventItem) -> Vec<DateTime<Utc>> {
    let mut timestamps = Vec::new();
    let is_all_day = item.is_all_day.unwrap_or(false);

    if let Some(ref orig_raw) = item.original_start {
        if let Ok(dt) = DateTime::parse_from_rfc3339(orig_raw.trim()) {
            timestamps.push(dt.with_timezone(&Utc));
        } else if let Ok(iso) = parse_graph_datetime(
            orig_raw.trim(),
            item.original_start_time_zone.as_deref(),
            is_all_day,
        ) {
            if let Ok(dt) = DateTime::parse_from_rfc3339(&iso) {
                timestamps.push(dt.with_timezone(&Utc));
            }
        }
    }

    if let Some(ref start) = item.start {
        if let Some(raw_dt) = start.date_time.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Ok(iso) = parse_graph_datetime(raw_dt, start.time_zone.as_deref(), is_all_day) {
                if let Ok(dt) = DateTime::parse_from_rfc3339(&iso) {
                    timestamps.push(dt.with_timezone(&Utc));
                }
            }
        }
    }

    timestamps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_graph_event_with_teams_meeting_and_recurrence() {
        let raw_json = r#"{
            "id": "ms-evt-1",
            "@odata.etag": "W/\"etag-ms\"",
            "iCalUId": "040000008200E000",
            "subject": "Architecture Sync",
            "body": { "contentType": "text", "content": "Discuss sync engine" },
            "location": { "displayName": "Microsoft Teams Meeting" },
            "start": { "dateTime": "2026-12-11T14:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-11T15:00:00.0000000", "timeZone": "UTC" },
            "originalStartTimeZone": "Eastern Standard Time",
            "isAllDay": false,
            "isCancelled": false,
            "showAs": "busy",
            "isOnlineMeeting": true,
            "onlineMeetingProvider": "teamsForBusiness",
            "onlineMeeting": {
                "joinUrl": "https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc"
            },
            "recurrence": {
                "pattern": {
                    "type": "weekly",
                    "interval": 1,
                    "daysOfWeek": ["monday", "wednesday", "friday"],
                    "firstDayOfWeek": "sunday"
                },
                "range": {
                    "type": "numbered",
                    "startDate": "2026-12-11",
                    "numberOfOccurrences": 12
                }
            },
            "attendees": [
                {
                    "emailAddress": { "address": "peer@contoso.com", "name": "Peer" },
                    "status": { "response": "tentativelyAccepted" }
                }
            ],
            "isReminderOn": true,
            "reminderMinutesBeforeStart": 15,
            "lastModifiedDateTime": "2026-12-10T22:00:00Z",
            "createdDateTime": "2026-12-01T10:00:00Z"
        }"#;

        let item: GraphEventItem = serde_json::from_str(raw_json).expect("parse graph event");
        let mapped = map_graph_event_to_calendar_event(
            "microsoft:user-1",
            "cal:microsoft:primary",
            None,
            item,
        )
        .expect("map")
        .expect("some");

        assert_eq!(mapped.remote_id.as_deref(), Some("ms-evt-1"));
        assert_eq!(mapped.etag.as_deref(), Some("W/\"etag-ms\""));
        assert_eq!(mapped.start_utc, "2026-12-11T14:00:00+00:00");
        assert_eq!(mapped.end_utc, "2026-12-11T15:00:00+00:00");
        assert_eq!(
            mapped.meeting_url.as_deref(),
            Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc")
        );
        assert_eq!(
            mapped.meeting_provider,
            Some(MeetingProvider::MicrosoftTeams)
        );
        assert_eq!(
            mapped.rrule.as_deref(),
            Some("FREQ=WEEKLY;BYDAY=MO,WE,FR;WKST=SU;COUNT=12")
        );
        assert_eq!(mapped.attendees.len(), 1);
        assert_eq!(
            mapped.attendees[0].response_status,
            AttendeeStatus::Tentative
        );
        assert_eq!(mapped.reminders.len(), 1);
        assert_eq!(mapped.reminders[0].minutes_before, 15);
    }

    #[test]
    fn graph_recurrence_roundtrips_weekly_monthly_yearly() {
        let weekly = "FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,TH;COUNT=6";
        let g_weekly = rrule_to_graph_recurrence(weekly, "2026-12-11T10:00:00Z")
            .expect("convert weekly");
        assert_eq!(
            graph_recurrence_to_rrule(&g_weekly).as_deref(),
            Some(weekly)
        );

        let rel_monthly = "FREQ=MONTHLY;BYDAY=-1FR;UNTIL=20271231T235959Z";
        let g_rel = rrule_to_graph_recurrence(rel_monthly, "2026-12-11T10:00:00Z")
            .expect("convert relative monthly");
        assert_eq!(
            g_rel
                .pattern
                .as_ref()
                .and_then(|p| p.pattern_type.as_deref()),
            Some("relativeMonthly")
        );
        assert_eq!(
            g_rel.pattern.as_ref().and_then(|p| p.index.as_deref()),
            Some("last")
        );
        assert_eq!(
            graph_recurrence_to_rrule(&g_rel).as_deref(),
            Some(rel_monthly)
        );

        let abs_yearly = "FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=25";
        let g_yearly = rrule_to_graph_recurrence(abs_yearly, "2026-12-25T00:00:00Z")
            .expect("convert yearly");
        assert_eq!(
            g_yearly
                .pattern
                .as_ref()
                .and_then(|p| p.pattern_type.as_deref()),
            Some("absoluteYearly")
        );
        assert_eq!(
            graph_recurrence_to_rrule(&g_yearly).as_deref(),
            Some(abs_yearly)
        );
    }

    #[test]
    fn graph_delta_parses_removed_tombstones() {
        let raw_delta = r#"{
            "value": [
                { "id": "deleted-evt-99", "@removed": { "reason": "deleted" } }
            ],
            "@odata.deltaLink": "https://graph.microsoft.com/v1.0/me/calendars/c1/events/delta?$deltatoken=xyz"
        }"#;

        let parsed: GraphEventsDeltaResponse =
            serde_json::from_str(raw_delta).expect("parse delta");
        assert_eq!(parsed.value.len(), 1);
        assert!(parsed.value[0].removed.is_some());
        assert_eq!(parsed.value[0].id, "deleted-evt-99");
        assert!(parsed.odata_delta_link.is_some());
    }

    #[test]
    fn deserializes_msa_calendar_and_event_with_null_and_missing_fields() {
        let cal_json = r#"{
            "value": [
                {
                    "id": "AQMkADAwATM0MDAAMS1i",
                    "name": "Calendar",
                    "color": null,
                    "hexColor": null,
                    "isDefaultCalendar": true,
                    "canEdit": null,
                    "owner": null
                },
                {
                    "id": "AQMkADAwATM0MDAAMS2c",
                    "name": "Cumpleaños",
                    "color": "auto",
                    "hexColor": "",
                    "canEdit": false,
                    "owner": { "name": "Diego", "address": "diego@hotmail.com" }
                }
            ]
        }"#;

        let mut cals: GraphCalendarsResponse =
            serde_json::from_str(cal_json).expect("parse MSA calendars with nulls");
        assert_eq!(cals.value.len(), 2);
        let mapped_primary = map_graph_calendar_item("microsoft:msa-1", cals.value.remove(0));
        assert_eq!(mapped_primary.name, "Calendar");
        assert!(mapped_primary.is_primary);
        assert!(!mapped_primary.is_read_only);
        assert_eq!(mapped_primary.color, "#0A84FF");

        let evt_json = r#"{
            "value": [
                {
                    "id": "msa-evt-1",
                    "subject": "Cita Médica Pasada",
                    "body": null,
                    "bodyPreview": null,
                    "location": null,
                    "start": { "dateTime": "2026-06-15T14:00:00.0000000", "timeZone": "UTC" },
                    "end": { "dateTime": "2026-06-15T15:00:00.0000000", "timeZone": "UTC" },
                    "isAllDay": false,
                    "onlineMeeting": null,
                    "onlineMeetingUrl": null,
                    "organizer": null,
                    "attendees": null
                },
                {
                    "id": "msa-evt-2",
                    "subject": "Reunión con invitado nulo",
                    "start": { "dateTime": "2026-12-20T10:00:00.0000000", "timeZone": "UTC" },
                    "end": { "dateTime": "2026-12-20T11:00:00.0000000", "timeZone": "UTC" },
                    "organizer": { "emailAddress": { "address": "diego@hotmail.com", "name": "Diego" } },
                    "attendees": [
                        { "emailAddress": null, "status": null },
                        { "emailAddress": { "address": "diego@hotmail.com", "name": "Diego" } }
                    ]
                }
            ]
        }"#;

        let parsed: GraphEventsDeltaResponse =
            serde_json::from_str(evt_json).expect("parse MSA events with nulls");
        assert_eq!(parsed.value.len(), 2);

        let e1 = map_graph_event_to_calendar_event(
            "microsoft:msa-1",
            "cal:microsoft:msa-1:primary",
            None,
            parsed.value.into_iter().next().expect("e1"),
        )
        .expect("map e1")
        .expect("some e1");
        assert_eq!(e1.title, "Cita Médica Pasada");
        assert!(e1.attendees.is_empty());
        assert!(e1.meeting_url.is_none());
    }

    #[tokio::test]
    async fn initial_sync_fetches_calendar_view_365d_and_captures_delta_link() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock graph");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");
        let base_for_server = base_url.clone();

        let server_task = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");

                let body = if path.contains("/calendarView?") && !path.contains("page=2") {
                    assert!(path.contains("startDateTime="));
                    assert!(path.contains("endDateTime="));
                    format!(
                        r#"{{
                            "value": [
                                {{
                                    "id": "past-evt-1",
                                    "subject": "Reunión Pasada",
                                    "start": {{ "dateTime": "2026-03-10T10:00:00.0000000", "timeZone": "UTC" }},
                                    "end": {{ "dateTime": "2026-03-10T11:00:00.0000000", "timeZone": "UTC" }}
                                }}
                            ],
                            "@odata.nextLink": "{base_for_server}/me/calendars/cal-1/calendarView?page=2"
                        }}"#
                    )
                } else if path.contains("page=2") {
                    r#"{
                        "value": [
                            {
                                "id": "future-evt-2",
                                "subject": "Reunión Futura",
                                "start": { "dateTime": "2027-02-10T15:00:00.0000000", "timeZone": "UTC" },
                                "end": { "dateTime": "2027-02-10T16:00:00.0000000", "timeZone": "UTC" }
                            }
                        ]
                    }"#
                    .to_string()
                } else if path.contains("/events/delta") {
                    format!(
                        r#"{{
                            "value": [],
                            "@odata.deltaLink": "{base_for_server}/me/calendars/cal-1/events/delta?$deltatoken=tok-initial"
                        }}"#
                    )
                } else {
                    r#"{"value":[]}"#.to_string()
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await.expect("write");
            }
        });

        let provider = MicrosoftGraphProvider::with_base_url(&base_url);
        let account = Account {
            id: "microsoft:msa-1".into(),
            provider: ProviderType::Microsoft,
            email: "diego@hotmail.com".into(),
            display_name: "Diego".into(),
            avatar_url: None,
            status: crate::models::AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };
        let calendar = Calendar {
            id: "cal:microsoft:msa-1:cal-1".into(),
            account_id: account.id.clone(),
            provider: ProviderType::Microsoft,
            remote_id: Some("cal-1".into()),
            name: "Calendar".into(),
            color: "#0A84FF".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: None,
            sync_token: None,
            etag: None,
        };

        let result = provider
            .pull_events(&account, &calendar, "fake-token")
            .await
            .expect("initial pull_events");
        server_task.await.expect("mock server done");

        assert!(!result.full_resync_required);
        assert_eq!(result.upserted_events.len(), 2);
        assert_eq!(result.upserted_events[0].title, "Reunión Pasada");
        assert_eq!(result.upserted_events[1].title, "Reunión Futura");
        assert_eq!(
            result.next_sync_token.as_deref(),
            Some(
                format!("{base_url}/me/calendars/cal-1/events/delta?$deltatoken=tok-initial")
                    .as_str()
            )
        );
    }

    #[test]
    fn maps_graph_exception_original_start_to_recurrence_id() {
        let raw_json = r#"{
            "id": "occ-exc-1",
            "type": "exception",
            "seriesMasterId": "master-1",
            "originalStart": "2026-12-18T11:00:00-03:00",
            "subject": "Moved Standup",
            "start": { "dateTime": "2026-12-18T15:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-18T15:30:00.0000000", "timeZone": "UTC" },
            "isAllDay": false
        }"#;

        let item: GraphEventItem = serde_json::from_str(raw_json).expect("parse exception");
        assert_eq!(item.event_type.as_deref(), Some("exception"));
        assert_eq!(
            item.original_start.as_deref(),
            Some("2026-12-18T11:00:00-03:00")
        );

        let mapped = map_graph_event_to_calendar_event(
            "microsoft:user-1",
            "cal:microsoft:primary",
            None,
            item,
        )
        .expect("map")
        .expect("some");

        assert_eq!(
            mapped.recurrence_id.as_deref(),
            Some("2026-12-18T14:00:00+00:00")
        );
        assert_eq!(mapped.start_utc, "2026-12-18T15:00:00+00:00");
    }

    #[tokio::test]
    async fn graph_resolves_and_patches_or_deletes_recurring_instance() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock graph");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let server_task = tokio::spawn(async move {
            // 1) GET /instances -> returns occurrence occ-20261215
            // 2) PATCH /events/occ-20261215
            // 3) GET /instances -> empty (update returns NotFound)
            // 4) GET /instances -> returns occurrence occ-20261222
            // 5) DELETE /events/occ-20261222 -> 204
            for step in 0..5 {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");

                let (status_line, body) = match step {
                    0 => {
                        assert!(first_line.starts_with("GET /me/calendars/cal-1/events/master-1/instances?"));
                        assert!(first_line.contains("startDateTime="));
                        assert!(first_line.contains("endDateTime="));
                        assert!(req.to_ascii_lowercase().contains("outlook.timezone=\"utc\""));
                        (
                            "200 OK",
                            r#"{
                                "value": [
                                    {
                                        "id": "occ-20261215",
                                        "type": "occurrence",
                                        "seriesMasterId": "master-1",
                                        "start": { "dateTime": "2026-12-15T14:00:00.0000000", "timeZone": "UTC" },
                                        "end": { "dateTime": "2026-12-15T15:00:00.0000000", "timeZone": "UTC" }
                                    }
                                ]
                            }"#,
                        )
                    }
                    1 => {
                        assert!(first_line.starts_with("PATCH /me/calendars/cal-1/events/occ-20261215 "));
                        assert!(!req.contains("\"recurrence\""));
                        (
                            "200 OK",
                            r#"{
                                "id": "occ-20261215",
                                "@odata.etag": "W/\"etag-occ\"",
                                "subject": "Edited Graph Instance",
                                "lastModifiedDateTime": "2026-12-11T12:00:00Z"
                            }"#,
                        )
                    }
                    2 => {
                        assert!(first_line.starts_with("GET /me/calendars/cal-1/events/master-1/instances?"));
                        ("200 OK", r#"{"value":[]}"#)
                    }
                    3 => {
                        assert!(first_line.starts_with("GET /me/calendars/cal-1/events/master-1/instances?"));
                        (
                            "200 OK",
                            r#"{
                                "value": [
                                    {
                                        "id": "occ-20261222",
                                        "type": "occurrence",
                                        "seriesMasterId": "master-1",
                                        "start": { "dateTime": "2026-12-22T14:00:00.0000000", "timeZone": "UTC" },
                                        "end": { "dateTime": "2026-12-22T15:00:00.0000000", "timeZone": "UTC" }
                                    }
                                ]
                            }"#,
                        )
                    }
                    _ => {
                        assert!(first_line.starts_with("DELETE /me/calendars/cal-1/events/occ-20261222 "));
                        ("204 No Content", "")
                    }
                };

                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await.expect("write");
            }
        });

        let provider = MicrosoftGraphProvider::with_base_url(&base_url);
        let account = Account {
            id: "microsoft:u1".into(),
            provider: ProviderType::Microsoft,
            email: "u1@contoso.com".into(),
            display_name: "U1".into(),
            avatar_url: None,
            status: crate::models::AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        };
        let calendar = Calendar {
            id: "cal:microsoft:u1:cal-1".into(),
            account_id: account.id.clone(),
            provider: ProviderType::Microsoft,
            remote_id: Some("cal-1".into()),
            name: "Calendar".into(),
            color: "#0A84FF".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: Some("UTC".into()),
            sync_token: None,
            etag: None,
        };
        let inst_event = CalendarEvent {
            id: "evt-ms-inst".into(),
            calendar_id: calendar.id.clone(),
            account_id: account.id.clone(),
            remote_id: None,
            ical_uid: None,
            etag: None,
            title: "Edited Graph Instance".into(),
            description: None,
            location: None,
            start_utc: "2026-12-15T16:00:00Z".into(),
            end_utc: "2026-12-15T17:00:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: Some("FREQ=WEEKLY".into()),
            recurrence_id: Some("2026-12-15T14:00:00Z".into()),
            exdates: vec![],
            status: EventStatus::Confirmed,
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

        let updated = provider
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
        assert_eq!(updated.remote_id, "occ-20261215");

        let missing = provider
            .push_update_recurring_instance(
                &account,
                &calendar,
                "master-1",
                "2026-12-29T14:00:00Z",
                &inst_event,
                "tok",
            )
            .await;
        assert!(matches!(missing, Err(AppError::NotFound(_))));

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
    fn builds_graph_payload_uses_minimum_reminder_minutes_before_start() {
        let mut event = CalendarEvent {
            id: "evt-ms-rem".into(),
            calendar_id: "cal-1".into(),
            account_id: "acc-1".into(),
            remote_id: None,
            ical_uid: None,
            etag: None,
            title: "Graph Reminder Test".into(),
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
                    method: ReminderMethod::Popup,
                },
                Reminder {
                    minutes_before: 15,
                    method: ReminderMethod::Popup,
                },
                Reminder {
                    minutes_before: 60,
                    method: ReminderMethod::Email,
                },
            ],
            color_override: None,
            linked_calendar_ids: vec!["cal-1".into()],
            sync_state: EventSyncState::PendingCreate,
            local_updated_at: "2026-12-10T00:00:00Z".into(),
            remote_updated_at: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };

        let payload = build_graph_event_payload(&event);
        assert!(payload.is_reminder_on);
        assert_eq!(payload.reminder_minutes_before_start, Some(15));

        event.reminders.clear();
        let empty_payload = build_graph_event_payload(&event);
        assert!(!empty_payload.is_reminder_on);
        assert_eq!(empty_payload.reminder_minutes_before_start, None);
    }

    #[tokio::test]
    async fn delta_partial_event_without_subject_fetches_full_event_preserving_title() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock graph delta hydration");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");
        let server_base_url = base_url.clone();
        let delta_start = format!("{base_url}/me/calendars/cal-ms-1/events/delta?token=1");

        let server_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = req.lines().next().unwrap_or("");

                let resp_body = if first_line.contains("/events/delta") {
                    format!(
                        r#"{{
                            "value": [
                                {{
                                    "id": "ms-partial-1",
                                    "@odata.etag": "W/\"etag-delta\"",
                                    "start": {{ "dateTime": "2026-12-20T14:00:00.0000000", "timeZone": "UTC" }},
                                    "end": {{ "dateTime": "2026-12-20T15:00:00.0000000", "timeZone": "UTC" }}
                                }}
                            ],
                            "@odata.deltaLink": "{server_base_url}/me/calendars/cal-ms-1/events/delta?token=2"
                        }}"#
                    )
                } else {
                    assert!(
                        first_line.contains("/me/calendars/cal-ms-1/events/ms-partial-1"),
                        "unexpected request path: {first_line}"
                    );
                    r#"{
                        "id": "ms-partial-1",
                        "@odata.etag": "W/\"etag-full\"",
                        "iCalUId": "uid-aaaa@outlook",
                        "subject": "aaaa",
                        "start": { "dateTime": "2026-12-20T14:00:00.0000000", "timeZone": "UTC" },
                        "end": { "dateTime": "2026-12-20T15:00:00.0000000", "timeZone": "UTC" },
                        "attendees": [
                            { "emailAddress": { "address": "diego.pletelier@gmail.com", "name": "diego.pletelier@gmail.com" } }
                        ]
                    }"#
                    .to_string()
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                socket.write_all(resp.as_bytes()).await.expect("write");
            }
        });

        let provider = MicrosoftGraphProvider::with_base_url(base_url);
        let account = Account {
            id: "ms:u1".into(),
            provider: ProviderType::Microsoft,
            email: "diego.paz@hotmail.com".into(),
            display_name: "Diego".into(),
            avatar_url: None,
            status: crate::models::AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        };
        let calendar = Calendar {
            id: "cal-ms-local".into(),
            account_id: account.id.clone(),
            provider: ProviderType::Microsoft,
            remote_id: Some("cal-ms-1".into()),
            name: "Calendario".into(),
            color: "#0A84FF".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: Some("UTC".into()),
            sync_token: Some(delta_start),
            etag: None,
        };

        let delta = provider
            .pull_events(&account, &calendar, "tok")
            .await
            .expect("pull_events");
        assert_eq!(delta.upserted_events.len(), 1);
        assert_eq!(delta.upserted_events[0].title, "aaaa");
        assert_eq!(delta.upserted_events[0].attendees.len(), 1);
        server_task.await.expect("server done");
    }
}
