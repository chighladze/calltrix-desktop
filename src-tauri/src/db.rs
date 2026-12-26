// SQLite persistence for local application data.

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use tracing::warn;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::*;
use crate::my_day::{retention_cutoff, Period, RegistrationInterval};

pub struct Database {
    conn: Mutex<Connection>,
    recovered_from_corruption: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IncomingMessageStoreOutcome {
    Inserted,
    AlreadyExists,
    StorageQuotaExceeded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OperatorReminderScan {
    pub claimed_count: u32,
    pub next_due_at_utc: Option<String>,
}

const MAX_STORED_INCOMING_MESSAGES_PER_ACCOUNT: u64 = 10_000;
const MAX_STORED_INCOMING_MESSAGE_BYTES_PER_ACCOUNT: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_STORED_OPERATOR_NOTES: u64 = 500;
const MAX_STORED_OPERATOR_NOTE_BODY_BYTES: u64 = 8 * 1024 * 1024;

// The original thread key dropped punctuation and ignored the account. Use
// a length prefix so legacy identifiers and SIP users can contain separators.
pub(crate) fn message_thread_id(account: &str, remote: &str) -> String {
    format!("thread:v2:{}:{account}{remote}", account.len())
}

fn message_thread_identity(id: &str) -> AppResult<(&str, &str)> {
    let invalid = || AppError::InvalidArgument("Invalid message thread".into());
    let (len, pair) = id
        .strip_prefix("thread:v2:")
        .and_then(|id| id.split_once(':'))
        .ok_or_else(invalid)?;
    let (account, remote) = pair
        .split_at_checked(len.parse().map_err(|_| invalid())?)
        .ok_or_else(invalid)?;
    if message_thread_id(account, remote) != id {
        return Err(invalid());
    }
    Ok((account, remote))
}

fn incoming_message_fits_storage_quota(
    stored_count: u64,
    stored_bytes: u64,
    new_message_bytes: usize,
) -> bool {
    stored_count < MAX_STORED_INCOMING_MESSAGES_PER_ACCOUNT
        && stored_bytes
            .checked_add(new_message_bytes as u64)
            .is_some_and(|total| total <= MAX_STORED_INCOMING_MESSAGE_BYTES_PER_ACCOUNT)
}

fn operator_note_body_fits_storage_quota(stored_bytes: u64, new_body_bytes: usize) -> bool {
    stored_bytes
        .checked_add(new_body_bytes as u64)
        .is_some_and(|bytes| bytes <= MAX_STORED_OPERATOR_NOTE_BODY_BYTES)
}

fn operator_note_from_row(row: &Row<'_>) -> rusqlite::Result<OperatorNote> {
    Ok(OperatorNote {
        id: row.get(0)?,
        body: row.get(1)?,
        due_at_utc: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        completed_at: row.get(5)?,
        notification_attempted_at: row.get(6)?,
        contact_id: row.get(7)?,
        call_record_id: row.get(8)?,
        account_id: row.get(9)?,
        subject_name: row.get(10)?,
        subject_number: row.get(11)?,
    })
}

fn query_operator_note(conn: &Connection, id: &str) -> AppResult<OperatorNote> {
    Ok(conn.query_row(
        "SELECT id, body, due_at_utc, created_at, updated_at, completed_at,
                notification_attempted_at, contact_id, call_record_id,
                account_id, subject_name, subject_number
         FROM operator_notes WHERE id = ?1",
        params![id],
        operator_note_from_row,
    )?)
}

fn nonempty_operator_note_snapshot(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

struct MyDayCallRow {
    id: String,
    kind: String,
    started_at: String,
    seconds: u64,
    report_json: Option<String>,
    row_id: i64,
}

#[derive(Default)]
struct MyDayTally {
    calls: MyDayCalls,
    manual_delays_ms: Vec<i64>,
}

impl MyDayTally {
    fn observe(&mut self, row: MyDayCallRow, started_at: jiff::Timestamp) {
        use jiff::SignedDuration;

        let seconds = row.seconds;
        // The attachment is optional. An invalid, missing or unrelated report
        // must not erase the history record or provide a fabricated answer.
        let report = |direction| {
            row.report_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<CompletedCallReport>(json).ok())
                .filter(|report| {
                    report.direction == direction
                        && report.is_valid_for(&row.id)
                        && crate::timestamps::parse(&report.started_at) == Some(started_at)
                })
                .map(|report| report.evidence)
        };
        let calls = &mut self.calls;
        match row.kind.as_str() {
            "incoming" => {
                calls.answered += 1;
                if let Some(evidence) = report(CallDirection::Incoming) {
                    use CallActionSource::{AutoAnswer, Hotkey, IncomingWindow, MainWindow};
                    match evidence.answer_source {
                        Some(AutoAnswer) => calls.auto_answers += 1,
                        Some(MainWindow | IncomingWindow | Hotkey) => {
                            calls.manual_answers += 1;
                            let delay = evidence
                                .connected_at
                                .as_deref()
                                .and_then(|s| crate::timestamps::parse(s))
                                .filter(|at| *at >= started_at)
                                .map(|at| at.duration_since(started_at));
                            if let Some(delay) = delay {
                                // A difference between Jiff timestamps always fits in i64 milliseconds.
                                self.manual_delays_ms.push(delay.as_millis() as i64);
                                calls.within_ten_secs +=
                                    u32::from(delay <= SignedDuration::from_secs(10));
                            }
                        }
                        _ => {}
                    }
                }
            }
            "outgoing" => {
                calls.outgoing += 1;
                if seconds > 0
                    || report(CallDirection::Outgoing).is_some_and(|r| r.connected_at.is_some())
                {
                    calls.connected += 1;
                }
            }
            "missed" => {
                calls.missed += 1;
                return;
            }
            "declined" => {
                calls.declined += 1;
                return;
            }
            _ => return,
        }
        calls.talk_secs = calls.talk_secs.saturating_add(seconds);
        calls.longest_secs = calls.longest_secs.max(seconds);
    }

    fn finish(mut self) -> MyDayCalls {
        let delays = &mut self.manual_delays_ms;
        if !delays.is_empty() {
            delays.sort_unstable();
            self.calls.timed_answers = delays.len() as u32;
            self.calls.median_answer_ms =
                Some((delays[(delays.len() - 1) / 2] + delays[delays.len() / 2]) / 2);
        }
        self.calls
    }
}

impl Database {
    pub fn open(path: &PathBuf) -> AppResult<Self> {
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Mutex::new(conn),
            recovered_from_corruption: false,
        };
        db.init_tables()?;
        if db.replay_pending_history().is_err() {
            warn!("[DB] Pending call history retained for a later recovery attempt");
        }
        Ok(db)
    }

    pub fn open_with_recovery(path: &PathBuf) -> AppResult<Self> {
        match Self::open(path) {
            Ok(db) => Ok(db),
            Err(first_error) if path.exists() && is_recoverable_database_error(&first_error) => {
                let backup_path = corrupted_database_backup_path(path);
                std::fs::rename(path, &backup_path).map_err(|backup_error| {
                    AppError::General(format!(
                        "Database appears corrupted; failed to create recovery backup: {backup_error}. Original error: {first_error}"
                    ))
                })?;

                warn!("[DB] Corrupted database backed up; initializing a new database");

                Self::open(path)
                    .map(|mut db| {
                        db.recovered_from_corruption = true;
                        db
                    })
                    .map_err(|recovery_error| {
                        AppError::General(format!(
                            "Database recovery failed after backup: {recovery_error}. Original error: {first_error}"
                        ))
                    })
            }
            Err(error) => Err(error),
        }
    }

    pub fn recovered_from_corruption(&self) -> bool {
        self.recovered_from_corruption
    }

    fn init_tables(&self) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS contacts (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                number TEXT NOT NULL DEFAULT '',
                phone TEXT NOT NULL DEFAULT '',
                mobile TEXT NOT NULL DEFAULT '',
                email TEXT NOT NULL DEFAULT '',
                company TEXT NOT NULL DEFAULT '',
                notes TEXT NOT NULL DEFAULT '',
                starred INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS call_history (
                id TEXT PRIMARY KEY,
                remote_name TEXT NOT NULL DEFAULT '',
                remote_number TEXT NOT NULL DEFAULT '',
                call_type TEXT NOT NULL DEFAULT 'outgoing',
                started_at TEXT NOT NULL,
                duration_secs INTEGER NOT NULL DEFAULT 0,
                account_id TEXT NOT NULL DEFAULT ''
            );

            CREATE INDEX IF NOT EXISTS idx_call_history_started_at ON call_history(started_at DESC);

            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                remote_number TEXT NOT NULL,
                remote_name TEXT NOT NULL DEFAULT '',
                direction TEXT NOT NULL,
                content TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'delivered',
                account_id TEXT NOT NULL DEFAULT '',
                is_read INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_messages_thread ON messages(thread_id);
            CREATE INDEX IF NOT EXISTS idx_messages_timestamp ON messages(timestamp DESC);
            
            CREATE TABLE IF NOT EXISTS message_threads (
                id TEXT PRIMARY KEY,
                remote_number TEXT NOT NULL UNIQUE,
                remote_name TEXT NOT NULL DEFAULT '',
                last_message TEXT NOT NULL DEFAULT '',
                last_timestamp TEXT NOT NULL,
                unread_count INTEGER NOT NULL DEFAULT 0,
                account_id TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_threads_timestamp ON message_threads(last_timestamp DESC);
            ",
        )?;
        Self::run_migrations(&conn)?;
        // A process-local dispatch claim cannot survive a restart. Never
        // resend it automatically, since the previous send may have landed.
        conn.execute(
            "UPDATE messages SET status = 'failed' WHERE direction = 'outgoing' AND status = 'pending'",
            [],
        )?;
        Self::prune_my_day_sessions(
            &conn,
            retention_cutoff(jiff::Timestamp::now().as_millisecond()),
        )?;
        Ok(())
    }

    /// Forward-only migration registry (TD-03 / R8).
    ///
    /// Each numbered migration is applied at most once and recorded in the
    /// `schema_migrations` table. Existing databases (created before the
    /// registry existed) are backfilled idempotently: every migration body is
    /// written to be safe to run against a schema that already has the change,
    /// so the first run on a legacy DB records the versions without altering
    /// already-present columns.
    fn run_migrations(conn: &Connection) -> AppResult<()> {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            )",
            [],
        )?;

        // (version, migration body). Append new migrations with the next
        // integer; never renumber or mutate an already-shipped entry.
        let migrations: &[(i64, fn(&Connection) -> AppResult<()>)] = &[
            (1, Self::migration_001_call_history_account_id),
            (2, Self::migration_002_operator_notes),
            (3, Self::migration_003_pending_history),
            (4, Self::migration_004_completed_call_reports),
            (5, Self::migration_005_my_day_sessions),
        ];

        for (version, apply) in migrations {
            if Self::migration_applied(conn, *version)? {
                continue;
            }
            apply(conn)?;
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, crate::timestamps::now()],
            )?;
        }

        Ok(())
    }

    fn migration_applied(conn: &Connection, version: i64) -> AppResult<bool> {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version = ?1",
            params![version],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    fn migration_003_pending_history(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS pending_call_history (
                id TEXT PRIMARY KEY,
                record_json TEXT NOT NULL CHECK(length(CAST(record_json AS BLOB)) <= 65536)
            );",
        )?;
        Ok(())
    }

    fn migration_004_completed_call_reports(conn: &Connection) -> AppResult<()> {
        for table in ["pending_call_history", "call_history"] {
            if !Self::column_exists(conn, table, "report_json")? {
                conn.execute(
                    &format!("ALTER TABLE {table} ADD COLUMN report_json TEXT CHECK(length(CAST(report_json AS BLOB)) <= 32768)"),
                    [],
                )?;
            }
        }
        Ok(())
    }

    fn migration_005_my_day_sessions(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS my_day_sessions (
                id TEXT PRIMARY KEY NOT NULL,
                account_id TEXT NOT NULL,
                start_ms INTEGER NOT NULL,
                end_ms INTEGER NOT NULL CHECK (end_ms >= start_ms)
            );
            CREATE INDEX IF NOT EXISTS idx_my_day_sessions_end ON my_day_sessions(end_ms);",
        )?;
        Ok(())
    }

    pub(crate) fn stage_call_history(
        &self,
        record: &CallRecord,
        report: Option<&CompletedCallReport>,
    ) -> AppResult<()> {
        let json = serde_json::to_string(record)?;
        if json.len() > 65536 {
            return Err(AppError::General(
                "Pending history record exceeds limit".into(),
            ));
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM call_history WHERE id=?1 UNION ALL SELECT 1 FROM pending_call_history WHERE id=?1)",
            params![record.id], |row| row.get(0),
        )?;
        if exists {
            return Ok(());
        }
        let (count, bytes): (usize, usize) = tx.query_row(
            "SELECT COUNT(*),COALESCE(SUM(length(CAST(record_json AS BLOB)) + COALESCE(length(CAST(report_json AS BLOB)),0)),0) FROM pending_call_history",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if count >= 4096 || bytes.saturating_add(json.len()) > 8 * 1024 * 1024 {
            return Err(AppError::General("Pending history capacity reached".into()));
        }
        let report_json = report
            .filter(|r| r.is_valid_for(&record.id))
            .map(serde_json::to_string)
            .transpose()?;
        // Preserve history when only the optional attachment would exhaust the
        // existing staging quota. Both columns are otherwise committed together.
        let report_json = report_json
            .filter(|s| s.len() <= 32768 && bytes + json.len() + s.len() <= 8 * 1024 * 1024);
        if report.is_some() && report_json.is_none() {
            warn!("[HISTORY] Completed call report could not be staged with history");
        }
        tx.execute(
            "INSERT INTO pending_call_history(id,record_json,report_json) VALUES (?1,?2,?3)",
            params![record.id, json, report_json],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn commit_pending_history(&self, id: &str) -> AppResult<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let staged: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT record_json,report_json FROM pending_call_history WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((json, report_json)) = staged else {
            return Ok(false);
        };
        let record: CallRecord = serde_json::from_str(&json)?;
        if record.id != id {
            return Err(AppError::General("Invalid pending history identity".into()));
        }
        Self::insert_history(&tx, &record, report_json.as_deref())?;
        tx.execute("DELETE FROM pending_call_history WHERE id=?1", params![id])?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn replay_pending_history(&self) -> AppResult<usize> {
        self.replay_pending_history_batch(4096)
            .map(|(committed, _)| committed)
    }

    pub(crate) fn replay_pending_history_batch(&self, limit: usize) -> AppResult<(usize, bool)> {
        let limit = limit.clamp(1, 4096);
        let ids = {
            let conn = self.conn.lock();
            let mut stmt =
                conn.prepare("SELECT id FROM pending_call_history ORDER BY rowid LIMIT ?1")?;
            let rows = stmt.query_map([limit], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        // A user deletion can remove a selected row before it is committed.
        // A full selection still warrants another pass for later rows.
        let batch_was_full = ids.len() == limit;
        let mut committed = 0;
        for id in ids {
            committed += usize::from(self.commit_pending_history(&id)?);
        }
        Ok((committed, batch_was_full))
    }

    /// Migration 1: ensure legacy call-history tables have the account link.
    fn migration_001_call_history_account_id(conn: &Connection) -> AppResult<()> {
        if !Self::column_exists(conn, "call_history", "account_id")? {
            conn.execute(
                "ALTER TABLE call_history ADD COLUMN account_id TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        Ok(())
    }

    /// Add independently-retained operator notes and reminders. Context
    /// columns intentionally have no foreign keys, so an operator note
    /// survives deletion of related history, contacts, or accounts.
    fn migration_002_operator_notes(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS operator_notes (
                id TEXT PRIMARY KEY,
                body TEXT NOT NULL,
                due_at_utc TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                completed_at TEXT,
                notification_attempted_at TEXT,
                contact_id TEXT,
                call_record_id TEXT,
                account_id TEXT,
                subject_name TEXT,
                subject_number TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_operator_notes_due
                ON operator_notes(completed_at, notification_attempted_at, due_at_utc);
            CREATE INDEX IF NOT EXISTS idx_operator_notes_order
                ON operator_notes(completed_at, updated_at DESC);",
        )?;
        Ok(())
    }

    fn column_exists(conn: &Connection, table: &str, column: &str) -> AppResult<bool> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let current: String = row.get(1)?;
            if current == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // ─── Contacts ─────────────────────────────────────────

    pub fn get_contacts(&self) -> AppResult<Vec<Contact>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, number, phone, mobile, email, company, notes, starred FROM contacts ORDER BY starred DESC, name ASC",
        )?;
        let contacts = stmt
            .query_map([], |row| {
                Ok(Contact {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    number: row.get(2)?,
                    phone: row.get(3)?,
                    mobile: row.get(4)?,
                    email: row.get(5)?,
                    company: row.get(6)?,
                    notes: row.get(7)?,
                    starred: row.get::<_, i32>(8)? != 0,
                    presence: PresenceStatus::Unknown,
                    avatar_url: String::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(contacts)
    }

    pub fn add_contact(&self, payload: &ContactPayload) -> AppResult<Contact> {
        let id = Uuid::new_v4().to_string();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO contacts (id, name, number, phone, mobile, email, company, notes, starred) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, payload.name, payload.number, payload.phone, payload.mobile, payload.email, payload.company, payload.notes, payload.starred as i32],
        )?;
        Ok(Contact {
            id,
            name: payload.name.clone(),
            number: payload.number.clone(),
            phone: payload.phone.clone(),
            mobile: payload.mobile.clone(),
            email: payload.email.clone(),
            company: payload.company.clone(),
            notes: payload.notes.clone(),
            starred: payload.starred,
            presence: PresenceStatus::Unknown,
            avatar_url: String::new(),
        })
    }

    pub fn update_contact(&self, id: &str, payload: &ContactPayload) -> AppResult<()> {
        let conn = self.conn.lock();
        let rows = conn.execute(
            "UPDATE contacts SET name=?1, number=?2, phone=?3, mobile=?4, email=?5, company=?6, notes=?7, starred=?8 WHERE id=?9",
            params![payload.name, payload.number, payload.phone, payload.mobile, payload.email, payload.company, payload.notes, payload.starred as i32, id],
        )?;
        if rows == 0 {
            return Err(AppError::NotFound(format!("Contact {id} not found")));
        }
        Ok(())
    }

    pub fn delete_contact(&self, id: &str) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM contacts WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn search_contacts(&self, query: &str) -> AppResult<Vec<Contact>> {
        let conn = self.conn.lock();
        let pattern = format!("%{query}%");
        let mut stmt = conn.prepare(
            "SELECT id, name, number, phone, mobile, email, company, notes, starred FROM contacts WHERE name LIKE ?1 OR number LIKE ?1 OR phone LIKE ?1 OR mobile LIKE ?1 OR email LIKE ?1 OR company LIKE ?1 ORDER BY starred DESC, name ASC",
        )?;
        let contacts = stmt
            .query_map(params![pattern], |row| {
                Ok(Contact {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    number: row.get(2)?,
                    phone: row.get(3)?,
                    mobile: row.get(4)?,
                    email: row.get(5)?,
                    company: row.get(6)?,
                    notes: row.get(7)?,
                    starred: row.get::<_, i32>(8)? != 0,
                    presence: PresenceStatus::Unknown,
                    avatar_url: String::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(contacts)
    }

    // ─── Call History ─────────────────────────────────────

    pub fn get_call_history(&self, limit: Option<u32>) -> AppResult<Vec<CallRecord>> {
        let conn = self.conn.lock();
        let limit_val = limit.unwrap_or(100);
        let mut stmt = conn.prepare(
            "SELECT id, remote_name, remote_number, call_type, started_at, duration_secs, account_id FROM call_history ORDER BY started_at DESC LIMIT ?1",
        )?;
        let records = stmt
            .query_map(params![limit_val], |row| {
                let ct: String = row.get(3)?;
                let call_type = match ct.as_str() {
                    "incoming" => CallHistoryType::Incoming,
                    "missed" => CallHistoryType::Missed,
                    "declined" => CallHistoryType::Declined,
                    _ => CallHistoryType::Outgoing,
                };
                Ok(CallRecord {
                    id: row.get(0)?,
                    remote_name: row.get(1)?,
                    remote_number: row.get(2)?,
                    call_type,
                    started_at: row.get(4)?,
                    duration_secs: row.get(5)?,
                    account_id: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(records)
    }

    #[allow(dead_code)]
    pub fn add_call_record(&self, record: &CallRecord) -> AppResult<()> {
        let conn = self.conn.lock();
        Self::insert_history(&conn, record, None)
    }

    pub(crate) fn completed_call_report(&self, id: &str) -> AppResult<Option<CompletedCallReport>> {
        let json: Option<String> = self
            .conn
            .lock()
            .query_row(
                "SELECT report_json FROM call_history WHERE id=?1 AND report_json IS NOT NULL",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(json) = json else { return Ok(None) };
        let report: CompletedCallReport = serde_json::from_str(&json)?;
        if !report.is_valid_for(id) {
            return Err(AppError::General("Invalid completed call report".into()));
        }
        Ok(Some(report))
    }

    fn insert_history(
        conn: &Connection,
        record: &CallRecord,
        report_json: Option<&str>,
    ) -> AppResult<()> {
        let call_type_str = match &record.call_type {
            CallHistoryType::Outgoing => "outgoing",
            CallHistoryType::Incoming => "incoming",
            CallHistoryType::Missed => "missed",
            CallHistoryType::Declined => "declined",
        };
        conn.execute(
            "INSERT INTO call_history (id, remote_name, remote_number, call_type, started_at, duration_secs, account_id, report_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(id) DO NOTHING",
            params![record.id, record.remote_name, record.remote_number, call_type_str, record.started_at, record.duration_secs, record.account_id, report_json],
        )?;
        Ok(())
    }

    pub fn clear_call_history(&self) -> AppResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM pending_call_history", [])?;
        tx.execute("DELETE FROM call_history", [])?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_call_record(&self, id: &str) -> AppResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM pending_call_history WHERE id=?1", params![id])?;
        tx.execute("DELETE FROM call_history WHERE id=?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    // ─── My Day ──────────────────────────────────────────

    fn prune_my_day_sessions(conn: &Connection, keep_from_ms: i64) -> AppResult<()> {
        conn.execute(
            "DELETE FROM my_day_sessions WHERE end_ms < ?1",
            [keep_from_ms],
        )?;
        Ok(())
    }

    pub(crate) fn save_my_day_sessions(
        &self,
        rows: &[RegistrationInterval],
        keep_from_ms: i64,
    ) -> AppResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut save = tx.prepare(
                "INSERT INTO my_day_sessions (id, account_id, start_ms, end_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET end_ms = MAX(end_ms, excluded.end_ms)
                 WHERE account_id = excluded.account_id AND start_ms = excluded.start_ms",
            )?;
            for row in rows {
                save.execute(params![row.id, row.account_id, row.start_ms, row.end_ms])?;
            }
        }
        Self::prune_my_day_sessions(&tx, keep_from_ms)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn my_day_summary(
        &self,
        account_id: Option<&str>,
        period: &Period,
        active_id: Option<&str>,
    ) -> AppResult<MyDaySummary> {
        use jiff::{tz::TimeZone, Timestamp};
        let local = TimeZone::system();

        let utc = |ms| {
            Timestamp::from_millisecond(ms)
                .map(|ts| format!("{ts:.3}"))
                .map_err(|_| AppError::InvalidArgument("Invalid My Day boundary".into()))
        };
        let conn = self.conn.lock();
        let cutoff = period.as_of_ms.min(period.end_ms);
        let mut sessions = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, MAX(start_ms, ?2), MIN(end_ms, ?3)
                 FROM my_day_sessions
                 WHERE (?1 IS NULL OR account_id = ?1) AND start_ms <= ?3 AND end_ms >= ?2
                 ORDER BY start_ms, end_ms",
            )?;
            let mut rows = stmt.query(params![account_id, period.start_ms, cutoff])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let start_ms = row.get(1)?;
                let end_ms = row.get(2)?;
                let live = period.as_of_ms < period.end_ms && active_id == Some(id.as_str());
                if live || end_ms > start_ms {
                    sessions.push(MyDaySession {
                        start_ms,
                        end_ms: (!live).then_some(end_ms),
                    });
                }
            }
        }

        // Reminder writes are normalized to UTC milliseconds by the command.
        let reminders = conn.query_row(
            "SELECT COUNT(*), COUNT(completed_at),
                    COUNT(CASE WHEN completed_at IS NULL AND due_at_utc <= ?4 THEN 1 END),
                    MIN(CASE WHEN completed_at IS NULL AND due_at_utc > ?4 THEN due_at_utc END)
             FROM operator_notes
             WHERE (?1 IS NULL OR account_id = ?1) AND due_at_utc >= ?2 AND due_at_utc < ?3",
            params![
                account_id,
                utc(period.start_ms)?,
                utc(period.end_ms)?,
                utc(period.as_of_ms)?
            ],
            |row| {
                Ok(MyDayReminders {
                    scheduled: row.get(0)?,
                    completed: row.get(1)?,
                    overdue: row.get(2)?,
                    next_due_ms: row
                        .get::<_, Option<String>>(3)?
                        .and_then(|s| crate::timestamps::parse(&s))
                        .map(|ts| ts.as_millisecond()),
                })
            },
        )?;

        drop(conn);
        let mut current = MyDayTally::default();
        let mut previous = MyDayTally::default();
        let mut hourly = [0; 24];
        // Pad the indexed textual timestamps for RFC3339 offsets, then check
        // exact instants. Release the shared DB between batches and before
        // deserializing reports so a long period cannot monopolize the writer.
        const BATCH: usize = 64;
        const OFFSET_PAD_MS: i64 = 86_400_000;
        let lower = utc(period.previous_start_ms - OFFSET_PAD_MS)?;
        let mut cursor = utc(cutoff + OFFSET_PAD_MS)?;
        let mut last_id = i64::MAX;
        loop {
            let batch = {
                let conn = self.conn.lock();
                let mut stmt = conn.prepare_cached(
                    "SELECT id, call_type, started_at, duration_secs,
                        CASE WHEN call_type = 'incoming' OR (call_type = 'outgoing' AND duration_secs = 0)
                             THEN report_json END, rowid
                     FROM call_history
                     WHERE (?1 IS NULL OR account_id = ?1) AND started_at >= ?2 AND started_at <= ?3
                       AND (started_at < ?3 OR rowid > ?4)
                       AND call_type IN ('incoming', 'outgoing', 'declined', 'missed')
                     ORDER BY started_at DESC, rowid ASC LIMIT ?5",
                )?;
                let rows =
                    stmt.query_map(params![account_id, lower, cursor, last_id, BATCH], |row| {
                        Ok(MyDayCallRow {
                            id: row.get(0)?,
                            kind: row.get(1)?,
                            started_at: row.get(2)?,
                            seconds: row.get(3)?,
                            report_json: row.get(4)?,
                            row_id: row.get(5)?,
                        })
                    })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let more = batch.len() == BATCH;
            if let Some(last) = batch.last() {
                cursor.clone_from(&last.started_at);
                last_id = last.row_id;
            }
            for row in batch {
                let Some(at) = crate::timestamps::parse(&row.started_at) else {
                    continue;
                };
                let instant = at.as_millisecond();
                if !(period.previous_start_ms..period.end_ms).contains(&instant)
                    || instant > period.as_of_ms
                {
                    continue;
                }
                let tally = if instant < period.start_ms {
                    &mut previous
                } else {
                    hourly[local.to_datetime(at).hour() as usize] += 1;
                    &mut current
                };
                tally.observe(row, at);
            }
            if !more {
                break;
            }
        }
        Ok(MyDaySummary {
            previous_start_ms: period.previous_start_ms,
            start_ms: period.start_ms,
            end_ms: period.end_ms,
            as_of_ms: period.as_of_ms,
            refresh_at_ms: period.refresh_at_ms,
            sessions,
            calls: current.finish(),
            previous_calls: previous.finish(),
            hourly,
            reminders,
        })
    }

    // ─── Operator notes and reminders ─────────────────────────────────────────

    /// Validates durable context identifiers and replaces renderer-provided
    /// snapshots with canonical local records where a durable source exists.
    /// Account existence is validated by the command layer because accounts
    /// are owned by `SettingsManager`, not SQLite.
    pub fn canonicalize_operator_note_context(
        &self,
        context: &OperatorNoteContext,
    ) -> AppResult<OperatorNoteContext> {
        let conn = self.conn.lock();
        let mut canonical = context.clone();

        if let Some(contact_id) = context.contact_id.as_deref() {
            let contact: Option<(String, String, String, String)> = conn
                .query_row(
                    "SELECT name, number, phone, mobile FROM contacts WHERE id = ?1",
                    params![contact_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((name, number, phone, mobile)) = contact else {
                return Err(AppError::NotFound(
                    "Operator note contact context was not found".to_string(),
                ));
            };
            canonical.subject_name = nonempty_operator_note_snapshot(name);
            canonical.subject_number = [number, phone, mobile]
                .into_iter()
                .find_map(nonempty_operator_note_snapshot);
        }

        if let Some(call_record_id) = context.call_record_id.as_deref() {
            let call_record: Option<(String, String, String)> = conn
                .query_row(
                    "SELECT remote_name, remote_number, account_id
                     FROM call_history
                     WHERE id = ?1",
                    params![call_record_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((remote_name, remote_number, account_id)) = call_record else {
                return Err(AppError::NotFound(
                    "Operator note call context was not found".to_string(),
                ));
            };

            if !account_id.trim().is_empty()
                && context
                    .account_id
                    .as_deref()
                    .is_some_and(|provided| provided != account_id)
            {
                return Err(AppError::InvalidArgument(
                    "Operator note account context does not match the call record".to_string(),
                ));
            }

            canonical.subject_name = nonempty_operator_note_snapshot(remote_name);
            canonical.subject_number = nonempty_operator_note_snapshot(remote_number);
            if !account_id.trim().is_empty() {
                canonical.account_id = Some(account_id);
            }
        }

        Ok(canonical)
    }

    pub fn list_operator_notes(
        &self,
        filter: OperatorNoteFilter,
        limit: u32,
    ) -> AppResult<Vec<OperatorNote>> {
        let conn = self.conn.lock();
        let predicate = match filter {
            OperatorNoteFilter::Open => "completed_at IS NULL",
            OperatorNoteFilter::Completed => "completed_at IS NOT NULL",
            OperatorNoteFilter::All => "1 = 1",
        };
        let query = format!(
            "SELECT id, body, due_at_utc, created_at, updated_at, completed_at,
                    notification_attempted_at, contact_id, call_record_id,
                    account_id, subject_name, subject_number
             FROM operator_notes
             WHERE {predicate}
             ORDER BY
                CASE WHEN completed_at IS NULL THEN 0 ELSE 1 END,
                CASE WHEN due_at_utc IS NULL THEN 1 ELSE 0 END,
                due_at_utc ASC,
                updated_at DESC
             LIMIT ?1"
        );
        let mut stmt = conn.prepare(&query)?;
        let notes = stmt
            .query_map(params![limit], operator_note_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(notes)
    }

    pub fn create_operator_note(
        &self,
        payload: &OperatorNotePayload,
        now_utc: &str,
    ) -> AppResult<OperatorNote> {
        let id = Uuid::new_v4().to_string();
        let conn = self.conn.lock();
        let (current_count, current_bytes): (u64, u64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(length(CAST(body AS BLOB))), 0)
             FROM operator_notes",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let fits_body_quota =
            operator_note_body_fits_storage_quota(current_bytes, payload.body.len());
        if current_count >= MAX_STORED_OPERATOR_NOTES || !fits_body_quota {
            return Err(AppError::InvalidArgument(
                "Operator note storage quota reached".to_string(),
            ));
        }

        conn.execute(
            "INSERT INTO operator_notes (
                id, body, due_at_utc, created_at, updated_at, completed_at,
                notification_attempted_at, contact_id, call_record_id,
                account_id, subject_name, subject_number
             ) VALUES (?1, ?2, ?3, ?4, ?4, NULL, NULL, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                payload.body,
                payload.due_at_utc,
                now_utc,
                payload.contact_id,
                payload.call_record_id,
                payload.account_id,
                payload.subject_name,
                payload.subject_number
            ],
        )?;

        Ok(OperatorNote {
            id,
            body: payload.body.clone(),
            due_at_utc: payload.due_at_utc.clone(),
            created_at: now_utc.to_string(),
            updated_at: now_utc.to_string(),
            completed_at: None,
            notification_attempted_at: None,
            contact_id: payload.contact_id.clone(),
            call_record_id: payload.call_record_id.clone(),
            account_id: payload.account_id.clone(),
            subject_name: payload.subject_name.clone(),
            subject_number: payload.subject_number.clone(),
        })
    }

    pub fn update_operator_note(
        &self,
        id: &str,
        payload: &OperatorNotePayload,
        now_utc: &str,
    ) -> AppResult<OperatorNote> {
        let conn = self.conn.lock();
        let existing_body_bytes: Option<u64> = conn
            .query_row(
                "SELECT length(CAST(body AS BLOB))
                 FROM operator_notes
                 WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(existing_body_bytes) = existing_body_bytes else {
            return Err(AppError::NotFound("Operator note not found".to_string()));
        };
        let total_body_bytes: u64 = conn.query_row(
            "SELECT COALESCE(SUM(length(CAST(body AS BLOB))), 0)
             FROM operator_notes",
            [],
            |row| row.get(0),
        )?;
        let other_body_bytes = total_body_bytes.saturating_sub(existing_body_bytes);
        let fits_body_quota =
            operator_note_body_fits_storage_quota(other_body_bytes, payload.body.len());
        if !fits_body_quota {
            return Err(AppError::InvalidArgument(
                "Operator note storage quota reached".to_string(),
            ));
        }
        let rows = conn.execute(
            "UPDATE operator_notes SET
                body = ?1,
                due_at_utc = ?2,
                updated_at = ?3,
                notification_attempted_at =
                    CASE WHEN due_at_utc IS ?2 THEN notification_attempted_at ELSE NULL END
             WHERE id = ?4",
            params![payload.body, payload.due_at_utc, now_utc, id],
        )?;
        if rows == 0 {
            return Err(AppError::NotFound("Operator note not found".to_string()));
        }
        query_operator_note(&conn, id)
    }

    pub fn set_operator_note_completed(
        &self,
        id: &str,
        completed: bool,
        now_utc: &str,
    ) -> AppResult<OperatorNote> {
        let conn = self.conn.lock();
        let rows = conn.execute(
            "UPDATE operator_notes SET
                completed_at =
                    CASE WHEN ?1 THEN COALESCE(completed_at, ?2) ELSE NULL END,
                updated_at = ?2
             WHERE id = ?3",
            params![completed, now_utc, id],
        )?;
        if rows == 0 {
            return Err(AppError::NotFound("Operator note not found".to_string()));
        }
        query_operator_note(&conn, id)
    }

    pub fn delete_operator_note(&self, id: &str) -> AppResult<()> {
        let conn = self.conn.lock();
        let rows = conn.execute("DELETE FROM operator_notes WHERE id = ?1", params![id])?;
        if rows == 0 {
            return Err(AppError::NotFound("Operator note not found".to_string()));
        }
        Ok(())
    }

    pub fn get_operator_note_summary(&self, now_utc: &str) -> AppResult<OperatorNoteSummary> {
        let conn = self.conn.lock();
        let (open_count, due_count, completed_count): (u32, u32, u32) = conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN completed_at IS NULL THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE
                    WHEN completed_at IS NULL
                         AND due_at_utc IS NOT NULL
                         AND due_at_utc <= ?1 THEN 1
                    ELSE 0
                END), 0),
                COALESCE(SUM(CASE WHEN completed_at IS NOT NULL THEN 1 ELSE 0 END), 0)
             FROM operator_notes",
            params![now_utc],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(OperatorNoteSummary {
            open_count,
            due_count,
            completed_count,
        })
    }

    /// Atomically marks newly-due reminders as attempted and returns the next
    /// unattempted reminder time. No note identifiers or content leave this
    /// storage boundary.
    pub fn claim_due_operator_reminders(&self, now_utc: &str) -> AppResult<OperatorReminderScan> {
        let mut conn = self.conn.lock();
        let transaction = conn.transaction()?;
        let claimed = transaction.execute(
            "UPDATE operator_notes
             SET notification_attempted_at = ?1
             WHERE completed_at IS NULL
               AND due_at_utc IS NOT NULL
               AND due_at_utc <= ?1
               AND notification_attempted_at IS NULL",
            params![now_utc],
        )?;
        let next_due_at_utc: Option<String> = transaction.query_row(
            "SELECT MIN(due_at_utc)
             FROM operator_notes
             WHERE completed_at IS NULL
               AND due_at_utc IS NOT NULL
               AND notification_attempted_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        transaction.commit()?;

        Ok(OperatorReminderScan {
            claimed_count: u32::try_from(claimed).unwrap_or(u32::MAX),
            next_due_at_utc,
        })
    }

    // ─── Messaging ───────────────────────────────────────

    pub fn store_incoming_message(
        &self,
        event: &crate::models::IncomingMessageEvent,
    ) -> AppResult<IncomingMessageStoreOutcome> {
        let mut conn = self.conn.lock();
        let transaction = conn.transaction()?;
        // Tables are already created in init_tables() — no need to repeat here.

        let thread_id = message_thread_id(&event.account_id, &event.remote_number);

        let already_stored = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
            params![event.id],
            |row| row.get::<_, bool>(0),
        )?;
        if already_stored {
            transaction.commit()?;
            return Ok(IncomingMessageStoreOutcome::AlreadyExists);
        }

        let (stored_count, stored_bytes) = transaction.query_row(
            "SELECT COUNT(*), COALESCE(SUM(length(CAST(content AS BLOB))), 0)
             FROM messages
             WHERE direction = 'incoming' AND account_id = ?1",
            params![event.account_id],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
        )?;
        if !incoming_message_fits_storage_quota(stored_count, stored_bytes, event.content.len()) {
            transaction.commit()?;
            return Ok(IncomingMessageStoreOutcome::StorageQuotaExceeded);
        }

        // Keep the message row and thread unread count in one transaction. A
        // SIP retransmission reuses the stable message ID, so it must be
        // acknowledged without updating the thread a second time.
        let inserted = transaction.execute(
            "INSERT INTO messages (id, thread_id, remote_number, remote_name, direction, content, timestamp, status, account_id, is_read)
             VALUES (?1, ?2, ?3, ?4, 'incoming', ?5, ?6, 'delivered', ?7, 0)
             ON CONFLICT(id) DO NOTHING",
            params![event.id, thread_id, event.remote_number, event.remote_name, event.content, event.timestamp, event.account_id],
        )?;
        debug_assert_eq!(inserted, 1);

        // Maintain the single-owner legacy cache for compatibility. Its
        // UNIQUE(remote_number) index cannot represent multiple accounts.
        let short_content: String = event.content.chars().take(100).collect();
        transaction.execute(
            "INSERT INTO message_threads (id, remote_number, remote_name, last_message, last_timestamp, unread_count, account_id)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)
             ON CONFLICT(remote_number) DO UPDATE SET
                 last_message = excluded.last_message,
                 last_timestamp = excluded.last_timestamp,
                 unread_count = unread_count + 1,
                 remote_name = CASE WHEN excluded.remote_name != '' THEN excluded.remote_name ELSE remote_name END
             WHERE message_threads.account_id = excluded.account_id",
            params![thread_id, event.remote_number, event.remote_name, short_content, event.timestamp, event.account_id],
        )?;

        transaction.commit()?;
        Ok(IncomingMessageStoreOutcome::Inserted)
    }

    pub fn store_outgoing_message(&self, msg: &Message) -> AppResult<()> {
        let mut conn = self.conn.lock();
        let transaction = conn.transaction()?;
        let thread_id = message_thread_id(&msg.account_id, &msg.remote_number);
        let direction = match msg.direction {
            MessageDirection::Outgoing => "outgoing",
            MessageDirection::Incoming => "incoming",
        };
        let status = match msg.status {
            MessageStatus::Pending => "pending",
            MessageStatus::Sent => "sent",
            MessageStatus::Delivered => "delivered",
            MessageStatus::Failed => "failed",
        };

        transaction.execute(
            "INSERT INTO messages (id, thread_id, remote_number, remote_name, direction, content, timestamp, status, account_id, is_read)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1)",
            params![msg.id, thread_id, msg.remote_number, msg.remote_name, direction, msg.content, msg.timestamp, status, msg.account_id],
        )?;

        let short_content: String = msg.content.chars().take(100).collect();
        transaction.execute(
            "INSERT INTO message_threads (id, remote_number, remote_name, last_message, last_timestamp, unread_count, account_id)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)
             ON CONFLICT(remote_number) DO UPDATE SET
                 last_message = excluded.last_message,
                 last_timestamp = excluded.last_timestamp
             WHERE message_threads.account_id = excluded.account_id",
            params![thread_id, msg.remote_number, msg.remote_name, short_content, msg.timestamp, msg.account_id],
        )?;

        transaction.commit()?;
        Ok(())
    }

    pub fn get_messages(&self, thread_id: &str, limit: Option<u32>) -> AppResult<Vec<Message>> {
        let (account, remote) = message_thread_identity(thread_id)?;
        let conn = self.conn.lock();
        let limit_val = limit.unwrap_or(100);
        let mut stmt = conn.prepare(
            "SELECT id, remote_number, remote_name, direction, content, timestamp, status, account_id
             FROM messages WHERE account_id = ?1 AND remote_number = ?2
             ORDER BY timestamp DESC, rowid DESC LIMIT ?3",
        )?;
        let mut messages = stmt
            .query_map(params![account, remote, limit_val], |row| {
                let dir: String = row.get(3)?;
                let status: String = row.get(6)?;
                Ok(Message {
                    id: row.get(0)?,
                    thread_id: thread_id.to_string(),
                    remote_number: row.get(1)?,
                    remote_name: row.get(2)?,
                    direction: if dir == "outgoing" {
                        MessageDirection::Outgoing
                    } else {
                        MessageDirection::Incoming
                    },
                    content: row.get(4)?,
                    timestamp: row.get(5)?,
                    status: match status.as_str() {
                        "pending" => MessageStatus::Pending,
                        "sent" => MessageStatus::Sent,
                        "delivered" => MessageStatus::Delivered,
                        _ => MessageStatus::Failed,
                    },
                    account_id: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        messages.reverse();
        Ok(messages)
    }

    pub(crate) fn has_messages_for_account(&self, account_id: &str) -> AppResult<bool> {
        let conn = self.conn.lock();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE account_id = ?1)",
            params![account_id],
            |row| row.get(0),
        )?)
    }

    pub fn get_message_threads(&self) -> AppResult<Vec<MessageThread>> {
        let conn = self.conn.lock();
        // Project even old, mixed histories from the original message rows.
        // No account is inferred from the last sender or persisted thread ID.
        let mut stmt = conn.prepare(
            "WITH threads AS (
                SELECT account_id, remote_number, substr(content, 1, 100) AS preview, timestamp,
                       FIRST_VALUE(remote_name) OVER (
                           PARTITION BY account_id, remote_number
                           ORDER BY remote_name = '', timestamp DESC, rowid DESC
                       ) AS name,
                       SUM(is_read = 0) OVER (PARTITION BY account_id, remote_number) AS unread,
                       ROW_NUMBER() OVER (
                           PARTITION BY account_id, remote_number ORDER BY timestamp DESC, rowid DESC
                       ) AS position
                FROM messages
             )
             SELECT account_id, remote_number, name, preview, timestamp, unread
             FROM threads WHERE position = 1 ORDER BY timestamp DESC, account_id, remote_number",
        )?;
        let threads = stmt
            .query_map([], |row| {
                let account_id: String = row.get(0)?;
                let remote_number: String = row.get(1)?;
                Ok(MessageThread {
                    id: message_thread_id(&account_id, &remote_number),
                    remote_number,
                    remote_name: row.get(2)?,
                    last_message: row.get(3)?,
                    last_timestamp: row.get(4)?,
                    unread_count: row.get(5)?,
                    account_id,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(threads)
    }

    pub fn delete_message_thread(&self, thread_id: &str) -> AppResult<()> {
        let (account, remote) = message_thread_identity(thread_id)?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM messages WHERE account_id = ?1 AND remote_number = ?2",
            params![account, remote],
        )?;
        // A legacy preview may contain text from either side of an old
        // merged thread. Invalidate it without touching any other messages.
        tx.execute(
            "DELETE FROM message_threads WHERE remote_number = ?1 AND (account_id = ?2 OR id NOT LIKE 'thread:v2:%')",
            params![remote, account],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mark_messages_read(&self, thread_id: &str) -> AppResult<()> {
        let (account, remote) = message_thread_identity(thread_id)?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE messages SET is_read = 1 WHERE account_id = ?1 AND remote_number = ?2",
            params![account, remote],
        )?;
        tx.execute(
            "UPDATE message_threads SET unread_count = 0 WHERE account_id = ?1 AND remote_number = ?2",
            params![account, remote],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn claim_message_retry(
        &self,
        id: &str,
        account: &str,
        remote: &str,
        content: &str,
    ) -> AppResult<bool> {
        // Equality and the failure-to-pending transition must be atomic.
        // A second retry cannot claim the same row before the first settles.
        Ok(self.conn.lock().execute(
            "UPDATE messages SET status = 'pending'
             WHERE id = ?1 AND account_id = ?2 AND remote_number = ?3 AND content = ?4
               AND direction = 'outgoing' AND status = 'failed'",
            params![id, account, remote, content],
        )? == 1)
    }

    pub fn update_message_status(&self, message_id: &str, status: &str) -> AppResult<()> {
        let conn = self.conn.lock();
        // An immediate final response can arrive before send returns. A
        // later 'sent' bookkeeping write must never erase that final result.
        conn.execute(
            "UPDATE messages SET status = ?1
             WHERE id = ?2 AND direction = 'outgoing' AND status IN ('pending', 'sent')",
            params![status, message_id],
        )?;
        Ok(())
    }
}

fn is_recoverable_database_error(error: &AppError) -> bool {
    let AppError::Database(db_error) = error else {
        return false;
    };

    if let rusqlite::Error::SqliteFailure(sqlite_error, message) = db_error {
        if matches!(
            sqlite_error.code,
            rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
        ) {
            return true;
        }

        let message = message.as_deref().unwrap_or_default().to_ascii_lowercase();
        return message.contains("file is not a database")
            || message.contains("database disk image is malformed");
    }

    false
}

fn corrupted_database_backup_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("calltrix.db");
    let ts = crate::timestamps::recovery_stamp(jiff::Timestamp::now());
    path.with_file_name(format!("{file_name}.corrupt-{ts}.bak"))
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    fn count_migrations(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let unique = format!(
            "{}_{}_{}",
            prefix,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn has_corrupt_db_backup(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .expect("read temp dir")
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .any(|name| name.starts_with("calltrix.db.corrupt-") && name.ends_with(".bak"))
    }

    #[test]
    fn open_with_recovery_backs_up_corrupted_database_file() {
        let dir = unique_temp_dir("calltrix-corrupt-db");
        let db_path = dir.join("calltrix.db");
        std::fs::write(&db_path, b"not a sqlite database").expect("write corrupted db");

        let db = Database::open_with_recovery(&db_path).expect("database should recover");

        assert!(db_path.exists());
        assert!(db.recovered_from_corruption());
        assert!(has_corrupt_db_backup(&dir));

        {
            let conn = db.conn.lock();
            assert!(Database::migration_applied(&conn, 1).unwrap());
            assert!(Database::migration_applied(&conn, 2).unwrap());
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        // Base table the migration operates on.
        conn.execute_batch(
            "CREATE TABLE call_history (
                id TEXT PRIMARY KEY,
                remote_name TEXT NOT NULL DEFAULT '',
                remote_number TEXT NOT NULL DEFAULT '',
                call_type TEXT NOT NULL DEFAULT 'outgoing',
                started_at TEXT NOT NULL,
                duration_secs INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();

        Database::run_migrations(&conn).unwrap();
        let first = count_migrations(&conn);
        assert!(first >= 1, "at least one migration must be recorded");
        assert!(Database::migration_applied(&conn, 1).unwrap());
        assert!(Database::migration_applied(&conn, 2).unwrap());
        assert!(Database::column_exists(&conn, "call_history", "account_id").unwrap());
        assert!(Database::migration_applied(&conn, 4).unwrap());
        assert!(Database::column_exists(&conn, "call_history", "report_json").unwrap());
        assert!(Database::column_exists(&conn, "pending_call_history", "report_json").unwrap());
        assert!(Database::column_exists(&conn, "operator_notes", "due_at_utc").unwrap());
        assert!(Database::migration_applied(&conn, 5).unwrap());
        assert!(Database::column_exists(&conn, "my_day_sessions", "end_ms").unwrap());

        // Running again must not re-apply or duplicate rows.
        Database::run_migrations(&conn).unwrap();
        assert_eq!(
            count_migrations(&conn),
            first,
            "migrations must be idempotent"
        );
    }

    #[test]
    fn migrations_backfill_legacy_db_with_account_column_present() {
        let conn = Connection::open_in_memory().unwrap();
        // Legacy DB: column already added by the old ensure_* path, no registry.
        conn.execute_batch(
            "CREATE TABLE call_history (
                id TEXT PRIMARY KEY,
                started_at TEXT NOT NULL,
                account_id TEXT NOT NULL DEFAULT ''
            );",
        )
        .unwrap();

        Database::run_migrations(&conn).unwrap();
        // Version recorded even though the column already existed.
        assert!(Database::migration_applied(&conn, 1).unwrap());
    }

    #[test]
    fn incoming_message_storage_is_atomic_and_idempotent_by_message_id() {
        let dir = unique_temp_dir("calltrix-incoming-message");
        let db_path = dir.join("calltrix.db");
        let db = Database::open(&db_path).expect("open database");
        let event = IncomingMessageEvent {
            id: "stable-transaction-message-id".to_string(),
            remote_number: "1002".to_string(),
            remote_name: "Synthetic Caller".to_string(),
            content: "synthetic message".to_string(),
            timestamp: "2026-01-02T03:04:05Z".to_string(),
            account_id: "account-1".to_string(),
        };

        assert_eq!(
            db.store_incoming_message(&event).unwrap(),
            IncomingMessageStoreOutcome::Inserted
        );
        assert_eq!(
            db.store_incoming_message(&event).unwrap(),
            IncomingMessageStoreOutcome::AlreadyExists
        );
        assert!(db.has_messages_for_account(&event.account_id).unwrap());
        assert!(!db.has_messages_for_account("other").unwrap());

        let conn = db.conn.lock();
        let message_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = ?1",
                params![event.id],
                |row| row.get(0),
            )
            .unwrap();
        let unread_count: i64 = conn
            .query_row(
                "SELECT unread_count FROM message_threads WHERE remote_number = ?1",
                params![event.remote_number],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(message_count, 1);
        assert_eq!(unread_count, 1);
        drop(conn);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn outgoing_message(id: &str, account: &str, remote: &str) -> Message {
        Message {
            id: id.into(),
            thread_id: message_thread_id(account, remote),
            remote_number: remote.into(),
            remote_name: String::new(),
            direction: MessageDirection::Outgoing,
            content: "synthetic outgoing".into(),
            timestamp: "2026-01-02T03:04:06Z".into(),
            status: MessageStatus::Pending,
            account_id: account.into(),
        }
    }

    #[test]
    fn message_threads_separate_legacy_mixed_accounts_and_punctuation_on_every_operation() {
        let db = Database::open(&PathBuf::from(":memory:")).unwrap();
        for (id, account, remote) in [
            ("one", "a", "*42"),
            ("two", "b", "*42"),
            ("three", "a", "#42"),
        ] {
            let event = IncomingMessageEvent {
                id: id.into(),
                remote_number: remote.into(),
                remote_name: format!("Caller {id}"),
                content: format!("Incoming {id}"),
                timestamp: "2026-01-02T03:04:05Z".into(),
                account_id: account.into(),
            };
            db.store_incoming_message(&event).unwrap();
        }
        // Old clients could collapse these three identities to the same ID.
        db.conn
            .lock()
            .execute("UPDATE messages SET thread_id = 'thread__42'", [])
            .unwrap();
        db.store_outgoing_message(&outgoing_message("four", "a", "*42"))
            .unwrap();
        let threads = db.get_message_threads().unwrap();
        assert_eq!(threads.len(), 3);
        let first = &threads[0];
        assert_eq!(first.id, message_thread_id("a", "*42"));
        assert_eq!(first.remote_name, "Caller one");
        assert_eq!(first.last_message, "synthetic outgoing");
        assert_eq!(first.unread_count, 1);
        let history = db.get_messages(&first.id, None).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["one", "four"]
        );
        assert!(history
            .iter()
            .all(|row| row.thread_id == first.id && row.account_id == "a"));
        assert_eq!(db.get_messages(&first.id, Some(1)).unwrap()[0].id, "four");
        assert!(db.delete_message_thread("thread__42").is_err());
        assert!(db.mark_messages_read("thread:v2:1:é").is_err());
        db.mark_messages_read(&first.id).unwrap();
        for thread in db.get_message_threads().unwrap() {
            assert_eq!(thread.unread_count, u32::from(thread.id != first.id));
        }
        db.delete_message_thread(&first.id).unwrap();
        let remaining = db.get_message_threads().unwrap();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|thread| thread.unread_count == 1));
        assert_eq!(
            db.get_messages(&message_thread_id("b", "*42"), None)
                .unwrap()[0]
                .id,
            "two"
        );
        assert_eq!(
            db.get_messages(&message_thread_id("a", "#42"), None)
                .unwrap()[0]
                .id,
            "three"
        );
    }

    #[test]
    fn message_retry_claim_requires_exact_failed_outgoing_row_and_preserves_fast_responses() {
        let db = Database::open(&PathBuf::from(":memory:")).unwrap();
        let msg = outgoing_message("retry", "a", "42");
        db.store_outgoing_message(&msg).unwrap();
        let claim = || {
            db.claim_message_retry("retry", "a", "42", &msg.content)
                .unwrap()
        };
        assert!(!claim());
        db.update_message_status(&msg.id, "failed").unwrap();
        db.update_message_status(&msg.id, "sent").unwrap();
        for (id, account, number, content) in [
            ("missing", "a", "42", msg.content.as_str()),
            ("retry", "b", "42", &msg.content),
            ("retry", "a", "43", &msg.content),
            ("retry", "a", "42", "substituted"),
        ] {
            assert!(!db
                .claim_message_retry(id, account, number, content)
                .unwrap());
        }
        std::thread::scope(|scope| {
            let first = scope.spawn(claim);
            let second = scope.spawn(claim);
            assert_ne!(first.join().unwrap(), second.join().unwrap());
        });
        db.update_message_status(&msg.id, "failed").unwrap();
        assert!(claim());
        db.update_message_status(&msg.id, "delivered").unwrap();
        db.update_message_status(&msg.id, "sent").unwrap();
        assert!(!claim());
        let history = db.get_messages(&msg.thread_id, None).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, MessageStatus::Delivered);
        db.conn
            .lock()
            .execute(
                "UPDATE messages SET direction = 'incoming', status = 'failed' WHERE id = 'retry'",
                [],
            )
            .unwrap();
        assert!(!claim());
    }

    #[test]
    fn message_restart_releases_only_unfinished_local_dispatches() {
        let dir = unique_temp_dir("calltrix-message-restart");
        let path = dir.join("calltrix.db");
        let db = Database::open(&path).unwrap();
        let pending = outgoing_message("pending", "a", "42");
        db.store_outgoing_message(&pending).unwrap();
        db.store_outgoing_message(&outgoing_message("sent", "a", "42"))
            .unwrap();
        db.update_message_status("sent", "sent").unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        let history = db.get_messages(&pending.thread_id, None).unwrap();
        assert_eq!(history[0].status, MessageStatus::Failed);
        assert_eq!(history[1].status, MessageStatus::Sent);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn incoming_message_storage_quota_checks_count_and_utf8_bytes() {
        assert!(incoming_message_fits_storage_quota(0, 0, "hello".len()));
        assert!(!incoming_message_fits_storage_quota(
            MAX_STORED_INCOMING_MESSAGES_PER_ACCOUNT,
            0,
            1
        ));
        assert!(incoming_message_fits_storage_quota(
            1,
            MAX_STORED_INCOMING_MESSAGE_BYTES_PER_ACCOUNT - "🦀".len() as u64,
            "🦀".len()
        ));
        assert!(!incoming_message_fits_storage_quota(
            1,
            MAX_STORED_INCOMING_MESSAGE_BYTES_PER_ACCOUNT,
            1
        ));
    }

    #[test]
    fn operator_note_storage_quota_counts_utf8_bytes_and_overflow() {
        assert!(operator_note_body_fits_storage_quota(0, "hello".len()));
        assert!(operator_note_body_fits_storage_quota(
            MAX_STORED_OPERATOR_NOTE_BODY_BYTES - "🦀".len() as u64,
            "🦀".len()
        ));
        assert!(!operator_note_body_fits_storage_quota(
            MAX_STORED_OPERATOR_NOTE_BODY_BYTES,
            1
        ));
        assert!(!operator_note_body_fits_storage_quota(u64::MAX, 1));
    }

    fn operator_note_payload(due_at_utc: Option<&str>) -> OperatorNotePayload {
        OperatorNotePayload {
            body: "Synthetic operator note".to_string(),
            due_at_utc: due_at_utc.map(ToString::to_string),
            contact_id: Some("contact-1".to_string()),
            call_record_id: Some("call-record-1".to_string()),
            account_id: Some("account-1".to_string()),
            subject_name: Some("Synthetic Customer".to_string()),
            subject_number: Some("1002".to_string()),
        }
    }

    #[test]
    fn operator_note_lifecycle_summary_and_claim_are_consistent() {
        let dir = unique_temp_dir("calltrix-operator-notes");
        let db_path = dir.join("calltrix.db");
        let db = Database::open(&db_path).expect("open database");
        let created = db
            .create_operator_note(
                &operator_note_payload(Some("2026-07-20T08:00:00.000Z")),
                "2026-07-20T07:00:00.000Z",
            )
            .expect("create note");

        let before = db
            .get_operator_note_summary("2026-07-20T09:00:00.000Z")
            .expect("summary");
        assert_eq!(
            before,
            OperatorNoteSummary {
                open_count: 1,
                due_count: 1,
                completed_count: 0,
            }
        );

        let first_claim = db
            .claim_due_operator_reminders("2026-07-20T09:00:00.000Z")
            .expect("claim due");
        let second_claim = db
            .claim_due_operator_reminders("2026-07-20T09:01:00.000Z")
            .expect("claim due again");
        assert_eq!(first_claim.claimed_count, 1);
        assert_eq!(second_claim.claimed_count, 0);

        let completed = db
            .set_operator_note_completed(&created.id, true, "2026-07-20T09:05:00.000Z")
            .expect("complete note");
        assert!(completed.completed_at.is_some());
        let completed_again = db
            .set_operator_note_completed(&created.id, true, "2026-07-20T09:05:30.000Z")
            .expect("complete note idempotently");
        assert_eq!(completed_again.completed_at, completed.completed_at);
        assert_eq!(
            db.get_operator_note_summary("2026-07-20T09:05:30.000Z")
                .unwrap(),
            OperatorNoteSummary {
                open_count: 0,
                due_count: 0,
                completed_count: 1,
            }
        );
        let reopened = db
            .set_operator_note_completed(&created.id, false, "2026-07-20T09:06:00.000Z")
            .expect("reopen note");
        assert_eq!(
            reopened.notification_attempted_at.as_deref(),
            Some("2026-07-20T09:00:00.000Z"),
            "reopening must not duplicate an already-attempted reminder"
        );
        assert_eq!(
            db.claim_due_operator_reminders("2026-07-20T09:07:00.000Z")
                .unwrap()
                .claimed_count,
            0
        );

        let mut rescheduled_payload = operator_note_payload(Some("2026-07-20T10:00:00.000Z"));
        rescheduled_payload.body = "Updated synthetic note".to_string();
        rescheduled_payload.contact_id = Some("forged-contact".to_string());
        rescheduled_payload.call_record_id = Some("forged-call".to_string());
        rescheduled_payload.account_id = Some("forged-account".to_string());
        rescheduled_payload.subject_name = Some("Forged name".to_string());
        rescheduled_payload.subject_number = Some("9999".to_string());
        let rescheduled = db
            .update_operator_note(
                &created.id,
                &rescheduled_payload,
                "2026-07-20T09:10:00.000Z",
            )
            .expect("reschedule note");
        assert!(rescheduled.notification_attempted_at.is_none());
        assert_eq!(rescheduled.contact_id, created.contact_id);
        assert_eq!(rescheduled.call_record_id, created.call_record_id);
        assert_eq!(rescheduled.account_id, created.account_id);
        assert_eq!(rescheduled.subject_name, created.subject_name);
        assert_eq!(rescheduled.subject_number, created.subject_number);
        assert_eq!(
            db.claim_due_operator_reminders("2026-07-20T10:01:00.000Z")
                .unwrap()
                .claimed_count,
            1
        );

        db.delete_operator_note(&created.id).expect("delete note");
        assert!(db
            .list_operator_notes(OperatorNoteFilter::All, 500)
            .unwrap()
            .is_empty());

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn operator_note_context_is_canonicalized_from_durable_records() {
        let dir = unique_temp_dir("calltrix-operator-note-canonical-context");
        let db_path = dir.join("calltrix.db");
        let db = Database::open(&db_path).expect("open database");
        {
            let conn = db.conn.lock();
            conn.execute(
                "INSERT INTO contacts (id, name, number, phone, mobile)
                 VALUES ('contact-1', 'Canonical Contact', '1002', '', '')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO call_history (
                    id, remote_name, remote_number, started_at, account_id
                 ) VALUES (
                    'call-record-1', 'Historical Caller', '1003',
                    '2026-07-20T06:00:00.000Z', 'account-1'
                 )",
                [],
            )
            .unwrap();
        }

        let canonical = db
            .canonicalize_operator_note_context(&OperatorNoteContext {
                contact_id: Some("contact-1".to_string()),
                call_record_id: Some("call-record-1".to_string()),
                account_id: Some("account-1".to_string()),
                subject_name: Some("Renderer supplied".to_string()),
                subject_number: Some("9999".to_string()),
            })
            .expect("canonical context");
        assert_eq!(canonical.subject_name.as_deref(), Some("Historical Caller"));
        assert_eq!(canonical.subject_number.as_deref(), Some("1003"));
        assert_eq!(canonical.account_id.as_deref(), Some("account-1"));

        let missing_contact = db.canonicalize_operator_note_context(&OperatorNoteContext {
            contact_id: Some("missing-contact".to_string()),
            ..OperatorNoteContext::default()
        });
        assert!(matches!(missing_contact, Err(AppError::NotFound(_))));

        let mismatched_account = db.canonicalize_operator_note_context(&OperatorNoteContext {
            call_record_id: Some("call-record-1".to_string()),
            account_id: Some("other-account".to_string()),
            ..OperatorNoteContext::default()
        });
        assert!(matches!(
            mismatched_account,
            Err(AppError::InvalidArgument(_))
        ));

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn operator_note_context_survives_related_record_deletion() {
        let dir = unique_temp_dir("calltrix-operator-note-retention");
        let db_path = dir.join("calltrix.db");
        let db = Database::open(&db_path).expect("open database");
        let note = db
            .create_operator_note(&operator_note_payload(None), "2026-07-20T07:00:00.000Z")
            .expect("create note");
        {
            let conn = db.conn.lock();
            conn.execute(
                "INSERT INTO contacts (id, name) VALUES ('contact-1', 'Synthetic')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO call_history (
                    id, started_at, account_id
                 ) VALUES ('call-record-1', '2026-07-20T06:00:00.000Z', 'account-1')",
                [],
            )
            .unwrap();
        }

        db.delete_contact("contact-1").unwrap();
        db.delete_call_record("call-record-1").unwrap();

        let notes = db
            .list_operator_notes(OperatorNoteFilter::All, 500)
            .unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, note.id);
        assert_eq!(notes[0].subject_number.as_deref(), Some("1002"));

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_due_claims_attempt_each_reminder_once() {
        let dir = unique_temp_dir("calltrix-operator-note-claim");
        let db_path = dir.join("calltrix.db");
        let db = std::sync::Arc::new(Database::open(&db_path).expect("open database"));
        db.create_operator_note(
            &operator_note_payload(Some("2026-07-20T08:00:00.000Z")),
            "2026-07-20T07:00:00.000Z",
        )
        .unwrap();

        let workers: Vec<_> = (0..4)
            .map(|_| {
                let db = std::sync::Arc::clone(&db);
                std::thread::spawn(move || {
                    db.claim_due_operator_reminders("2026-07-20T09:00:00.000Z")
                        .unwrap()
                        .claimed_count
                })
            })
            .collect();
        let total_claimed: u32 = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum();
        assert_eq!(total_claimed, 1);

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn operator_note_count_quota_matches_list_accessibility_cap() {
        let dir = unique_temp_dir("calltrix-operator-note-quota");
        let db_path = dir.join("calltrix.db");
        let db = Database::open(&db_path).expect("open database");
        {
            let mut conn = db.conn.lock();
            let transaction = conn.transaction().unwrap();
            for index in 0..MAX_STORED_OPERATOR_NOTES {
                transaction
                    .execute(
                        "INSERT INTO operator_notes (
                            id, body, created_at, updated_at
                         ) VALUES (?1, 'synthetic', ?2, ?2)",
                        params![format!("note-{index}"), "2026-07-20T07:00:00.000Z"],
                    )
                    .unwrap();
            }
            transaction.commit().unwrap();
        }

        assert_eq!(
            db.list_operator_notes(
                OperatorNoteFilter::All,
                u32::try_from(MAX_STORED_OPERATOR_NOTES).unwrap()
            )
            .unwrap()
            .len() as u64,
            MAX_STORED_OPERATOR_NOTES
        );
        let error = db
            .create_operator_note(&operator_note_payload(None), "2026-07-20T08:00:00.000Z")
            .err()
            .expect("quota must reject another note");
        assert!(matches!(error, AppError::InvalidArgument(_)));

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod my_day_tests {
    use super::*;
    use jiff::{tz::TimeZone, Timestamp};

    const DAY_MS: i64 = 86_400_000;

    fn period() -> Period {
        let start_ms = crate::timestamps::parse("2030-06-15T00:00:00Z")
            .unwrap()
            .as_millisecond();
        Period {
            previous_start_ms: start_ms - DAY_MS,
            start_ms,
            end_ms: start_ms + DAY_MS,
            as_of_ms: start_ms + DAY_MS / 2,
            refresh_at_ms: start_ms + DAY_MS,
        }
    }

    #[test]
    fn my_day_sessions_clip_to_the_period_and_only_the_current_process_is_live() {
        let db = Database::open(&":memory:".into()).unwrap();
        let mut period = period();
        let start = period.start_ms;
        let slot = |id: &str, account: &str, from: i64, to: i64| RegistrationInterval {
            id: id.into(),
            account_id: account.into(),
            start_ms: start + from,
            end_ms: start + to,
        };
        db.save_my_day_sessions(
            &[
                slot("a-live", "a", 500, 1_000),
                slot("b", "b", 50, 100),
                slot("a-early", "a", -200, 100),
                slot("a-zero", "a", 150, 150),
                slot("prior", "a", -200, 0),
            ],
            start - DAY_MS,
        )
        .unwrap();
        db.save_my_day_sessions(
            &[
                slot("a-live", "a", 500, DAY_MS / 2),
                slot("a-live", "a", 500, 1_100),
            ],
            start - DAY_MS,
        )
        .unwrap();

        let live = db
            .my_day_summary(Some("a"), &period, Some("a-live"))
            .unwrap();
        assert_eq!(live.sessions.len(), 2);
        assert_eq!(live.sessions[0].start_ms, start);
        assert_eq!(live.sessions[0].end_ms, Some(start + 100));
        assert_eq!(live.sessions[1].start_ms, start + 500);
        assert_eq!(live.sessions[1].end_ms, None);
        let restarted = db.my_day_summary(None, &period, None).unwrap();
        assert_eq!(restarted.sessions.len(), 3);
        assert_eq!(restarted.sessions[2].end_ms, Some(period.as_of_ms));
        period.end_ms = start + 1_000;
        let past = db
            .my_day_summary(Some("a"), &period, Some("a-live"))
            .unwrap();
        assert_eq!(past.sessions[1].end_ms, Some(period.end_ms));
        db.save_my_day_sessions(&[], period.as_of_ms + 1).unwrap();
        assert!(db
            .my_day_summary(None, &period, None)
            .unwrap()
            .sessions
            .is_empty());
    }

    #[test]
    fn my_day_counts_unpaged_history_and_only_reminders_in_scope() {
        let db = Database::open(&":memory:".into()).unwrap();
        let period = period();
        db.conn.lock().execute_batch(
            "WITH RECURSIVE numbers(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM numbers WHERE x < 105)
             INSERT INTO call_history(id, account_id, call_type, started_at, duration_secs)
                SELECT x, 'a', 'incoming', '2030-06-15T04:00:00+04:00', 2 FROM numbers;
             INSERT INTO call_history(id, account_id, call_type, started_at, duration_secs) VALUES
                ('other', 'b', 'incoming', '2030-06-15T00:00:00Z', 10),
                ('legacy', '', 'incoming', '2030-06-15T00:00:00Z', 20),
                ('previous', 'a', 'incoming', '2030-06-14T23:59:59.999999Z', 5),
                ('previous-start', 'a', 'declined', '2030-06-14T00:00:00Z', 0),
                ('too-early', 'a', 'incoming', '2030-06-13T23:59:59.999999Z', 5),
                ('future', 'a', 'incoming', '2030-06-15T12:00:00.001Z', 5),
                ('next-day', 'a', 'incoming', '2030-06-16T00:00:00Z', 5),
                ('missed', 'a', 'missed', '2030-06-15T02:00:00+02:00', 0),
                ('declined', 'a', 'declined', '2030-06-15T00:00:00Z', 0),
                ('attempt', 'a', 'outgoing', '2030-06-15T00:00:00Z', 0),
                ('connected', 'a', 'outgoing', '2030-06-15T00:00:00Z', 14);
             INSERT INTO operator_notes(id,account_id,body,created_at,updated_at,due_at_utc,completed_at) VALUES
                ('due','a','private','t','t','2030-06-15T12:00:00.000Z',NULL),
                ('done','a','private','t','t','2030-06-15T00:00:00.000Z','done'),
                ('later','a','private','t','t','2030-06-15T13:00:00.000Z',NULL),
                ('next','a','private','t','t','2030-06-16T00:00:00.000Z',NULL),
                ('other','b','private','t','t','2030-06-15T01:00:00.000Z',NULL),
                ('unassigned',NULL,'private','t','t','2030-06-15T01:00:00.000Z',NULL);"
        ).unwrap();
        let day = db.my_day_summary(Some("a"), &period, None).unwrap();
        let calls = &day.calls;
        assert_eq!((calls.answered, calls.missed, calls.declined), (105, 1, 1));
        assert_eq!((calls.outgoing, calls.connected), (2, 1));
        assert_eq!((calls.talk_secs, calls.longest_secs), (224, 14));
        assert_eq!(
            (
                calls.manual_answers,
                calls.auto_answers,
                calls.timed_answers
            ),
            (0, 0, 0)
        );
        assert_eq!(calls.median_answer_ms, None);
        assert_eq!(
            (day.previous_calls.answered, day.previous_calls.declined),
            (1, 1)
        );
        let hour = Timestamp::from_millisecond(period.start_ms)
            .unwrap()
            .to_zoned(TimeZone::system())
            .hour();
        assert_eq!(day.hourly[hour as usize], 109);
        assert_eq!(day.hourly.iter().sum::<u32>(), 109);
        assert_eq!(
            (
                day.reminders.scheduled,
                day.reminders.completed,
                day.reminders.overdue
            ),
            (3, 1, 1)
        );
        assert_eq!(day.reminders.next_due_ms, Some(period.as_of_ms + 3_600_000));
        let all = db.my_day_summary(None, &period, None).unwrap();
        assert_eq!(all.calls.answered, 107);
        assert_eq!(all.reminders.scheduled, 5);
        assert!(!serde_json::to_string(&all).unwrap().contains("private"));
    }

    #[test]
    fn my_day_times_only_manual_answers_from_recovered_reports_and_follows_deletion() {
        let db = Database::open(&":memory:".into()).unwrap();
        let period = period();
        let add =
            |source: Option<CallActionSource>, direction: CallDirection, connected_at: &str| {
                let mut report: CompletedCallReport = serde_json::from_str(include_str!(
                    "../../tests/contract/completed_call_report.json"
                ))
                .unwrap();
                report.report_id = Uuid::new_v4();
                report.started_at = "2030-06-15T11:59:40Z".into();
                report.evidence.answer_source = source;
                report.evidence.connected_at = Some(connected_at.into());
                report.direction = direction;
                let mut record: CallRecord =
                    serde_json::from_str(include_str!("../../tests/contract/call_record.json"))
                        .unwrap();
                record.id = report.report_id.to_string();
                record.started_at = report.started_at.clone();
                record.duration_secs = 0;
                record.call_type = match report.direction {
                    CallDirection::Incoming => CallHistoryType::Incoming,
                    CallDirection::Outgoing => CallHistoryType::Outgoing,
                };
                db.stage_call_history(&record, Some(&report)).unwrap();
                record.id
            };
        use CallActionSource::{AutoAnswer, Hotkey, IncomingWindow, MainWindow};
        use CallDirection::{Incoming, Outgoing};
        let first = add(Some(MainWindow), Incoming, "2030-06-15T11:59:50Z");
        add(Some(Hotkey), Incoming, "2030-06-15T11:59:50.000001Z");
        add(Some(IncomingWindow), Incoming, "2030-06-15T11:59:58Z");
        add(Some(IncomingWindow), Incoming, "2030-06-15T11:59:39Z");
        add(Some(AutoAnswer), Incoming, "2030-06-15T11:59:41Z");
        add(None, Incoming, "2030-06-15T11:59:42Z");
        add(None, Outgoing, "2030-06-15T11:59:41Z");
        assert_eq!(db.replay_pending_history().unwrap(), 7);
        let calls = db.my_day_summary(None, &period, None).unwrap().calls;
        assert_eq!(
            (calls.answered, calls.manual_answers, calls.auto_answers),
            (6, 4, 1)
        );
        assert_eq!((calls.timed_answers, calls.within_ten_secs), (3, 1));
        assert_eq!(calls.median_answer_ms, Some(10_000));
        assert_eq!((calls.outgoing, calls.connected), (1, 1));
        db.delete_call_record(&first).unwrap();
        let after = db.my_day_summary(None, &period, None).unwrap().calls;
        assert_eq!((after.timed_answers, after.within_ten_secs), (2, 0));
        assert_eq!(after.median_answer_ms, Some(14_000));
        db.clear_call_history().unwrap();
        assert_eq!(
            db.my_day_summary(None, &period, None)
                .unwrap()
                .calls
                .median_answer_ms,
            None
        );
    }
}

#[cfg(test)]
mod history_recovery_tests {
    use super::*;
    fn record() -> CallRecord {
        serde_json::from_str(include_str!("../../tests/contract/call_record.json")).unwrap()
    }

    #[test]
    fn stored_v1_call_report_remains_readable_without_inventing_action_sources_or_rtp_phases() {
        let mut previous: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        previous["schemaVersion"] = serde_json::json!(1);
        let fields = previous.as_object_mut().unwrap();
        for key in [
            "answerSource",
            "endSource",
            "furthestStage",
            "rtpPhases",
            "rtpStartup",
        ] {
            fields.remove(key);
        }
        let db = Database::open(&":memory:".into()).unwrap();
        let mut call = record();
        call.id = previous["reportId"].as_str().unwrap().into();
        Database::insert_history(&db.conn.lock(), &call, Some(&previous.to_string())).unwrap();

        let stored = db.completed_call_report(&call.id).unwrap().unwrap();
        assert_eq!(serde_json::to_value(stored).unwrap(), previous);
    }

    #[test]
    fn stored_v2_without_startup_remains_readable_without_synthetic_timings() {
        let mut previous: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        assert!(previous
            .as_object_mut()
            .unwrap()
            .remove("rtpStartup")
            .is_some());
        let db = Database::open(&":memory:".into()).unwrap();
        let mut call = record();
        call.id = previous["reportId"].as_str().unwrap().into();
        Database::insert_history(&db.conn.lock(), &call, Some(&previous.to_string())).unwrap();
        let stored = db.completed_call_report(&call.id).unwrap().unwrap();
        assert!(stored.evidence.rtp_startup.is_none());
        assert_eq!(serde_json::to_value(stored).unwrap(), previous);
    }

    #[tokio::test]
    async fn history_worker_recovers_a_staged_report_after_sqlite_resumes_without_restart() {
        let path =
            std::env::temp_dir().join(format!("calltrix-report-recovery-{}.db", Uuid::new_v4()));
        let db = std::sync::Arc::new(Database::open(&path).unwrap());
        let report: CompletedCallReport = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        let mut call = record();
        call.id = report.report_id.to_string();
        db.stage_call_history(&call, Some(&report)).unwrap();
        db.conn.lock().execute_batch("CREATE TRIGGER block_history BEFORE INSERT ON call_history BEGIN SELECT RAISE(ABORT,'temporary failure'); END;").unwrap();
        assert!(db.commit_pending_history(&call.id).is_err());
        let (sent, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        let writer =
            crate::call_history::HistoryWriter::start(db.clone(), Uuid::new_v4(), move || {
                let _ = sent.send(());
            });
        db.conn
            .lock()
            .execute_batch("DROP TRIGGER block_history")
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(12), notifications.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(db.completed_call_report(&call.id).unwrap(), Some(report));
        assert_eq!(db.replay_pending_history().unwrap(), 0);
        writer.shutdown();
        drop(writer);
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn completed_call_report_is_atomic_with_history_across_restart_deletion_and_clear() {
        let path = std::env::temp_dir().join(format!("calltrix-reports-{}.db", Uuid::new_v4()));
        let mut report: CompletedCallReport = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        let mut call = record();
        call.id = report.report_id.to_string();
        let legacy = record();
        {
            let db = Database::open(&path).unwrap();
            db.stage_call_history(&legacy, None).unwrap();
            db.stage_call_history(&call, Some(&report)).unwrap();
            assert!(db.completed_call_report(&call.id).unwrap().is_none());
            // A duplicate with different evidence must not replace the original.
            let mut late = report.clone();
            late.evidence.end_reason = CallEndReason::Unknown;
            db.stage_call_history(&call, Some(&late)).unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert!(db.completed_call_report(&legacy.id).unwrap().is_none());
        assert_eq!(
            db.completed_call_report(&call.id).unwrap(),
            Some(report.clone())
        );
        assert_eq!(db.get_call_history(None).unwrap().len(), 2);
        db.delete_call_record(&call.id).unwrap();
        assert!(db.completed_call_report(&call.id).unwrap().is_none());
        report.report_id = Uuid::new_v4();
        call.id = report.report_id.to_string();
        db.stage_call_history(&call, Some(&report)).unwrap();
        assert!(db.commit_pending_history(&call.id).unwrap());
        db.clear_call_history().unwrap();
        assert!(db.completed_call_report(&call.id).unwrap().is_none());
        assert_eq!(db.replay_pending_history().unwrap(), 0);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reports_cannot_be_attached_to_another_call_or_populated_from_legacy_history() {
        let path =
            std::env::temp_dir().join(format!("calltrix-report-mismatch-{}.db", Uuid::new_v4()));
        let db = Database::open(&path).unwrap();
        let report: CompletedCallReport = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        let mut call = record();
        call.id = Uuid::new_v4().to_string();
        db.stage_call_history(&call, Some(&report)).unwrap();
        assert!(db.commit_pending_history(&call.id).unwrap());
        assert!(db.completed_call_report(&call.id).unwrap().is_none());
        assert_eq!(db.get_call_history(None).unwrap().len(), 1);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn pending_history_survives_restart_and_replays_exactly_once() {
        let path = std::env::temp_dir().join(format!("calltrix-pending-{}.db", Uuid::new_v4()));
        {
            let db = Database::open(&path).unwrap();
            db.stage_call_history(&record(), None).unwrap();
            db.stage_call_history(&record(), None).unwrap();
            assert!(db.get_call_history(None).unwrap().is_empty());
        }
        {
            let db = Database::open(&path).unwrap();
            assert_eq!(db.get_call_history(None).unwrap().len(), 1);
            assert_eq!(db.replay_pending_history().unwrap(), 0);
            db.add_call_record(&record()).unwrap();
            assert_eq!(db.get_call_history(None).unwrap().len(), 1);
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn failed_commit_preserves_pending_record_and_user_deletion_prevents_replay() {
        let path =
            std::env::temp_dir().join(format!("calltrix-history-failure-{}.db", Uuid::new_v4()));
        let db = Database::open(&path).unwrap();
        let record = record();
        db.stage_call_history(&record, None).unwrap();
        db.conn.lock().execute_batch("CREATE TRIGGER fail_history BEFORE INSERT ON call_history BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;").unwrap();
        assert!(db.commit_pending_history(&record.id).is_err());
        let count: i64 = db
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM pending_call_history", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
        db.conn
            .lock()
            .execute_batch("DROP TRIGGER fail_history")
            .unwrap();
        db.delete_call_record(&record.id).unwrap();
        assert_eq!(db.replay_pending_history().unwrap(), 0);
        db.stage_call_history(&record, None).unwrap();
        db.clear_call_history().unwrap();
        assert!(!db.commit_pending_history(&record.id).unwrap());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn pending_history_is_bounded_and_declined_is_preserved() {
        let path =
            std::env::temp_dir().join(format!("calltrix-history-bounds-{}.db", Uuid::new_v4()));
        let db = Database::open(&path).unwrap();
        let mut record = record();
        record.remote_name = "x".repeat(65537);
        assert!(db.stage_call_history(&record, None).is_err());
        record.remote_name = "Synthetic".into();
        record.call_type = CallHistoryType::Declined;
        db.stage_call_history(&record, None).unwrap();
        db.commit_pending_history(&record.id).unwrap();
        assert_eq!(
            db.get_call_history(None).unwrap()[0].call_type,
            CallHistoryType::Declined
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}
