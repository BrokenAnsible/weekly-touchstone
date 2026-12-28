//! An insert-only event log in SQLite. Nothing is ever updated or deleted.

pub mod jobs;

use std::fmt;
use std::path::Path;
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::{Connection, ErrorCode, Row, params};
use serde_json::Value;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
  seq            INTEGER PRIMARY KEY AUTOINCREMENT,
  stream_id      TEXT    NOT NULL,
  version        INTEGER NOT NULL,
  type           TEXT    NOT NULL,
  schema_version INTEGER NOT NULL,
  at             TEXT    NOT NULL,
  payload        TEXT    NOT NULL,
  UNIQUE (stream_id, version)
);
CREATE INDEX IF NOT EXISTS events_by_type ON events (type, seq);
CREATE TRIGGER IF NOT EXISTS events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events are insert-only'); END;
CREATE TRIGGER IF NOT EXISTS events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events are insert-only'); END;
";

const COLUMNS: &str = "seq, stream_id, version, type, schema_version, at, payload";

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// Position in the whole log.
    pub seq: i64,
    /// The one recording, job or screenshot this is about.
    pub stream: String,
    /// Position within the stream: 1, 2, 3...
    pub version: i64,
    pub kind: String,
    pub schema_version: i64,
    /// When it was written, in UTC.
    pub at: String,
    pub payload: Value,
}

#[derive(Debug)]
pub enum LogError {
    /// Someone else added to this stream first.
    Conflict,
    Sqlite(rusqlite::Error),
}

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => write!(f, "another writer changed this first"),
            Self::Sqlite(error) => write!(f, "event log: {error}"),
        }
    }
}

impl std::error::Error for LogError {}

impl From<rusqlite::Error> for LogError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error() {
            // The only constraint a well-formed insert can break is (stream_id, version).
            Some(e) if e.code == ErrorCode::ConstraintViolation => Self::Conflict,
            _ => Self::Sqlite(error),
        }
    }
}

pub type Result<T> = std::result::Result<T, LogError>;

pub struct EventLog {
    db: Connection,
}

impl EventLog {
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // Marks must survive a power cut, not just a crash.
        db.pragma_update(None, "synchronous", "FULL")?;
        // Without this, INSERT OR REPLACE could slip past the delete trigger.
        db.pragma_update(None, "recursive_triggers", true)?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    /// Adds an event after version `after` of the stream (0 for a new stream) and
    /// returns its version. Fails with `Conflict` if the stream has moved on.
    pub fn append(&self, stream: &str, after: i64, kind: &str, payload: &Value) -> Result<i64> {
        let version = after + 1;
        self.db.execute(
            "INSERT INTO events (stream_id, version, type, schema_version, at, payload)
             VALUES (?1, ?2, ?3, 1, ?4, ?5)",
            params![
                stream,
                version,
                kind,
                Timestamp::now().to_string(),
                payload.to_string()
            ],
        )?;
        Ok(version)
    }

    /// Every event in one stream, oldest first.
    pub fn stream(&self, stream: &str) -> Result<Vec<Event>> {
        self.query("stream_id = ?1 ORDER BY version", stream)
    }

    /// Every event of one type, oldest first.
    pub fn of_type(&self, kind: &str) -> Result<Vec<Event>> {
        self.query("type = ?1 ORDER BY seq", kind)
    }

    /// The newest `count` events, oldest first.
    pub fn recent(&self, count: u32) -> Result<Vec<Event>> {
        self.query(
            "seq > (SELECT COALESCE(MAX(seq), 0) FROM events) - ?1 ORDER BY seq",
            count,
        )
    }

    fn query(&self, filter: &str, value: impl rusqlite::ToSql) -> Result<Vec<Event>> {
        let sql = format!("SELECT {COLUMNS} FROM events WHERE {filter}");
        let mut statement = self.db.prepare_cached(&sql)?;
        let events = statement.query_map([value], read_event)?;
        Ok(events.collect::<rusqlite::Result<_>>()?)
    }
}

fn read_event(row: &Row<'_>) -> rusqlite::Result<Event> {
    let payload: String = row.get(6)?;
    Ok(Event {
        seq: row.get(0)?,
        stream: row.get(1)?,
        version: row.get(2)?,
        kind: row.get(3)?,
        schema_version: row.get(4)?,
        at: row.get(5)?,
        payload: serde_json::from_str(&payload).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, error.into())
        })?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_come_back_in_order() {
        let log = EventLog::in_memory().unwrap();
        let v = log.append("a", 0, "one", &json!({"n": 1})).unwrap();
        log.append("b", 0, "other", &json!({})).unwrap();
        log.append("a", v, "two", &json!({"n": 2})).unwrap();

        let events = log.stream("a").unwrap();
        let kinds: Vec<_> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["one", "two"]);
        assert_eq!(events[1].payload, json!({"n": 2}));
        assert_eq!(log.recent(2).unwrap().len(), 2);
    }

    #[test]
    fn a_stale_writer_is_rejected() {
        let log = EventLog::in_memory().unwrap();
        log.append("a", 0, "first", &json!({})).unwrap();
        let second = log.append("a", 0, "also first", &json!({}));
        assert!(matches!(second, Err(LogError::Conflict)));
    }

    #[test]
    fn nothing_can_be_changed() {
        let log = EventLog::in_memory().unwrap();
        log.append("a", 0, "one", &json!({})).unwrap();
        for sql in [
            "UPDATE events SET type = 'x'",
            "DELETE FROM events",
            "INSERT OR REPLACE INTO events VALUES (1, 'a', 1, 'x', 1, '', '{}')",
        ] {
            assert!(log.db.execute(sql, []).is_err(), "allowed: {sql}");
        }
        assert_eq!(log.stream("a").unwrap()[0].kind, "one");
    }
}
