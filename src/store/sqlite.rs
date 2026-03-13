use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

use crate::models::event::{Event, EventType};
use crate::models::session::{Session, SessionStatus};

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory: {}", parent.display()))?;
        }
        let conn = Connection::open(path)?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&default_db_path()?)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                id          TEXT PRIMARY KEY,
                session_id  TEXT NOT NULL,
                timestamp   TEXT NOT NULL,
                event_type  TEXT NOT NULL,
                tool_name   TEXT,
                cwd         TEXT,
                raw_payload TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_events_session
                ON events(session_id);
            CREATE INDEX IF NOT EXISTS idx_events_timestamp
                ON events(timestamp);

            CREATE TABLE IF NOT EXISTS sessions (
                session_id TEXT PRIMARY KEY,
                repo_path  TEXT,
                started_at TEXT NOT NULL,
                ended_at   TEXT,
                status     TEXT NOT NULL DEFAULT 'running'
            );",
        )?;
        Ok(())
    }

    // -- writes --

    pub fn insert_event(&self, event: &Event) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO events
                (id, session_id, timestamp, event_type, tool_name, cwd, raw_payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.id,
                event.session_id,
                event.timestamp.to_rfc3339(),
                event.event_type.as_str(),
                event.tool_name,
                event.cwd,
                event.raw_payload.as_ref().map(|v| v.to_string()),
            ],
        )?;
        Ok(())
    }

    pub fn upsert_session(
        &self,
        session_id: &str,
        repo_path: Option<&str>,
        event_type: &EventType,
        timestamp: &DateTime<Utc>,
    ) -> Result<()> {
        match event_type {
            EventType::SessionStart => {
                self.conn.execute(
                    "INSERT OR REPLACE INTO sessions
                        (session_id, repo_path, started_at, status)
                     VALUES (?1, ?2, ?3, 'running')",
                    params![session_id, repo_path, timestamp.to_rfc3339()],
                )?;
            }
            EventType::SessionEnd => {
                self.conn.execute(
                    "UPDATE sessions SET ended_at = ?1, status = 'finished'
                     WHERE session_id = ?2",
                    params![timestamp.to_rfc3339(), session_id],
                )?;
            }
            _ => {
                // Ensure session row exists even if we missed SessionStart
                self.conn.execute(
                    "INSERT OR IGNORE INTO sessions
                        (session_id, repo_path, started_at, status)
                     VALUES (?1, ?2, ?3, 'running')",
                    params![session_id, repo_path, timestamp.to_rfc3339()],
                )?;
            }
        }
        Ok(())
    }

    // -- reads --

    pub fn list_sessions(&self) -> Result<Vec<Session>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.session_id, s.repo_path, s.started_at, s.ended_at, s.status,
                    (SELECT COUNT(*) FROM events e
                     WHERE e.session_id = s.session_id
                       AND e.event_type IN ('PreToolUse', 'PostToolUse')),
                    (SELECT COUNT(*) FROM events e
                     WHERE e.session_id = s.session_id)
             FROM sessions s
             ORDER BY s.started_at DESC",
        )?;
        let rows = stmt
            .query_map([], |row| row_to_session(row))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Find sessions matching an exact ID or prefix. Returns all matches
    /// so the caller can handle ambiguity.
    pub fn find_sessions(&self, session_id: &str) -> Result<Vec<Session>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.session_id, s.repo_path, s.started_at, s.ended_at, s.status,
                    (SELECT COUNT(*) FROM events e
                     WHERE e.session_id = s.session_id
                       AND e.event_type IN ('PreToolUse', 'PostToolUse')),
                    (SELECT COUNT(*) FROM events e
                     WHERE e.session_id = s.session_id)
             FROM sessions s
             WHERE s.session_id = ?1 OR s.session_id LIKE ?2
             ORDER BY s.started_at DESC",
        )?;
        let prefix = format!("{session_id}%");
        let rows = stmt
            .query_map(params![session_id, prefix], |row| row_to_session(row))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_active_sessions(&self) -> Result<Vec<Session>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.session_id, s.repo_path, s.started_at, s.ended_at, s.status,
                    (SELECT COUNT(*) FROM events e
                     WHERE e.session_id = s.session_id
                       AND e.event_type IN ('PreToolUse', 'PostToolUse')),
                    (SELECT COUNT(*) FROM events e
                     WHERE e.session_id = s.session_id)
             FROM sessions s
             WHERE s.status = 'running'
             ORDER BY s.started_at DESC",
        )?;
        let rows = stmt
            .query_map([], |row| row_to_session(row))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_events_for_session(&self, session_id: &str) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, timestamp, event_type, tool_name, cwd, raw_payload
             FROM events
             WHERE session_id = ?1
             ORDER BY timestamp ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id], |row| row_to_event(row))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_recent_events(&self, limit: usize) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, timestamp, event_type, tool_name, cwd, raw_payload
             FROM events
             ORDER BY timestamp DESC
             LIMIT ?1",
        )?;
        let mut rows: Vec<Event> = stmt
            .query_map(params![limit as i64], |row| row_to_event(row))?
            .collect::<Result<Vec<_>, _>>()?;
        rows.reverse(); // chronological order
        Ok(rows)
    }
}

// -- row mappers --

fn row_to_session(row: &rusqlite::Row) -> rusqlite::Result<Session> {
    Ok(Session {
        session_id: row.get(0)?,
        repo_path: row.get(1)?,
        started_at: parse_dt(&row.get::<_, String>(2)?),
        ended_at: row.get::<_, Option<String>>(3)?.map(|s| parse_dt(&s)),
        status: row
            .get::<_, String>(4)?
            .parse()
            .unwrap_or(SessionStatus::Running),
        tool_call_count: row.get(5)?,
        event_count: row.get(6)?,
    })
}

fn row_to_event(row: &rusqlite::Row) -> rusqlite::Result<Event> {
    Ok(Event {
        id: row.get(0)?,
        session_id: row.get(1)?,
        timestamp: parse_dt(&row.get::<_, String>(2)?),
        event_type: row
            .get::<_, String>(3)?
            .parse()
            .unwrap_or(EventType::Stop),
        tool_name: row.get(4)?,
        cwd: row.get(5)?,
        raw_payload: row
            .get::<_, Option<String>>(6)?
            .and_then(|s| serde_json::from_str(&s).ok()),
    })
}

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn default_db_path() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME environment variable not set")?;
    Ok(PathBuf::from(home).join(".agentops").join("data.db"))
}
