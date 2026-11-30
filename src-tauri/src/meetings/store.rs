//! Meetings and their tasks, in `meetings.db` beside the history database.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use rusqlite_migration::{Migrations, M};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;

use super::notes::MeetingNotes;
use crate::managers::transcription::DoneChunk;
use crate::managers::transcription_jobs::TranscriptCheckpoints;

static MIGRATIONS: &[M] = &[
    M::up(
        "CREATE TABLE meetings (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        title TEXT NOT NULL,
        started_at INTEGER NOT NULL,
        duration_secs INTEGER NOT NULL DEFAULT 0,
        status TEXT NOT NULL,
        notes_error TEXT,
        history_entry_id INTEGER,
        summary TEXT,
        key_points TEXT NOT NULL DEFAULT '[]',
        decisions TEXT NOT NULL DEFAULT '[]',
        vocabulary TEXT NOT NULL DEFAULT '[]'
    );
    CREATE TABLE meeting_tasks (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        meeting_id INTEGER NOT NULL,
        text TEXT NOT NULL,
        owner TEXT,
        done BOOLEAN NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX meeting_tasks_meeting ON meeting_tasks(meeting_id);",
    ),
    // Meetings a Vexa bot joined: no local recording, a stored transcript.
    M::up(
        "ALTER TABLE meetings ADD COLUMN source TEXT NOT NULL DEFAULT 'microphone';
        ALTER TABLE meetings ADD COLUMN platform TEXT;
        ALTER TABLE meetings ADD COLUMN native_meeting_id TEXT;
        ALTER TABLE meetings ADD COLUMN transcript TEXT;",
    ),
    // Chunks of a recording's transcription, kept as they finish so one cut
    // short resumes. Keyed by the history entry the job transcribes.
    M::up(
        "CREATE TABLE meeting_transcript_chunks (
        history_entry_id INTEGER NOT NULL,
        total_samples INTEGER NOT NULL,
        start_sample INTEGER NOT NULL,
        end_sample INTEGER NOT NULL,
        text TEXT NOT NULL,
        language TEXT,
        PRIMARY KEY (history_entry_id, start_sample)
    );",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStatus {
    /// A bot is on its way in, or waiting in the lobby.
    Joining,
    Recording,
    Transcribing,
    Summarizing,
    Ready,
    Failed,
}

impl MeetingStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Joining => "joining",
            Self::Recording => "recording",
            Self::Transcribing => "transcribing",
            Self::Summarizing => "summarizing",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "joining" => Self::Joining,
            "recording" => Self::Recording,
            "transcribing" => Self::Transcribing,
            "summarizing" => Self::Summarizing,
            "ready" => Self::Ready,
            _ => Self::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MeetingSource {
    /// Recorded from this computer's microphone.
    Microphone,
    /// A Vexa bot joined the call.
    Bot,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct Meeting {
    pub id: i64,
    pub title: String,
    /// Unix seconds.
    pub started_at: i64,
    pub duration_secs: i64,
    pub status: MeetingStatus,
    /// Why notes are missing: `no_provider`, or the provider's error.
    pub notes_error: Option<String>,
    pub history_entry_id: Option<i64>,
    pub summary: Option<String>,
    pub key_points: Vec<String>,
    pub decisions: Vec<String>,
    /// Words the notes suggested adding to Custom Words.
    pub vocabulary: Vec<String>,
    pub open_tasks: i64,
    pub source: MeetingSource,
    /// The call app of a bot meeting: `google_meet`, `teams` or `zoom`.
    pub platform: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct MeetingTask {
    pub id: i64,
    pub meeting_id: i64,
    pub text: String,
    pub owner: Option<String>,
    pub done: bool,
}

const MEETING_COLUMNS: &str = "id, title, started_at, duration_secs, status, notes_error, \
    history_entry_id, summary, key_points, decisions, vocabulary, source, platform, \
    (SELECT COUNT(*) FROM meeting_tasks t WHERE t.meeting_id = meetings.id AND t.done = 0) AS open_tasks";

#[derive(Clone)]
pub struct MeetingStore {
    db_path: PathBuf,
}

impl MeetingStore {
    pub fn open(db_path: PathBuf) -> Result<Self> {
        let mut conn = Connection::open(&db_path)?;
        Migrations::new(MIGRATIONS.to_vec()).to_latest(&mut conn)?;
        Ok(Self { db_path })
    }

    fn conn(&self) -> Result<Connection> {
        Ok(Connection::open(&self.db_path)?)
    }

    fn map_meeting(row: &Row<'_>) -> rusqlite::Result<Meeting> {
        let list = |column: &str| -> rusqlite::Result<Vec<String>> {
            let raw: String = row.get(column)?;
            Ok(serde_json::from_str(&raw).unwrap_or_default())
        };
        Ok(Meeting {
            id: row.get("id")?,
            title: row.get("title")?,
            started_at: row.get("started_at")?,
            duration_secs: row.get("duration_secs")?,
            status: MeetingStatus::parse(&row.get::<_, String>("status")?),
            notes_error: row.get("notes_error")?,
            history_entry_id: row.get("history_entry_id")?,
            summary: row.get("summary")?,
            key_points: list("key_points")?,
            decisions: list("decisions")?,
            vocabulary: list("vocabulary")?,
            open_tasks: row.get("open_tasks")?,
            source: if row.get::<_, String>("source")? == "bot" {
                MeetingSource::Bot
            } else {
                MeetingSource::Microphone
            },
            platform: row.get("platform")?,
        })
    }

    fn map_task(row: &Row<'_>) -> rusqlite::Result<MeetingTask> {
        Ok(MeetingTask {
            id: row.get("id")?,
            meeting_id: row.get("meeting_id")?,
            text: row.get("text")?,
            owner: row.get("owner")?,
            done: row.get("done")?,
        })
    }

    pub fn create(&self, title: &str, started_at: i64) -> Result<i64> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO meetings (title, started_at, status) VALUES (?1, ?2, ?3)",
            params![title, started_at, MeetingStatus::Recording.as_str()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn create_bot(
        &self,
        title: &str,
        started_at: i64,
        platform: &str,
        native_id: &str,
    ) -> Result<i64> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO meetings (title, started_at, status, source, platform, native_meeting_id)
             VALUES (?1, ?2, ?3, 'bot', ?4, ?5)",
            params![
                title,
                started_at,
                MeetingStatus::Joining.as_str(),
                platform,
                native_id
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Vexa's platform and meeting id for a bot meeting.
    pub fn bot_target(&self, id: i64) -> Result<Option<(String, String)>> {
        let target = self
            .conn()?
            .query_row(
                "SELECT platform, native_meeting_id FROM meetings WHERE id = ?1 AND source = 'bot'",
                [id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        Ok(match target {
            Some((Some(platform), Some(native_id))) => Some((platform, native_id)),
            _ => None,
        })
    }

    pub fn transcript(&self, id: i64) -> Result<Option<String>> {
        let text = self
            .conn()?
            .query_row(
                "SELECT transcript FROM meetings WHERE id = ?1",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(text)
    }

    pub fn set_transcript(&self, id: i64, text: &str) -> Result<()> {
        self.conn()?.execute(
            "UPDATE meetings SET transcript = ?2 WHERE id = ?1",
            params![id, text],
        )?;
        Ok(())
    }

    pub fn set_duration(&self, id: i64, duration_secs: i64) -> Result<()> {
        self.conn()?.execute(
            "UPDATE meetings SET duration_secs = ?2 WHERE id = ?1",
            params![id, duration_secs],
        )?;
        Ok(())
    }

    pub fn get(&self, id: i64) -> Result<Option<Meeting>> {
        let conn = self.conn()?;
        let meeting = conn
            .query_row(
                &format!("SELECT {MEETING_COLUMNS} FROM meetings WHERE id = ?1"),
                [id],
                Self::map_meeting,
            )
            .optional()?;
        Ok(meeting)
    }

    pub fn list(&self) -> Result<Vec<Meeting>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {MEETING_COLUMNS} FROM meetings ORDER BY started_at DESC"
        ))?;
        let meetings = stmt
            .query_map([], Self::map_meeting)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(meetings)
    }

    pub fn with_status(&self, status: MeetingStatus) -> Result<Vec<Meeting>> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|m| m.status == status)
            .collect())
    }

    pub fn finish_recording(
        &self,
        id: i64,
        duration_secs: i64,
        history_entry_id: i64,
    ) -> Result<()> {
        self.conn()?.execute(
            "UPDATE meetings SET duration_secs = ?2, history_entry_id = ?3, status = ?4 WHERE id = ?1",
            params![
                id,
                duration_secs,
                history_entry_id,
                MeetingStatus::Transcribing.as_str()
            ],
        )?;
        Ok(())
    }

    pub fn set_status(
        &self,
        id: i64,
        status: MeetingStatus,
        notes_error: Option<&str>,
    ) -> Result<()> {
        self.conn()?.execute(
            "UPDATE meetings SET status = ?2, notes_error = ?3 WHERE id = ?1",
            params![id, status.as_str(), notes_error],
        )?;
        Ok(())
    }

    pub fn rename(&self, id: i64, title: &str) -> Result<()> {
        self.conn()?.execute(
            "UPDATE meetings SET title = ?2 WHERE id = ?1",
            params![id, title],
        )?;
        Ok(())
    }

    /// Saves the notes and replaces the tasks they generated. Tasks the user
    /// added or ticked off are kept.
    pub fn save_notes(&self, id: i64, notes: &MeetingNotes, keep_title: bool) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let json = |v: &Vec<String>| serde_json::to_string(v).unwrap_or_else(|_| "[]".into());
        let updated = tx.execute(
            "UPDATE meetings SET summary = ?2, key_points = ?3, decisions = ?4, vocabulary = ?5,
                 status = ?6, notes_error = NULL
             WHERE id = ?1",
            params![
                id,
                notes.summary,
                json(&notes.key_points),
                json(&notes.decisions),
                json(&notes.vocabulary),
                MeetingStatus::Ready.as_str()
            ],
        )?;
        // Deleted while its notes were being written.
        if updated == 0 {
            return Ok(());
        }
        if !keep_title && !notes.title.is_empty() {
            tx.execute(
                "UPDATE meetings SET title = ?2 WHERE id = ?1",
                params![id, notes.title],
            )?;
        }
        tx.execute(
            "DELETE FROM meeting_tasks WHERE meeting_id = ?1 AND done = 0",
            [id],
        )?;
        let now = chrono::Utc::now().timestamp();
        for item in &notes.action_items {
            tx.execute(
                "INSERT INTO meeting_tasks (meeting_id, text, owner, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, item.text, item.owner, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_vocabulary(&self, id: i64, words: &[String]) -> Result<()> {
        let Some(meeting) = self.get(id)? else {
            return Ok(());
        };
        let remaining: Vec<&String> = meeting
            .vocabulary
            .iter()
            .filter(|w| !words.contains(w))
            .collect();
        self.conn()?.execute(
            "UPDATE meetings SET vocabulary = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&remaining)?],
        )?;
        Ok(())
    }

    /// Deletes the meeting and its tasks, returning its history entry.
    pub fn delete(&self, id: i64) -> Result<Option<i64>> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let entry: Option<i64> = tx
            .query_row(
                "SELECT history_entry_id FROM meetings WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        tx.execute("DELETE FROM meeting_tasks WHERE meeting_id = ?1", [id])?;
        tx.execute(
            "DELETE FROM meeting_transcript_chunks WHERE history_entry_id = ?1",
            [entry],
        )?;
        tx.execute("DELETE FROM meetings WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(entry)
    }

    /// Tasks of one meeting, or of every meeting when `meeting_id` is `None`.
    pub fn tasks(&self, meeting_id: Option<i64>) -> Result<Vec<MeetingTask>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT t.id, t.meeting_id, t.text, t.owner, t.done
             FROM meeting_tasks t JOIN meetings m ON m.id = t.meeting_id
             WHERE ?1 IS NULL OR t.meeting_id = ?1
             ORDER BY m.started_at DESC, t.id",
        )?;
        let tasks = stmt
            .query_map([meeting_id], Self::map_task)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tasks)
    }

    pub fn add_task(&self, meeting_id: i64, text: &str) -> Result<MeetingTask> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO meeting_tasks (meeting_id, text, created_at) VALUES (?1, ?2, ?3)",
            params![meeting_id, text, chrono::Utc::now().timestamp()],
        )?;
        Ok(MeetingTask {
            id: conn.last_insert_rowid(),
            meeting_id,
            text: text.to_string(),
            owner: None,
            done: false,
        })
    }

    pub fn set_task_done(&self, task_id: i64, done: bool) -> Result<()> {
        self.conn()?.execute(
            "UPDATE meeting_tasks SET done = ?2 WHERE id = ?1",
            params![task_id, done],
        )?;
        Ok(())
    }

    pub fn delete_task(&self, task_id: i64) -> Result<()> {
        self.conn()?
            .execute("DELETE FROM meeting_tasks WHERE id = ?1", [task_id])?;
        Ok(())
    }
}

impl MeetingStore {
    fn saved_chunks(&self, entry_id: i64, total: usize) -> Result<Vec<DoneChunk>> {
        let conn = self.conn()?;
        // Chunks of another length are from a recording this entry no
        // longer has.
        conn.execute(
            "DELETE FROM meeting_transcript_chunks
             WHERE history_entry_id = ?1 AND total_samples != ?2",
            params![entry_id, total as i64],
        )?;
        let mut stmt = conn.prepare(
            "SELECT start_sample, end_sample, text, language FROM meeting_transcript_chunks
             WHERE history_entry_id = ?1 ORDER BY start_sample",
        )?;
        let chunks = stmt
            .query_map([entry_id], |row| {
                Ok(DoneChunk {
                    start: row.get::<_, i64>(0)?.max(0) as usize,
                    end: row.get::<_, i64>(1)?.max(0) as usize,
                    text: row.get(2)?,
                    language: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(chunks)
    }

    fn save_chunk(&self, entry_id: i64, total: usize, chunk: &DoneChunk) -> Result<()> {
        // Only a meeting's transcription is kept; other jobs start over.
        self.conn()?.execute(
            "INSERT OR REPLACE INTO meeting_transcript_chunks
                 (history_entry_id, total_samples, start_sample, end_sample, text, language)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM meetings WHERE history_entry_id = ?1)",
            params![
                entry_id,
                total as i64,
                chunk.start as i64,
                chunk.end as i64,
                chunk.text,
                chunk.language
            ],
        )?;
        Ok(())
    }

    fn clear_chunks(&self, entry_id: i64) -> Result<()> {
        self.conn()?.execute(
            "DELETE FROM meeting_transcript_chunks WHERE history_entry_id = ?1",
            [entry_id],
        )?;
        Ok(())
    }

    fn owns_entry(&self, entry_id: i64) -> Result<bool> {
        Ok(self.conn()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM meetings WHERE history_entry_id = ?1)",
            [entry_id],
            |row| row.get(0),
        )?)
    }
}

/// A failure here only costs a resume, so it is logged, not raised.
impl TranscriptCheckpoints for MeetingStore {
    fn load(&self, entry_id: i64, total: usize) -> Vec<DoneChunk> {
        self.saved_chunks(entry_id, total).unwrap_or_else(|e| {
            log::warn!("Couldn't read the saved transcript of entry {entry_id}: {e}");
            Vec::new()
        })
    }

    fn save(&self, entry_id: i64, total: usize, chunk: &DoneChunk) {
        if let Err(e) = self.save_chunk(entry_id, total, chunk) {
            log::warn!("Couldn't save a transcript chunk of entry {entry_id}: {e}");
        }
    }

    fn clear(&self, entry_id: i64) {
        if let Err(e) = self.clear_chunks(entry_id) {
            log::warn!("Couldn't clear the saved transcript of entry {entry_id}: {e}");
        }
    }

    /// Unknown counts as a meeting, so a failed lookup never sends a meeting
    /// online that the user asked to keep local.
    fn is_meeting(&self, entry_id: i64) -> bool {
        self.owns_entry(entry_id).unwrap_or_else(|e| {
            log::warn!("Couldn't check whether entry {entry_id} is a meeting: {e}");
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meetings::notes::ActionItem;

    fn store() -> (MeetingStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = MeetingStore::open(dir.path().join("meetings.db")).unwrap();
        (store, dir)
    }

    fn notes(tasks: &[&str]) -> MeetingNotes {
        MeetingNotes {
            title: "Weekly sync".into(),
            summary: "We synced.".into(),
            key_points: vec!["Point".into()],
            action_items: tasks
                .iter()
                .map(|t| ActionItem {
                    text: t.to_string(),
                    owner: None,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn regenerating_notes_keeps_done_and_drops_open_generated_tasks() {
        let (store, _dir) = store();
        let id = store.create("Meeting", 1).unwrap();
        store.save_notes(id, &notes(&["A", "B"]), false).unwrap();

        let tasks = store.tasks(Some(id)).unwrap();
        store.set_task_done(tasks[0].id, true).unwrap();
        store.save_notes(id, &notes(&["C"]), true).unwrap();

        let texts: Vec<_> = store
            .tasks(Some(id))
            .unwrap()
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(texts, vec!["A", "C"]);

        let meeting = store.get(id).unwrap().unwrap();
        assert_eq!(meeting.title, "Weekly sync");
        assert_eq!(meeting.status, MeetingStatus::Ready);
        assert_eq!(meeting.open_tasks, 1);
    }

    #[test]
    fn bot_meetings_keep_their_target_and_transcript() {
        let (store, _dir) = store();
        let id = store.create_bot("", 1, "teams", "12345").unwrap();
        let meeting = store.get(id).unwrap().unwrap();
        assert_eq!(meeting.source, MeetingSource::Bot);
        assert_eq!(meeting.status, MeetingStatus::Joining);
        assert_eq!(meeting.platform.as_deref(), Some("teams"));
        assert_eq!(
            store.bot_target(id).unwrap(),
            Some(("teams".into(), "12345".into()))
        );

        store.set_transcript(id, "Priya: Hi.").unwrap();
        assert_eq!(store.transcript(id).unwrap().as_deref(), Some("Priya: Hi."));
        assert_eq!(
            store.bot_target(store.create("", 2).unwrap()).unwrap(),
            None
        );
    }

    fn chunk(start: usize, end: usize, text: &str) -> DoneChunk {
        DoneChunk {
            start,
            end,
            text: text.into(),
            language: Some("en".into()),
        }
    }

    #[test]
    fn a_meeting_transcription_resumes_from_its_saved_chunks() {
        let (store, _dir) = store();
        let id = store.create("Meeting", 1).unwrap();
        store.finish_recording(id, 60, 7).unwrap();

        store.save(7, 1_000, &chunk(0, 400, "First part."));
        store.save(7, 1_000, &chunk(400, 700, "Second part."));
        // Not a meeting's entry: nothing is kept.
        store.save(8, 1_000, &chunk(0, 400, "A dropped file."));

        assert_eq!(
            store.load(7, 1_000),
            vec![
                chunk(0, 400, "First part."),
                chunk(400, 700, "Second part.")
            ]
        );
        assert!(store.load(8, 1_000).is_empty());

        // Another length is another recording.
        assert!(store.load(7, 2_000).is_empty());
        assert!(store.load(7, 1_000).is_empty());

        store.save(7, 1_000, &chunk(0, 400, "Again."));
        store.clear(7);
        assert!(store.load(7, 1_000).is_empty());
    }

    #[test]
    fn deleting_a_meeting_drops_its_saved_chunks() {
        let (store, _dir) = store();
        let id = store.create("Meeting", 1).unwrap();
        store.finish_recording(id, 60, 9).unwrap();
        store.save(9, 1_000, &chunk(0, 400, "Kept."));
        store.delete(id).unwrap();
        assert!(store.saved_chunks(9, 1_000).unwrap().is_empty());
    }

    #[test]
    fn delete_removes_tasks_and_returns_the_history_entry() {
        let (store, _dir) = store();
        let id = store.create("Meeting", 1).unwrap();
        store.finish_recording(id, 60, 42).unwrap();
        store.add_task(id, "Follow up").unwrap();

        assert_eq!(store.delete(id).unwrap(), Some(42));
        assert!(store.get(id).unwrap().is_none());
        assert!(store.tasks(None).unwrap().is_empty());
    }
}
