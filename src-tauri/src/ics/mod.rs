//! iCalendar (RFC 5545) parser and exporter module.

use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use icalendar::{
    Alarm, Calendar, CalendarComponent, CalendarDateTime, Component, DatePerhapsTime, Event,
    EventLike, EventStatus as IcalEventStatus, Property,
};
use uuid::Uuid;

use crate::db::{contains_html_markup, detect_meeting_provider, sanitize_html_description};
use crate::db::recurrence::{format_utc_rfc3339, parse_utc_datetime};
use crate::models::{
    AppError, AppResult, CalendarEvent, EventStatus, EventSyncState, Reminder, ReminderMethod,
};

const MAX_ICS_BYTES: usize = 10 * 1024 * 1024;
const MAX_ICS_EVENTS: usize = 5_000;

fn is_safe_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some_and(|h| !h.is_empty() && !h.contains('\\'))
        && parsed.username().is_empty()
        && parsed.password().is_none()
}

fn sanitize_single_line_field(raw: String, max_bytes: usize) -> String {
    let stripped: String = raw
        .chars()
        .filter(|&c| !c.is_control())
        .collect();
    let trimmed = stripped.trim();
    let mut out = String::new();
    for ch in trimmed.chars() {
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

fn cap_multiline_bytes(raw: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch == '\0' || (ch.is_control() && ch != '\n' && ch != '\t') {
            continue;
        }
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

/// Parses an RFC 5545 iCalendar string into Chronos `CalendarEvent`s and non-fatal warning messages.
pub fn parse_ics(
    ics_content: &str,
    calendar_id: &str,
    account_id: &str,
) -> AppResult<(Vec<CalendarEvent>, Vec<String>)> {
    if ics_content.len() > MAX_ICS_BYTES {
        return Err(AppError::Ics(format!(
            "iCalendar input exceeds maximum size ({} MB)",
            MAX_ICS_BYTES / (1024 * 1024)
        )));
    }
    let trimmed = ics_content.trim();
    if trimmed.is_empty() {
        return Err(AppError::Ics("Empty iCalendar content".into()));
    }

    let upper_preview = trimmed.to_ascii_uppercase();
    if !upper_preview.contains("BEGIN:VCALENDAR") && !upper_preview.contains("BEGIN:VEVENT") {
        return Err(AppError::Ics(
            "Invalid iCalendar content: missing BEGIN:VCALENDAR / BEGIN:VEVENT".into(),
        ));
    }

    let parsed_cal = Calendar::from_str(trimmed).map_err(AppError::Ics)?;
    let default_tz = parsed_cal
        .get_timezone()
        .and_then(|tz| tz.trim_matches('"').parse::<chrono_tz::Tz>().ok());

    let mut events = Vec::new();
    let mut warnings = Vec::new();
    let now = format_utc_rfc3339(Utc::now());

    for (idx, component) in parsed_cal.components.iter().enumerate() {
        let CalendarComponent::Event(ev) = component else {
            continue;
        };

        if events.len() >= MAX_ICS_EVENTS {
            warnings.push(format!(
                "Truncated .ics import at maximum supported limit ({MAX_ICS_EVENTS} events)"
            ));
            break;
        }

        match convert_vevent(ev, idx, calendar_id, account_id, default_tz, &now) {
            Ok(event) => events.push(event),
            Err(err) => warnings.push(err),
        }
    }

    if events.is_empty() && warnings.is_empty() {
        warnings.push("No VEVENT components found in iCalendar input".into());
    }

    Ok((events, warnings))
}

/// Exports Chronos `CalendarEvent`s into a valid RFC 5545 `VCALENDAR` string.
pub fn export_events_to_ics(calendar_name: &str, events: &[CalendarEvent]) -> AppResult<String> {
    let mut cal = Calendar::new();
    if !calendar_name.trim().is_empty() {
        cal.name(calendar_name.trim());
    }

    for ev in events {
        let start_dt = parse_utc_datetime(&ev.start_utc).ok_or_else(|| {
            AppError::Ics(format!(
                "Event '{}' has invalid start_utc '{}'",
                ev.id, ev.start_utc
            ))
        })?;
        let end_dt = parse_utc_datetime(&ev.end_utc).ok_or_else(|| {
            AppError::Ics(format!(
                "Event '{}' has invalid end_utc '{}'",
                ev.id, ev.end_utc
            ))
        })?;

        let mut ical_ev = Event::new();
        let uid = ev
            .ical_uid
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&ev.id);
        ical_ev.uid(uid);
        ical_ev.summary(&escape_ics_text(&ev.title));
        ical_ev.timestamp(Utc::now());

        if ev.is_all_day {
            let start_date = start_dt.date_naive();
            let raw_end_date = end_dt.date_naive();
            let end_date = if raw_end_date > start_date {
                raw_end_date
            } else {
                start_date + Duration::days(1)
            };
            ical_ev.starts(DatePerhapsTime::Date(start_date));
            ical_ev.ends(DatePerhapsTime::Date(end_date));
        } else {
            ical_ev.starts(start_dt);
            ical_ev.ends(end_dt);
        }

        if let Some(desc) = ev.description.as_deref().filter(|s| !s.is_empty()) {
            ical_ev.description(&escape_ics_text(desc));
        }
        if let Some(loc) = ev.location.as_deref().filter(|s| !s.is_empty()) {
            ical_ev.location(&escape_ics_text(loc));
        }
        if let Some(rrule) = ev.rrule.as_deref().filter(|s| !s.trim().is_empty()) {
            let clean = rrule.trim();
            let clean = if clean.len() >= 6 && clean[..6].eq_ignore_ascii_case("RRULE:") {
                clean[6..].trim()
            } else {
                clean
            };
            ical_ev.add_property("RRULE", clean);
        }
        if let Some(url) = ev.meeting_url.as_deref().filter(|s| !s.trim().is_empty()) {
            ical_ev.url(url.trim());
        }

        if !ev.exdates.is_empty() {
            let formatted: Vec<String> = ev
                .exdates
                .iter()
                .filter_map(|raw| parse_utc_datetime(raw))
                .map(|dt| dt.format("%Y%m%dT%H%M%SZ").to_string())
                .collect();
            if !formatted.is_empty() {
                ical_ev.append_multi_property(Property::new("EXDATE", formatted.join(",")));
            }
        }

        let status = match ev.status {
            EventStatus::Confirmed => IcalEventStatus::Confirmed,
            EventStatus::Tentative => IcalEventStatus::Tentative,
            EventStatus::Cancelled => IcalEventStatus::Cancelled,
        };
        ical_ev.status(status);

        for rem in &ev.reminders {
            let mins = i64::from(rem.minutes_before.max(0));
            let alarm = Alarm::display(&escape_ics_text(&ev.title), -Duration::minutes(mins));
            ical_ev.alarm(alarm);
        }

        cal.push(ical_ev.done());
    }

    Ok(cal.to_string())
}

// ============================================================================
// Internal Helpers
// ============================================================================

fn convert_vevent(
    ev: &Event,
    index: usize,
    calendar_id: &str,
    account_id: &str,
    default_tz: Option<chrono_tz::Tz>,
    now: &str,
) -> Result<CalendarEvent, String> {
    let dtstart = extract_date_perhaps_time(ev, "DTSTART")
        .ok_or_else(|| format!("VEVENT #{index}: missing or invalid DTSTART"))?;
    let (start_dt, original_timezone, is_all_day) =
        date_perhaps_time_to_utc(&dtstart, default_tz)
            .ok_or_else(|| format!("VEVENT #{index}: failed to resolve DTSTART timestamp"))?;

    let mut end_dt = if let Some(dtend) = extract_date_perhaps_time(ev, "DTEND") {
        let (end_utc, _, _) = date_perhaps_time_to_utc(&dtend, default_tz)
            .ok_or_else(|| format!("VEVENT #{index}: failed to resolve DTEND timestamp"))?;
        end_utc
    } else if let Some(dur_raw) = ev.property_value("DURATION") {
        let dur = parse_ics_duration(dur_raw).unwrap_or_else(|| Duration::hours(1));
        start_dt + dur
    } else if is_all_day {
        start_dt + Duration::days(1)
    } else {
        start_dt + Duration::hours(1)
    };

    if is_all_day && end_dt <= start_dt {
        end_dt = start_dt + Duration::days(1);
    } else if end_dt < start_dt {
        end_dt = start_dt;
    }

    let title = ev
        .get_summary()
        .map(unescape_ics_text)
        .map(|s| sanitize_single_line_field(s, 500))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(Sin título)".to_string());

    let description = ev
        .get_description()
        .map(unescape_ics_text)
        .and_then(|s| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else if contains_html_markup(trimmed) {
                sanitize_html_description(trimmed).map(|clean| cap_multiline_bytes(&clean, 65_536))
            } else {
                let capped = cap_multiline_bytes(trimmed, 65_536);
                if capped.trim().is_empty() {
                    None
                } else {
                    Some(capped)
                }
            }
        });

    let location = ev
        .get_location()
        .map(unescape_ics_text)
        .map(|s| sanitize_single_line_field(s, 1_000))
        .filter(|s| !s.is_empty());

    let id = Uuid::new_v4().to_string();
    let ical_uid = ev
        .get_uid()
        .map(str::to_string)
        .map(|s| sanitize_single_line_field(s, 256))
        .filter(|s| !s.is_empty())
        .or_else(|| Some(format!("{id}@chronos")));

    let rrule = ev
        .property_value("RRULE")
        .map(str::to_string)
        .map(|s| sanitize_single_line_field(s, 512))
        .filter(|s| !s.is_empty());

    let mut exdates = extract_exdates(ev, default_tz);
    exdates.truncate(1_000);
    let mut reminders = extract_alarms(ev);
    reminders.truncate(10);

    let status = match ev.get_status() {
        Some(IcalEventStatus::Tentative) => EventStatus::Tentative,
        Some(IcalEventStatus::Cancelled) => EventStatus::Cancelled,
        Some(IcalEventStatus::Confirmed) | None => EventStatus::Confirmed,
    };

    let meeting_url = ev
        .get_url()
        .map(str::trim)
        .filter(|s| is_safe_http_url(s))
        .map(str::to_string)
        .or_else(|| find_meeting_link_in_text(description.as_deref()))
        .or_else(|| find_meeting_link_in_text(location.as_deref()));

    let meeting_provider = detect_meeting_provider(meeting_url.as_deref());

    Ok(CalendarEvent {
        id,
        calendar_id: calendar_id.to_string(),
        account_id: account_id.to_string(),
        remote_id: None,
        ical_uid,
        etag: None,
        title,
        description,
        location,
        start_utc: format_utc_rfc3339(start_dt),
        end_utc: format_utc_rfc3339(end_dt),
        original_timezone,
        is_all_day,
        rrule,
        recurrence_id: None,
        exdates,
        status,
        meeting_url,
        meeting_provider,
        attendees: Vec::new(),
        reminders,
        color_override: None,
        linked_calendar_ids: vec![calendar_id.to_string()],
        sync_state: EventSyncState::Synced,
        local_updated_at: now.to_string(),
        remote_updated_at: None,
        created_at: now.to_string(),
    })
}

fn extract_date_perhaps_time(ev: &Event, key: &str) -> Option<DatePerhapsTime> {
    let prop = ev.properties().get(key)?;
    if let Some(parsed) = DatePerhapsTime::from_property(prop) {
        return Some(parsed);
    }
    // Fallback for bare YYYYMMDD without VALUE=DATE parameter
    if let Ok(date) = NaiveDate::parse_from_str(prop.value().trim(), "%Y%m%d") {
        return Some(DatePerhapsTime::Date(date));
    }
    None
}

fn date_perhaps_time_to_utc(
    dpt: &DatePerhapsTime,
    default_tz: Option<chrono_tz::Tz>,
) -> Option<(DateTime<Utc>, Option<String>, bool)> {
    match dpt {
        DatePerhapsTime::Date(date) => {
            let naive = date.and_hms_opt(0, 0, 0)?;
            Some((Utc.from_utc_datetime(&naive), None, true))
        }
        DatePerhapsTime::DateTime(CalendarDateTime::Utc(dt)) => Some((*dt, None, false)),
        DatePerhapsTime::DateTime(CalendarDateTime::WithTimezone { date_time, tzid }) => {
            let clean_tzid = tzid.trim_matches('"').trim();
            if let Ok(tz) = clean_tzid.parse::<chrono_tz::Tz>() {
                let dt = tz
                    .from_local_datetime(date_time)
                    .single()
                    .or_else(|| tz.from_local_datetime(date_time).earliest())?
                    .with_timezone(&Utc);
                Some((dt, Some(tz.name().to_string()), false))
            } else {
                Some((
                    Utc.from_utc_datetime(date_time),
                    Some(clean_tzid.to_string()),
                    false,
                ))
            }
        }
        DatePerhapsTime::DateTime(CalendarDateTime::Floating(naive)) => {
            if let Some(tz) = default_tz {
                let dt = tz
                    .from_local_datetime(naive)
                    .single()
                    .or_else(|| tz.from_local_datetime(naive).earliest())?
                    .with_timezone(&Utc);
                Some((dt, Some(tz.name().to_string()), false))
            } else {
                Some((Utc.from_utc_datetime(naive), None, false))
            }
        }
    }
}

fn extract_exdates(ev: &Event, default_tz: Option<chrono_tz::Tz>) -> Vec<String> {
    let mut props: Vec<&Property> = Vec::new();
    if let Some(multi) = ev.multi_properties().get("EXDATE") {
        props.extend(multi.iter());
    }
    if let Some(single) = ev.properties().get("EXDATE") {
        props.push(single);
    }

    let mut out = Vec::new();
    for prop in props {
        let tzid_override = prop
            .params()
            .get("TZID")
            .and_then(|p| p.value().trim_matches('"').parse::<chrono_tz::Tz>().ok())
            .or(default_tz);

        for token in prop.value().split(',') {
            let val = token.trim();
            if val.is_empty() {
                continue;
            }
            if let Some(dt) = parse_utc_datetime(val) {
                out.push(format_utc_rfc3339(dt));
            } else if let Ok(naive) = NaiveDateTime::parse_from_str(val, "%Y%m%dT%H%M%S") {
                let dt = match tzid_override {
                    Some(tz) => tz
                        .from_local_datetime(&naive)
                        .single()
                        .or_else(|| tz.from_local_datetime(&naive).earliest())
                        .map(|d| d.with_timezone(&Utc))
                        .unwrap_or_else(|| Utc.from_utc_datetime(&naive)),
                    None => Utc.from_utc_datetime(&naive),
                };
                out.push(format_utc_rfc3339(dt));
            } else if let Ok(date) = NaiveDate::parse_from_str(val, "%Y%m%d") {
                if let Some(naive) = date.and_hms_opt(0, 0, 0) {
                    out.push(format_utc_rfc3339(Utc.from_utc_datetime(&naive)));
                }
            }
        }
    }
    out
}

fn extract_alarms(ev: &Event) -> Vec<Reminder> {
    let mut reminders = Vec::new();
    for child in ev.components() {
        if !child.component_kind().eq_ignore_ascii_case("VALARM") {
            continue;
        }
        let Some(trigger_prop) = child.properties().get("TRIGGER") else {
            continue;
        };
        let Some(dur) = parse_ics_duration(trigger_prop.value()) else {
            continue;
        };
        if dur > Duration::zero() {
            continue;
        }
        let minutes_before = (-dur.num_minutes()).clamp(0, i64::from(i32::MAX)) as i32;
        let method = match child
            .property_value("ACTION")
            .map(|s| s.trim().to_ascii_uppercase())
            .as_deref()
        {
            Some("EMAIL") => ReminderMethod::Email,
            _ => ReminderMethod::Popup,
        };
        reminders.push(Reminder {
            minutes_before,
            method,
        });
    }
    reminders
}

/// Parses an RFC 5545 DURATION value like `-PT15M`, `-P1D`, `-PT1H30M`, or `PT0S`.
fn parse_ics_duration(raw: &str) -> Option<Duration> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let (negative, rest) = if let Some(stripped) = s.strip_prefix('-') {
        (true, stripped)
    } else if let Some(stripped) = s.strip_prefix('+') {
        (false, stripped)
    } else {
        (false, s)
    };

    let rest = rest.strip_prefix('P')?;
    if rest.is_empty() {
        return None;
    }

    let (date_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (rest, None),
    };

    let mut total_secs: i64 = 0;
    let mut num_buf = String::new();

    for ch in date_part.chars() {
        if ch.is_ascii_digit() {
            num_buf.push(ch);
        } else {
            let val: i64 = num_buf.parse().ok()?;
            num_buf.clear();
            match ch {
                'W' => total_secs = total_secs.checked_add(val.checked_mul(7 * 86_400)?)?,
                'D' => total_secs = total_secs.checked_add(val.checked_mul(86_400)?)?,
                _ => return None,
            }
        }
    }
    if !num_buf.is_empty() {
        return None;
    }

    if let Some(tp) = time_part {
        for ch in tp.chars() {
            if ch.is_ascii_digit() {
                num_buf.push(ch);
            } else {
                let val: i64 = num_buf.parse().ok()?;
                num_buf.clear();
                match ch {
                    'H' => total_secs = total_secs.checked_add(val.checked_mul(3_600)?)?,
                    'M' => total_secs = total_secs.checked_add(val.checked_mul(60)?)?,
                    'S' => total_secs = total_secs.checked_add(val)?,
                    _ => return None,
                }
            }
        }
        if !num_buf.is_empty() {
            return None;
        }
    }

    let signed = if negative { -total_secs } else { total_secs };
    Some(Duration::seconds(signed))
}

fn find_meeting_link_in_text(text: Option<&str>) -> Option<String> {
    let raw = text?;
    for token in raw.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | '"' | '\''));
        if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("zoom.us")
            || lower.contains("meet.google.com")
            || lower.contains("teams.microsoft.com")
            || lower.contains("teams.live.com")
        {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn escape_ics_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let normalized = input.replace("\r\n", "\n");
    for ch in normalized.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_ics_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('n' | 'N') => {
                    chars.next();
                    out.push('\n');
                }
                Some(',') => {
                    chars.next();
                    out.push(',');
                }
                Some(';') => {
                    chars.next();
                    out.push(';');
                }
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                _ => out.push(ch),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MeetingProvider;

    #[test]
    fn parse_and_export_roundtrip_standard_and_rrule_and_valarm() {
        let ics = "\
BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//Chronos//Test//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup-1@chronos\r\n\
SUMMARY:Daily Standup\\, Engineering\r\n\
DESCRIPTION:Join here: https://meet.google.com/abc-defg-hij\\nBring updates\r\n\
LOCATION:Virtual\r\n\
DTSTART;TZID=America/New_York:20261211T090000\r\n\
DTEND;TZID=America/New_York:20261211T093000\r\n\
RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR\r\n\
EXDATE;TZID=America/New_York:20261225T090000\r\n\
STATUS:CONFIRMED\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
DESCRIPTION:Reminder\r\n\
TRIGGER:-PT15M\r\n\
END:VALARM\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

        let (events, warnings) =
            parse_ics(ics, "cal-local-personal", "local-default").expect("parse ics");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(events.len(), 1);

        let ev = &events[0];
        assert_eq!(ev.ical_uid.as_deref(), Some("standup-1@chronos"));
        assert_eq!(ev.title, "Daily Standup, Engineering");
        assert_eq!(
            ev.description.as_deref(),
            Some("Join here: https://meet.google.com/abc-defg-hij\nBring updates")
        );
        assert_eq!(ev.original_timezone.as_deref(), Some("America/New_York"));
        // Dec 11, 2026 is EST (UTC-5): 09:00 EST == 14:00Z
        assert_eq!(ev.start_utc, "2026-12-11T14:00:00Z");
        assert_eq!(ev.end_utc, "2026-12-11T14:30:00Z");
        assert_eq!(ev.rrule.as_deref(), Some("FREQ=WEEKLY;BYDAY=MO,WE,FR"));
        assert_eq!(ev.exdates, vec!["2026-12-25T14:00:00Z"]);
        assert_eq!(
            ev.meeting_url.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(ev.meeting_provider, Some(MeetingProvider::GoogleMeet));
        assert_eq!(
            ev.reminders,
            vec![Reminder {
                minutes_before: 15,
                method: ReminderMethod::Popup,
            }]
        );

        let exported = export_events_to_ics("Personal", &events).expect("export ics");
        assert!(exported.contains("BEGIN:VCALENDAR"));
        assert!(exported.contains("RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR"));
        assert!(exported.contains("UID:standup-1@chronos"));

        let (reimported, rewarnings) =
            parse_ics(&exported, "cal-local-personal", "local-default").expect("re-parse");
        assert!(rewarnings.is_empty());
        assert_eq!(reimported.len(), 1);
        assert_eq!(reimported[0].title, ev.title);
        assert_eq!(reimported[0].start_utc, ev.start_utc);
        assert_eq!(reimported[0].end_utc, ev.end_utc);
        assert_eq!(reimported[0].rrule, ev.rrule);
        assert_eq!(reimported[0].exdates, ev.exdates);
        assert_eq!(reimported[0].reminders, ev.reminders);
    }

    #[test]
    fn parse_and_export_all_day_event() {
        let ics = "\
BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//Chronos//Test//EN\r\n\
BEGIN:VEVENT\r\n\
UID:holiday-2026@chronos\r\n\
SUMMARY:Navidad\r\n\
DTSTART;VALUE=DATE:20261225\r\n\
DTEND;VALUE=DATE:20261226\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

        let (events, warnings) =
            parse_ics(ics, "cal-local-personal", "local-default").expect("parse all-day");
        assert!(warnings.is_empty());
        assert_eq!(events.len(), 1);
        assert!(events[0].is_all_day);
        assert_eq!(events[0].start_utc, "2026-12-25T00:00:00Z");
        assert_eq!(events[0].end_utc, "2026-12-26T00:00:00Z");

        let exported = export_events_to_ics("Feriados", &events).expect("export all-day");
        assert!(exported.contains("DTSTART;VALUE=DATE:20261225"));
        assert!(exported.contains("DTEND;VALUE=DATE:20261226"));

        let (reimported, _) =
            parse_ics(&exported, "cal-local-personal", "local-default").expect("re-parse");
        assert!(reimported[0].is_all_day);
        assert_eq!(reimported[0].start_utc, "2026-12-25T00:00:00Z");
        assert_eq!(reimported[0].end_utc, "2026-12-26T00:00:00Z");
    }

    #[test]
    fn reject_garbage_ics_input() {
        assert!(parse_ics("", "cal-1", "acc-1").is_err());
        assert!(parse_ics("not an ics file", "cal-1", "acc-1").is_err());
    }

    #[test]
    fn malicious_ics_urls_and_html_scripts_are_neutralized() {
        let ics_js = "\
BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
BEGIN:VEVENT\r\n\
UID:xss-1@chronos\r\n\
SUMMARY:XSS\\nAttempt\r\n\
URL:javascript:alert(1)\r\n\
DESCRIPTION:<script>alert('xss')</script><p>Reunión válida</p>\r\n\
DTSTART:20261220T150000Z\r\n\
DTEND:20261220T160000Z\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:file-1@chronos\r\n\
SUMMARY:File URL\r\n\
URL:file:///C:/Windows/win.ini\r\n\
DTSTART:20261221T150000Z\r\n\
DTEND:20261221T160000Z\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

        let (events, warnings) = parse_ics(ics_js, "cal-1", "acc-1").expect("parse");
        assert!(warnings.is_empty());
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].meeting_url, None);
        assert_eq!(events[0].title, "XSSAttempt");
        assert_eq!(events[0].description.as_deref(), Some("Reunión válida"));
        assert_eq!(events[1].meeting_url, None);
    }
}
