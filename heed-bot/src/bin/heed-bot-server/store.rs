//! Meetings the server's bots joined and their transcript segments, in
//! SQLite.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MeetingRow {
    pub id: i64,
    pub platform: String,
    pub native_meeting_id: String,
    pub status: String,
    /// Why the bot left or failed.
    pub reason: Option<String>,
    pub created_at: i64,
    pub ended_at: Option<i64>,
}

/// A stretch of transcript, in Vexa's shape.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Segment {
    pub speaker: Option<String>,
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// Always true: a segment is written once, when its chunk is done.
    pub completed: bool,
}

/// Statuses a meeting can't leave.
pub const FINAL: [&str; 2] = ["completed", "failed"];

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS meetings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                platform TEXT NOT NULL,
                native_meeting_id TEXT NOT NULL,
                meeting_url TEXT NOT NULL,
                bot_name TEXT NOT NULL,
                status TEXT NOT NULL,
                reason TEXT,
                created_at INTEGER NOT NULL,
                ended_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS meetings_by_target
                ON meetings(platform, native_meeting_id, id);
            CREATE TABLE IF NOT EXISTS segments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                meeting_id INTEGER NOT NULL,
                start REAL NOT NULL,
                end REAL NOT NULL,
                speaker TEXT,
                text TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS segments_by_meeting ON segments(meeting_id, start);",
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or_default()
    }

    pub fn create(
        &self,
        platform: &str,
        native_id: &str,
        url: &str,
        bot_name: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO meetings (platform, native_meeting_id, meeting_url, bot_name, status, created_at)
             VALUES (?1, ?2, ?3, ?4, 'requested', ?5)",
            params![platform, native_id, url, bot_name, Self::now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn set_status(&self, id: i64, status: &str, reason: Option<&str>) -> Result<()> {
        let ended = FINAL.contains(&status).then(Self::now);
        self.conn.lock().unwrap().execute(
            "UPDATE meetings SET status = ?2, reason = coalesce(?3, reason),
                 ended_at = coalesce(?4, ended_at)
             WHERE id = ?1",
            params![id, status, reason, ended],
        )?;
        Ok(())
    }

    /// The most recent meeting for this platform and id.
    pub fn latest(&self, platform: &str, native_id: &str) -> Result<Option<MeetingRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT id, platform, native_meeting_id, status, reason, created_at, ended_at
                 FROM meetings WHERE platform = ?1 AND native_meeting_id = ?2
                 ORDER BY id DESC LIMIT 1",
                params![platform, native_id],
                |row| {
                    Ok(MeetingRow {
                        id: row.get(0)?,
                        platform: row.get(1)?,
                        native_meeting_id: row.get(2)?,
                        status: row.get(3)?,
                        reason: row.get(4)?,
                        created_at: row.get(5)?,
                        ended_at: row.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn add_segments(&self, meeting_id: i64, segments: &[Segment]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for s in segments {
            tx.execute(
                "INSERT INTO segments (meeting_id, start, end, speaker, text) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![meeting_id, s.start, s.end, s.speaker, s.text],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn segments(&self, meeting_id: i64) -> Result<Vec<Segment>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT speaker, text, start, end FROM segments WHERE meeting_id = ?1 ORDER BY start, id",
        )?;
        let rows = stmt
            .query_map([meeting_id], |row| {
                Ok(Segment {
                    speaker: row.get(0)?,
                    text: row.get(1)?,
                    start: row.get(2)?,
                    end: row.get(3)?,
                    completed: true,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Meetings a previous run left unfinished: their bots died with it.
    pub fn fail_unfinished(&self) -> Result<usize> {
        Ok(self.conn.lock().unwrap().execute(
            "UPDATE meetings SET status = 'failed', reason = 'server_restarted', ended_at = ?1
             WHERE status NOT IN ('completed', 'failed')",
            [Self::now()],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_latest_meeting_and_its_segments() {
        let store = Store::in_memory().unwrap();
        let first = store.create("zoom", "812345678", "u", "Heed").unwrap();
        store
            .set_status(first, "completed", Some("stopped"))
            .unwrap();
        let second = store.create("zoom", "812345678", "u", "Heed").unwrap();
        store
            .add_segments(
                second,
                &[
                    Segment {
                        speaker: Some("Priya".into()),
                        text: "Later.".into(),
                        start: 4.0,
                        end: 5.0,
                        completed: true,
                    },
                    Segment {
                        speaker: None,
                        text: "First.".into(),
                        start: 1.0,
                        end: 2.0,
                        completed: true,
                    },
                ],
            )
            .unwrap();
        let latest = store.latest("zoom", "812345678").unwrap().unwrap();
        assert_eq!(latest.id, second);
        assert_eq!(latest.status, "requested");
        let texts: Vec<String> = store
            .segments(second)
            .unwrap()
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert_eq!(texts, ["First.", "Later."]);
        assert!(store.segments(first).unwrap().is_empty());

        assert_eq!(store.fail_unfinished().unwrap(), 1);
        let failed = store.latest("zoom", "812345678").unwrap().unwrap();
        assert_eq!(failed.status, "failed");
        assert!(failed.ended_at.is_some());
    }
}
