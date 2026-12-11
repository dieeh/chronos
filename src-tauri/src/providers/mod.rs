pub mod google;
pub mod keyring_store;
pub mod microsoft;
pub mod oauth;

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::models::{
    Account, AppError, AppResult, Calendar, CalendarEvent, MeetingProvider, ProviderType,
};

pub use google::GoogleCalendarProvider;
pub use keyring_store::{InMemoryTokenStore, KeyringTokenStore, StoredTokens, TokenStore};
pub use microsoft::MicrosoftGraphProvider;
pub use oauth::{OAuthConfig, OAuthManager};

/// Boxed future alias allowing `CalendarProvider` to be object-safe (`dyn CalendarProvider`).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const CONFLICT_PREFIX: &str = "CONFLICT_HTTP_";

/// Result of an incremental or full delta pull from a remote calendar provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteDeltaResult {
    pub upserted_events: Vec<CalendarEvent>,
    pub deleted_remote_ids: Vec<String>,
    pub next_sync_token: Option<String>,
    pub full_resync_required: bool,
}

/// Result of pushing a local event creation or update to a remote provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePushResult {
    pub remote_id: String,
    pub etag: Option<String>,
    pub remote_updated_at: Option<String>,
    pub meeting_url: Option<String>,
    pub meeting_provider: Option<MeetingProvider>,
}

/// Common abstraction over remote calendar providers (Google Calendar, Microsoft Graph).
pub trait CalendarProvider: Send + Sync {
    /// Returns the provider kind handled by this implementation.
    fn provider_type(&self) -> ProviderType;

    /// Fetches all calendars accessible to the authenticated account.
    fn list_calendars<'a>(
        &'a self,
        account: &'a Account,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<Vec<Calendar>>>;

    /// Pulls incremental changes (or full list if `calendar.sync_token` is `None`).
    fn pull_events<'a>(
        &'a self,
        account: &'a Account,
        calendar: &'a Calendar,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemoteDeltaResult>>;

    /// Creates a new event on the remote calendar.
    fn push_create_event<'a>(
        &'a self,
        account: &'a Account,
        calendar: &'a Calendar,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemotePushResult>>;

    /// Updates an existing event on the remote calendar.
    fn push_update_event<'a>(
        &'a self,
        account: &'a Account,
        calendar: &'a Calendar,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemotePushResult>>;

    /// Deletes an event on the remote calendar.
    fn push_delete_event<'a>(
        &'a self,
        account: &'a Account,
        calendar: &'a Calendar,
        event: &'a CalendarEvent,
        access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<()>>;

    /// Updates a single occurrence of a recurring series natively via provider `/instances`.
    fn push_update_recurring_instance<'a>(
        &'a self,
        _account: &'a Account,
        _calendar: &'a Calendar,
        _master_remote_id: &'a str,
        _original_start_utc: &'a str,
        _event: &'a CalendarEvent,
        _access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
        let provider = self.provider_type();
        Box::pin(async move {
            Err(AppError::NotImplemented(format!(
                "push_update_recurring_instance not implemented for {}",
                provider.as_str()
            )))
        })
    }

    /// Deletes (cancels) a single occurrence of a recurring series natively via provider `/instances`.
    fn push_delete_recurring_instance<'a>(
        &'a self,
        _account: &'a Account,
        _calendar: &'a Calendar,
        _master_remote_id: &'a str,
        _original_start_utc: &'a str,
        _access_token: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        let provider = self.provider_type();
        Box::pin(async move {
            Err(AppError::NotImplemented(format!(
                "push_delete_recurring_instance not implemented for {}",
                provider.as_str()
            )))
        })
    }
}

pub(crate) fn conflict_error(status: u16, detail: &str) -> AppError {
    AppError::Sync(format!("{CONFLICT_PREFIX}{status}: {detail}"))
}

pub(crate) fn is_conflict_error(err: &AppError) -> bool {
    matches!(err, AppError::Sync(msg) if msg.starts_with(CONFLICT_PREFIX))
}

pub(crate) fn sanitize_for_log(input: &str, max_len: usize) -> String {
    let normalized: String = input
        .chars()
        .map(|c| if matches!(c, '\r' | '\n' | '\t') || c.is_control() { ' ' } else { c })
        .collect();

    let mut sanitized = normalized;
    for marker in [
        "authorization:",
        "bearer ",
        "access_token",
        "refresh_token",
        "id_token",
        "client_secret",
        "code_verifier",
    ] {
        sanitized = redact_marker_case_insensitive(&sanitized, marker);
    }

    sanitized.chars().take(max_len).collect()
}

fn redact_marker_case_insensitive(input: &str, marker_lower: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let Some(pos) = lower.find(marker_lower) else {
        return input.to_string();
    };
    let prefix = &input[..pos + marker_lower.len()];
    format!("{prefix} [REDACTED]")
}

pub(crate) fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let val = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    val.parse::<u64>().ok().map(|secs| secs.clamp(1, 3600))
}

pub(crate) fn extract_retry_after_secs(err: &AppError) -> Option<u64> {
    let AppError::Network(msg) = err else {
        return None;
    };
    let start = msg.find("[retry_after=")? + "[retry_after=".len();
    let end = msg[start..].find(']')?;
    msg[start..start + end]
        .parse::<u64>()
        .ok()
        .map(|secs| secs.clamp(1, 3600))
}

pub(crate) fn build_hardened_http_client(base_url: &str) -> reqwest::Client {
    let enforce_https = base_url.trim().to_ascii_lowercase().starts_with("https://");
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if enforce_https {
        builder = builder.https_only(true);
    }
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

#[cfg(test)]
pub(crate) fn map_http_status_error(
    provider_name: &str,
    status: reqwest::StatusCode,
    body: &str,
) -> AppError {
    map_http_status_error_with_retry(provider_name, status, None, body)
}

pub(crate) fn map_http_status_error_with_retry(
    provider_name: &str,
    status: reqwest::StatusCode,
    retry_after_secs: Option<u64>,
    body: &str,
) -> AppError {
    let code = status.as_u16();
    let snippet = sanitize_for_log(body, 240);
    match code {
        401 | 403 => AppError::Auth(format!(
            "{provider_name} authentication rejected ({code}): {snippet}"
        )),
        404 | 410 => AppError::NotFound(format!(
            "{provider_name} resource not found ({code}): {snippet}"
        )),
        409 | 412 => conflict_error(code, &format!("{provider_name} precondition/conflict: {snippet}")),
        429 | 500..=599 => {
            let retry_tag = retry_after_secs
                .map(|secs| format!(" [retry_after={secs}]"))
                .unwrap_or_default();
            AppError::Network(format!(
                "{provider_name} transient HTTP {code}{retry_tag}: {snippet}"
            ))
        }
        _ => AppError::Sync(format!("{provider_name} API error HTTP {code}: {snippet}")),
    }
}

pub(crate) fn detect_meeting_provider(
    url: &str,
    fallback: MeetingProvider,
) -> MeetingProvider {
    let lower = url.to_lowercase();
    if lower.contains("meet.google.com") {
        MeetingProvider::GoogleMeet
    } else if lower.contains("teams.microsoft.com") || lower.contains("teams.live.com") {
        MeetingProvider::MicrosoftTeams
    } else if lower.contains("zoom.us") {
        MeetingProvider::Zoom
    } else {
        fallback
    }
}

pub(crate) fn encode_path_segment(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes()).collect()
}

pub(crate) use crate::db::sanitize_html_description;

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
    use reqwest::StatusCode;

    #[test]
    fn sanitize_for_log_redacts_secrets_and_newlines() {
        let raw = "Error\nAuthorization: Bearer super.secret.jwt\r\naccess_token=ya29.secret";
        let sanitized = sanitize_for_log(raw, 200);
        assert!(!sanitized.contains("super.secret.jwt"));
        assert!(!sanitized.contains("ya29.secret"));
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\r'));
        assert!(sanitized.contains("[REDACTED]"));
    }

    #[test]
    fn http_410_maps_to_not_found_and_429_preserves_retry_after() {
        let err_410 = map_http_status_error("Google", StatusCode::GONE, "Resource gone");
        assert!(matches!(err_410, AppError::NotFound(_)));

        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("120"));
        let retry_secs = parse_retry_after_header(&headers);
        assert_eq!(retry_secs, Some(120));

        let err_429 = map_http_status_error_with_retry(
            "Microsoft Graph",
            StatusCode::TOO_MANY_REQUESTS,
            retry_secs,
            "throttled",
        );
        assert!(matches!(err_429, AppError::Network(_)));
        assert_eq!(extract_retry_after_secs(&err_429), Some(120));
    }
}
