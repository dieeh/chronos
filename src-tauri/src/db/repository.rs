use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension, Row};
use uuid::Uuid;

use crate::db::html::{contains_html_markup, sanitize_html_description};
use crate::db::recurrence::{
    event_overlaps_range, expand_recurring_event, format_utc_rfc3339, parse_utc_datetime,
    truncate_rrule_until,
};
use crate::db::INIT_MIGRATION_SQL;
use crate::models::{
    Account, AccountStatus, AppError, AppResult, AppSettings, Attendee, Calendar, CalendarEvent,
    CalendarUpdateInput, CreateLocalCalendarInput, EventInput, EventStatus, EventSyncState,
    MeetingProvider, OutboxInstancePayload, OutboxOperation, ProviderType,
    RecurrenceMutationResult, RecurrenceScope, RecurringInstanceAction, Reminder,
    SearchEventsQuery, SyncOutboxItem,
};

const EVENT_SELECT_COLUMNS: &str = "
    id, calendar_id, account_id, remote_id, ical_uid, etag,
    title, description, location, start_utc, end_utc, original_timezone,
    is_all_day, rrule, recurrence_id, exdates_json, status,
    meeting_url, meeting_provider, attendees_json, reminders_json,
    color_override, sync_state, local_updated_at, remote_updated_at, created_at
";

const EVENT_SELECT_ALIASED_COLUMNS: &str = "
    e.id, e.calendar_id, e.account_id, e.remote_id, e.ical_uid, e.etag,
    e.title, e.description, e.location, e.start_utc, e.end_utc, e.original_timezone,
    e.is_all_day, e.rrule, e.recurrence_id, e.exdates_json, e.status,
    e.meeting_url, e.meeting_provider, e.attendees_json, e.reminders_json,
    e.color_override, e.sync_state, e.local_updated_at, e.remote_updated_at, e.created_at
";

/// Result returned by `upsert_event_across_calendars`, providing the consolidated primary event
/// plus all calendar and event IDs touched so callers can notify the UI and trigger remote sync.
#[derive(Debug, Clone)]
pub struct UpsertAcrossCalendarsResult {
    pub primary_event: CalendarEvent,
    pub affected_calendar_ids: Vec<String>,
    pub affected_event_ids: Vec<String>,
}

/// Thread-safe SQLite repository backing Chronos storage, transactional outbox, and FTS5 search.
pub struct CalendarRepository {
    conn: Mutex<Connection>,
}

impl CalendarRepository {
    /// Opens (or creates) a persistent SQLite database at `db_path`, enables WAL & foreign keys,
    /// and applies the initial schema migration.
    pub fn open(db_path: &Path) -> AppResult<Self> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(db_err)?;
            }
        }
        let conn = Connection::open(db_path).map_err(db_err)?;
        Self::initialize_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory SQLite database for testing and ephemeral usage.
    pub fn open_in_memory() -> AppResult<Self> {
        let conn = Connection::open_in_memory().map_err(db_err)?;
        Self::initialize_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn initialize_connection(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA secure_delete = ON;",
        )
        .map_err(db_err)?;
        conn.execute_batch(INIT_MIGRATION_SQL).map_err(db_err)?;
        Self::ensure_schema_migrations(conn)?;
        Self::sanitize_existing_html_descriptions(conn)?;
        Ok(())
    }

    /// Applies additive, idempotent schema upgrades to existing SQLite databases.
    fn ensure_schema_migrations(conn: &Connection) -> AppResult<()> {
        let mut has_outbox_remote_id = false;
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(sync_outbox)")
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(db_err)?;
            for col in rows {
                if col.map_err(db_err)? == "remote_id" {
                    has_outbox_remote_id = true;
                    break;
                }
            }
        }
        if !has_outbox_remote_id {
            conn.execute("ALTER TABLE sync_outbox ADD COLUMN remote_id TEXT", [])
                .map_err(db_err)?;
        }
        Ok(())
    }

    /// Startup cleanup routine that sanitizes any historical HTML descriptions already
    /// stored in SQLite `events` and synchronizes `events_fts` so search results stay clean.
    fn sanitize_existing_html_descriptions(conn: &Connection) -> AppResult<usize> {
        let candidates: Vec<(String, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id, description
                     FROM events
                     WHERE description IS NOT NULL
                       AND (
                           description LIKE '%<%'
                           OR description LIKE '%&nbsp;%'
                           OR description LIKE '%&amp;%'
                           OR description LIKE '%&lt;%'
                           OR description LIKE '%&gt;%'
                           OR description LIKE '%&quot;%'
                           OR description LIKE '%&#39;%'
                       )",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .map_err(db_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
        };

        let mut cleaned_count = 0usize;
        for (event_id, raw_description) in candidates {
            if !contains_html_markup(&raw_description) {
                continue;
            }
            let sanitized = sanitize_html_description(&raw_description);
            if sanitized.as_deref() != Some(raw_description.as_str()) {
                conn.execute(
                    "UPDATE events SET description = ?2 WHERE id = ?1",
                    params![event_id, sanitized],
                )
                .map_err(db_err)?;
                cleaned_count += 1;
            }
        }

        if cleaned_count > 0 {
            conn.execute(
                "INSERT INTO events_fts(events_fts) VALUES('rebuild')",
                [],
            )
            .map_err(db_err)?;
            tracing::info!(
                cleaned_count,
                "Cleaned historical HTML descriptions in SQLite and rebuilt events_fts"
            );
        }

        Ok(cleaned_count)
    }

    fn lock_conn(&self) -> AppResult<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|err| AppError::Database(format!("Database mutex poisoned: {err}")))
    }

    // ========================================================================
    // Accounts
    // ========================================================================

    pub fn list_accounts(&self) -> AppResult<Vec<Account>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, provider, email, display_name, avatar_url, status,
                        last_sync_at, last_error, created_at
                 FROM accounts
                 ORDER BY created_at ASC",
            )
            .map_err(db_err)?;
        let rows = stmt.query_map([], map_account_row).map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn get_account(&self, id: &str) -> AppResult<Option<Account>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT id, provider, email, display_name, avatar_url, status,
                    last_sync_at, last_error, created_at
             FROM accounts
             WHERE id = ?1",
            params![id],
            map_account_row,
        )
        .optional()
        .map_err(db_err)
    }

    pub fn upsert_account(&self, account: &Account) -> AppResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO accounts (
                id, provider, email, display_name, avatar_url, status,
                last_sync_at, last_error, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                provider = excluded.provider,
                email = excluded.email,
                display_name = excluded.display_name,
                avatar_url = excluded.avatar_url,
                status = excluded.status,
                last_sync_at = excluded.last_sync_at,
                last_error = excluded.last_error",
            params![
                account.id,
                account.provider.as_str(),
                account.email,
                account.display_name,
                account.avatar_url,
                account_status_as_str(account.status),
                account.last_sync_at,
                account.last_error,
                account.created_at,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn update_account_status(
        &self,
        account_id: &str,
        status: AccountStatus,
        last_sync_at: Option<String>,
        last_error: Option<String>,
    ) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let updated = conn
            .execute(
                "UPDATE accounts
                 SET status = ?2,
                     last_sync_at = COALESCE(?3, last_sync_at),
                     last_error = ?4
                 WHERE id = ?1",
                params![
                    account_id,
                    account_status_as_str(status),
                    last_sync_at,
                    last_error,
                ],
            )
            .map_err(db_err)?;
        if updated == 0 {
            return Err(AppError::NotFound(format!(
                "Account {account_id} not found"
            )));
        }
        Ok(())
    }

    pub fn delete_account(&self, account_id: &str) -> AppResult<()> {
        if account_id == "local-default" {
            return Err(AppError::Validation(
                "Cannot delete default local account".into(),
            ));
        }
        let conn = self.lock_conn()?;
        let deleted = conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![account_id])
            .map_err(db_err)?;
        if deleted == 0 {
            return Err(AppError::NotFound(format!(
                "Account {account_id} not found"
            )));
        }
        Ok(())
    }

    // ========================================================================
    // Calendars
    // ========================================================================

    pub fn list_calendars(&self) -> AppResult<Vec<Calendar>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, account_id, provider, remote_id, name, color,
                        is_visible, is_primary, is_read_only, timezone, sync_token, etag
                 FROM calendars
                 ORDER BY is_primary DESC, name ASC",
            )
            .map_err(db_err)?;
        let rows = stmt.query_map([], map_calendar_row).map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn list_calendars_for_account(&self, account_id: &str) -> AppResult<Vec<Calendar>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, account_id, provider, remote_id, name, color,
                        is_visible, is_primary, is_read_only, timezone, sync_token, etag
                 FROM calendars
                 WHERE account_id = ?1
                 ORDER BY is_primary DESC, name ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![account_id], map_calendar_row)
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn get_calendar(&self, calendar_id: &str) -> AppResult<Option<Calendar>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT id, account_id, provider, remote_id, name, color,
                    is_visible, is_primary, is_read_only, timezone, sync_token, etag
             FROM calendars
             WHERE id = ?1",
            params![calendar_id],
            map_calendar_row,
        )
        .optional()
        .map_err(db_err)
    }

    pub fn create_local_calendar(&self, input: CreateLocalCalendarInput) -> AppResult<Calendar> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::Validation(
                "Calendar name must not be empty".into(),
            ));
        }
        let color = if input.color.trim().is_empty() {
            "#0A84FF".to_string()
        } else {
            input.color.trim().to_string()
        };

        let calendar = Calendar {
            id: format!("cal-local-{}", Uuid::new_v4()),
            account_id: "local-default".to_string(),
            provider: ProviderType::Local,
            remote_id: None,
            name,
            color,
            is_visible: true,
            is_primary: false,
            is_read_only: false,
            timezone: None,
            sync_token: None,
            etag: None,
        };
        let now = format_utc_rfc3339(Utc::now());

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO calendars (
                id, account_id, provider, remote_id, name, color,
                is_visible, is_primary, is_read_only, timezone, sync_token, etag,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                calendar.id,
                calendar.account_id,
                calendar.provider.as_str(),
                calendar.remote_id,
                calendar.name,
                calendar.color,
                calendar.is_visible,
                calendar.is_primary,
                calendar.is_read_only,
                calendar.timezone,
                calendar.sync_token,
                calendar.etag,
                now,
                now,
            ],
        )
        .map_err(db_err)?;

        Ok(calendar)
    }

    pub fn update_calendar(
        &self,
        calendar_id: &str,
        input: CalendarUpdateInput,
    ) -> AppResult<Calendar> {
        let conn = self.lock_conn()?;
        let mut cal = conn
            .query_row(
                "SELECT id, account_id, provider, remote_id, name, color,
                        is_visible, is_primary, is_read_only, timezone, sync_token, etag
                 FROM calendars
                 WHERE id = ?1",
                params![calendar_id],
                map_calendar_row,
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| AppError::NotFound(format!("Calendar {calendar_id} not found")))?;

        if let Some(name) = input.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(AppError::Validation(
                    "Calendar name must not be empty".into(),
                ));
            }
            cal.name = trimmed.to_string();
        }
        if let Some(color) = input.color {
            let trimmed = color.trim();
            if !trimmed.is_empty() {
                cal.color = trimmed.to_string();
            }
        }
        if let Some(is_visible) = input.is_visible {
            cal.is_visible = is_visible;
        }

        let now = format_utc_rfc3339(Utc::now());
        conn.execute(
            "UPDATE calendars
             SET name = ?2, color = ?3, is_visible = ?4, updated_at = ?5
             WHERE id = ?1",
            params![cal.id, cal.name, cal.color, cal.is_visible, now],
        )
        .map_err(db_err)?;

        Ok(cal)
    }

    pub fn delete_local_calendar(&self, calendar_id: &str) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let cal = conn
            .query_row(
                "SELECT id, account_id, provider, remote_id, name, color,
                        is_visible, is_primary, is_read_only, timezone, sync_token, etag
                 FROM calendars
                 WHERE id = ?1",
                params![calendar_id],
                map_calendar_row,
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| AppError::NotFound(format!("Calendar {calendar_id} not found")))?;

        if cal.provider != ProviderType::Local {
            return Err(AppError::Validation(
                "Only local calendars can be deleted".into(),
            ));
        }
        if cal.is_primary {
            return Err(AppError::Validation(
                "Cannot delete primary local calendar".into(),
            ));
        }

        conn.execute("DELETE FROM calendars WHERE id = ?1", params![calendar_id])
            .map_err(db_err)?;
        Ok(())
    }

    pub fn upsert_remote_calendar(&self, calendar: &Calendar) -> AppResult<Calendar> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let now = format_utc_rfc3339(Utc::now());

        let existing_id: Option<String> = if let Some(remote_id) = &calendar.remote_id {
            tx.query_row(
                "SELECT id FROM calendars WHERE account_id = ?1 AND remote_id = ?2",
                params![calendar.account_id, remote_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?
        } else {
            None
        };

        let mut stored = calendar.clone();
        if let Some(id) = existing_id {
            stored.id = id;
        }

        tx.execute(
            "INSERT INTO calendars (
                id, account_id, provider, remote_id, name, color,
                is_visible, is_primary, is_read_only, timezone, sync_token, etag,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                account_id = excluded.account_id,
                provider = excluded.provider,
                remote_id = excluded.remote_id,
                name = excluded.name,
                color = excluded.color,
                is_visible = excluded.is_visible,
                is_primary = excluded.is_primary,
                is_read_only = excluded.is_read_only,
                timezone = excluded.timezone,
                sync_token = COALESCE(excluded.sync_token, calendars.sync_token),
                etag = COALESCE(excluded.etag, calendars.etag),
                updated_at = excluded.updated_at",
            params![
                stored.id,
                stored.account_id,
                stored.provider.as_str(),
                stored.remote_id,
                stored.name,
                stored.color,
                stored.is_visible,
                stored.is_primary,
                stored.is_read_only,
                stored.timezone,
                stored.sync_token,
                stored.etag,
                now,
                now,
            ],
        )
        .map_err(db_err)?;

        let result = tx
            .query_row(
                "SELECT id, account_id, provider, remote_id, name, color,
                        is_visible, is_primary, is_read_only, timezone, sync_token, etag
                 FROM calendars
                 WHERE id = ?1",
                params![stored.id],
                map_calendar_row,
            )
            .map_err(db_err)?;

        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    pub fn update_calendar_sync_token(
        &self,
        calendar_id: &str,
        sync_token: Option<String>,
        etag: Option<String>,
    ) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let now = format_utc_rfc3339(Utc::now());
        let updated = conn
            .execute(
                "UPDATE calendars
                 SET sync_token = ?2, etag = ?3, updated_at = ?4
                 WHERE id = ?1",
                params![calendar_id, sync_token, etag, now],
            )
            .map_err(db_err)?;
        if updated == 0 {
            return Err(AppError::NotFound(format!(
                "Calendar {calendar_id} not found"
            )));
        }
        Ok(())
    }

    // ========================================================================
    // Events & Transactional Outbox
    // ========================================================================

    pub fn get_event(&self, event_id: &str) -> AppResult<Option<CalendarEvent>> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS} FROM events WHERE id = ?1 AND deleted_at IS NULL"
        );
        let maybe_event = conn
            .query_row(&sql, params![event_id], map_event_row)
            .optional()
            .map_err(db_err)?;

        match maybe_event {
            Some(mut ev) => {
                ev.linked_calendar_ids = query_linked_calendar_ids(&conn, &ev)?;
                Ok(Some(ev))
            }
            None => Ok(None),
        }
    }

    pub fn list_events_for_calendar(&self, calendar_id: &str) -> AppResult<Vec<CalendarEvent>> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS}
             FROM events
             WHERE calendar_id = ?1 AND deleted_at IS NULL
             ORDER BY start_utc ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![calendar_id], map_event_row)
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn create_event(&self, input: EventInput) -> AppResult<CalendarEvent> {
        Ok(self.upsert_event_across_calendars(None, input)?.primary_event)
    }

    pub fn update_event(&self, event_id: &str, input: EventInput) -> AppResult<CalendarEvent> {
        Ok(self
            .upsert_event_across_calendars(Some(event_id), input)?
            .primary_event)
    }

    /// Creates, updates, or removes an event simultaneously across all calendars specified in
    /// `input.target_calendar_ids` (falling back to `[input.calendar_id]` when empty), grouping
    /// linked instances under a shared `ical_uid`.
    pub fn upsert_event_across_calendars(
        &self,
        existing_event_id: Option<&str>,
        input: EventInput,
    ) -> AppResult<UpsertAcrossCalendarsResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let details = upsert_event_across_calendars_tx(&tx, existing_event_id, input, None)?;
        tx.commit().map_err(db_err)?;

        Ok(UpsertAcrossCalendarsResult {
            primary_event: details.primary_event,
            affected_calendar_ids: details.affected_calendar_ids,
            affected_event_ids: details.affected_event_ids,
        })
    }

    pub fn delete_event(&self, event_id: &str) -> AppResult<()> {
        let _ = self.delete_event_group(event_id)?;
        Ok(())
    }

    /// Deletes an event and any linked instances sharing its `ical_uid`, enqueueing explicit
    /// `Delete` outbox items with `calendar_id` and `remote_id` for remote calendars.
    pub fn delete_event_group(&self, event_id: &str) -> AppResult<Vec<String>> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;

        let existing_sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS} FROM events WHERE id = ?1 AND deleted_at IS NULL"
        );
        let anchor = tx
            .query_row(&existing_sql, params![event_id], map_event_row)
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| AppError::NotFound(format!("Event {event_id} not found")))?;

        let anchor_read_only: bool = tx
            .query_row(
                "SELECT is_read_only FROM calendars WHERE id = ?1",
                params![anchor.calendar_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| {
                AppError::NotFound(format!("Calendar {} not found", anchor.calendar_id))
            })?;

        if anchor_read_only {
            return Err(AppError::Validation(
                "Cannot delete event in a read-only calendar".into(),
            ));
        }

        let mut targets: Vec<CalendarEvent> = if let Some(uid) = anchor
            .ical_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let group_sql = format!(
                "SELECT {EVENT_SELECT_COLUMNS}
                 FROM events
                 WHERE ical_uid = ?1 AND deleted_at IS NULL"
            );
            let mut stmt = tx.prepare(&group_sql).map_err(db_err)?;
            let rows = stmt
                .query_map(params![uid], map_event_row)
                .map_err(db_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
        } else {
            vec![anchor.clone()]
        };

        if !targets.iter().any(|ev| ev.id == anchor.id) {
            targets.push(anchor);
        }

        let now = format_utc_rfc3339(Utc::now());
        let mut affected_calendar_ids: Vec<String> = Vec::new();

        for event in targets {
            let cal_meta: Option<(String, bool)> = tx
                .query_row(
                    "SELECT provider, is_read_only FROM calendars WHERE id = ?1",
                    params![event.calendar_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(db_err)?;

            let Some((provider_str, is_read_only)) = cal_meta else {
                continue;
            };
            if is_read_only {
                continue;
            }

            let provider = parse_provider_type(&provider_str)?;

            if provider == ProviderType::Local {
                tx.execute("DELETE FROM events WHERE id = ?1", params![event.id])
                    .map_err(db_err)?;
            } else if event.sync_state == EventSyncState::PendingCreate && event.remote_id.is_none()
            {
                tx.execute(
                    "DELETE FROM sync_outbox WHERE event_id = ?1",
                    params![event.id],
                )
                .map_err(db_err)?;
                tx.execute("DELETE FROM events WHERE id = ?1", params![event.id])
                    .map_err(db_err)?;
            } else {
                tx.execute(
                    "UPDATE events
                     SET deleted_at = ?2,
                         sync_state = ?3,
                         local_updated_at = ?2
                     WHERE id = ?1",
                    params![
                        event.id,
                        now,
                        sync_state_as_str(EventSyncState::PendingDelete),
                    ],
                )
                .map_err(db_err)?;

                tx.execute(
                    "DELETE FROM sync_outbox WHERE event_id = ?1 AND operation != 'delete'",
                    params![event.id],
                )
                .map_err(db_err)?;

                if let Some(remote_id) = event
                    .remote_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    enqueue_explicit_delete_outbox(&tx, &event, remote_id, &now)?;
                } else {
                    enqueue_explicit_delete_outbox_opt(&tx, &event, None, &now)?;
                }
            }

            affected_calendar_ids.push(event.calendar_id);
        }

        tx.commit().map_err(db_err)?;
        Ok(dedup_preserve_order(affected_calendar_ids))
    }

    /// Updates a recurring event (or detached occurrence) according to the requested `RecurrenceScope`,
    /// returning affected IDs and pre-mutation snapshots for Undo support.
    pub fn update_recurring_event(
        &self,
        event_id: &str,
        occurrence_start_utc: &str,
        scope: RecurrenceScope,
        input: EventInput,
    ) -> AppResult<RecurrenceMutationResult> {
        let (norm_start_utc, norm_end_utc) =
            validate_and_normalize_range(&input.start_utc, &input.end_utc)?;
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(AppError::Validation(
                "Event title must not be empty".into(),
            ));
        }
        let occ_dt = parse_utc_datetime(occurrence_start_utc).ok_or_else(|| {
            AppError::Validation(format!(
                "Invalid RFC3339 occurrence_start_utc: {occurrence_start_utc}"
            ))
        })?;
        let occ_utc_str = format_utc_rfc3339(occ_dt);

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;

        let anchor = load_event_tx(&tx, event_id)?;
        let anchor_cal = load_calendar_tx(&tx, &anchor.calendar_id)?;
        if anchor_cal.is_read_only {
            return Err(AppError::Validation(format!(
                "Cannot modify events in read-only calendar '{}'",
                anchor_cal.name
            )));
        }

        let group_rows = load_ical_uid_group_tx(&tx, &anchor)?;
        let mut editable_masters: Vec<CalendarEvent> = Vec::new();
        for ev in &group_rows {
            if is_recurring_event(ev) {
                if let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? {
                    if !cal.is_read_only {
                        editable_masters.push(ev.clone());
                    }
                }
            }
        }

        let result = if editable_masters.is_empty() {
            if scope == RecurrenceScope::SingleOccurrence && anchor.recurrence_id.is_some() {
                update_single_occurrence_tx(
                    &tx,
                    &anchor,
                    &editable_masters,
                    &group_rows,
                    occ_dt,
                    &occ_utc_str,
                    input,
                    &norm_start_utc,
                    &norm_end_utc,
                    &title,
                )?
            } else {
                let details = upsert_event_across_calendars_tx(&tx, Some(event_id), input, None)?;
                RecurrenceMutationResult {
                    primary_event: Some(details.primary_event),
                    created_event_ids: details.created_event_ids,
                    modified_event_ids: details.modified_event_ids,
                    previous_snapshots: details.previous_snapshots,
                    affected_calendar_ids: details.affected_calendar_ids,
                }
            }
        } else {
            let primary_master = editable_masters
                .iter()
                .find(|m| m.id == anchor.id)
                .or_else(|| editable_masters.first())
                .cloned()
                .ok_or_else(|| {
                    AppError::NotFound(format!("Recurring master for {event_id} not found"))
                })?;

            match scope {
                RecurrenceScope::SingleOccurrence => update_single_occurrence_tx(
                    &tx,
                    &anchor,
                    &editable_masters,
                    &group_rows,
                    occ_dt,
                    &occ_utc_str,
                    input,
                    &norm_start_utc,
                    &norm_end_utc,
                    &title,
                )?,
                RecurrenceScope::ThisAndFollowing => {
                    let master_start =
                        parse_utc_datetime(&primary_master.start_utc).ok_or_else(|| {
                            AppError::Database(format!(
                                "Invalid start_utc on master event {}",
                                primary_master.id
                            ))
                        })?;
                    if occ_dt <= master_start {
                        update_all_events_tx(
                            &tx,
                            &primary_master,
                            occ_dt,
                            input,
                            &norm_start_utc,
                            &norm_end_utc,
                        )?
                    } else {
                        update_this_and_following_tx(
                            &tx,
                            &editable_masters,
                            &group_rows,
                            occ_dt,
                            input,
                        )?
                    }
                }
                RecurrenceScope::AllEvents => update_all_events_tx(
                    &tx,
                    &primary_master,
                    occ_dt,
                    input,
                    &norm_start_utc,
                    &norm_end_utc,
                )?,
            }
        };

        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    /// Deletes a recurring event (or a single/future slice of it) according to `RecurrenceScope`,
    /// returning pre-mutation snapshots and affected IDs for Undo support.
    pub fn delete_recurring_event(
        &self,
        event_id: &str,
        occurrence_start_utc: &str,
        scope: RecurrenceScope,
    ) -> AppResult<RecurrenceMutationResult> {
        let occ_dt = parse_utc_datetime(occurrence_start_utc).ok_or_else(|| {
            AppError::Validation(format!(
                "Invalid RFC3339 occurrence_start_utc: {occurrence_start_utc}"
            ))
        })?;
        let occ_utc_str = format_utc_rfc3339(occ_dt);

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;

        let anchor = load_event_tx(&tx, event_id)?;
        let anchor_cal = load_calendar_tx(&tx, &anchor.calendar_id)?;
        if anchor_cal.is_read_only {
            return Err(AppError::Validation(
                "Cannot delete event in a read-only calendar".into(),
            ));
        }

        let group_rows = load_ical_uid_group_tx(&tx, &anchor)?;
        let mut editable_masters: Vec<CalendarEvent> = Vec::new();
        for ev in &group_rows {
            if is_recurring_event(ev) {
                if let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? {
                    if !cal.is_read_only {
                        editable_masters.push(ev.clone());
                    }
                }
            }
        }

        let now = format_utc_rfc3339(Utc::now());
        let mut previous_snapshots: Vec<CalendarEvent> = Vec::new();
        let mut modified_event_ids: Vec<String> = Vec::new();
        let mut affected_calendar_ids: Vec<String> = Vec::new();

        let effective_scope = match scope {
            RecurrenceScope::ThisAndFollowing if !editable_masters.is_empty() => {
                let primary_master = editable_masters
                    .iter()
                    .find(|m| m.id == anchor.id)
                    .or_else(|| editable_masters.first())
                    .ok_or_else(|| {
                        AppError::NotFound(format!("Recurring master for {event_id} not found"))
                    })?;
                let master_start =
                    parse_utc_datetime(&primary_master.start_utc).ok_or_else(|| {
                        AppError::Database(format!(
                            "Invalid start_utc on master event {}",
                            primary_master.id
                        ))
                    })?;
                if occ_dt <= master_start {
                    RecurrenceScope::AllEvents
                } else {
                    RecurrenceScope::ThisAndFollowing
                }
            }
            other => other,
        };

        match effective_scope {
            RecurrenceScope::SingleOccurrence => {
                if !is_recurring_event(&anchor) {
                    // Delete only matching non-recurring event/exception rows (never the master)
                    let mut targets: Vec<CalendarEvent> = Vec::new();
                    for ev in &group_rows {
                        if is_recurring_event(ev) {
                            continue;
                        }
                        let matches = match (
                            anchor.recurrence_id.as_deref().and_then(parse_utc_datetime),
                            ev.recurrence_id.as_deref().and_then(parse_utc_datetime),
                        ) {
                            (Some(a_dt), Some(b_dt)) => (a_dt - b_dt).num_seconds().abs() <= 60,
                            (None, None) => true,
                            _ => ev.id == anchor.id,
                        };
                        if matches {
                            targets.push(ev.clone());
                        }
                    }
                    if !targets.iter().any(|ev| ev.id == anchor.id) {
                        targets.push(anchor.clone());
                    }

                    for ev in targets {
                        let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? else {
                            continue;
                        };
                        if cal.is_read_only {
                            continue;
                        }
                        previous_snapshots.push(ev.clone());
                        delete_existing_event_tx(&tx, &ev, cal.provider, &now)?;
                        modified_event_ids.push(ev.id);
                        affected_calendar_ids.push(ev.calendar_id);
                    }
                } else {
                    for mut master in editable_masters {
                        let Some(cal) = load_calendar_opt_tx(&tx, &master.calendar_id)? else {
                            continue;
                        };
                        previous_snapshots.push(master.clone());
                        let _ = add_exdate_if_missing(&mut master.exdates, occ_dt, &occ_utc_str);
                        master.local_updated_at = now.clone();

                        if cal.provider == ProviderType::Local {
                            master.sync_state = EventSyncState::Synced;
                            update_event_row(&tx, &master)?;
                        } else if let Some(master_rid) = master
                            .remote_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                        {
                            update_event_row(&tx, &master)?;
                            enqueue_instance_outbox_tx(
                                &tx,
                                &master,
                                &master_rid,
                                &occ_utc_str,
                                RecurringInstanceAction::DeleteInstance,
                                &now,
                            )?;
                        } else {
                            coalesce_remote_update_outbox(&tx, &mut master, &now)?;
                            update_event_row(&tx, &master)?;
                        }

                        modified_event_ids.push(master.id);
                        affected_calendar_ids.push(master.calendar_id);
                    }

                    // Also remove any detached exception row for the same occurrence if present
                    for ev in &group_rows {
                        if is_recurring_event(ev) {
                            continue;
                        }
                        let matches_occ = ev
                            .recurrence_id
                            .as_deref()
                            .and_then(parse_utc_datetime)
                            .is_some_and(|rec_dt| (rec_dt - occ_dt).num_seconds().abs() <= 60);
                        if !matches_occ {
                            continue;
                        }
                        let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? else {
                            continue;
                        };
                        if cal.is_read_only {
                            continue;
                        }
                        previous_snapshots.push(ev.clone());
                        delete_existing_event_tx(&tx, ev, cal.provider, &now)?;
                        modified_event_ids.push(ev.id.clone());
                        affected_calendar_ids.push(ev.calendar_id.clone());
                    }
                }
            }
            RecurrenceScope::ThisAndFollowing => {
                if editable_masters.is_empty() {
                    let Some(cal) = load_calendar_opt_tx(&tx, &anchor.calendar_id)? else {
                        return Err(AppError::NotFound(format!(
                            "Calendar {} not found",
                            anchor.calendar_id
                        )));
                    };
                    previous_snapshots.push(anchor.clone());
                    delete_existing_event_tx(&tx, &anchor, cal.provider, &now)?;
                    modified_event_ids.push(anchor.id);
                    affected_calendar_ids.push(anchor.calendar_id);
                } else {
                    let until_dt = occ_dt - Duration::seconds(1);
                    for mut master in editable_masters {
                        let Some(cal) = load_calendar_opt_tx(&tx, &master.calendar_id)? else {
                            continue;
                        };
                        previous_snapshots.push(master.clone());
                        let raw_rrule = master.rrule.as_deref().unwrap_or("");
                        master.rrule = Some(truncate_rrule_until(raw_rrule, until_dt));
                        master.local_updated_at = now.clone();

                        if cal.provider == ProviderType::Local {
                            master.sync_state = EventSyncState::Synced;
                            tx.execute(
                                "DELETE FROM sync_outbox WHERE event_id = ?1",
                                params![master.id],
                            )
                            .map_err(db_err)?;
                        } else {
                            coalesce_remote_update_outbox(&tx, &mut master, &now)?;
                        }
                        update_event_row(&tx, &master)?;
                        modified_event_ids.push(master.id);
                        affected_calendar_ids.push(master.calendar_id);
                    }

                    for ev in &group_rows {
                        if is_recurring_event(ev) {
                            continue;
                        }
                        let is_future_exc = ev
                            .recurrence_id
                            .as_deref()
                            .and_then(parse_utc_datetime)
                            .is_some_and(|rec_dt| rec_dt >= occ_dt);
                        if !is_future_exc {
                            continue;
                        }
                        let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? else {
                            continue;
                        };
                        if cal.is_read_only {
                            continue;
                        }
                        previous_snapshots.push(ev.clone());
                        delete_existing_event_tx(&tx, ev, cal.provider, &now)?;
                        modified_event_ids.push(ev.id.clone());
                        affected_calendar_ids.push(ev.calendar_id.clone());
                    }
                }
            }
            RecurrenceScope::AllEvents => {
                for ev in group_rows {
                    let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? else {
                        continue;
                    };
                    if cal.is_read_only {
                        continue;
                    }
                    previous_snapshots.push(ev.clone());
                    delete_existing_event_tx(&tx, &ev, cal.provider, &now)?;
                    modified_event_ids.push(ev.id);
                    affected_calendar_ids.push(ev.calendar_id);
                }
            }
        }

        tx.commit().map_err(db_err)?;
        Ok(RecurrenceMutationResult {
            primary_event: None,
            created_event_ids: Vec::new(),
            modified_event_ids: dedup_preserve_order(modified_event_ids),
            previous_snapshots,
            affected_calendar_ids: dedup_preserve_order(affected_calendar_ids),
        })
    }

    /// Atomically restores pre-mutation `snapshots` and removes `delete_event_ids`
    /// to support Undo across local and remote calendars.
    pub fn restore_events_snapshot(
        &self,
        snapshots: Vec<CalendarEvent>,
        delete_event_ids: Vec<String>,
    ) -> AppResult<Vec<String>> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        let now = format_utc_rfc3339(Utc::now());
        let mut affected_calendar_ids: Vec<String> = Vec::new();

        // 1. Undo newly created events
        let active_sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS} FROM events WHERE id = ?1 AND deleted_at IS NULL"
        );
        for id in delete_event_ids {
            let maybe_ev = tx
                .query_row(&active_sql, params![id], map_event_row)
                .optional()
                .map_err(db_err)?;
            let Some(ev) = maybe_ev else {
                continue;
            };
            let Some(cal) = load_calendar_opt_tx(&tx, &ev.calendar_id)? else {
                continue;
            };

            if cal.provider == ProviderType::Local
                || ev
                    .remote_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                tx.execute("DELETE FROM sync_outbox WHERE event_id = ?1", params![ev.id])
                    .map_err(db_err)?;
                tx.execute("DELETE FROM events WHERE id = ?1", params![ev.id])
                    .map_err(db_err)?;
            } else if let Some(remote_id) =
                ev.remote_id.as_deref().filter(|s| !s.trim().is_empty())
            {
                tx.execute(
                    "UPDATE events
                     SET deleted_at = ?2,
                         sync_state = ?3,
                         local_updated_at = ?2
                     WHERE id = ?1",
                    params![
                        ev.id,
                        now,
                        sync_state_as_str(EventSyncState::PendingDelete),
                    ],
                )
                .map_err(db_err)?;
                tx.execute(
                    "DELETE FROM sync_outbox WHERE event_id = ?1 AND operation != 'delete'",
                    params![ev.id],
                )
                .map_err(db_err)?;
                enqueue_explicit_delete_outbox(&tx, &ev, remote_id, &now)?;
            }

            affected_calendar_ids.push(ev.calendar_id);
        }

        // 2. Restore prior snapshots
        for snap in snapshots {
            let Some(cal) = load_calendar_opt_tx(&tx, &snap.calendar_id)? else {
                continue;
            };

            let current_row_info: Option<(Option<String>, Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT deleted_at, remote_id, etag FROM events WHERE id = ?1",
                    params![snap.id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(db_err)?;

            let mut restored = snap.clone();
            restored.local_updated_at = now.clone();

            if cal.provider == ProviderType::Local {
                restored.sync_state = EventSyncState::Synced;
                tx.execute(
                    "DELETE FROM sync_outbox WHERE event_id = ?1",
                    params![restored.id],
                )
                .map_err(db_err)?;
                restore_full_event_row_tx(&tx, &restored, current_row_info.is_some())?;
            } else {
                match current_row_info {
                    None => {
                        // Row was hard-deleted (e.g. PendingCreate): re-insert and enqueue Create
                        restored.remote_id = None;
                        restored.etag = None;
                        restored.sync_state = EventSyncState::PendingCreate;
                        tx.execute(
                            "DELETE FROM sync_outbox WHERE event_id = ?1",
                            params![restored.id],
                        )
                        .map_err(db_err)?;
                        restore_full_event_row_tx(&tx, &restored, false)?;
                        enqueue_create_outbox_tx(&tx, &restored, &now)?;
                    }
                    Some((Some(_deleted_at), cur_remote_id, cur_etag)) => {
                        let pending_delete_id: Option<String> = tx
                            .query_row(
                                "SELECT id FROM sync_outbox
                                 WHERE event_id = ?1 AND operation = 'delete'
                                   AND payload_json NOT LIKE '%\"instanceAction\"%'
                                 LIMIT 1",
                                params![restored.id],
                                |row| row.get(0),
                            )
                            .optional()
                            .map_err(db_err)?;

                        if pending_delete_id.is_some() {
                            // Cancel pending delete before it ever reached remote
                            tx.execute(
                                "DELETE FROM sync_outbox
                                 WHERE event_id = ?1 AND operation = 'delete'
                                   AND payload_json NOT LIKE '%\"instanceAction\"%'",
                                params![restored.id],
                            )
                            .map_err(db_err)?;

                            restored.remote_id = cur_remote_id.or(restored.remote_id);
                            restored.etag = cur_etag.or(restored.etag);

                            if snap.sync_state == EventSyncState::PendingUpdate {
                                coalesce_remote_update_outbox(&tx, &mut restored, &now)?;
                            } else if snap.sync_state == EventSyncState::PendingCreate
                                && restored.remote_id.is_none()
                            {
                                restored.sync_state = EventSyncState::PendingCreate;
                                enqueue_create_outbox_tx(&tx, &restored, &now)?;
                            } else {
                                restored.sync_state = EventSyncState::Synced;
                            }

                            restore_full_event_row_tx(&tx, &restored, true)?;
                        } else {
                            // Delete already executed on remote: clear remote identifiers and recreate
                            restored.remote_id = None;
                            restored.etag = None;
                            restored.sync_state = EventSyncState::PendingCreate;
                            tx.execute(
                                "DELETE FROM sync_outbox WHERE event_id = ?1",
                                params![restored.id],
                            )
                            .map_err(db_err)?;
                            restore_full_event_row_tx(&tx, &restored, true)?;
                            enqueue_create_outbox_tx(&tx, &restored, &now)?;
                        }
                    }
                    Some((None, cur_remote_id, cur_etag)) => {
                        // Row was active (restore from move/edit/truncation/exdate): preserve remote_id/etag
                        restored.remote_id = cur_remote_id.or(restored.remote_id);
                        restored.etag = cur_etag.or(restored.etag);
                        cancel_obsolete_delete_instance_outbox(
                            &tx,
                            &restored.id,
                            &restored.exdates,
                        )?;
                        coalesce_remote_update_outbox(&tx, &mut restored, &now)?;
                        restore_full_event_row_tx(&tx, &restored, true)?;
                    }
                }
            }

            affected_calendar_ids.push(restored.calendar_id);
        }

        tx.commit().map_err(db_err)?;
        Ok(dedup_preserve_order(affected_calendar_ids))
    }

    // ========================================================================
    // Sync Support & Outbox Queries
    // ========================================================================

    pub fn find_event_by_remote_id(
        &self,
        account_id: &str,
        remote_id: &str,
    ) -> AppResult<Option<CalendarEvent>> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS}
             FROM events
             WHERE account_id = ?1 AND remote_id = ?2 AND deleted_at IS NULL
             LIMIT 1"
        );
        conn.query_row(&sql, params![account_id, remote_id], map_event_row)
            .optional()
            .map_err(db_err)
    }

    pub fn upsert_remote_event(&self, event: &CalendarEvent) -> AppResult<CalendarEvent> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;

        let existing_id: Option<String> = if let Some(remote_id) = &event.remote_id {
            tx.query_row(
                "SELECT id FROM events WHERE account_id = ?1 AND remote_id = ?2 LIMIT 1",
                params![event.account_id, remote_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?
        } else {
            None
        };

        let mut stored = event.clone();
        if let Some(id) = existing_id {
            stored.id = id;
        }
        if let Some(dt) = parse_utc_datetime(&stored.start_utc) {
            stored.start_utc = format_utc_rfc3339(dt);
        }
        if let Some(dt) = parse_utc_datetime(&stored.end_utc) {
            stored.end_utc = format_utc_rfc3339(dt);
        }
        if stored.meeting_provider.is_none() {
            stored.meeting_provider = detect_meeting_provider(stored.meeting_url.as_deref());
        }
        if let Some(raw_desc) = stored.description.as_deref() {
            if contains_html_markup(raw_desc) {
                stored.description = sanitize_html_description(raw_desc);
            }
        }

        let exdates_json = serde_json::to_string(&stored.exdates).map_err(db_err)?;
        let attendees_json = serde_json::to_string(&stored.attendees).map_err(db_err)?;
        let reminders_json = serde_json::to_string(&stored.reminders).map_err(db_err)?;

        tx.execute(
            "INSERT INTO events (
                id, calendar_id, account_id, remote_id, ical_uid, etag,
                title, description, location, start_utc, end_utc, original_timezone,
                is_all_day, rrule, recurrence_id, exdates_json, status,
                meeting_url, meeting_provider, attendees_json, reminders_json,
                color_override, sync_state, local_updated_at, remote_updated_at,
                created_at, deleted_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25,
                ?26, NULL
             )
             ON CONFLICT(id) DO UPDATE SET
                calendar_id = excluded.calendar_id,
                account_id = excluded.account_id,
                remote_id = excluded.remote_id,
                ical_uid = COALESCE(events.ical_uid, excluded.ical_uid),
                etag = excluded.etag,
                title = CASE
                    WHEN TRIM(excluded.title) IN ('', '(No title)', '(Sin título)')
                         AND TRIM(events.title) NOT IN ('', '(No title)', '(Sin título)')
                    THEN events.title
                    ELSE excluded.title
                END,
                description = excluded.description,
                location = excluded.location,
                start_utc = excluded.start_utc,
                end_utc = excluded.end_utc,
                original_timezone = excluded.original_timezone,
                is_all_day = excluded.is_all_day,
                rrule = excluded.rrule,
                recurrence_id = excluded.recurrence_id,
                exdates_json = excluded.exdates_json,
                status = excluded.status,
                meeting_url = excluded.meeting_url,
                meeting_provider = excluded.meeting_provider,
                attendees_json = excluded.attendees_json,
                reminders_json = excluded.reminders_json,
                color_override = excluded.color_override,
                sync_state = excluded.sync_state,
                local_updated_at = excluded.local_updated_at,
                remote_updated_at = excluded.remote_updated_at,
                deleted_at = NULL",
            params![
                stored.id,
                stored.calendar_id,
                stored.account_id,
                stored.remote_id,
                stored.ical_uid,
                stored.etag,
                stored.title,
                stored.description,
                stored.location,
                stored.start_utc,
                stored.end_utc,
                stored.original_timezone,
                stored.is_all_day,
                stored.rrule,
                stored.recurrence_id,
                exdates_json,
                event_status_as_str(stored.status),
                stored.meeting_url,
                stored.meeting_provider.map(meeting_provider_as_str),
                attendees_json,
                reminders_json,
                stored.color_override,
                sync_state_as_str(stored.sync_state),
                stored.local_updated_at,
                stored.remote_updated_at,
                stored.created_at,
            ],
        )
        .map_err(db_err)?;

        let select_sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS} FROM events WHERE id = ?1 AND deleted_at IS NULL"
        );
        let persisted = tx
            .query_row(&select_sql, params![stored.id], map_event_row)
            .optional()
            .map_err(db_err)?
            .unwrap_or(stored);

        tx.commit().map_err(db_err)?;
        Ok(persisted)
    }

    pub fn mark_event_synced(
        &self,
        event_id: &str,
        remote_id: Option<String>,
        etag: Option<String>,
        remote_updated_at: Option<String>,
    ) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let updated = conn
            .execute(
                "UPDATE events
                 SET sync_state = ?2,
                     remote_id = COALESCE(?3, remote_id),
                     etag = COALESCE(?4, etag),
                     remote_updated_at = COALESCE(?5, remote_updated_at)
                 WHERE id = ?1",
                params![
                    event_id,
                    sync_state_as_str(EventSyncState::Synced),
                    remote_id,
                    etag,
                    remote_updated_at,
                ],
            )
            .map_err(db_err)?;
        if updated == 0 {
            return Err(AppError::NotFound(format!("Event {event_id} not found")));
        }
        Ok(())
    }

    /// Clears a stale or malformed remote identifier on an event so the next sync push
    /// recreates it cleanly on the remote provider.
    pub fn clear_event_remote_id(&self, event_id: &str) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let now = format_utc_rfc3339(Utc::now());
        conn.execute(
            "UPDATE events
             SET remote_id = NULL,
                 etag = NULL,
                 sync_state = ?2,
                 local_updated_at = ?3
             WHERE id = ?1",
            params![event_id, sync_state_as_str(EventSyncState::PendingCreate), now],
        )
        .map_err(db_err)?;
        conn.execute(
            "UPDATE sync_outbox
             SET remote_id = NULL,
                 updated_at = ?2
             WHERE event_id = ?1",
            params![event_id, now],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn soft_delete_by_remote_id(
        &self,
        account_id: &str,
        remote_id: &str,
    ) -> AppResult<Option<String>> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;

        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM events
                 WHERE account_id = ?1 AND remote_id = ?2 AND deleted_at IS NULL
                 LIMIT 1",
                params![account_id, remote_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;

        if let Some(event_id) = existing_id {
            let now = format_utc_rfc3339(Utc::now());
            tx.execute(
                "UPDATE events
                 SET deleted_at = ?2, sync_state = ?3, local_updated_at = ?2
                 WHERE id = ?1",
                params![event_id, now, sync_state_as_str(EventSyncState::Synced)],
            )
            .map_err(db_err)?;
            tx.execute(
                "DELETE FROM sync_outbox WHERE event_id = ?1",
                params![event_id],
            )
            .map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            return Ok(Some(event_id));
        }

        tx.commit().map_err(db_err)?;
        Ok(None)
    }

    pub fn list_pending_outbox(&self, account_id: Option<&str>) -> AppResult<Vec<SyncOutboxItem>> {
        let conn = self.lock_conn()?;
        let now = format_utc_rfc3339(Utc::now());

        let mut sql = String::from(
            "SELECT id, account_id, calendar_id, event_id, remote_id, operation, payload_json,
                    attempts, max_attempts, last_error, next_retry_at, created_at, updated_at
             FROM sync_outbox
             WHERE attempts < max_attempts
               AND (next_retry_at IS NULL OR next_retry_at <= ?1)",
        );
        let mut values: Vec<Value> = vec![Value::Text(now)];

        if let Some(acc_id) = account_id {
            sql.push_str(" AND account_id = ?2");
            values.push(Value::Text(acc_id.to_string()));
        }
        sql.push_str(" ORDER BY created_at ASC");

        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(values), map_outbox_row)
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn list_all_outbox(&self) -> AppResult<Vec<SyncOutboxItem>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, account_id, calendar_id, event_id, remote_id, operation, payload_json,
                        attempts, max_attempts, last_error, next_retry_at, created_at, updated_at
                 FROM sync_outbox
                 ORDER BY created_at ASC",
            )
            .map_err(db_err)?;
        let rows = stmt.query_map([], map_outbox_row).map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn count_pending_outbox(&self) -> AppResult<usize> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sync_outbox WHERE attempts < max_attempts",
                [],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    pub fn mark_outbox_done(&self, outbox_id: &str) -> AppResult<()> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM sync_outbox WHERE id = ?1", params![outbox_id])
            .map_err(db_err)?;
        Ok(())
    }

    pub fn mark_outbox_retry(
        &self,
        outbox_id: &str,
        error: &str,
        next_retry_at: &str,
    ) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let now = format_utc_rfc3339(Utc::now());
        let updated = conn
            .execute(
                "UPDATE sync_outbox
                 SET attempts = attempts + 1,
                     last_error = ?2,
                     next_retry_at = ?3,
                     updated_at = ?4
                 WHERE id = ?1",
                params![outbox_id, error, next_retry_at, now],
            )
            .map_err(db_err)?;
        if updated == 0 {
            return Err(AppError::NotFound(format!(
                "Outbox item {outbox_id} not found"
            )));
        }
        Ok(())
    }

    // ========================================================================
    // Range Queries + RRULE Expansion
    // ========================================================================

    pub fn list_events_in_range(
        &self,
        start_utc: &str,
        end_utc: &str,
        calendar_ids: Option<&[String]>,
    ) -> AppResult<Vec<CalendarEvent>> {
        let range_start = parse_utc_datetime(start_utc).ok_or_else(|| {
            AppError::Validation(format!("Invalid RFC3339 start_utc: {start_utc}"))
        })?;
        let range_end = parse_utc_datetime(end_utc)
            .ok_or_else(|| AppError::Validation(format!("Invalid RFC3339 end_utc: {end_utc}")))?;
        if range_end < range_start {
            return Err(AppError::Validation(
                "end_utc must be greater than or equal to start_utc".into(),
            ));
        }

        if let Some(ids) = calendar_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
        }

        let start_str = format_utc_rfc3339(range_start);
        let end_str = format_utc_rfc3339(range_end);
        let conn = self.lock_conn()?;

        // 1. Non-recurring events
        let mut non_rec_sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS}
             FROM events
             WHERE deleted_at IS NULL
               AND (rrule IS NULL OR TRIM(rrule) = '')
               AND start_utc < ?1
               AND end_utc >= ?2"
        );
        let mut non_rec_params: Vec<Value> =
            vec![Value::Text(end_str.clone()), Value::Text(start_str)];
        append_calendar_filter(&mut non_rec_sql, &mut non_rec_params, calendar_ids, None);

        let mut stmt = conn.prepare(&non_rec_sql).map_err(db_err)?;
        let non_rec_rows = stmt
            .query_map(params_from_iter(non_rec_params), map_event_row)
            .map_err(db_err)?;

        let mut events = Vec::new();
        for row_res in non_rec_rows {
            let ev = row_res.map_err(db_err)?;
            if let (Some(ev_start), Some(ev_end)) = (
                parse_utc_datetime(&ev.start_utc),
                parse_utc_datetime(&ev.end_utc),
            ) {
                if event_overlaps_range(ev_start, ev_end, range_start, range_end) {
                    events.push(ev);
                }
            }
        }

        // 2. Collect active non-recurring exception recurrence_ids across queried calendars
        // (including exceptions moved outside [range_start, range_end) so original occurrences
        // do not reappear as ghosts).
        let mut exc_sql = String::from(
            "SELECT calendar_id, ical_uid, recurrence_id
             FROM events
             WHERE deleted_at IS NULL
               AND (rrule IS NULL OR TRIM(rrule) = '')
               AND recurrence_id IS NOT NULL
               AND TRIM(recurrence_id) != ''
               AND ical_uid IS NOT NULL
               AND TRIM(ical_uid) != ''",
        );
        let mut exc_params: Vec<Value> = Vec::new();
        append_calendar_filter(&mut exc_sql, &mut exc_params, calendar_ids, None);

        let mut exc_stmt = conn.prepare(&exc_sql).map_err(db_err)?;
        let exc_rows = exc_stmt
            .query_map(params_from_iter(exc_params), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(db_err)?;

        let mut exceptions_by_cal_uid: HashMap<(String, String), Vec<DateTime<Utc>>> =
            HashMap::new();
        for row_res in exc_rows {
            let (cal_id, raw_uid, raw_rec_id) = row_res.map_err(db_err)?;
            let uid = raw_uid.trim().to_string();
            if uid.is_empty() {
                continue;
            }
            if let Some(rec_dt) = parse_utc_datetime(&raw_rec_id) {
                exceptions_by_cal_uid
                    .entry((cal_id, uid))
                    .or_default()
                    .push(rec_dt);
            }
        }

        // 3. Recurring master events expanded within [range_start, range_end]
        let mut rec_sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS}
             FROM events
             WHERE deleted_at IS NULL
               AND rrule IS NOT NULL
               AND TRIM(rrule) != ''
               AND start_utc <= ?1"
        );
        let mut rec_params: Vec<Value> = vec![Value::Text(end_str)];
        append_calendar_filter(&mut rec_sql, &mut rec_params, calendar_ids, None);

        let mut rec_stmt = conn.prepare(&rec_sql).map_err(db_err)?;
        let rec_rows = rec_stmt
            .query_map(params_from_iter(rec_params), map_event_row)
            .map_err(db_err)?;

        for row_res in rec_rows {
            let master = row_res.map_err(db_err)?;
            let expanded = expand_recurring_event(&master, range_start, range_end);
            let exc_dates = master
                .ical_uid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|uid| {
                    exceptions_by_cal_uid.get(&(master.calendar_id.clone(), uid.to_string()))
                });

            if let Some(exc_list) = exc_dates {
                for occ in expanded {
                    let is_overridden = parse_utc_datetime(&occ.start_utc).is_some_and(|occ_dt| {
                        exc_list
                            .iter()
                            .any(|ex_dt| (occ_dt - *ex_dt).num_seconds().abs() <= 60)
                    });
                    if !is_overridden {
                        events.push(occ);
                    }
                }
            } else {
                events.extend(expanded);
            }
        }

        let mut consolidated = consolidate_linked_events(events);

        consolidated.sort_by(|a, b| {
            let ta = parse_utc_datetime(&a.start_utc);
            let tb = parse_utc_datetime(&b.start_utc);
            ta.cmp(&tb)
                .then_with(|| a.start_utc.cmp(&b.start_utc))
                .then_with(|| a.title.cmp(&b.title))
        });

        Ok(consolidated)
    }

    // ========================================================================
    // FTS5 Search
    // ========================================================================

    pub fn search_events(&self, query: &SearchEventsQuery) -> AppResult<Vec<CalendarEvent>> {
        let Some(fts_query) = build_fts5_match_query(&query.query) else {
            return Ok(Vec::new());
        };

        if let Some(ids) = &query.calendar_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
        }

        let limit = query.limit.unwrap_or(50).clamp(1, 500) as i64;
        let conn = self.lock_conn()?;

        let mut sql = format!(
            "SELECT {EVENT_SELECT_ALIASED_COLUMNS}
             FROM events e
             JOIN events_fts f ON e.rowid = f.rowid
             WHERE e.deleted_at IS NULL
               AND events_fts MATCH ?1"
        );
        let mut params_vec: Vec<Value> = vec![Value::Text(fts_query)];
        append_calendar_filter(
            &mut sql,
            &mut params_vec,
            query.calendar_ids.as_deref(),
            Some("e"),
        );

        let limit_idx = params_vec.len() + 1;
        sql.push_str(&format!(
            " ORDER BY bm25(events_fts), e.start_utc ASC LIMIT ?{limit_idx}"
        ));
        params_vec.push(Value::Integer(limit));

        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec), map_event_row)
            .map_err(db_err)?;
        let mut events = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        for ev in &mut events {
            ev.linked_calendar_ids = query_linked_calendar_ids(&conn, ev)?;
        }
        Ok(consolidate_linked_events(events))
    }

    // ========================================================================
    // Settings & Fired Reminders
    // ========================================================================

    pub fn get_settings(&self) -> AppResult<AppSettings> {
        let conn = self.lock_conn()?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'app_settings'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;

        match raw {
            Some(json) => serde_json::from_str(&json).map_err(db_err),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> AppResult<AppSettings> {
        let json = serde_json::to_string(settings).map_err(db_err)?;
        let now = format_utc_rfc3339(Utc::now());
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(db_err)?;
        tx.execute(
            "INSERT INTO app_settings (key, value, updated_at)
             VALUES ('app_settings', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at",
            params![json, now],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO app_settings (key, value, updated_at)
             VALUES ('date_format', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at",
            params![settings.date_format.as_str(), now],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(settings.clone())
    }

    pub fn has_fired_reminder(
        &self,
        event_id: &str,
        occurrence_start_utc: &str,
        minutes_before: i32,
    ) -> AppResult<bool> {
        let conn = self.lock_conn()?;
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM fired_reminders
                    WHERE event_id = ?1
                      AND occurrence_start_utc = ?2
                      AND minutes_before = ?3
                )",
                params![event_id, occurrence_start_utc, minutes_before],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        Ok(exists)
    }

    pub fn record_fired_reminder(
        &self,
        event_id: &str,
        occurrence_start_utc: &str,
        minutes_before: i32,
    ) -> AppResult<()> {
        let conn = self.lock_conn()?;
        let now = format_utc_rfc3339(Utc::now());
        conn.execute(
            "INSERT OR IGNORE INTO fired_reminders (
                event_id, occurrence_start_utc, minutes_before, fired_at
             ) VALUES (?1, ?2, ?3, ?4)",
            params![event_id, occurrence_start_utc, minutes_before, now],
        )
        .map_err(db_err)?;
        Ok(())
    }
}

// ============================================================================
// Public Helpers
// ============================================================================

/// Detects the video-conferencing provider from an optional meeting URL.
pub fn detect_meeting_provider(url: Option<&str>) -> Option<MeetingProvider> {
    let raw = url?.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("teams.microsoft.com") || lower.contains("teams.live.com") {
        Some(MeetingProvider::MicrosoftTeams)
    } else if lower.contains("meet.google.com") {
        Some(MeetingProvider::GoogleMeet)
    } else if lower.contains("zoom.us") {
        Some(MeetingProvider::Zoom)
    } else {
        Some(MeetingProvider::Other)
    }
}

// ============================================================================
// Internal Helpers & Row Mappers
// ============================================================================

fn db_err<E: std::fmt::Display>(err: E) -> AppError {
    AppError::Database(err.to_string())
}

fn normalize_opt_string(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn validate_and_normalize_range(start_raw: &str, end_raw: &str) -> AppResult<(String, String)> {
    let start: DateTime<Utc> = parse_utc_datetime(start_raw)
        .ok_or_else(|| AppError::Validation(format!("Invalid RFC3339 start_utc: {start_raw}")))?;
    let end: DateTime<Utc> = parse_utc_datetime(end_raw)
        .ok_or_else(|| AppError::Validation(format!("Invalid RFC3339 end_utc: {end_raw}")))?;
    if end < start {
        return Err(AppError::Validation(
            "end_utc must be greater than or equal to start_utc".into(),
        ));
    }
    Ok((format_utc_rfc3339(start), format_utc_rfc3339(end)))
}

fn append_calendar_filter(
    sql: &mut String,
    params_vec: &mut Vec<Value>,
    calendar_ids: Option<&[String]>,
    table_alias: Option<&str>,
) {
    let Some(ids) = calendar_ids else {
        return;
    };
    if ids.is_empty() {
        return;
    }
    let col = match table_alias {
        Some(alias) => format!("{alias}.calendar_id"),
        None => "calendar_id".to_string(),
    };
    let start_idx = params_vec.len() + 1;
    let placeholders: Vec<String> = ids
        .iter()
        .enumerate()
        .map(|(offset, id)| {
            params_vec.push(Value::Text(id.clone()));
            format!("?{}", start_idx + offset)
        })
        .collect();
    sql.push_str(&format!(" AND {col} IN ({})", placeholders.join(", ")));
}

fn build_fts5_match_query(raw: &str) -> Option<String> {
    let capped: String = raw.chars().take(256).collect();
    let tokens: Vec<String> = capped
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.chars().any(|c| c.is_alphanumeric()))
        .take(12)
        .map(|t| {
            let escaped: String = t
                .chars()
                .filter(|&c| !matches!(c, '"' | '*' | '^' | ':' | '-' | '+' | '(' | ')' | '{' | '}'))
                .collect();
            format!("\"{escaped}\"*")
        })
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

fn normalize_target_calendar_ids(input: &EventInput) -> AppResult<Vec<String>> {
    let mut targets: Vec<String> = input
        .target_calendar_ids
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();

    if targets.is_empty() {
        let fallback = input.calendar_id.trim();
        if !fallback.is_empty() {
            targets.push(fallback.to_string());
        }
    }

    let targets = dedup_preserve_order(targets);
    if targets.is_empty() {
        return Err(AppError::Validation(
            "At least one target calendar is required".into(),
        ));
    }
    Ok(targets)
}

fn query_linked_calendar_ids(conn: &Connection, event: &CalendarEvent) -> AppResult<Vec<String>> {
    let Some(uid) = event
        .ical_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(vec![event.calendar_id.clone()]);
    };

    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT calendar_id
             FROM events
             WHERE ical_uid = ?1 AND deleted_at IS NULL
             ORDER BY created_at ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![uid], |row| row.get::<_, String>(0))
        .map_err(db_err)?;
    let mut ids: Vec<String> = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    if !ids.contains(&event.calendar_id) {
        ids.insert(0, event.calendar_id.clone());
    }
    Ok(dedup_preserve_order(ids))
}

fn is_placeholder_title(title: &str) -> bool {
    matches!(title.trim(), "" | "(No title)" | "(Sin título)")
}

fn consolidate_linked_events(events: Vec<CalendarEvent>) -> Vec<CalendarEvent> {
    let mut grouped_indices: HashMap<(String, String, String), usize> = HashMap::new();
    let mut result: Vec<CalendarEvent> = Vec::with_capacity(events.len());

    for mut ev in events {
        if ev.linked_calendar_ids.is_empty() {
            ev.linked_calendar_ids.push(ev.calendar_id.clone());
        }

        let Some(uid) = ev
            .ical_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            result.push(ev);
            continue;
        };

        let key = (uid.to_string(), ev.start_utc.clone(), ev.end_utc.clone());
        if let Some(&existing_idx) = grouped_indices.get(&key) {
            let rep = &mut result[existing_idx];
            if is_placeholder_title(&rep.title) && !is_placeholder_title(&ev.title) {
                rep.title = ev.title.clone();
            }
            if rep.attendees.is_empty() && !ev.attendees.is_empty() {
                rep.attendees = ev.attendees.clone();
            }
            for cal_id in ev.linked_calendar_ids {
                if !rep.linked_calendar_ids.contains(&cal_id) {
                    rep.linked_calendar_ids.push(cal_id);
                }
            }
            if !rep.linked_calendar_ids.contains(&ev.calendar_id) {
                rep.linked_calendar_ids.push(ev.calendar_id);
            }
            if rep.meeting_url.is_none() && ev.meeting_url.is_some() {
                rep.meeting_url = ev.meeting_url;
                rep.meeting_provider = ev.meeting_provider;
            }
            if rep.description.is_none() && ev.description.is_some() {
                rep.description = ev.description;
            }
        } else {
            let idx = result.len();
            grouped_indices.insert(key, idx);
            result.push(ev);
        }
    }

    result
}

struct UpsertTxDetails {
    primary_event: CalendarEvent,
    affected_calendar_ids: Vec<String>,
    affected_event_ids: Vec<String>,
    created_event_ids: Vec<String>,
    modified_event_ids: Vec<String>,
    previous_snapshots: Vec<CalendarEvent>,
}

fn upsert_event_across_calendars_tx(
    tx: &rusqlite::Transaction<'_>,
    existing_event_id: Option<&str>,
    input: EventInput,
    forced_ical_uid: Option<String>,
) -> AppResult<UpsertTxDetails> {
    let (start_utc, end_utc) = validate_and_normalize_range(&input.start_utc, &input.end_utc)?;
    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::Validation(
            "Event title must not be empty".into(),
        ));
    }

    let target_calendar_ids = normalize_target_calendar_ids(&input)?;
    let target_set: HashSet<String> = target_calendar_ids.iter().cloned().collect();

    // Load and validate all target calendars
    let mut target_calendars: HashMap<String, Calendar> = HashMap::new();
    for cal_id in &target_calendar_ids {
        let cal = load_calendar_tx(tx, cal_id)?;
        if cal.is_read_only {
            return Err(AppError::Validation(format!(
                "Cannot modify events in read-only calendar '{}'",
                cal.name
            )));
        }
        target_calendars.insert(cal.id.clone(), cal);
    }

    // Resolve group ical_uid and existing linked rows
    let (group_ical_uid, existing_rows) = if let Some(anchor_id) = existing_event_id {
        let anchor = load_event_tx(tx, anchor_id)?;
        let uid = forced_ical_uid.unwrap_or_else(|| {
            anchor
                .ical_uid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}@chronos", anchor.id))
        });

        let mut rows: Vec<CalendarEvent> = {
            let group_sql = format!(
                "SELECT {EVENT_SELECT_COLUMNS}
                 FROM events
                 WHERE ical_uid = ?1 AND deleted_at IS NULL
                 ORDER BY created_at ASC"
            );
            let mut stmt = tx.prepare(&group_sql).map_err(db_err)?;
            let mapped = stmt
                .query_map(params![uid], map_event_row)
                .map_err(db_err)?;
            mapped.collect::<Result<Vec<_>, _>>().map_err(db_err)?
        };

        if !rows.iter().any(|ev| ev.id == anchor.id) {
            rows.insert(0, anchor);
        }
        (uid, rows)
    } else {
        let uid = forced_ical_uid.unwrap_or_else(|| format!("{}@chronos", Uuid::new_v4()));
        (uid, Vec::new())
    };

    // Map existing rows by calendar_id (preferring anchor_id, then recurring master)
    let mut existing_by_calendar: HashMap<String, CalendarEvent> = HashMap::new();
    for ev in &existing_rows {
        let is_anchor = existing_event_id == Some(ev.id.as_str());
        let should_replace = match existing_by_calendar.get(&ev.calendar_id) {
            None => true,
            Some(prev) => {
                let prev_is_anchor = existing_event_id == Some(prev.id.as_str());
                is_anchor
                    || (!prev_is_anchor
                        && is_recurring_event(ev)
                        && !is_recurring_event(prev))
            }
        };
        if should_replace {
            existing_by_calendar.insert(ev.calendar_id.clone(), ev.clone());
        }
    }

    let now = format_utc_rfc3339(Utc::now());
    let description = normalize_opt_string(input.description);
    let location = normalize_opt_string(input.location);
    let original_timezone = normalize_opt_string(input.original_timezone);
    let rrule = normalize_opt_string(input.rrule);
    let meeting_url = normalize_opt_string(input.meeting_url);
    let meeting_provider = detect_meeting_provider(meeting_url.as_deref());
    let color_override = normalize_opt_string(input.color_override);

    let mut affected_calendar_ids: Vec<String> = Vec::new();
    let mut affected_event_ids: Vec<String> = Vec::new();
    let mut created_event_ids: Vec<String> = Vec::new();
    let mut modified_event_ids: Vec<String> = Vec::new();
    let mut previous_snapshots: Vec<CalendarEvent> = Vec::new();
    let mut surviving_events: Vec<CalendarEvent> = Vec::new();

    // 1. Create or update for every target calendar
    for cal_id in &target_calendar_ids {
        let Some(cal) = target_calendars.get(cal_id) else {
            continue;
        };

        if let Some(mut existing) = existing_by_calendar.get(cal_id).cloned() {
            previous_snapshots.push(existing.clone());

            existing.account_id = cal.account_id.clone();
            existing.ical_uid = Some(group_ical_uid.clone());
            existing.title = title.clone();
            existing.description = description.clone();
            existing.location = location.clone();
            existing.start_utc = start_utc.clone();
            existing.end_utc = end_utc.clone();
            existing.original_timezone = original_timezone.clone();
            existing.is_all_day = input.is_all_day;
            existing.rrule = rrule.clone();
            existing.meeting_url = meeting_url.clone();
            existing.meeting_provider = meeting_provider;
            existing.attendees = input.attendees.clone();
            existing.reminders = input.reminders.clone();
            existing.color_override = color_override.clone();
            existing.local_updated_at = now.clone();

            if cal.provider == ProviderType::Local {
                existing.sync_state = EventSyncState::Synced;
                tx.execute(
                    "DELETE FROM sync_outbox WHERE event_id = ?1",
                    params![existing.id],
                )
                .map_err(db_err)?;
            } else {
                coalesce_remote_update_outbox(tx, &mut existing, &now)?;
            }

            update_event_row(tx, &existing)?;
            affected_calendar_ids.push(cal.id.clone());
            affected_event_ids.push(existing.id.clone());
            modified_event_ids.push(existing.id.clone());
            surviving_events.push(existing);
        } else {
            let new_id = Uuid::new_v4().to_string();
            let sync_state = if cal.provider == ProviderType::Local {
                EventSyncState::Synced
            } else {
                EventSyncState::PendingCreate
            };

            let new_event = CalendarEvent {
                id: new_id,
                calendar_id: cal.id.clone(),
                account_id: cal.account_id.clone(),
                remote_id: None,
                ical_uid: Some(group_ical_uid.clone()),
                etag: None,
                title: title.clone(),
                description: description.clone(),
                location: location.clone(),
                start_utc: start_utc.clone(),
                end_utc: end_utc.clone(),
                original_timezone: original_timezone.clone(),
                is_all_day: input.is_all_day,
                rrule: rrule.clone(),
                recurrence_id: None,
                exdates: Vec::new(),
                status: EventStatus::Confirmed,
                meeting_url: meeting_url.clone(),
                meeting_provider,
                attendees: input.attendees.clone(),
                reminders: input.reminders.clone(),
                color_override: color_override.clone(),
                linked_calendar_ids: Vec::new(),
                sync_state,
                local_updated_at: now.clone(),
                remote_updated_at: None,
                created_at: now.clone(),
            };

            insert_event_row(tx, &new_event)?;

            if cal.provider != ProviderType::Local {
                enqueue_create_outbox_tx(tx, &new_event, &now)?;
            }

            affected_calendar_ids.push(cal.id.clone());
            affected_event_ids.push(new_event.id.clone());
            created_event_ids.push(new_event.id.clone());
            surviving_events.push(new_event);
        }
    }

    // 2. Unchecked calendars: delete row in events & enqueue explicit Delete with calendar_id + remote_id
    for ev in &existing_rows {
        if target_set.contains(&ev.calendar_id) {
            continue;
        }

        let Some(cal) = load_calendar_opt_tx(tx, &ev.calendar_id)? else {
            continue;
        };
        if cal.is_read_only {
            continue;
        }

        previous_snapshots.push(ev.clone());

        if cal.provider == ProviderType::Local
            || (ev.sync_state == EventSyncState::PendingCreate && ev.remote_id.is_none())
        {
            tx.execute("DELETE FROM sync_outbox WHERE event_id = ?1", params![ev.id])
                .map_err(db_err)?;
            tx.execute("DELETE FROM events WHERE id = ?1", params![ev.id])
                .map_err(db_err)?;
        } else {
            tx.execute(
                "DELETE FROM sync_outbox WHERE event_id = ?1 AND operation != 'delete'",
                params![ev.id],
            )
            .map_err(db_err)?;

            if let Some(remote_id) = ev.remote_id.as_deref().filter(|s| !s.trim().is_empty()) {
                enqueue_explicit_delete_outbox(tx, ev, remote_id, &now)?;
            }

            tx.execute("DELETE FROM events WHERE id = ?1", params![ev.id])
                .map_err(db_err)?;
        }

        affected_calendar_ids.push(ev.calendar_id.clone());
        affected_event_ids.push(ev.id.clone());
        modified_event_ids.push(ev.id.clone());
    }

    let mut final_linked: Vec<String> = target_calendar_ids;
    for ev in &existing_rows {
        if !final_linked.contains(&ev.calendar_id) {
            let still_exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE id = ?1 AND deleted_at IS NULL)",
                    params![ev.id],
                    |row| row.get(0),
                )
                .map_err(db_err)?;
            if still_exists {
                final_linked.push(ev.calendar_id.clone());
            }
        }
    }

    let mut primary_event = surviving_events
        .iter()
        .find(|ev| existing_event_id == Some(ev.id.as_str()))
        .cloned()
        .or_else(|| surviving_events.into_iter().next())
        .ok_or_else(|| {
            AppError::Database("Failed to resolve primary event after multi-calendar upsert".into())
        })?;
    primary_event.linked_calendar_ids = dedup_preserve_order(final_linked);

    Ok(UpsertTxDetails {
        primary_event,
        affected_calendar_ids: dedup_preserve_order(affected_calendar_ids),
        affected_event_ids: dedup_preserve_order(affected_event_ids),
        created_event_ids: dedup_preserve_order(created_event_ids),
        modified_event_ids: dedup_preserve_order(modified_event_ids),
        previous_snapshots,
    })
}

#[allow(clippy::too_many_arguments)]
fn update_single_occurrence_tx(
    tx: &rusqlite::Transaction<'_>,
    anchor: &CalendarEvent,
    editable_masters: &[CalendarEvent],
    group_rows: &[CalendarEvent],
    occ_dt: DateTime<Utc>,
    occ_utc_str: &str,
    input: EventInput,
    norm_start_utc: &str,
    norm_end_utc: &str,
    title: &str,
) -> AppResult<RecurrenceMutationResult> {
    let target_calendar_ids = if !input.target_calendar_ids.is_empty() {
        normalize_target_calendar_ids(&input)?
    } else if !editable_masters.is_empty() {
        dedup_preserve_order(
            editable_masters
                .iter()
                .map(|m| m.calendar_id.clone())
                .collect(),
        )
    } else {
        let mut cals = Vec::new();
        for ev in group_rows {
            if !is_recurring_event(ev) {
                let matches_occ = ev
                    .recurrence_id
                    .as_deref()
                    .and_then(parse_utc_datetime)
                    .is_some_and(|rec_dt| (rec_dt - occ_dt).num_seconds().abs() <= 60);
                if matches_occ || ev.id == anchor.id {
                    if let Some(cal) = load_calendar_opt_tx(tx, &ev.calendar_id)? {
                        if !cal.is_read_only {
                            cals.push(cal.id);
                        }
                    }
                }
            }
        }
        let deduped = dedup_preserve_order(cals);
        if deduped.is_empty() {
            normalize_target_calendar_ids(&input)?
        } else {
            deduped
        }
    };
    let target_set: HashSet<String> = target_calendar_ids.iter().cloned().collect();

    let mut target_calendars: HashMap<String, Calendar> = HashMap::new();
    for cal_id in &target_calendar_ids {
        let cal = load_calendar_tx(tx, cal_id)?;
        if cal.is_read_only {
            return Err(AppError::Validation(format!(
                "Cannot modify events in read-only calendar '{}'",
                cal.name
            )));
        }
        target_calendars.insert(cal.id.clone(), cal);
    }

    let group_ical_uid = anchor
        .ical_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}@chronos", anchor.id));

    let now = format_utc_rfc3339(Utc::now());
    let description = normalize_opt_string(input.description);
    let location = normalize_opt_string(input.location);
    let original_timezone = normalize_opt_string(input.original_timezone);
    let meeting_url = normalize_opt_string(input.meeting_url);
    let meeting_provider = detect_meeting_provider(meeting_url.as_deref());
    let color_override = normalize_opt_string(input.color_override);

    let mut masters_by_cal: HashMap<String, CalendarEvent> = HashMap::new();
    for m in editable_masters {
        masters_by_cal
            .entry(m.calendar_id.clone())
            .or_insert_with(|| m.clone());
    }

    let mut existing_exceptions_by_cal: HashMap<String, CalendarEvent> = HashMap::new();
    for ev in group_rows {
        if is_recurring_event(ev) {
            continue;
        }
        let matches_occ = ev
            .recurrence_id
            .as_deref()
            .and_then(parse_utc_datetime)
            .is_some_and(|rec_dt| (rec_dt - occ_dt).num_seconds().abs() <= 60);
        if matches_occ || ev.id == anchor.id {
            if let Some(cal) = load_calendar_opt_tx(tx, &ev.calendar_id)? {
                if !cal.is_read_only {
                    existing_exceptions_by_cal
                        .entry(ev.calendar_id.clone())
                        .or_insert_with(|| ev.clone());
                }
            }
        }
    }

    let mut previous_snapshots: Vec<CalendarEvent> = Vec::new();
    let mut snapshot_ids: HashSet<String> = HashSet::new();
    let mut created_event_ids: Vec<String> = Vec::new();
    let mut modified_event_ids: Vec<String> = Vec::new();
    let mut affected_calendar_ids: Vec<String> = Vec::new();
    let mut surviving_exceptions: Vec<CalendarEvent> = Vec::new();

    // 1. Add exdate on all editable masters in the group (preserving rrule)
    for master_orig in editable_masters {
        let Some(cal) = load_calendar_opt_tx(tx, &master_orig.calendar_id)? else {
            continue;
        };
        let mut master = master_orig.clone();
        let exdate_added = add_exdate_if_missing(&mut master.exdates, occ_dt, occ_utc_str);
        let uid_changed = master.ical_uid.as_deref() != Some(group_ical_uid.as_str());
        let is_excluded_cal = !target_set.contains(&master.calendar_id);

        if exdate_added || uid_changed || is_excluded_cal {
            if snapshot_ids.insert(master_orig.id.clone()) {
                previous_snapshots.push(master_orig.clone());
            }
            master.ical_uid = Some(group_ical_uid.clone());
            master.local_updated_at = now.clone();

            if cal.provider == ProviderType::Local {
                master.sync_state = EventSyncState::Synced;
                update_event_row(tx, &master)?;
            } else if let Some(master_rid) = master
                .remote_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
            {
                update_event_row(tx, &master)?;
                if is_excluded_cal {
                    enqueue_instance_outbox_tx(
                        tx,
                        &master,
                        &master_rid,
                        occ_utc_str,
                        RecurringInstanceAction::DeleteInstance,
                        &now,
                    )?;
                }
            } else {
                coalesce_remote_update_outbox(tx, &mut master, &now)?;
                update_event_row(tx, &master)?;
            }

            masters_by_cal.insert(master.calendar_id.clone(), master.clone());
            modified_event_ids.push(master.id);
            affected_calendar_ids.push(master.calendar_id);
        }
    }

    // 2. Insert or update exception rows for each target calendar
    for cal_id in &target_calendar_ids {
        let Some(cal) = target_calendars.get(cal_id) else {
            continue;
        };
        let master_rid = masters_by_cal
            .get(cal_id)
            .and_then(|m| m.remote_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(mut existing_ex) = existing_exceptions_by_cal.get(cal_id).cloned() {
            if snapshot_ids.insert(existing_ex.id.clone()) {
                previous_snapshots.push(existing_ex.clone());
            }
            existing_ex.account_id = cal.account_id.clone();
            existing_ex.ical_uid = Some(group_ical_uid.clone());
            existing_ex.title = title.to_string();
            existing_ex.description = description.clone();
            existing_ex.location = location.clone();
            existing_ex.start_utc = norm_start_utc.to_string();
            existing_ex.end_utc = norm_end_utc.to_string();
            existing_ex.original_timezone = original_timezone.clone();
            existing_ex.is_all_day = input.is_all_day;
            existing_ex.rrule = None;
            existing_ex.recurrence_id = Some(occ_utc_str.to_string());
            existing_ex.meeting_url = meeting_url.clone();
            existing_ex.meeting_provider = meeting_provider;
            existing_ex.attendees = input.attendees.clone();
            existing_ex.reminders = input.reminders.clone();
            existing_ex.color_override = color_override.clone();
            existing_ex.local_updated_at = now.clone();

            if cal.provider == ProviderType::Local {
                existing_ex.sync_state = EventSyncState::Synced;
                tx.execute(
                    "DELETE FROM sync_outbox WHERE event_id = ?1",
                    params![existing_ex.id],
                )
                .map_err(db_err)?;
            } else if existing_ex.remote_id.is_none() {
                if let Some(rid) = master_rid.as_deref() {
                    existing_ex.sync_state = EventSyncState::PendingUpdate;
                    let existing_instance_outbox: Option<String> = tx
                        .query_row(
                            "SELECT id FROM sync_outbox
                             WHERE event_id = ?1 AND operation = 'update'
                               AND payload_json LIKE '%\"instanceAction\"%'
                             LIMIT 1",
                            params![existing_ex.id],
                            |row| row.get(0),
                        )
                        .optional()
                        .map_err(db_err)?;
                    if let Some(outbox_id) = existing_instance_outbox {
                        let payload_json = serde_json::to_string(&OutboxInstancePayload {
                            instance_action: RecurringInstanceAction::UpdateInstance,
                            master_remote_id: rid.to_string(),
                            original_start_utc: occ_utc_str.to_string(),
                            calendar_id: existing_ex.calendar_id.clone(),
                            event_id: existing_ex.id.clone(),
                            event: Some(existing_ex.clone()),
                        })
                        .map_err(db_err)?;
                        tx.execute(
                            "UPDATE sync_outbox
                             SET payload_json = ?2, next_retry_at = NULL, updated_at = ?3
                             WHERE id = ?1",
                            params![outbox_id, payload_json, now],
                        )
                        .map_err(db_err)?;
                    } else {
                        coalesce_remote_update_outbox(tx, &mut existing_ex, &now)?;
                    }
                } else {
                    coalesce_remote_update_outbox(tx, &mut existing_ex, &now)?;
                }
            } else {
                coalesce_remote_update_outbox(tx, &mut existing_ex, &now)?;
            }

            update_event_row(tx, &existing_ex)?;
            modified_event_ids.push(existing_ex.id.clone());
            affected_calendar_ids.push(cal.id.clone());
            surviving_exceptions.push(existing_ex);
        } else {
            let sync_state = if cal.provider == ProviderType::Local {
                EventSyncState::Synced
            } else if master_rid.is_some() {
                EventSyncState::PendingUpdate
            } else {
                EventSyncState::PendingCreate
            };

            let exception = CalendarEvent {
                id: Uuid::new_v4().to_string(),
                calendar_id: cal.id.clone(),
                account_id: cal.account_id.clone(),
                remote_id: None,
                ical_uid: Some(group_ical_uid.clone()),
                etag: None,
                title: title.to_string(),
                description: description.clone(),
                location: location.clone(),
                start_utc: norm_start_utc.to_string(),
                end_utc: norm_end_utc.to_string(),
                original_timezone: original_timezone.clone(),
                is_all_day: input.is_all_day,
                rrule: None,
                recurrence_id: Some(occ_utc_str.to_string()),
                exdates: Vec::new(),
                status: EventStatus::Confirmed,
                meeting_url: meeting_url.clone(),
                meeting_provider,
                attendees: input.attendees.clone(),
                reminders: input.reminders.clone(),
                color_override: color_override.clone(),
                linked_calendar_ids: Vec::new(),
                sync_state,
                local_updated_at: now.clone(),
                remote_updated_at: None,
                created_at: now.clone(),
            };

            insert_event_row(tx, &exception)?;

            if cal.provider != ProviderType::Local {
                if let Some(rid) = master_rid {
                    enqueue_instance_outbox_tx(
                        tx,
                        &exception,
                        &rid,
                        occ_utc_str,
                        RecurringInstanceAction::UpdateInstance,
                        &now,
                    )?;
                } else {
                    enqueue_create_outbox_tx(tx, &exception, &now)?;
                }
            }

            created_event_ids.push(exception.id.clone());
            affected_calendar_ids.push(cal.id.clone());
            surviving_exceptions.push(exception);
        }
    }

    // 3. Remove any pre-existing exception rows on unchecked calendars
    for (cal_id, ex) in existing_exceptions_by_cal {
        if target_set.contains(&cal_id) {
            continue;
        }
        let Some(cal) = load_calendar_opt_tx(tx, &cal_id)? else {
            continue;
        };
        if snapshot_ids.insert(ex.id.clone()) {
            previous_snapshots.push(ex.clone());
        }
        delete_existing_event_tx(tx, &ex, cal.provider, &now)?;
        modified_event_ids.push(ex.id);
        affected_calendar_ids.push(cal_id);
    }

    let mut primary_event = surviving_exceptions
        .iter()
        .find(|ev| ev.calendar_id == input.calendar_id)
        .or_else(|| surviving_exceptions.iter().find(|ev| ev.calendar_id == anchor.calendar_id))
        .or_else(|| surviving_exceptions.first())
        .cloned()
        .ok_or_else(|| {
            AppError::Database("Failed to resolve exception event after single-occurrence update".into())
        })?;
    primary_event.linked_calendar_ids = target_calendar_ids;

    Ok(RecurrenceMutationResult {
        primary_event: Some(primary_event),
        created_event_ids: dedup_preserve_order(created_event_ids),
        modified_event_ids: dedup_preserve_order(modified_event_ids),
        previous_snapshots,
        affected_calendar_ids: dedup_preserve_order(affected_calendar_ids),
    })
}

fn update_this_and_following_tx(
    tx: &rusqlite::Transaction<'_>,
    editable_masters: &[CalendarEvent],
    group_rows: &[CalendarEvent],
    occ_dt: DateTime<Utc>,
    input: EventInput,
) -> AppResult<RecurrenceMutationResult> {
    let target_calendar_ids = normalize_target_calendar_ids(&input)?;
    for cal_id in &target_calendar_ids {
        let cal = load_calendar_tx(tx, cal_id)?;
        if cal.is_read_only {
            return Err(AppError::Validation(format!(
                "Cannot modify events in read-only calendar '{}'",
                cal.name
            )));
        }
    }

    let now = format_utc_rfc3339(Utc::now());
    let until_dt = occ_dt - Duration::seconds(1);

    let mut previous_snapshots: Vec<CalendarEvent> = Vec::new();
    let mut modified_event_ids: Vec<String> = Vec::new();
    let mut affected_calendar_ids: Vec<String> = Vec::new();

    for master_orig in editable_masters {
        let Some(cal) = load_calendar_opt_tx(tx, &master_orig.calendar_id)? else {
            continue;
        };
        previous_snapshots.push(master_orig.clone());

        let mut master = master_orig.clone();
        let raw_rrule = master.rrule.as_deref().unwrap_or("");
        master.rrule = Some(truncate_rrule_until(raw_rrule, until_dt));
        master.local_updated_at = now.clone();

        if cal.provider == ProviderType::Local {
            master.sync_state = EventSyncState::Synced;
            tx.execute(
                "DELETE FROM sync_outbox WHERE event_id = ?1",
                params![master.id],
            )
            .map_err(db_err)?;
        } else {
            coalesce_remote_update_outbox(tx, &mut master, &now)?;
        }
        update_event_row(tx, &master)?;
        modified_event_ids.push(master.id);
        affected_calendar_ids.push(master.calendar_id);
    }

    for ev in group_rows {
        if is_recurring_event(ev) {
            continue;
        }
        let is_future_exc = ev
            .recurrence_id
            .as_deref()
            .and_then(parse_utc_datetime)
            .is_some_and(|rec_dt| rec_dt >= occ_dt);
        if !is_future_exc {
            continue;
        }
        let Some(cal) = load_calendar_opt_tx(tx, &ev.calendar_id)? else {
            continue;
        };
        if cal.is_read_only {
            continue;
        }
        previous_snapshots.push(ev.clone());
        delete_existing_event_tx(tx, ev, cal.provider, &now)?;
        modified_event_ids.push(ev.id.clone());
        affected_calendar_ids.push(ev.calendar_id.clone());
    }

    let new_ical_uid = format!("{}@chronos", Uuid::new_v4());
    let created = upsert_event_across_calendars_tx(tx, None, input, Some(new_ical_uid))?;
    affected_calendar_ids.extend(created.affected_calendar_ids);

    Ok(RecurrenceMutationResult {
        primary_event: Some(created.primary_event),
        created_event_ids: created.created_event_ids,
        modified_event_ids: dedup_preserve_order(modified_event_ids),
        previous_snapshots,
        affected_calendar_ids: dedup_preserve_order(affected_calendar_ids),
    })
}

fn update_all_events_tx(
    tx: &rusqlite::Transaction<'_>,
    primary_master: &CalendarEvent,
    occ_dt: DateTime<Utc>,
    mut input: EventInput,
    norm_start_utc: &str,
    norm_end_utc: &str,
) -> AppResult<RecurrenceMutationResult> {
    let master_start = parse_utc_datetime(&primary_master.start_utc).ok_or_else(|| {
        AppError::Database(format!(
            "Invalid start_utc on master event {}",
            primary_master.id
        ))
    })?;
    let new_start = parse_utc_datetime(norm_start_utc).ok_or_else(|| {
        AppError::Validation(format!("Invalid RFC3339 start_utc: {}", input.start_utc))
    })?;
    let new_end = parse_utc_datetime(norm_end_utc).ok_or_else(|| {
        AppError::Validation(format!("Invalid RFC3339 end_utc: {}", input.end_utc))
    })?;

    let delta = new_start.signed_duration_since(occ_dt);
    let new_duration = new_end.signed_duration_since(new_start);
    let shifted_master_start = master_start + delta;
    let shifted_master_end = shifted_master_start + new_duration;

    input.start_utc = format_utc_rfc3339(shifted_master_start);
    input.end_utc = format_utc_rfc3339(shifted_master_end);

    let details = upsert_event_across_calendars_tx(tx, Some(&primary_master.id), input, None)?;
    Ok(RecurrenceMutationResult {
        primary_event: Some(details.primary_event),
        created_event_ids: details.created_event_ids,
        modified_event_ids: details.modified_event_ids,
        previous_snapshots: details.previous_snapshots,
        affected_calendar_ids: details.affected_calendar_ids,
    })
}

fn load_event_tx(tx: &Connection, event_id: &str) -> AppResult<CalendarEvent> {
    let sql = format!(
        "SELECT {EVENT_SELECT_COLUMNS} FROM events WHERE id = ?1 AND deleted_at IS NULL"
    );
    tx.query_row(&sql, params![event_id], map_event_row)
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| AppError::NotFound(format!("Event {event_id} not found")))
}

fn load_calendar_opt_tx(tx: &Connection, calendar_id: &str) -> AppResult<Option<Calendar>> {
    tx.query_row(
        "SELECT id, account_id, provider, remote_id, name, color,
                is_visible, is_primary, is_read_only, timezone, sync_token, etag
         FROM calendars
         WHERE id = ?1",
        params![calendar_id],
        map_calendar_row,
    )
    .optional()
    .map_err(db_err)
}

fn load_calendar_tx(tx: &Connection, calendar_id: &str) -> AppResult<Calendar> {
    load_calendar_opt_tx(tx, calendar_id)?
        .ok_or_else(|| AppError::NotFound(format!("Calendar {calendar_id} not found")))
}

fn load_ical_uid_group_tx(tx: &Connection, anchor: &CalendarEvent) -> AppResult<Vec<CalendarEvent>> {
    let mut rows: Vec<CalendarEvent> = if let Some(uid) = anchor
        .ical_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let group_sql = format!(
            "SELECT {EVENT_SELECT_COLUMNS}
             FROM events
             WHERE ical_uid = ?1 AND deleted_at IS NULL
             ORDER BY created_at ASC"
        );
        let mut stmt = tx.prepare(&group_sql).map_err(db_err)?;
        let mapped = stmt
            .query_map(params![uid], map_event_row)
            .map_err(db_err)?;
        mapped.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    } else {
        vec![anchor.clone()]
    };

    if !rows.iter().any(|ev| ev.id == anchor.id) {
        rows.insert(0, anchor.clone());
    }
    Ok(rows)
}

fn is_recurring_event(event: &CalendarEvent) -> bool {
    event
        .rrule
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
}

fn add_exdate_if_missing(
    exdates: &mut Vec<String>,
    occ_dt: DateTime<Utc>,
    occ_utc_str: &str,
) -> bool {
    let already_present = exdates
        .iter()
        .filter_map(|s| parse_utc_datetime(s))
        .any(|dt| (dt - occ_dt).num_seconds().abs() <= 1);
    if already_present {
        false
    } else {
        exdates.push(occ_utc_str.to_string());
        true
    }
}

fn enqueue_create_outbox_tx(
    tx: &rusqlite::Transaction<'_>,
    event: &CalendarEvent,
    now: &str,
) -> AppResult<()> {
    let payload_json = serde_json::to_string(event).map_err(db_err)?;
    tx.execute(
        "INSERT INTO sync_outbox (
            id, account_id, calendar_id, event_id, remote_id, operation, payload_json,
            attempts, max_attempts, last_error, next_retry_at, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, 0, 5, NULL, NULL, ?7, ?7)",
        params![
            Uuid::new_v4().to_string(),
            event.account_id,
            event.calendar_id,
            event.id,
            outbox_op_as_str(OutboxOperation::Create),
            payload_json,
            now,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn enqueue_instance_outbox_tx(
    tx: &rusqlite::Transaction<'_>,
    event: &CalendarEvent,
    master_remote_id: &str,
    original_start_utc: &str,
    action: RecurringInstanceAction,
    now: &str,
) -> AppResult<()> {
    let operation = match action {
        RecurringInstanceAction::UpdateInstance => OutboxOperation::Update,
        RecurringInstanceAction::DeleteInstance => OutboxOperation::Delete,
    };
    let payload = OutboxInstancePayload {
        instance_action: action,
        master_remote_id: master_remote_id.to_string(),
        original_start_utc: original_start_utc.to_string(),
        calendar_id: event.calendar_id.clone(),
        event_id: event.id.clone(),
        event: match action {
            RecurringInstanceAction::UpdateInstance => Some(event.clone()),
            RecurringInstanceAction::DeleteInstance => None,
        },
    };
    let payload_json = serde_json::to_string(&payload).map_err(db_err)?;
    tx.execute(
        "INSERT INTO sync_outbox (
            id, account_id, calendar_id, event_id, remote_id, operation, payload_json,
            attempts, max_attempts, last_error, next_retry_at, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 5, NULL, NULL, ?8, ?8)",
        params![
            Uuid::new_v4().to_string(),
            event.account_id,
            event.calendar_id,
            event.id,
            master_remote_id,
            outbox_op_as_str(operation),
            payload_json,
            now,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn delete_existing_event_tx(
    tx: &rusqlite::Transaction<'_>,
    event: &CalendarEvent,
    provider: ProviderType,
    now: &str,
) -> AppResult<()> {
    if provider == ProviderType::Local
        || event
            .remote_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        tx.execute(
            "DELETE FROM sync_outbox WHERE event_id = ?1",
            params![event.id],
        )
        .map_err(db_err)?;
        tx.execute("DELETE FROM events WHERE id = ?1", params![event.id])
            .map_err(db_err)?;
    } else if let Some(remote_id) = event
        .remote_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        tx.execute(
            "UPDATE events
             SET deleted_at = ?2,
                 sync_state = ?3,
                 local_updated_at = ?2
             WHERE id = ?1",
            params![
                event.id,
                now,
                sync_state_as_str(EventSyncState::PendingDelete),
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM sync_outbox WHERE event_id = ?1 AND operation != 'delete'",
            params![event.id],
        )
        .map_err(db_err)?;
        enqueue_explicit_delete_outbox(tx, event, remote_id, now)?;
    }
    Ok(())
}

fn cancel_obsolete_delete_instance_outbox(
    tx: &rusqlite::Transaction<'_>,
    event_id: &str,
    restored_exdates: &[String],
) -> AppResult<()> {
    let mut stmt = tx
        .prepare(
            "SELECT id, payload_json FROM sync_outbox
             WHERE event_id = ?1 AND operation = 'delete' AND payload_json LIKE '%\"instanceAction\"%'",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![event_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let candidates: Vec<(String, String)> = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    drop(stmt);

    let restored_dts: Vec<DateTime<Utc>> = restored_exdates
        .iter()
        .filter_map(|s| parse_utc_datetime(s))
        .collect();

    for (outbox_id, payload_json) in candidates {
        if let Ok(payload) = serde_json::from_str::<OutboxInstancePayload>(&payload_json) {
            if payload.instance_action == RecurringInstanceAction::DeleteInstance {
                let still_excluded =
                    parse_utc_datetime(&payload.original_start_utc).is_some_and(|orig_dt| {
                        restored_dts
                            .iter()
                            .any(|ex_dt| (orig_dt - *ex_dt).num_seconds().abs() <= 1)
                    });
                if !still_excluded {
                    tx.execute("DELETE FROM sync_outbox WHERE id = ?1", params![outbox_id])
                        .map_err(db_err)?;
                }
            }
        }
    }
    Ok(())
}

fn restore_full_event_row_tx(
    tx: &Connection,
    event: &CalendarEvent,
    row_exists: bool,
) -> AppResult<()> {
    if !row_exists {
        return insert_event_row(tx, event);
    }

    let exdates_json = serde_json::to_string(&event.exdates).map_err(db_err)?;
    let attendees_json = serde_json::to_string(&event.attendees).map_err(db_err)?;
    let reminders_json = serde_json::to_string(&event.reminders).map_err(db_err)?;

    tx.execute(
        "UPDATE events SET
            calendar_id = ?2,
            account_id = ?3,
            remote_id = ?4,
            ical_uid = ?5,
            etag = ?6,
            title = ?7,
            description = ?8,
            location = ?9,
            start_utc = ?10,
            end_utc = ?11,
            original_timezone = ?12,
            is_all_day = ?13,
            rrule = ?14,
            recurrence_id = ?15,
            exdates_json = ?16,
            status = ?17,
            meeting_url = ?18,
            meeting_provider = ?19,
            attendees_json = ?20,
            reminders_json = ?21,
            color_override = ?22,
            sync_state = ?23,
            local_updated_at = ?24,
            remote_updated_at = ?25,
            created_at = ?26,
            deleted_at = NULL
         WHERE id = ?1",
        params![
            event.id,
            event.calendar_id,
            event.account_id,
            event.remote_id,
            event.ical_uid,
            event.etag,
            event.title,
            event.description,
            event.location,
            event.start_utc,
            event.end_utc,
            event.original_timezone,
            event.is_all_day,
            event.rrule,
            event.recurrence_id,
            exdates_json,
            event_status_as_str(event.status),
            event.meeting_url,
            event.meeting_provider.map(meeting_provider_as_str),
            attendees_json,
            reminders_json,
            event.color_override,
            sync_state_as_str(event.sync_state),
            event.local_updated_at,
            event.remote_updated_at,
            event.created_at,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn coalesce_remote_update_outbox(
    tx: &rusqlite::Transaction<'_>,
    event: &mut CalendarEvent,
    now: &str,
) -> AppResult<()> {
    let existing_create_id: Option<String> = tx
        .query_row(
            "SELECT id FROM sync_outbox
             WHERE event_id = ?1 AND operation = 'create'
               AND payload_json NOT LIKE '%\"instanceAction\"%'
             LIMIT 1",
            params![event.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_err)?;

    if let Some(create_outbox_id) = existing_create_id {
        event.sync_state = EventSyncState::PendingCreate;
        let payload_json = serde_json::to_string(&event).map_err(db_err)?;
        tx.execute(
            "UPDATE sync_outbox
             SET account_id = ?2,
                 calendar_id = ?3,
                 remote_id = ?4,
                 payload_json = ?5,
                 next_retry_at = NULL,
                 updated_at = ?6
             WHERE id = ?1",
            params![
                create_outbox_id,
                event.account_id,
                event.calendar_id,
                event.remote_id,
                payload_json,
                now,
            ],
        )
        .map_err(db_err)?;
    } else {
        event.sync_state = EventSyncState::PendingUpdate;
        let payload_json = serde_json::to_string(&event).map_err(db_err)?;
        let existing_update_id: Option<String> = tx
            .query_row(
                "SELECT id FROM sync_outbox
                 WHERE event_id = ?1 AND operation = 'update'
                   AND payload_json NOT LIKE '%\"instanceAction\"%'
                 LIMIT 1",
                params![event.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;

        if let Some(update_outbox_id) = existing_update_id {
            tx.execute(
                "UPDATE sync_outbox
                 SET account_id = ?2,
                     calendar_id = ?3,
                     remote_id = ?4,
                     payload_json = ?5,
                     attempts = 0,
                     last_error = NULL,
                     next_retry_at = NULL,
                     updated_at = ?6
                 WHERE id = ?1",
                params![
                    update_outbox_id,
                    event.account_id,
                    event.calendar_id,
                    event.remote_id,
                    payload_json,
                    now,
                ],
            )
            .map_err(db_err)?;
        } else {
            tx.execute(
                "INSERT INTO sync_outbox (
                    id, account_id, calendar_id, event_id, remote_id, operation, payload_json,
                    attempts, max_attempts, last_error, next_retry_at, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 5, NULL, NULL, ?8, ?8)",
                params![
                    Uuid::new_v4().to_string(),
                    event.account_id,
                    event.calendar_id,
                    event.id,
                    event.remote_id,
                    outbox_op_as_str(OutboxOperation::Update),
                    payload_json,
                    now,
                ],
            )
            .map_err(db_err)?;
        }
    }

    Ok(())
}

fn enqueue_explicit_delete_outbox(
    tx: &rusqlite::Transaction<'_>,
    event: &CalendarEvent,
    remote_id: &str,
    now: &str,
) -> AppResult<()> {
    enqueue_explicit_delete_outbox_opt(tx, event, Some(remote_id), now)
}

fn enqueue_explicit_delete_outbox_opt(
    tx: &rusqlite::Transaction<'_>,
    event: &CalendarEvent,
    remote_id: Option<&str>,
    now: &str,
) -> AppResult<()> {
    let payload_json = serde_json::to_string(event).map_err(db_err)?;
    let existing_delete_id: Option<String> = tx
        .query_row(
            "SELECT id FROM sync_outbox
             WHERE event_id = ?1 AND operation = 'delete'
               AND payload_json NOT LIKE '%\"instanceAction\"%'
             LIMIT 1",
            params![event.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_err)?;

    if let Some(delete_outbox_id) = existing_delete_id {
        tx.execute(
            "UPDATE sync_outbox
             SET calendar_id = ?2,
                 remote_id = ?3,
                 payload_json = ?4,
                 attempts = 0,
                 last_error = NULL,
                 next_retry_at = NULL,
                 updated_at = ?5
             WHERE id = ?1",
            params![delete_outbox_id, event.calendar_id, remote_id, payload_json, now],
        )
        .map_err(db_err)?;
    } else {
        tx.execute(
            "INSERT INTO sync_outbox (
                id, account_id, calendar_id, event_id, remote_id, operation, payload_json,
                attempts, max_attempts, last_error, next_retry_at, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 5, NULL, NULL, ?8, ?8)",
            params![
                Uuid::new_v4().to_string(),
                event.account_id,
                event.calendar_id,
                event.id,
                remote_id,
                outbox_op_as_str(OutboxOperation::Delete),
                payload_json,
                now,
            ],
        )
        .map_err(db_err)?;
    }

    Ok(())
}

fn update_event_row(conn: &Connection, event: &CalendarEvent) -> AppResult<()> {
    let exdates_json = serde_json::to_string(&event.exdates).map_err(db_err)?;
    let attendees_json = serde_json::to_string(&event.attendees).map_err(db_err)?;
    let reminders_json = serde_json::to_string(&event.reminders).map_err(db_err)?;

    conn.execute(
        "UPDATE events SET
            calendar_id = ?2,
            account_id = ?3,
            ical_uid = ?4,
            title = ?5,
            description = ?6,
            location = ?7,
            start_utc = ?8,
            end_utc = ?9,
            original_timezone = ?10,
            is_all_day = ?11,
            rrule = ?12,
            exdates_json = ?13,
            meeting_url = ?14,
            meeting_provider = ?15,
            attendees_json = ?16,
            reminders_json = ?17,
            color_override = ?18,
            sync_state = ?19,
            local_updated_at = ?20
         WHERE id = ?1",
        params![
            event.id,
            event.calendar_id,
            event.account_id,
            event.ical_uid,
            event.title,
            event.description,
            event.location,
            event.start_utc,
            event.end_utc,
            event.original_timezone,
            event.is_all_day,
            event.rrule,
            exdates_json,
            event.meeting_url,
            event.meeting_provider.map(meeting_provider_as_str),
            attendees_json,
            reminders_json,
            event.color_override,
            sync_state_as_str(event.sync_state),
            event.local_updated_at,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn insert_event_row(conn: &Connection, event: &CalendarEvent) -> AppResult<()> {
    let exdates_json = serde_json::to_string(&event.exdates).map_err(db_err)?;
    let attendees_json = serde_json::to_string(&event.attendees).map_err(db_err)?;
    let reminders_json = serde_json::to_string(&event.reminders).map_err(db_err)?;

    conn.execute(
        "INSERT INTO events (
            id, calendar_id, account_id, remote_id, ical_uid, etag,
            title, description, location, start_utc, end_utc, original_timezone,
            is_all_day, rrule, recurrence_id, exdates_json, status,
            meeting_url, meeting_provider, attendees_json, reminders_json,
            color_override, sync_state, local_updated_at, remote_updated_at,
            created_at, deleted_at
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6,
            ?7, ?8, ?9, ?10, ?11, ?12,
            ?13, ?14, ?15, ?16, ?17,
            ?18, ?19, ?20, ?21,
            ?22, ?23, ?24, ?25,
            ?26, NULL
         )",
        params![
            event.id,
            event.calendar_id,
            event.account_id,
            event.remote_id,
            event.ical_uid,
            event.etag,
            event.title,
            event.description,
            event.location,
            event.start_utc,
            event.end_utc,
            event.original_timezone,
            event.is_all_day,
            event.rrule,
            event.recurrence_id,
            exdates_json,
            event_status_as_str(event.status),
            event.meeting_url,
            event.meeting_provider.map(meeting_provider_as_str),
            attendees_json,
            reminders_json,
            event.color_override,
            sync_state_as_str(event.sync_state),
            event.local_updated_at,
            event.remote_updated_at,
            event.created_at,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn map_account_row(row: &Row<'_>) -> rusqlite::Result<Account> {
    let provider_str: String = row.get(1)?;
    let status_str: String = row.get(5)?;
    let provider = parse_provider_type(&provider_str).map_err(to_sql_conversion_err)?;
    let status = parse_account_status(&status_str).map_err(to_sql_conversion_err)?;

    Ok(Account {
        id: row.get(0)?,
        provider,
        email: row.get(2)?,
        display_name: row.get(3)?,
        avatar_url: row.get(4)?,
        status,
        last_sync_at: row.get(6)?,
        last_error: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn map_calendar_row(row: &Row<'_>) -> rusqlite::Result<Calendar> {
    let provider_str: String = row.get(2)?;
    let provider = parse_provider_type(&provider_str).map_err(to_sql_conversion_err)?;

    Ok(Calendar {
        id: row.get(0)?,
        account_id: row.get(1)?,
        provider,
        remote_id: row.get(3)?,
        name: row.get(4)?,
        color: row.get(5)?,
        is_visible: row.get(6)?,
        is_primary: row.get(7)?,
        is_read_only: row.get(8)?,
        timezone: row.get(9)?,
        sync_token: row.get(10)?,
        etag: row.get(11)?,
    })
}

fn map_event_row(row: &Row<'_>) -> rusqlite::Result<CalendarEvent> {
    let calendar_id: String = row.get(1)?;
    let exdates_json: String = row.get(15)?;
    let status_str: String = row.get(16)?;
    let meeting_provider_str: Option<String> = row.get(18)?;
    let attendees_json: String = row.get(19)?;
    let reminders_json: String = row.get(20)?;
    let sync_state_str: String = row.get(22)?;

    let exdates: Vec<String> = serde_json::from_str(&exdates_json)
        .map_err(|e| to_sql_conversion_err(AppError::Database(e.to_string())))?;
    let attendees: Vec<Attendee> = serde_json::from_str(&attendees_json)
        .map_err(|e| to_sql_conversion_err(AppError::Database(e.to_string())))?;
    let reminders: Vec<Reminder> = serde_json::from_str(&reminders_json)
        .map_err(|e| to_sql_conversion_err(AppError::Database(e.to_string())))?;
    let status = parse_event_status(&status_str).map_err(to_sql_conversion_err)?;
    let meeting_provider = match meeting_provider_str {
        Some(s) => Some(parse_meeting_provider(&s).map_err(to_sql_conversion_err)?),
        None => None,
    };
    let sync_state = parse_sync_state(&sync_state_str).map_err(to_sql_conversion_err)?;

    Ok(CalendarEvent {
        id: row.get(0)?,
        linked_calendar_ids: vec![calendar_id.clone()],
        calendar_id,
        account_id: row.get(2)?,
        remote_id: row.get(3)?,
        ical_uid: row.get(4)?,
        etag: row.get(5)?,
        title: row.get(6)?,
        description: row.get(7)?,
        location: row.get(8)?,
        start_utc: row.get(9)?,
        end_utc: row.get(10)?,
        original_timezone: row.get(11)?,
        is_all_day: row.get(12)?,
        rrule: row.get(13)?,
        recurrence_id: row.get(14)?,
        exdates,
        status,
        meeting_url: row.get(17)?,
        meeting_provider,
        attendees,
        reminders,
        color_override: row.get(21)?,
        sync_state,
        local_updated_at: row.get(23)?,
        remote_updated_at: row.get(24)?,
        created_at: row.get(25)?,
    })
}

fn map_outbox_row(row: &Row<'_>) -> rusqlite::Result<SyncOutboxItem> {
    let op_str: String = row.get(5)?;
    let operation = parse_outbox_op(&op_str).map_err(to_sql_conversion_err)?;

    Ok(SyncOutboxItem {
        id: row.get(0)?,
        account_id: row.get(1)?,
        calendar_id: row.get(2)?,
        event_id: row.get(3)?,
        remote_id: row.get(4)?,
        operation,
        payload_json: row.get(6)?,
        attempts: row.get(7)?,
        max_attempts: row.get(8)?,
        last_error: row.get(9)?,
        next_retry_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn to_sql_conversion_err(err: AppError) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            err.to_string(),
        )),
    )
}

fn parse_provider_type(raw: &str) -> AppResult<ProviderType> {
    match raw.to_ascii_lowercase().as_str() {
        "google" => Ok(ProviderType::Google),
        "microsoft" => Ok(ProviderType::Microsoft),
        "local" => Ok(ProviderType::Local),
        other => Err(AppError::Database(format!("Unknown provider type: {other}"))),
    }
}

fn account_status_as_str(status: AccountStatus) -> &'static str {
    match status {
        AccountStatus::Connected => "connected",
        AccountStatus::Syncing => "syncing",
        AccountStatus::AuthRequired => "authRequired",
        AccountStatus::Error => "error",
        AccountStatus::Offline => "offline",
    }
}

fn parse_account_status(raw: &str) -> AppResult<AccountStatus> {
    match raw {
        "connected" => Ok(AccountStatus::Connected),
        "syncing" => Ok(AccountStatus::Syncing),
        "authRequired" | "auth_required" => Ok(AccountStatus::AuthRequired),
        "error" => Ok(AccountStatus::Error),
        "offline" => Ok(AccountStatus::Offline),
        other => Err(AppError::Database(format!("Unknown account status: {other}"))),
    }
}

fn event_status_as_str(status: EventStatus) -> &'static str {
    match status {
        EventStatus::Confirmed => "confirmed",
        EventStatus::Tentative => "tentative",
        EventStatus::Cancelled => "cancelled",
    }
}

fn parse_event_status(raw: &str) -> AppResult<EventStatus> {
    match raw.to_ascii_lowercase().as_str() {
        "confirmed" => Ok(EventStatus::Confirmed),
        "tentative" => Ok(EventStatus::Tentative),
        "cancelled" => Ok(EventStatus::Cancelled),
        other => Err(AppError::Database(format!("Unknown event status: {other}"))),
    }
}

fn meeting_provider_as_str(provider: MeetingProvider) -> &'static str {
    match provider {
        MeetingProvider::GoogleMeet => "googleMeet",
        MeetingProvider::MicrosoftTeams => "microsoftTeams",
        MeetingProvider::Zoom => "zoom",
        MeetingProvider::Other => "other",
    }
}

fn parse_meeting_provider(raw: &str) -> AppResult<MeetingProvider> {
    match raw {
        "googleMeet" | "google_meet" => Ok(MeetingProvider::GoogleMeet),
        "microsoftTeams" | "microsoft_teams" => Ok(MeetingProvider::MicrosoftTeams),
        "zoom" => Ok(MeetingProvider::Zoom),
        "other" => Ok(MeetingProvider::Other),
        other => Err(AppError::Database(format!(
            "Unknown meeting provider: {other}"
        ))),
    }
}

fn sync_state_as_str(state: EventSyncState) -> &'static str {
    match state {
        EventSyncState::Synced => "synced",
        EventSyncState::PendingCreate => "pendingCreate",
        EventSyncState::PendingUpdate => "pendingUpdate",
        EventSyncState::PendingDelete => "pendingDelete",
        EventSyncState::Conflict => "conflict",
    }
}

fn parse_sync_state(raw: &str) -> AppResult<EventSyncState> {
    match raw {
        "synced" => Ok(EventSyncState::Synced),
        "pendingCreate" | "pending_create" => Ok(EventSyncState::PendingCreate),
        "pendingUpdate" | "pending_update" => Ok(EventSyncState::PendingUpdate),
        "pendingDelete" | "pending_delete" => Ok(EventSyncState::PendingDelete),
        "conflict" => Ok(EventSyncState::Conflict),
        other => Err(AppError::Database(format!("Unknown sync state: {other}"))),
    }
}

fn outbox_op_as_str(op: OutboxOperation) -> &'static str {
    match op {
        OutboxOperation::Create => "create",
        OutboxOperation::Update => "update",
        OutboxOperation::Delete => "delete",
    }
}

fn parse_outbox_op(raw: &str) -> AppResult<OutboxOperation> {
    match raw.to_ascii_lowercase().as_str() {
        "create" => Ok(OutboxOperation::Create),
        "update" => Ok(OutboxOperation::Update),
        "delete" => Ok(OutboxOperation::Delete),
        other => Err(AppError::Database(format!(
            "Unknown outbox operation: {other}"
        ))),
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ReminderMethod;

    fn seed_google_account_and_calendar(repo: &CalendarRepository) -> (Account, Calendar) {
        let account = Account {
            id: "acc-google-1".into(),
            provider: ProviderType::Google,
            email: "user@gmail.com".into(),
            display_name: "Test User".into(),
            avatar_url: None,
            status: AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        };
        repo.upsert_account(&account).expect("upsert account");

        let calendar = Calendar {
            id: "cal-google-1".into(),
            account_id: account.id.clone(),
            provider: ProviderType::Google,
            remote_id: Some("primary".into()),
            name: "Work".into(),
            color: "#34C759".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: Some("America/New_York".into()),
            sync_token: None,
            etag: None,
        };
        let stored_cal = repo
            .upsert_remote_calendar(&calendar)
            .expect("upsert remote calendar");
        (account, stored_cal)
    }

    fn base_event_input(calendar_id: &str, title: &str, start: &str, end: &str) -> EventInput {
        EventInput {
            calendar_id: calendar_id.to_string(),
            target_calendar_ids: vec![calendar_id.to_string()],
            title: title.to_string(),
            description: Some("Team discussion".into()),
            location: Some("Room 1".into()),
            start_utc: start.to_string(),
            end_utc: end.to_string(),
            original_timezone: None,
            is_all_day: false,
            rrule: None,
            meeting_url: None,
            attendees: Vec::new(),
            reminders: vec![Reminder {
                minutes_before: 15,
                method: ReminderMethod::Popup,
            }],
            color_override: None,
        }
    }

    #[test]
    fn accounts_and_calendars_crud_and_guards() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");

        let accounts = repo.list_accounts().expect("list seeded accounts");
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "local-default");

        assert!(repo.delete_account("local-default").is_err());

        let (acc, cal) = seed_google_account_and_calendar(&repo);
        assert_eq!(repo.list_accounts().expect("list").len(), 2);
        assert_eq!(
            repo.list_calendars_for_account(&acc.id)
                .expect("for account")
                .len(),
            1
        );

        repo.update_account_status(
            &acc.id,
            AccountStatus::Error,
            None,
            Some("token expired".into()),
        )
        .expect("update status");
        let fetched_acc = repo
            .get_account(&acc.id)
            .expect("get")
            .expect("account exists");
        assert_eq!(fetched_acc.status, AccountStatus::Error);
        assert_eq!(fetched_acc.last_error.as_deref(), Some("token expired"));

        repo.update_calendar_sync_token(&cal.id, Some("tok-123".into()), Some("etag-1".into()))
            .expect("update sync token");
        let fetched_cal = repo
            .get_calendar(&cal.id)
            .expect("get cal")
            .expect("cal exists");
        assert_eq!(fetched_cal.sync_token.as_deref(), Some("tok-123"));

        // Primary local calendar cannot be deleted
        assert!(repo.delete_local_calendar("cal-local-personal").is_err());
        // Remote calendar cannot be deleted via delete_local_calendar
        assert!(repo.delete_local_calendar(&cal.id).is_err());

        let custom_local = repo
            .create_local_calendar(CreateLocalCalendarInput {
                name: "Proyectos".into(),
                color: "#FF9F0A".into(),
            })
            .expect("create local cal");
        let updated_local = repo
            .update_calendar(
                &custom_local.id,
                CalendarUpdateInput {
                    name: Some("Proyectos 2027".into()),
                    color: None,
                    is_visible: Some(false),
                },
            )
            .expect("update cal");
        assert_eq!(updated_local.name, "Proyectos 2027");
        assert!(!updated_local.is_visible);

        repo.delete_local_calendar(&custom_local.id)
            .expect("delete custom local cal");
        assert!(repo
            .get_calendar(&custom_local.id)
            .expect("get deleted")
            .is_none());
    }

    #[test]
    fn local_event_crud_has_no_outbox() {
        let repo = CalendarRepository::open_in_memory().expect("open db");
        let mut input = base_event_input(
            "cal-local-personal",
            "Cita médica",
            "2026-12-15T14:00:00Z",
            "2026-12-15T15:00:00Z",
        );
        input.meeting_url = Some("https://meet.google.com/abc-defg-hij".into());

        let created = repo.create_event(input).expect("create local event");
        assert_eq!(created.sync_state, EventSyncState::Synced);
        assert_eq!(created.meeting_provider, Some(MeetingProvider::GoogleMeet));
        assert_eq!(repo.count_pending_outbox().expect("count"), 0);

        let mut update_input = base_event_input(
            "cal-local-personal",
            "Cita médica reprogramada",
            "2026-12-15T16:00:00Z",
            "2026-12-15T17:00:00Z",
        );
        update_input.meeting_url = Some("https://zoom.us/j/123456".into());
        let updated = repo
            .update_event(&created.id, update_input)
            .expect("update local event");
        assert_eq!(updated.title, "Cita médica reprogramada");
        assert_eq!(updated.meeting_provider, Some(MeetingProvider::Zoom));

        repo.delete_event(&created.id).expect("delete local event");
        assert!(repo.get_event(&created.id).expect("get").is_none());
    }

    #[test]
    fn remote_outbox_coalescing_and_soft_delete() {
        let repo = CalendarRepository::open_in_memory().expect("open db");
        let (acc, cal) = seed_google_account_and_calendar(&repo);

        // 1. Create offline -> PendingCreate + 1 create outbox row
        let mut input = base_event_input(
            &cal.id,
            "Sprint Planning",
            "2026-12-12T10:00:00Z",
            "2026-12-12T11:00:00Z",
        );
        input.meeting_url = Some("https://teams.microsoft.com/l/meetup-join/xyz".into());
        let ev1 = repo.create_event(input).expect("create remote event");
        assert_eq!(ev1.sync_state, EventSyncState::PendingCreate);
        assert_eq!(ev1.meeting_provider, Some(MeetingProvider::MicrosoftTeams));

        let outbox = repo.list_pending_outbox(None).expect("pending outbox");
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].operation, OutboxOperation::Create);

        // 2. Update before sync -> coalesces into the existing Create outbox row
        let updated_ev1 = repo
            .update_event(
                &ev1.id,
                base_event_input(
                    &cal.id,
                    "Sprint Planning v2",
                    "2026-12-12T10:30:00Z",
                    "2026-12-12T11:30:00Z",
                ),
            )
            .expect("update pending create");
        assert_eq!(updated_ev1.sync_state, EventSyncState::PendingCreate);
        let outbox_after_edit = repo.list_pending_outbox(None).expect("pending outbox");
        assert_eq!(outbox_after_edit.len(), 1);
        assert_eq!(outbox_after_edit[0].operation, OutboxOperation::Create);
        assert!(outbox_after_edit[0]
            .payload_json
            .contains("Sprint Planning v2"));

        // 3. Delete before ever pushing -> hard deletes event and removes outbox row
        repo.delete_event(&ev1.id).expect("delete pending create");
        assert!(repo.get_event(&ev1.id).expect("get").is_none());
        assert_eq!(repo.count_pending_outbox().expect("count"), 0);

        // 4. Create + sync -> then update -> PendingUpdate + Delete -> PendingDelete
        let ev2 = repo
            .create_event(base_event_input(
                &cal.id,
                "Synced Meeting",
                "2026-12-13T09:00:00Z",
                "2026-12-13T10:00:00Z",
            ))
            .expect("create ev2");
        let item_id = repo.list_pending_outbox(None).expect("outbox")[0].id.clone();
        repo.mark_event_synced(
            &ev2.id,
            Some("gcal-evt-999".into()),
            Some("etag-999".into()),
            Some("2026-12-13T08:00:00Z".into()),
        )
        .expect("mark synced");
        repo.mark_outbox_done(&item_id).expect("mark done");

        let found = repo
            .find_event_by_remote_id(&acc.id, "gcal-evt-999")
            .expect("find")
            .expect("exists");
        assert_eq!(found.id, ev2.id);

        let ev2_upd = repo
            .update_event(
                &ev2.id,
                base_event_input(
                    &cal.id,
                    "Synced Meeting Renamed",
                    "2026-12-13T09:00:00Z",
                    "2026-12-13T10:00:00Z",
                ),
            )
            .expect("update synced");
        assert_eq!(ev2_upd.sync_state, EventSyncState::PendingUpdate);

        repo.delete_event(&ev2.id).expect("soft delete synced");
        assert!(repo.get_event(&ev2.id).expect("get").is_none());
        let del_outbox = repo.list_all_outbox().expect("all outbox");
        assert_eq!(del_outbox.len(), 1);
        assert_eq!(del_outbox[0].operation, OutboxOperation::Delete);

        // Retry backoff test
        repo.mark_outbox_retry(&del_outbox[0].id, "network down", "2099-01-01T00:00:00Z")
            .expect("mark retry");
        assert_eq!(repo.list_pending_outbox(None).expect("pending").len(), 0);
        assert_eq!(repo.list_all_outbox().expect("all")[0].attempts, 1);
    }

    #[test]
    fn rrule_expansion_with_exdates_and_dst_timezone() {
        let repo = CalendarRepository::open_in_memory().expect("open db");

        // Recurring daily standup starting in America/New_York EDT (UTC-4) before Nov 1 DST fallback
        // Oct 30, 2026 09:00 EDT = 13:00Z; Nov 2, 2026 09:00 EST = 14:00Z
        let mut input = base_event_input(
            "cal-local-personal",
            "Daily Standup",
            "2026-10-30T13:00:00Z",
            "2026-10-30T13:30:00Z",
        );
        input.original_timezone = Some("America/New_York".into());
        input.rrule = Some("FREQ=DAILY;COUNT=5".into());
        let master = repo.create_event(input).expect("create recurring");

        // Add an exdate on Oct 31, 2026 (13:00Z) via upsert_remote_event
        let mut with_exdate = master.clone();
        with_exdate.exdates = vec!["2026-10-31T13:00:00Z".into()];
        repo.upsert_remote_event(&with_exdate)
            .expect("update exdates");

        let expanded = repo
            .list_events_in_range(
                "2026-10-30T00:00:00Z",
                "2026-11-05T00:00:00Z",
                Some(&["cal-local-personal".into()]),
            )
            .expect("list in range");

        // 5 days minus 1 exdate = 4 occurrences
        assert_eq!(expanded.len(), 4);
        let starts: Vec<&str> = expanded.iter().map(|e| e.start_utc.as_str()).collect();
        assert_eq!(
            starts,
            vec![
                "2026-10-30T13:00:00Z", // EDT
                "2026-11-01T14:00:00Z", // EST (DST ended at 02:00 Nov 1, 2026)
                "2026-11-02T14:00:00Z", // EST
                "2026-11-03T14:00:00Z", // EST
            ]
        );
        assert_eq!(
            expanded[0].recurrence_id.as_deref(),
            Some("2026-10-30T13:00:00Z")
        );
        assert_eq!(expanded[1].end_utc, "2026-11-01T14:30:00Z");

        // Malformed RRULE falls back gracefully without panic
        let mut bad_input = base_event_input(
            "cal-local-personal",
            "Bad Rule Event",
            "2026-10-30T18:00:00Z",
            "2026-10-30T19:00:00Z",
        );
        bad_input.rrule = Some("FREQ=INVALID_FREQ".into());
        repo.create_event(bad_input).expect("create bad rule event");

        let with_bad = repo
            .list_events_in_range("2026-10-30T00:00:00Z", "2026-10-31T00:00:00Z", None)
            .expect("list with malformed rrule");
        assert_eq!(with_bad.len(), 2);
    }

    #[test]
    fn fts5_search_and_settings_and_fired_reminders() {
        let repo = CalendarRepository::open_in_memory().expect("open db");

        let ev1 = repo
            .create_event(base_event_input(
                "cal-local-personal",
                "Reunión de Arquitectura",
                "2026-12-11T15:00:00Z",
                "2026-12-11T16:00:00Z",
            ))
            .expect("create ev1");
        let ev2 = repo
            .create_event(base_event_input(
                "cal-local-personal",
                "Almuerzo con equipo",
                "2026-12-11T12:00:00Z",
                "2026-12-11T13:00:00Z",
            ))
            .expect("create ev2");

        // Diacritic-insensitive + prefix + punctuation sanitization
        let results = repo
            .search_events(&SearchEventsQuery {
                query: "Reunion (Arq)* \"Room\"!".into(),
                calendar_ids: None,
                limit: Some(10),
            })
            .expect("search");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, ev1.id);

        // Deleted event excluded
        repo.delete_event(&ev2.id).expect("delete ev2");
        let results_deleted = repo
            .search_events(&SearchEventsQuery {
                query: "Almuerzo".into(),
                calendar_ids: None,
                limit: None,
            })
            .expect("search deleted");
        assert!(results_deleted.is_empty());

        // Settings roundtrip
        let mut settings = repo.get_settings().expect("default settings");
        assert!(settings.use_24h_time);
        settings.use_24h_time = false;
        settings.default_reminder_minutes = 30;
        repo.save_settings(&settings).expect("save settings");
        let loaded = repo.get_settings().expect("load settings");
        assert_eq!(loaded, settings);

        // Fired reminders idempotency
        assert!(!repo
            .has_fired_reminder(&ev1.id, &ev1.start_utc, 15)
            .expect("not fired yet"));
        repo.record_fired_reminder(&ev1.id, &ev1.start_utc, 15)
            .expect("record fired");
        repo.record_fired_reminder(&ev1.id, &ev1.start_utc, 15)
            .expect("idempotent second insert");
        assert!(repo
            .has_fired_reminder(&ev1.id, &ev1.start_utc, 15)
            .expect("fired"));
    }

    #[test]
    fn startup_cleanup_sanitizes_historical_html_descriptions_and_updates_fts5() {
        let temp_path = std::env::temp_dir().join(format!(
            "chronos_html_cleanup_{}.db",
            uuid::Uuid::new_v4()
        ));

        {
            let conn = Connection::open(&temp_path).expect("open raw sqlite");
            conn.execute_batch(INIT_MIGRATION_SQL)
                .expect("init schema");
            conn.execute(
                "INSERT INTO events (
                    id, calendar_id, account_id, title, description, location,
                    start_utc, end_utc, local_updated_at, created_at
                ) VALUES (
                    'evt-html-legacy', 'cal-local-personal', 'local-default',
                    'Reunión Outlook',
                    '<html><head><style>.mso{font-family:Calibri;}</style><script>var x=1;</script></head><body><div>Agenda&nbsp;trimestral &amp; KPIs</div><p>Link: <a href=\"https://teams.microsoft.com/l/meetup-join/abc\">Unirse</a></p></body></html>',
                    'Teams',
                    '2026-12-12T15:00:00Z', '2026-12-12T16:00:00Z',
                    '2026-12-10T20:00:00Z', '2026-12-10T20:00:00Z'
                )",
                [],
            )
            .expect("insert raw html event");
        }

        let repo = CalendarRepository::open(&temp_path).expect("reopen via repository");
        let cleaned = repo
            .get_event("evt-html-legacy")
            .expect("get cleaned event")
            .expect("event exists");
        let desc = cleaned.description.expect("cleaned description");

        assert!(!desc.contains("<html"));
        assert!(!desc.contains("Calibri"));
        assert!(!desc.contains("var x=1"));
        assert!(desc.contains("Agenda trimestral & KPIs"));
        assert!(desc.contains("https://teams.microsoft.com/l/meetup-join/abc"));

        // Verify events_fts no longer matches raw CSS/HTML tokens, and matches cleaned plain text
        let css_hits = repo
            .search_events(&SearchEventsQuery {
                query: "Calibri".into(),
                calendar_ids: None,
                limit: Some(10),
            })
            .expect("fts search css");
        assert!(css_hits.is_empty());

        let clean_hits = repo
            .search_events(&SearchEventsQuery {
                query: "trimestral".into(),
                calendar_ids: None,
                limit: Some(10),
            })
            .expect("fts search cleaned text");
        assert_eq!(clean_hits.len(), 1);
        assert_eq!(clean_hits[0].id, "evt-html-legacy");

        drop(repo);
        let _ = std::fs::remove_file(&temp_path);
        let _ = std::fs::remove_file(format!("{}-wal", temp_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", temp_path.display()));
    }

    #[test]
    fn multi_calendar_upsert_groups_by_ical_uid_and_enqueues_create_update_delete() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        let (_g_acc, g_cal) = seed_google_account_and_calendar(&repo);

        // Seed a Microsoft account + calendar
        let ms_acc = Account {
            id: "acc-ms-1".into(),
            provider: ProviderType::Microsoft,
            email: "user@outlook.com".into(),
            display_name: "Outlook User".into(),
            avatar_url: None,
            status: AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        };
        repo.upsert_account(&ms_acc).expect("upsert ms account");
        let ms_cal = repo
            .upsert_remote_calendar(&Calendar {
                id: "cal-ms-1".into(),
                account_id: ms_acc.id.clone(),
                provider: ProviderType::Microsoft,
                remote_id: Some("ms-primary".into()),
                name: "Outlook".into(),
                color: "#0078D4".into(),
                is_visible: true,
                is_primary: true,
                is_read_only: false,
                timezone: None,
                sync_token: None,
                etag: None,
            })
            .expect("upsert ms cal");

        // 1. Create simultaneously across Local + Google
        let mut create_input = base_event_input(
            "cal-local-personal",
            "Reunión Multi-Calendario",
            "2026-12-18T14:00:00Z",
            "2026-12-18T15:00:00Z",
        );
        create_input.target_calendar_ids = vec!["cal-local-personal".into(), g_cal.id.clone()];
        let created = repo
            .upsert_event_across_calendars(None, create_input)
            .expect("multi create");
        assert_eq!(
            created.primary_event.linked_calendar_ids,
            vec!["cal-local-personal".to_string(), g_cal.id.clone()]
        );

        // Range query consolidates the two SQLite rows into ONE card with both linkedCalendarIds
        let range = repo
            .list_events_in_range("2026-12-18T00:00:00Z", "2026-12-19T00:00:00Z", None)
            .expect("list range");
        assert_eq!(range.len(), 1);
        assert_eq!(range[0].linked_calendar_ids.len(), 2);
        assert!(range[0]
            .linked_calendar_ids
            .contains(&"cal-local-personal".to_string()));
        assert!(range[0].linked_calendar_ids.contains(&g_cal.id));

        // Google row got a Create outbox item; simulate remote sync assigning remote_id
        let outbox1 = repo.list_pending_outbox(None).expect("outbox1");
        assert_eq!(outbox1.len(), 1);
        assert_eq!(outbox1[0].calendar_id, g_cal.id);
        assert_eq!(outbox1[0].operation, OutboxOperation::Create);
        let google_event_id = outbox1[0].event_id.clone();
        repo.mark_event_synced(
            &google_event_id,
            Some("g-remote-42".into()),
            Some("etag-g1".into()),
            Some("2026-12-18T00:00:00Z".into()),
        )
        .expect("mark google synced");
        repo.mark_outbox_done(&outbox1[0].id).expect("done");

        // 2. Edit: keep Local, uncheck Google (should enqueue Delete with explicit calendar_id & remote_id),
        //    and check Microsoft (should insert new row + enqueue Create)
        let mut update_input = base_event_input(
            "cal-local-personal",
            "Reunión Multi-Calendario Editada",
            "2026-12-18T14:30:00Z",
            "2026-12-18T15:30:00Z",
        );
        update_input.target_calendar_ids = vec!["cal-local-personal".into(), ms_cal.id.clone()];
        let updated = repo
            .upsert_event_across_calendars(Some(&created.primary_event.id), update_input)
            .expect("multi update");
        assert_eq!(
            updated.primary_event.linked_calendar_ids,
            vec!["cal-local-personal".to_string(), ms_cal.id.clone()]
        );

        // Google event row deleted from events table
        assert!(repo.get_event(&google_event_id).expect("get deleted").is_none());

        // Outbox has explicit Delete for Google (with calendar_id & remote_id) + Create for Microsoft
        let outbox2 = repo.list_pending_outbox(None).expect("outbox2");
        assert_eq!(outbox2.len(), 2);
        let del_item = outbox2
            .iter()
            .find(|o| o.operation == OutboxOperation::Delete)
            .expect("delete outbox item");
        assert_eq!(del_item.calendar_id, g_cal.id);
        assert_eq!(del_item.remote_id.as_deref(), Some("g-remote-42"));

        let create_item = outbox2
            .iter()
            .find(|o| o.operation == OutboxOperation::Create)
            .expect("create outbox item");
        assert_eq!(create_item.calendar_id, ms_cal.id);
        assert_eq!(create_item.remote_id, None);

        // Range query still returns 1 consolidated card linked to Local + Microsoft
        let range2 = repo
            .list_events_in_range("2026-12-18T00:00:00Z", "2026-12-19T00:00:00Z", None)
            .expect("list range 2");
        assert_eq!(range2.len(), 1);
        assert_eq!(range2[0].title, "Reunión Multi-Calendario Editada");
        assert_eq!(range2[0].linked_calendar_ids.len(), 2);
        assert!(range2[0].linked_calendar_ids.contains(&ms_cal.id));
    }

    #[test]
    fn recurring_single_occurrence_update_and_list_deduplication() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        let (_acc, g_cal) = seed_google_account_and_calendar(&repo);

        // 1. Create recurring event on remote calendar and simulate synced state with remote_id
        let mut master_input = base_event_input(
            &g_cal.id,
            "Daily Sync",
            "2026-12-10T10:00:00Z",
            "2026-12-10T10:30:00Z",
        );
        master_input.rrule = Some("FREQ=DAILY;COUNT=5".into());
        let master = repo.create_event(master_input).expect("create master");

        let outbox_create = repo.list_pending_outbox(None).expect("create outbox");
        assert_eq!(outbox_create.len(), 1);
        repo.mark_event_synced(
            &master.id,
            Some("g-master-1".into()),
            Some("etag-m1".into()),
            Some("2026-12-10T09:00:00Z".into()),
        )
        .expect("mark synced");
        repo.mark_outbox_done(&outbox_create[0].id)
            .expect("clear create outbox");

        // 2. Move occurrence 2026-12-12T10:00:00Z outside the 10..15 window (to Dec 20)
        let mut single_input = base_event_input(
            &g_cal.id,
            "Daily Sync (Moved)",
            "2026-12-20T15:00:00Z",
            "2026-12-20T16:00:00Z",
        );
        single_input.target_calendar_ids = vec![g_cal.id.clone()];
        let mutation = repo
            .update_recurring_event(
                &master.id,
                "2026-12-12T10:00:00Z",
                RecurrenceScope::SingleOccurrence,
                single_input,
            )
            .expect("single occurrence update");

        let exception = mutation.primary_event.expect("primary exception");
        assert_eq!(exception.rrule, None);
        assert_eq!(
            exception.recurrence_id.as_deref(),
            Some("2026-12-12T10:00:00Z")
        );
        assert_eq!(exception.remote_id, None);
        assert_eq!(mutation.created_event_ids, vec![exception.id.clone()]);
        assert_eq!(mutation.modified_event_ids, vec![master.id.clone()]);
        assert_eq!(mutation.previous_snapshots.len(), 1);
        assert!(mutation.previous_snapshots[0].exdates.is_empty());

        let updated_master = repo
            .get_event(&master.id)
            .expect("get master")
            .expect("master exists");
        assert_eq!(
            updated_master.exdates,
            vec!["2026-12-12T10:00:00Z".to_string()]
        );
        assert_eq!(
            updated_master.rrule.as_deref(),
            Some("FREQ=DAILY;COUNT=5")
        );

        // Outbox has UpdateInstance with operation = Update and master_remote_id
        let outbox = repo.list_pending_outbox(None).expect("instance outbox");
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].operation, OutboxOperation::Update);
        assert_eq!(outbox[0].event_id, exception.id);
        let inst_payload: OutboxInstancePayload =
            serde_json::from_str(&outbox[0].payload_json).expect("decode instance payload");
        assert_eq!(
            inst_payload.instance_action,
            RecurringInstanceAction::UpdateInstance
        );
        assert_eq!(inst_payload.master_remote_id, "g-master-1");
        assert_eq!(inst_payload.original_start_utc, "2026-12-12T10:00:00Z");

        // 3. Also test list_events_in_range deduplication WITHOUT exdate on master
        // (simulating a remote provider exception moved outside the queried range)
        let mut master_no_exdate = updated_master.clone();
        master_no_exdate.exdates.clear();
        repo.upsert_remote_event(&master_no_exdate)
            .expect("clear exdates to test deduplication");

        let range = repo
            .list_events_in_range(
                "2026-12-10T00:00:00Z",
                "2026-12-15T00:00:00Z",
                Some(std::slice::from_ref(&g_cal.id)),
            )
            .expect("list range");
        // Dec 10, 11, 13, 14 (Dec 12 deduplicated because exception has recurrence_id=Dec 12)
        let starts: Vec<&str> = range.iter().map(|e| e.start_utc.as_str()).collect();
        assert_eq!(
            starts,
            vec![
                "2026-12-10T10:00:00Z",
                "2026-12-11T10:00:00Z",
                "2026-12-13T10:00:00Z",
                "2026-12-14T10:00:00Z",
            ]
        );

        // 4. PendingCreate master (no remote_id) -> coalesces master Create + enqueues exception Create
        let mut pending_input = base_event_input(
            &g_cal.id,
            "Pending Series",
            "2026-12-01T08:00:00Z",
            "2026-12-01T09:00:00Z",
        );
        pending_input.rrule = Some("FREQ=DAILY;COUNT=3".into());
        let pending_master = repo
            .create_event(pending_input)
            .expect("create pending master");
        let mut pending_single = base_event_input(
            &g_cal.id,
            "Pending Exception",
            "2026-12-02T11:00:00Z",
            "2026-12-02T12:00:00Z",
        );
        pending_single.target_calendar_ids = vec![g_cal.id.clone()];
        let pending_mut = repo
            .update_recurring_event(
                &pending_master.id,
                "2026-12-02T08:00:00Z",
                RecurrenceScope::SingleOccurrence,
                pending_single,
            )
            .expect("pending single update");
        let pending_ex = pending_mut.primary_event.expect("pending ex");
        let all_outbox = repo.list_pending_outbox(None).expect("outbox");
        let master_outbox = all_outbox
            .iter()
            .find(|o| o.event_id == pending_master.id)
            .expect("master outbox");
        assert_eq!(master_outbox.operation, OutboxOperation::Create);
        assert!(master_outbox.payload_json.contains("2026-12-02T08:00:00Z"));
        let ex_outbox = all_outbox
            .iter()
            .find(|o| o.event_id == pending_ex.id)
            .expect("exception outbox");
        assert_eq!(ex_outbox.operation, OutboxOperation::Create);
    }

    #[test]
    fn recurring_this_and_following_and_all_events_update() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        let (_acc, g_cal) = seed_google_account_and_calendar(&repo);

        // Create local+google recurring series starting Dec 10 (5 daily occurrences)
        let mut input = base_event_input(
            "cal-local-personal",
            "Standup",
            "2026-12-10T10:00:00Z",
            "2026-12-10T10:30:00Z",
        );
        input.target_calendar_ids = vec!["cal-local-personal".into(), g_cal.id.clone()];
        input.rrule = Some("FREQ=DAILY;COUNT=5".into());
        let created = repo
            .upsert_event_across_calendars(None, input)
            .expect("create multi recurring");
        let local_master_id = created.primary_event.id.clone();

        // Mark Google master synced
        let outbox1 = repo.list_pending_outbox(None).expect("outbox1");
        let g_master_id = outbox1[0].event_id.clone();
        repo.mark_event_synced(
            &g_master_id,
            Some("g-rec-1".into()),
            Some("etag-1".into()),
            None,
        )
        .expect("mark g master synced");
        repo.mark_outbox_done(&outbox1[0].id).expect("done");

        // Create a future single exception on Dec 13 so we verify ThisAndFollowing cleans it up
        let mut exc_input = base_event_input(
            "cal-local-personal",
            "Special Dec 13",
            "2026-12-13T14:00:00Z",
            "2026-12-13T14:30:00Z",
        );
        exc_input.target_calendar_ids = vec!["cal-local-personal".into(), g_cal.id.clone()];
        let exc_mut = repo
            .update_recurring_event(
                &local_master_id,
                "2026-12-13T10:00:00Z",
                RecurrenceScope::SingleOccurrence,
                exc_input,
            )
            .expect("create future exception");
        let g_exc_id = exc_mut
            .created_event_ids
            .iter()
            .find(|id| *id != &exc_mut.primary_event.as_ref().expect("p").id)
            .cloned()
            .expect("google exc id");
        repo.mark_event_synced(&g_exc_id, Some("g-exc-1".into()), None, None)
            .expect("mark g exc synced");
        for item in repo.list_pending_outbox(None).expect("outbox") {
            repo.mark_outbox_done(&item.id).expect("clear outbox");
        }

        // 1. ThisAndFollowing starting Dec 12 (occ_dt > master_start)
        let mut split_input = base_event_input(
            "cal-local-personal",
            "Standup Afternoon",
            "2026-12-12T16:00:00Z",
            "2026-12-12T16:45:00Z",
        );
        split_input.target_calendar_ids = vec!["cal-local-personal".into(), g_cal.id.clone()];
        split_input.rrule = Some("FREQ=DAILY;COUNT=3".into());
        let split_res = repo
            .update_recurring_event(
                &local_master_id,
                "2026-12-12T10:00:00Z",
                RecurrenceScope::ThisAndFollowing,
                split_input,
            )
            .expect("this and following");

        let new_series = split_res.primary_event.expect("new series primary");
        assert_eq!(new_series.title, "Standup Afternoon");
        assert_ne!(new_series.ical_uid, created.primary_event.ical_uid);
        assert_eq!(split_res.created_event_ids.len(), 2);
        // 2 truncated masters + 2 deleted Dec 13 exceptions = 4 snapshots
        assert_eq!(split_res.previous_snapshots.len(), 4);

        let truncated_local = repo
            .get_event(&local_master_id)
            .expect("get")
            .expect("exists");
        assert_eq!(
            truncated_local.rrule.as_deref(),
            Some("FREQ=DAILY;UNTIL=20261212T095959Z")
        );
        assert!(repo.get_event(&g_exc_id).expect("get deleted exc").is_none());

        let outbox_after_split = repo.list_pending_outbox(None).expect("split outbox");
        assert!(outbox_after_split
            .iter()
            .any(|o| o.event_id == g_master_id && o.operation == OutboxOperation::Update));
        assert!(outbox_after_split
            .iter()
            .any(|o| o.event_id == g_exc_id && o.operation == OutboxOperation::Delete));
        assert!(outbox_after_split
            .iter()
            .any(|o| o.operation == OutboxOperation::Create && o.calendar_id == g_cal.id));

        // 2. AllEvents on the new series from Dec 13 occurrence shifting +1h and duration 60m
        let mut all_input = base_event_input(
            "cal-local-personal",
            "Standup All Updated",
            "2026-12-13T17:00:00Z",
            "2026-12-13T18:00:00Z",
        );
        all_input.target_calendar_ids = vec!["cal-local-personal".into(), g_cal.id.clone()];
        all_input.rrule = Some("FREQ=DAILY;COUNT=3".into());
        let all_res = repo
            .update_recurring_event(
                &new_series.id,
                "2026-12-13T16:00:00Z",
                RecurrenceScope::AllEvents,
                all_input,
            )
            .expect("all events update");
        let updated_all = all_res.primary_event.expect("updated all");
        // Master start shifted from Dec 12 16:00 by +1h => Dec 12 17:00, duration 60m => 18:00
        assert_eq!(updated_all.start_utc, "2026-12-12T17:00:00Z");
        assert_eq!(updated_all.end_utc, "2026-12-12T18:00:00Z");
        assert_eq!(updated_all.title, "Standup All Updated");
        assert_eq!(all_res.previous_snapshots.len(), 2);

        // 3. ThisAndFollowing on the first occurrence delegates to AllEvents (no new series created)
        let mut first_occ_input = base_event_input(
            "cal-local-personal",
            "Standup Delegated",
            "2026-12-12T17:00:00Z",
            "2026-12-12T18:00:00Z",
        );
        first_occ_input.target_calendar_ids =
            vec!["cal-local-personal".into(), g_cal.id.clone()];
        first_occ_input.rrule = Some("FREQ=DAILY;COUNT=3".into());
        let delegated = repo
            .update_recurring_event(
                &new_series.id,
                "2026-12-12T17:00:00Z",
                RecurrenceScope::ThisAndFollowing,
                first_occ_input,
            )
            .expect("delegated to all events");
        assert!(delegated.created_event_ids.is_empty());
        assert_eq!(
            delegated.primary_event.expect("p").title,
            "Standup Delegated"
        );
    }

    #[test]
    fn recurring_delete_all_scopes() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        let (_acc, g_cal) = seed_google_account_and_calendar(&repo);

        let mut input = base_event_input(
            &g_cal.id,
            "Weekly Review",
            "2026-12-01T10:00:00Z",
            "2026-12-01T11:00:00Z",
        );
        input.rrule = Some("FREQ=DAILY;COUNT=6".into());
        let master = repo.create_event(input).expect("create master");
        repo.mark_event_synced(&master.id, Some("g-rev-1".into()), None, None)
            .expect("mark synced");
        for item in repo.list_pending_outbox(None).expect("outbox") {
            repo.mark_outbox_done(&item.id).expect("done");
        }

        // 1. Delete SingleOccurrence -> adds exdate & enqueues DeleteInstance
        let del_single = repo
            .delete_recurring_event(
                &master.id,
                "2026-12-02T10:00:00Z",
                RecurrenceScope::SingleOccurrence,
            )
            .expect("delete single");
        assert_eq!(del_single.previous_snapshots.len(), 1);
        let after_single = repo.get_event(&master.id).expect("get").expect("exists");
        assert_eq!(
            after_single.exdates,
            vec!["2026-12-02T10:00:00Z".to_string()]
        );

        let outbox1 = repo.list_pending_outbox(None).expect("outbox1");
        assert_eq!(outbox1.len(), 1);
        assert_eq!(outbox1[0].operation, OutboxOperation::Delete);
        assert_eq!(outbox1[0].remote_id.as_deref(), Some("g-rev-1"));
        let del_payload: OutboxInstancePayload =
            serde_json::from_str(&outbox1[0].payload_json).expect("decode del payload");
        assert_eq!(
            del_payload.instance_action,
            RecurringInstanceAction::DeleteInstance
        );
        assert_eq!(del_payload.original_start_utc, "2026-12-02T10:00:00Z");
        repo.mark_outbox_done(&outbox1[0].id).expect("done");

        // 2. Create an exception on Dec 03, then delete that exception row with SingleOccurrence
        let mut ex_in = base_event_input(
            &g_cal.id,
            "Edited Dec 03",
            "2026-12-03T12:00:00Z",
            "2026-12-03T13:00:00Z",
        );
        ex_in.target_calendar_ids = vec![g_cal.id.clone()];
        let ex_mut = repo
            .update_recurring_event(
                &master.id,
                "2026-12-03T10:00:00Z",
                RecurrenceScope::SingleOccurrence,
                ex_in,
            )
            .expect("create exception");
        let ex_id = ex_mut.primary_event.expect("ex").id;
        repo.mark_event_synced(&ex_id, Some("g-ex-03".into()), None, None)
            .expect("sync ex");
        for item in repo.list_pending_outbox(None).expect("outbox") {
            repo.mark_outbox_done(&item.id).expect("done");
        }

        let del_ex = repo
            .delete_recurring_event(
                &ex_id,
                "2026-12-03T12:00:00Z",
                RecurrenceScope::SingleOccurrence,
            )
            .expect("delete exception only");
        assert_eq!(del_ex.modified_event_ids, vec![ex_id.clone()]);
        assert!(repo.get_event(&ex_id).expect("get ex").is_none());
        // Master MUST still exist!
        assert!(repo.get_event(&master.id).expect("get master").is_some());
        for item in repo.list_pending_outbox(None).expect("outbox") {
            repo.mark_outbox_done(&item.id).expect("done");
        }

        // 3. Delete ThisAndFollowing from Dec 05
        let del_following = repo
            .delete_recurring_event(
                &master.id,
                "2026-12-05T10:00:00Z",
                RecurrenceScope::ThisAndFollowing,
            )
            .expect("delete following");
        assert_eq!(del_following.previous_snapshots.len(), 1);
        let after_following = repo.get_event(&master.id).expect("get").expect("exists");
        assert_eq!(
            after_following.rrule.as_deref(),
            Some("FREQ=DAILY;UNTIL=20261205T095959Z")
        );
        let outbox_follow = repo.list_pending_outbox(None).expect("outbox follow");
        assert_eq!(outbox_follow.len(), 1);
        assert_eq!(outbox_follow[0].operation, OutboxOperation::Update);
        repo.mark_outbox_done(&outbox_follow[0].id).expect("done");

        // 4. Delete AllEvents -> soft-deletes master & enqueues Delete
        let del_all = repo
            .delete_recurring_event(
                &master.id,
                "2026-12-01T10:00:00Z",
                RecurrenceScope::AllEvents,
            )
            .expect("delete all");
        assert_eq!(del_all.previous_snapshots.len(), 1);
        assert!(repo.get_event(&master.id).expect("get").is_none());
        let outbox_all = repo.list_pending_outbox(None).expect("outbox all");
        assert_eq!(outbox_all.len(), 1);
        assert_eq!(outbox_all[0].operation, OutboxOperation::Delete);
    }

    #[test]
    fn restore_events_snapshot_before_and_after_outbox_delete() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        let (_acc, g_cal) = seed_google_account_and_calendar(&repo);

        // 1. Create and sync a remote event
        let ev = repo
            .create_event(base_event_input(
                &g_cal.id,
                "Important Call",
                "2026-12-14T15:00:00Z",
                "2026-12-14T16:00:00Z",
            ))
            .expect("create");
        let create_outbox = repo.list_pending_outbox(None).expect("create outbox");
        repo.mark_event_synced(
            &ev.id,
            Some("g-call-1".into()),
            Some("etag-call-1".into()),
            Some("2026-12-14T00:00:00Z".into()),
        )
        .expect("mark synced");
        repo.mark_outbox_done(&create_outbox[0].id).expect("done");
        let synced_snap = repo.get_event(&ev.id).expect("get").expect("exists");

        // 2. Delete and undo BEFORE outbox delete is processed
        repo.delete_event(&ev.id).expect("soft delete");
        assert!(repo.get_event(&ev.id).expect("get").is_none());
        assert_eq!(repo.list_pending_outbox(None).expect("del outbox").len(), 1);

        let restored_cals = repo
            .restore_events_snapshot(vec![synced_snap.clone()], Vec::new())
            .expect("restore before delete sent");
        assert_eq!(restored_cals, vec![g_cal.id.clone()]);
        assert_eq!(repo.list_pending_outbox(None).expect("outbox cleared").len(), 0);
        let restored_before = repo.get_event(&ev.id).expect("get").expect("restored");
        assert_eq!(restored_before.remote_id.as_deref(), Some("g-call-1"));
        assert_eq!(restored_before.etag.as_deref(), Some("etag-call-1"));
        assert_eq!(restored_before.sync_state, EventSyncState::Synced);

        // 3. Delete and undo AFTER outbox delete was already executed on remote
        repo.delete_event(&ev.id).expect("soft delete again");
        let del_outbox = repo.list_pending_outbox(None).expect("del outbox");
        assert_eq!(del_outbox.len(), 1);
        repo.mark_outbox_done(&del_outbox[0].id)
            .expect("simulate remote delete completed");

        repo.restore_events_snapshot(vec![synced_snap], Vec::new())
            .expect("restore after remote delete");
        let restored_after = repo.get_event(&ev.id).expect("get").expect("recreated");
        assert_eq!(restored_after.remote_id, None);
        assert_eq!(restored_after.etag, None);
        assert_eq!(restored_after.sync_state, EventSyncState::PendingCreate);
        let recreate_outbox = repo.list_pending_outbox(None).expect("recreate outbox");
        assert_eq!(recreate_outbox.len(), 1);
        assert_eq!(recreate_outbox[0].operation, OutboxOperation::Create);
        assert_eq!(recreate_outbox[0].event_id, ev.id);

        // 4. Undo SingleOccurrence creation (delete created exception + restore master exdates)
        repo.mark_outbox_done(&recreate_outbox[0].id).expect("done");
        let mut rec_in = base_event_input(
            &g_cal.id,
            "Recurring Undo Test",
            "2026-12-16T09:00:00Z",
            "2026-12-16T10:00:00Z",
        );
        rec_in.rrule = Some("FREQ=DAILY;COUNT=3".into());
        let rec_master = repo.create_event(rec_in).expect("create rec");
        let rec_outbox = repo.list_pending_outbox(None).expect("rec outbox");
        repo.mark_event_synced(&rec_master.id, Some("g-rec-undo".into()), None, None)
            .expect("sync rec");
        repo.mark_outbox_done(&rec_outbox[0].id).expect("done");

        let mut single_in = base_event_input(
            &g_cal.id,
            "Occurrence Edited",
            "2026-12-17T11:00:00Z",
            "2026-12-17T12:00:00Z",
        );
        single_in.target_calendar_ids = vec![g_cal.id.clone()];
        let mut_res = repo
            .update_recurring_event(
                &rec_master.id,
                "2026-12-17T09:00:00Z",
                RecurrenceScope::SingleOccurrence,
                single_in,
            )
            .expect("single occ");
        assert_eq!(mut_res.created_event_ids.len(), 1);

        repo.restore_events_snapshot(mut_res.previous_snapshots, mut_res.created_event_ids.clone())
            .expect("undo single occurrence");
        assert!(repo
            .get_event(&mut_res.created_event_ids[0])
            .expect("get undone exception")
            .is_none());
        let restored_master = repo
            .get_event(&rec_master.id)
            .expect("get master")
            .expect("exists");
        assert!(restored_master.exdates.is_empty());
        let final_outbox = repo.list_pending_outbox(None).expect("final outbox");
        assert_eq!(final_outbox.len(), 1);
        assert_eq!(final_outbox[0].event_id, rec_master.id);
        assert_eq!(final_outbox[0].operation, OutboxOperation::Update);
    }

    #[test]
    fn upsert_remote_and_consolidation_preserve_real_title_over_placeholder() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        let ms_acc = Account {
            id: "acc-ms-1".into(),
            provider: ProviderType::Microsoft,
            email: "diego.paz@hotmail.com".into(),
            display_name: "Diego".into(),
            avatar_url: None,
            status: AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        };
        repo.upsert_account(&ms_acc).expect("upsert ms account");
        let ms_cal = repo
            .upsert_remote_calendar(&Calendar {
                id: "cal-ms-1".into(),
                account_id: ms_acc.id.clone(),
                provider: ProviderType::Microsoft,
                remote_id: Some("ms-primary".into()),
                name: "Calendario".into(),
                color: "#0A84FF".into(),
                is_visible: true,
                is_primary: true,
                is_read_only: false,
                timezone: Some("UTC".into()),
                sync_token: None,
                etag: None,
            })
            .expect("upsert ms cal");
        let (_g_acc, g_cal) = seed_google_account_and_calendar(&repo);

        let initial = CalendarEvent {
            id: "evt-ms-real".into(),
            calendar_id: ms_cal.id.clone(),
            account_id: ms_acc.id.clone(),
            remote_id: Some("ms-remote-aaaa".into()),
            ical_uid: Some("shared-uid-aaaa@chronos".into()),
            etag: Some("W/\"1\"".into()),
            title: "aaaa".into(),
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
            attendees: vec![],
            reminders: vec![],
            color_override: None,
            linked_calendar_ids: vec![ms_cal.id.clone()],
            sync_state: EventSyncState::Synced,
            local_updated_at: "2026-12-20T10:00:00Z".into(),
            remote_updated_at: Some("2026-12-20T10:00:00Z".into()),
            created_at: "2026-12-20T10:00:00Z".into(),
        };
        repo.upsert_remote_event(&initial).expect("insert real");

        let mut placeholder_delta = initial.clone();
        placeholder_delta.title = "(No title)".into();
        let after_delta = repo
            .upsert_remote_event(&placeholder_delta)
            .expect("upsert placeholder delta");
        assert_eq!(after_delta.title, "aaaa");

        let mut g_placeholder = initial.clone();
        g_placeholder.id = "evt-g-placeholder".into();
        g_placeholder.calendar_id = g_cal.id.clone();
        g_placeholder.account_id = g_cal.account_id.clone();
        g_placeholder.remote_id = Some("g-remote-1".into());
        g_placeholder.title = "(No title)".into();
        let mut ms_real = initial;
        ms_real.id = "evt-ms-2".into();
        ms_real.attendees = vec![Attendee {
            email: "guest@example.com".into(),
            name: None,
            response_status: crate::models::AttendeeStatus::NeedsAction,
            is_organizer: false,
        }];
        let consolidated = consolidate_linked_events(vec![g_placeholder, ms_real]);
        assert_eq!(consolidated.len(), 1);
        assert_eq!(consolidated[0].title, "aaaa");
        assert_eq!(consolidated[0].attendees.len(), 1);
    }

    #[test]
    fn sqlite_hardening_pragmas_and_fts5_injection_safety() {
        let repo = CalendarRepository::open_in_memory().expect("open memory db");
        {
            let conn = repo.lock_conn().expect("lock");
            let fk: i64 = conn
                .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
                .expect("foreign_keys");
            let sync_mode: i64 = conn
                .query_row("PRAGMA synchronous", [], |r| r.get(0))
                .expect("synchronous");
            let busy_ms: i64 = conn
                .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
                .expect("busy_timeout");
            assert_eq!(fk, 1);
            assert_eq!(sync_mode, 1);
            assert_eq!(busy_ms, 5000);
        }

        let input = EventInput {
            calendar_id: "cal-local-personal".into(),
            target_calendar_ids: vec!["cal-local-personal".into()],
            title: "Seguridad SQLite FTS5".into(),
            description: Some("Revisión de consultas".into()),
            location: None,
            start_utc: "2026-12-20T10:00:00Z".into(),
            end_utc: "2026-12-20T11:00:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: None,
            meeting_url: None,
            attendees: vec![],
            reminders: vec![],
            color_override: None,
        };
        repo.create_event(input).expect("create event");

        for malicious in [
            "AND OR NOT NEAR",
            "title:foo",
            "\"unclosed",
            "foo* (bar) ^baz -qux",
            "___",
            &"word ".repeat(500),
        ] {
            let res = repo.search_events(&SearchEventsQuery {
                query: malicious.to_string(),
                calendar_ids: None,
                limit: Some(20),
            });
            assert!(
                res.is_ok(),
                "FTS5 search should never fail on query '{malicious}': {res:?}"
            );
        }

        let hits = repo
            .search_events(&SearchEventsQuery {
                query: "Seguridad:FTS5 (\"SQLite\")".into(),
                calendar_ids: None,
                limit: Some(10),
            })
            .expect("escaped hit");
        assert_eq!(hits.len(), 1);
    }
}
