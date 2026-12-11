//! SQLite storage, transactional outbox, RRULE expansion, and FTS5 repository module.

pub mod html;
pub mod recurrence;
pub mod repository;

pub use html::{contains_html_markup, sanitize_html_description};
pub use repository::{detect_meeting_provider, CalendarRepository};

pub const INIT_MIGRATION_SQL: &str = include_str!("../../migrations/001_init.sql");

#[cfg(test)]
mod tests {
    use super::INIT_MIGRATION_SQL;
    use rusqlite::Connection;

    #[test]
    fn migration_001_initializes_tables_fts5_and_seeds() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        conn.execute_batch(INIT_MIGRATION_SQL)
            .expect("execute 001_init.sql");

        let account_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM accounts WHERE id = 'local-default'",
                [],
                |row| row.get(0),
            )
            .expect("query seeded local account");
        assert_eq!(account_count, 1);

        let calendar_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM calendars WHERE id = 'cal-local-personal'",
                [],
                |row| row.get(0),
            )
            .expect("query seeded local calendar");
        assert_eq!(calendar_count, 1);

        // Verify FTS5 insert trigger and instant search
        conn.execute(
            "INSERT INTO events (
                id, calendar_id, account_id, title, description, location,
                start_utc, end_utc, local_updated_at, created_at
            ) VALUES (
                'evt-test-1', 'cal-local-personal', 'local-default',
                'Reunión de Arquitectura', 'Revisar contratos Tauri', 'Sala Teams',
                '2026-12-11T15:00:00Z', '2026-12-11T16:00:00Z',
                '2026-12-10T20:00:00Z', '2026-12-10T20:00:00Z'
            )",
            [],
        )
        .expect("insert event");

        let matched_id: String = conn
            .query_row(
                "SELECT e.id FROM events e
                 JOIN events_fts f ON e.rowid = f.rowid
                 WHERE events_fts MATCH 'Reunion'",
                [],
                |row| row.get(0),
            )
            .expect("search event via fts5 with diacritic folding");
        assert_eq!(matched_id, "evt-test-1");
    }
}
