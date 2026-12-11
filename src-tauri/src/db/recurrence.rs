use chrono::{DateTime, Duration, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use rrule::{RRuleSet, Tz};
use std::str::FromStr;

use crate::models::CalendarEvent;

const MAX_RECURRENCE_OCCURRENCES: u16 = 500;

/// Formats a UTC `DateTime` consistently as RFC3339 with trailing `Z` and whole seconds
/// so SQLite string comparisons remain lexicographically ordered.
pub fn format_utc_rfc3339(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Parses an RFC3339 timestamp (or compact iCalendar UTC `YYYYMMDDTHHMMSSZ`) into `DateTime<Utc>`.
pub fn parse_utc_datetime(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y%m%dT%H%M%SZ") {
        return Some(Utc.from_utc_datetime(&naive));
    }
    None
}

/// Checks whether `[ev_start, ev_end]` overlaps `[range_start, range_end)`.
pub fn event_overlaps_range(
    ev_start: DateTime<Utc>,
    ev_end: DateTime<Utc>,
    range_start: DateTime<Utc>,
    range_end: DateTime<Utc>,
) -> bool {
    if ev_end <= ev_start {
        ev_start >= range_start && ev_start < range_end
    } else {
        ev_start < range_end && ev_end > range_start
    }
}

fn resolve_timezone(tz_name: Option<&str>) -> chrono_tz::Tz {
    tz_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<chrono_tz::Tz>().ok())
        .unwrap_or(chrono_tz::UTC)
}

fn strip_rrule_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("RRULE:") {
        trimmed[6..].trim()
    } else {
        trimmed
    }
}

fn build_rrule_set(
    master_start_utc: DateTime<Utc>,
    tz: chrono_tz::Tz,
    raw_rrule: &str,
) -> Result<RRuleSet, String> {
    let rrule_tz = Tz::Tz(tz);
    let dt_start_tz = master_start_utc.with_timezone(&rrule_tz);
    let dtstart_line = if tz == chrono_tz::UTC {
        format!("DTSTART:{}", dt_start_tz.format("%Y%m%dT%H%M%SZ"))
    } else {
        format!(
            "DTSTART;TZID={}:{}",
            tz.name(),
            dt_start_tz.format("%Y%m%dT%H%M%S")
        )
    };
    let clean_rrule = strip_rrule_prefix(raw_rrule);
    let spec = format!("{dtstart_line}\nRRULE:{clean_rrule}");
    RRuleSet::from_str(&spec).map_err(|err| err.to_string())
}

/// Expands a recurring master `CalendarEvent` into concrete occurrences within `[range_start, range_end]`.
///
/// Malformed `RRULE` strings never panic: they log a warning and fall back to the master
/// occurrence if it overlaps the requested window.
pub fn expand_recurring_event(
    master: &CalendarEvent,
    range_start: DateTime<Utc>,
    range_end: DateTime<Utc>,
) -> Vec<CalendarEvent> {
    let Some(master_start) = parse_utc_datetime(&master.start_utc) else {
        tracing::warn!(
            event_id = %master.id,
            start_utc = %master.start_utc,
            "Skipping recurring event with unparseable start_utc"
        );
        return Vec::new();
    };
    let Some(master_end) = parse_utc_datetime(&master.end_utc) else {
        tracing::warn!(
            event_id = %master.id,
            end_utc = %master.end_utc,
            "Skipping recurring event with unparseable end_utc"
        );
        return Vec::new();
    };

    let duration = if master_end >= master_start {
        master_end.signed_duration_since(master_start)
    } else {
        Duration::zero()
    };

    let Some(raw_rrule) = master
        .rrule
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return if event_overlaps_range(master_start, master_start + duration, range_start, range_end) {
            vec![master.clone()]
        } else {
            Vec::new()
        };
    };

    let tz = resolve_timezone(master.original_timezone.as_deref());
    let rrule_set = match build_rrule_set(master_start, tz, raw_rrule) {
        Ok(set) => set,
        Err(err) => {
            tracing::warn!(
                event_id = %master.id,
                rrule = %raw_rrule,
                error = %err,
                "Failed to parse RRULE; falling back to master occurrence"
            );
            return if event_overlaps_range(
                master_start,
                master_start + duration,
                range_start,
                range_end,
            ) {
                vec![master.clone()]
            } else {
                Vec::new()
            };
        }
    };

    let rrule_tz = Tz::Tz(tz);
    let win_start_utc = range_start - duration;
    let after_tz = win_start_utc.with_timezone(&rrule_tz);
    let before_tz = range_end.with_timezone(&rrule_tz);

    let exdates: Vec<DateTime<Utc>> = master
        .exdates
        .iter()
        .filter_map(|s| parse_utc_datetime(s))
        .collect();

    let result = rrule_set
        .after(after_tz)
        .before(before_tz)
        .all(MAX_RECURRENCE_OCCURRENCES);

    let mut occurrences = Vec::new();
    for occ_tz in result.dates {
        let occ_utc = occ_tz.with_timezone(&Utc);
        let occ_end_utc = occ_utc + duration;

        let is_excluded = exdates
            .iter()
            .any(|ex| (occ_utc - *ex).num_seconds().abs() <= 1);
        if is_excluded {
            continue;
        }

        if !event_overlaps_range(occ_utc, occ_end_utc, range_start, range_end) {
            continue;
        }

        let occ_start_str = format_utc_rfc3339(occ_utc);
        let mut instance = master.clone();
        instance.start_utc = occ_start_str.clone();
        instance.end_utc = format_utc_rfc3339(occ_end_utc);
        instance.recurrence_id = Some(occ_start_str);
        occurrences.push(instance);
    }

    occurrences
}

/// Truncates an `RRULE` string so that it ends no later than `until_utc`.
///
/// Strips any optional `RRULE:` prefix, removes existing `COUNT=...` or `UNTIL=...`
/// parts (case-insensitive) while preserving the order of all other parts, and
/// appends `UNTIL={YYYYMMDDTHHMMSSZ}`.
pub fn truncate_rrule_until(raw_rrule: &str, until_utc: DateTime<Utc>) -> String {
    let clean = strip_rrule_prefix(raw_rrule);
    let mut parts: Vec<String> = clean
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .filter(|part| {
            let key = part
                .split_once('=')
                .map(|(k, _)| k.trim())
                .unwrap_or(*part);
            !key.eq_ignore_ascii_case("COUNT") && !key.eq_ignore_ascii_case("UNTIL")
        })
        .map(str::to_string)
        .collect();

    parts.push(format!("UNTIL={}", until_utc.format("%Y%m%dT%H%M%SZ")));
    parts.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_rrule_until_adds_until_without_prior_limit() {
        let until = parse_utc_datetime("2026-12-10T23:59:59Z").expect("valid until");
        let truncated = truncate_rrule_until("FREQ=WEEKLY;BYDAY=MO,WE,FR", until);
        assert_eq!(
            truncated,
            "FREQ=WEEKLY;BYDAY=MO,WE,FR;UNTIL=20261210T235959Z"
        );
    }

    #[test]
    fn truncate_rrule_until_replaces_count_and_strips_prefix() {
        let until = parse_utc_datetime("2026-12-15T10:00:00Z").expect("valid until");
        let truncated = truncate_rrule_until("RRULE:FREQ=DAILY;COUNT=10;INTERVAL=2", until);
        assert_eq!(truncated, "FREQ=DAILY;INTERVAL=2;UNTIL=20261215T100000Z");
    }

    #[test]
    fn truncate_rrule_until_replaces_existing_until_case_insensitively() {
        let until = parse_utc_datetime("2026-12-20T08:30:00Z").expect("valid until");
        let truncated = truncate_rrule_until(
            "rrule:FREQ=WEEKLY;until=20270101T000000Z;INTERVAL=2;BYDAY=MO,TH;count=25",
            until,
        );
        assert_eq!(
            truncated,
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH;UNTIL=20261220T083000Z"
        );
    }
}
