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
    // Ask Heed's full-text index. See `ASK_INDEX` below.
    M::up(ASK_INDEX),
    // The chunks are also a meeting's transcript while it is made, readable
    // by meeting. See `MeetingTranscriptChunk` for what each column means.
    M::up(
        "ALTER TABLE meeting_transcript_chunks ADD COLUMN meeting_id INTEGER;
        ALTER TABLE meeting_transcript_chunks ADD COLUMN seq INTEGER;
        ALTER TABLE meeting_transcript_chunks ADD COLUMN speaker TEXT;
        ALTER TABLE meeting_transcript_chunks ADD COLUMN raw_text TEXT;
        ALTER TABLE meeting_transcript_chunks ADD COLUMN start_secs REAL
            GENERATED ALWAYS AS (start_sample / 16000.0) VIRTUAL;
        ALTER TABLE meeting_transcript_chunks ADD COLUMN end_secs REAL
            GENERATED ALWAYS AS (end_sample / 16000.0) VIRTUAL;
        UPDATE meeting_transcript_chunks SET
            meeting_id = (SELECT m.id FROM meetings m
                          WHERE m.history_entry_id = meeting_transcript_chunks.history_entry_id),
            seq = (SELECT COUNT(*) FROM meeting_transcript_chunks c
                   WHERE c.history_entry_id = meeting_transcript_chunks.history_entry_id
                     AND c.start_sample < meeting_transcript_chunks.start_sample);
        CREATE INDEX meeting_transcript_chunks_meeting
            ON meeting_transcript_chunks(meeting_id, seq);",
    ),
    // Ask Heed reads a chunk's meeting and speaker from the chunk itself.
    M::up(ASK_CHUNKS_BY_MEETING),
];

/// Rebinds Ask Heed's chunk triggers to the chunks' own `meeting_id` and
/// `speaker`: a recording in progress has no history entry to look its
/// meeting up by.
const ASK_CHUNKS_BY_MEETING: &str = "
DROP TRIGGER ask_chunk_insert;
DROP TRIGGER ask_entry;
CREATE TRIGGER ask_chunk_insert AFTER INSERT ON meeting_transcript_chunks BEGIN
    DELETE FROM ask_index
    WHERE kind = 'chunk' AND entry_id = new.history_entry_id AND seq = new.start_sample;
    INSERT INTO ask_index (text, title, kind, meeting_id, entry_id, seq, start_secs)
    SELECT coalesce(new.speaker || ': ', '') || new.text, m.title, 'chunk', m.id,
           new.history_entry_id, new.start_sample, new.start_sample / 16000.0
    FROM meetings m
    WHERE m.id = coalesce(
              new.meeting_id,
              (SELECT id FROM meetings WHERE history_entry_id = new.history_entry_id LIMIT 1))
      AND trim(new.text) != '';
END;
DELETE FROM ask_index WHERE kind = 'chunk';
INSERT INTO ask_index (text, title, kind, meeting_id, entry_id, seq, start_secs)
SELECT coalesce(c.speaker || ': ', '') || c.text, m.title, 'chunk', m.id,
       c.history_entry_id, c.start_sample, c.start_sample / 16000.0
FROM meeting_transcript_chunks c
JOIN meetings m ON m.id = coalesce(
    c.meeting_id,
    (SELECT id FROM meetings WHERE history_entry_id = c.history_entry_id LIMIT 1))
WHERE trim(c.text) != '';
";

/// Samples per second of every recording the chunks are measured in.
const CHUNK_RATE: f64 = 16_000.0;

/// Ask Heed's full-text index over everything a meeting has in this
/// database: notes, tasks and the transcript chunks of a recording in
/// progress. Triggers keep it in step with those tables. Whole transcripts
/// live in history.db or change wholesale, so `crate::ask` indexes them
/// itself and records what it indexed in `ask_sources`.
///
/// `seq` orders a meeting's passages of one kind: the list index of a key
/// point, a task's id, a chunk's first sample, a transcript passage's number.
const ASK_INDEX: &str = "
CREATE VIRTUAL TABLE ask_index USING fts5(
    text,
    title,
    kind UNINDEXED,
    meeting_id UNINDEXED,
    entry_id UNINDEXED,
    seq UNINDEXED,
    start_secs UNINDEXED,
    tokenize = 'porter unicode61 remove_diacritics 2'
);
CREATE TABLE ask_sources (
    meeting_id INTEGER PRIMARY KEY,
    fingerprint TEXT NOT NULL
);

CREATE TRIGGER ask_notes AFTER UPDATE OF summary, key_points, decisions ON meetings BEGIN
    DELETE FROM ask_index
    WHERE meeting_id = new.id AND kind IN ('summary', 'key_point', 'decision');
    INSERT INTO ask_index (text, title, kind, meeting_id, seq)
    SELECT new.summary, new.title, 'summary', new.id, 0
    WHERE trim(coalesce(new.summary, '')) != '';
    INSERT INTO ask_index (text, title, kind, meeting_id, seq)
    SELECT value, new.title, 'key_point', new.id, key
    FROM json_each(CASE WHEN json_valid(new.key_points) THEN new.key_points ELSE '[]' END);
    INSERT INTO ask_index (text, title, kind, meeting_id, seq)
    SELECT value, new.title, 'decision', new.id, key
    FROM json_each(CASE WHEN json_valid(new.decisions) THEN new.decisions ELSE '[]' END);
END;

CREATE TRIGGER ask_title AFTER UPDATE OF title ON meetings BEGIN
    UPDATE ask_index SET title = new.title WHERE meeting_id = new.id;
END;

CREATE TRIGGER ask_entry AFTER UPDATE OF history_entry_id ON meetings
WHEN new.history_entry_id IS NOT NULL BEGIN
    UPDATE ask_index SET meeting_id = new.id, title = new.title
    WHERE kind = 'chunk' AND entry_id = new.history_entry_id;
END;

CREATE TRIGGER ask_meeting_delete AFTER DELETE ON meetings BEGIN
    DELETE FROM ask_index WHERE meeting_id = old.id;
    DELETE FROM ask_sources WHERE meeting_id = old.id;
END;

CREATE TRIGGER ask_task_insert AFTER INSERT ON meeting_tasks BEGIN
    INSERT INTO ask_index (text, title, kind, meeting_id, seq)
    SELECT CASE WHEN new.done THEN '[done] ' ELSE '' END
               || coalesce(new.owner || ': ', '') || new.text,
           (SELECT title FROM meetings WHERE id = new.meeting_id),
           'task', new.meeting_id, new.id;
END;

CREATE TRIGGER ask_task_update AFTER UPDATE OF text, owner, done ON meeting_tasks BEGIN
    DELETE FROM ask_index WHERE kind = 'task' AND seq = old.id;
    INSERT INTO ask_index (text, title, kind, meeting_id, seq)
    SELECT CASE WHEN new.done THEN '[done] ' ELSE '' END
               || coalesce(new.owner || ': ', '') || new.text,
           (SELECT title FROM meetings WHERE id = new.meeting_id),
           'task', new.meeting_id, new.id;
END;

CREATE TRIGGER ask_task_delete AFTER DELETE ON meeting_tasks BEGIN
    DELETE FROM ask_index WHERE kind = 'task' AND seq = old.id;
END;

-- INSERT OR REPLACE doesn't fire the delete trigger, so drop any old copy.
CREATE TRIGGER ask_chunk_insert AFTER INSERT ON meeting_transcript_chunks BEGIN
    DELETE FROM ask_index
    WHERE kind = 'chunk' AND entry_id = new.history_entry_id AND seq = new.start_sample;
    INSERT INTO ask_index (text, title, kind, meeting_id, entry_id, seq, start_secs)
    SELECT new.text,
           (SELECT title FROM meetings WHERE history_entry_id = new.history_entry_id LIMIT 1),
           'chunk',
           (SELECT id FROM meetings WHERE history_entry_id = new.history_entry_id LIMIT 1),
           new.history_entry_id, new.start_sample, new.start_sample / 16000.0
    WHERE trim(new.text) != '';
END;

CREATE TRIGGER ask_chunk_delete AFTER DELETE ON meeting_transcript_chunks BEGIN
    DELETE FROM ask_index
    WHERE kind = 'chunk' AND entry_id = old.history_entry_id AND seq = old.start_sample;
END;

-- Backfill what's already here.
INSERT INTO ask_index (text, title, kind, meeting_id, seq)
SELECT summary, title, 'summary', id, 0 FROM meetings WHERE trim(coalesce(summary, '')) != '';
INSERT INTO ask_index (text, title, kind, meeting_id, seq)
SELECT j.value, m.title, 'key_point', m.id, j.key
FROM meetings m, json_each(CASE WHEN json_valid(m.key_points) THEN m.key_points ELSE '[]' END) j;
INSERT INTO ask_index (text, title, kind, meeting_id, seq)
SELECT j.value, m.title, 'decision', m.id, j.key
FROM meetings m, json_each(CASE WHEN json_valid(m.decisions) THEN m.decisions ELSE '[]' END) j;
INSERT INTO ask_index (text, title, kind, meeting_id, seq)
SELECT CASE WHEN t.done THEN '[done] ' ELSE '' END || coalesce(t.owner || ': ', '') || t.text,
       m.title, 'task', t.meeting_id, t.id
FROM meeting_tasks t JOIN meetings m ON m.id = t.meeting_id;
INSERT INTO ask_index (text, title, kind, meeting_id, entry_id, seq, start_secs)
SELECT c.text, m.title, 'chunk', m.id, c.history_entry_id, c.start_sample, c.start_sample / 16000.0
FROM meeting_transcript_chunks c LEFT JOIN meetings m ON m.history_entry_id = c.history_entry_id
WHERE trim(c.text) != '';
";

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

/// One finished piece of a meeting's transcript while the meeting is still
/// going: a recording's chunk, transcribed about every 15-30 s, or a bot's
/// completed segment. It is also the `meeting-transcript-chunk` event.
///
/// The rows live in `meeting_transcript_chunks`, which other parts of Heed
/// (Ask Heed) read directly. These columns are the contract:
///
/// - `meeting_id`: the meeting the chunk belongs to.
/// - `seq`: its order in the meeting, from 0. Unique per meeting; it can
///   skip numbers.
/// - `start_secs`, `end_secs`: where it sits, in seconds from the start of
///   the meeting (virtual columns, from `start_sample` and `end_sample` at
///   16 kHz).
/// - `text`: the words, post-processed as the final transcript will be. It
///   is empty for a stretch with no speech; skip those rows.
/// - `speaker`: who spoke, when known (a bot meeting's names). `NULL` for a
///   recording, which mixes everyone into one track.
/// - `language`: what the model detected, if it said.
///
/// The rest is bookkeeping for the final transcription, not for readers:
/// `history_entry_id` is `-meeting_id` while a recording is still going and
/// for every bot chunk, then the recording's history entry once it is
/// queued; `total_samples` is 0 until the recording's length is known;
/// `raw_text` is what the model returned, which a resumed transcription
/// builds on. Rows are deleted and inserted, never updated in place, so
/// triggers on inserts and deletes see every change.
///
/// Lifetime: a recording's chunks carry over into its final transcription,
/// which resumes after them instead of transcribing them again, and are
/// deleted once it finishes; the whole transcript in History takes over. A
/// bot's chunks are deleted when the bot meeting finishes; the transcript
/// saved on the meeting takes over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingTranscriptChunk {
    pub meeting_id: i64,
    pub seq: i64,
    /// Seconds from the start of the meeting.
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub speaker: Option<String>,
}

/// A stretch of speech a meeting bot transcribed, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct SpokenSegment {
    pub speaker: Option<String>,
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// What `meeting_transcript_chunks.history_entry_id` holds for a meeting's
/// chunks that belong to no history entry (yet).
fn unqueued(meeting_id: i64) -> i64 {
    -meeting_id
}

#[derive(Clone)]
pub struct MeetingStore {
    db_path: PathBuf,
}

impl MeetingStore {
    pub fn open(db_path: PathBuf) -> Result<Self> {
        let mut conn = Connection::open(&db_path)?;
        Self::migrate(&mut conn)?;
        Ok(Self { db_path })
    }

    /// Brings a connection's schema up to date; also used for in-memory
    /// databases in tests.
    pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
        Migrations::new(MIGRATIONS.to_vec()).to_latest(conn)?;
        Ok(())
    }

    pub(crate) fn conn(&self) -> Result<Connection> {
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
            // A bot on this computer is still a bot meeting to the UI.
            source: if matches!(
                row.get::<_, String>("source")?.as_str(),
                "bot" | "local_bot"
            ) {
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

    /// A meeting Heed's own bot joins from this computer. It records
    /// audio like a microphone meeting, so it is told apart by `source`.
    pub fn create_local_bot(
        &self,
        title: &str,
        started_at: i64,
        platform: &str,
        native_id: &str,
    ) -> Result<i64> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO meetings (title, started_at, status, source, platform, native_meeting_id)
             VALUES (?1, ?2, ?3, 'local_bot', ?4, ?5)",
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

    /// Whether the meeting's bot ran on this computer.
    pub fn is_local_bot(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn()?
            .query_row(
                "SELECT source = 'local_bot' FROM meetings WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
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
            "DELETE FROM meeting_transcript_chunks
             WHERE history_entry_id IN (?1, ?2) OR meeting_id = ?3",
            params![entry, unqueued(id), id],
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
            "SELECT start_sample, end_sample, coalesce(raw_text, text), language
             FROM meeting_transcript_chunks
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

    fn save_chunk(&self, entry_id: i64, total: usize, chunk: &DoneChunk, text: &str) -> Result<()> {
        // Only a meeting's transcription is kept; other jobs start over. A
        // chunk saved again keeps its place.
        self.conn()?.execute(
            "INSERT OR REPLACE INTO meeting_transcript_chunks
                 (history_entry_id, total_samples, start_sample, end_sample, text, language,
                  meeting_id, seq, raw_text)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, m.id,
                    coalesce(
                        (SELECT seq FROM meeting_transcript_chunks
                         WHERE history_entry_id = ?1 AND start_sample = ?3),
                        (SELECT coalesce(max(seq) + 1, 0) FROM meeting_transcript_chunks
                         WHERE meeting_id = m.id)),
                    ?7
             FROM meetings m WHERE m.history_entry_id = ?1 LIMIT 1",
            params![
                entry_id,
                total as i64,
                chunk.start as i64,
                chunk.end as i64,
                text,
                chunk.language,
                chunk.text
            ],
        )?;
        Ok(())
    }

    fn map_chunk(row: &Row<'_>) -> rusqlite::Result<MeetingTranscriptChunk> {
        Ok(MeetingTranscriptChunk {
            meeting_id: row.get("meeting_id")?,
            seq: row.get("seq")?,
            start: row.get("start_secs")?,
            end: row.get("end_secs")?,
            text: row.get("text")?,
            speaker: row.get("speaker")?,
        })
    }

    /// The meeting's transcript so far, in order, without the stretches
    /// that had no speech.
    pub fn transcript_chunks(&self, meeting_id: i64) -> Result<Vec<MeetingTranscriptChunk>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT meeting_id, seq, start_secs, end_secs, text, speaker
             FROM meeting_transcript_chunks
             WHERE meeting_id = ?1 AND trim(text) != '' ORDER BY seq",
        )?;
        let chunks = stmt
            .query_map([meeting_id], Self::map_chunk)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(chunks)
    }

    /// Keeps a chunk of a recording that is still going. `chunk` holds the
    /// model's text, `text` the text as it reads.
    pub fn add_live_chunk(
        &self,
        meeting_id: i64,
        chunk: &DoneChunk,
        text: &str,
    ) -> Result<MeetingTranscriptChunk> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO meeting_transcript_chunks
                 (history_entry_id, total_samples, start_sample, end_sample, text, language,
                  meeting_id, seq, raw_text)
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6,
                     (SELECT coalesce(max(seq) + 1, 0) FROM meeting_transcript_chunks
                      WHERE meeting_id = ?6),
                     ?7)",
            params![
                unqueued(meeting_id),
                chunk.start as i64,
                chunk.end as i64,
                text,
                chunk.language,
                meeting_id,
                chunk.text
            ],
        )?;
        Ok(conn.query_row(
            "SELECT meeting_id, seq, start_secs, end_secs, text, speaker
             FROM meeting_transcript_chunks WHERE history_entry_id = ?1 AND start_sample = ?2",
            params![unqueued(meeting_id), chunk.start as i64],
            Self::map_chunk,
        )?)
    }

    /// Hands a finished recording's live chunks to the history entry that
    /// transcribes it, `total` samples long, so its transcription resumes
    /// after them. Returns how many there were.
    pub fn adopt_live_chunks(&self, meeting_id: i64, entry_id: i64, total: u64) -> Result<usize> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let key = unqueued(meeting_id);
        type Row = (
            i64,
            i64,
            String,
            Option<String>,
            i64,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<Row> = {
            let mut stmt = tx.prepare(
                "SELECT start_sample, end_sample, text, language, seq, speaker, raw_text
                 FROM meeting_transcript_chunks WHERE history_entry_id = ?1 ORDER BY seq",
            )?;
            let rows = stmt
                .query_map([key], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        // Deleted and inserted rather than updated, so triggers see it.
        tx.execute(
            "DELETE FROM meeting_transcript_chunks WHERE history_entry_id = ?1",
            [key],
        )?;
        for (start, end, text, language, seq, speaker, raw_text) in &rows {
            tx.execute(
                "INSERT OR REPLACE INTO meeting_transcript_chunks
                     (history_entry_id, total_samples, start_sample, end_sample, text, language,
                      meeting_id, seq, speaker, raw_text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    entry_id,
                    total as i64,
                    start,
                    end,
                    text,
                    language,
                    meeting_id,
                    seq,
                    speaker,
                    raw_text
                ],
            )?;
        }
        let adopted = rows.len();
        tx.commit()?;
        Ok(adopted)
    }

    /// Drops the chunks that belong to no history entry: a recording that
    /// failed, or a bot meeting that finished.
    pub fn clear_unqueued_chunks(&self, meeting_id: i64) -> Result<()> {
        self.conn()?.execute(
            "DELETE FROM meeting_transcript_chunks WHERE history_entry_id = ?1",
            [unqueued(meeting_id)],
        )?;
        Ok(())
    }

    /// Brings a bot meeting's chunks in line with the segments Vexa has
    /// completed, in order. Returns the chunks that are new. Segments only
    /// ever get added at the end; if earlier ones changed, every chunk is
    /// written again and returned.
    pub fn sync_bot_chunks(
        &self,
        meeting_id: i64,
        segments: &[SpokenSegment],
    ) -> Result<Vec<MeetingTranscriptChunk>> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let key = unqueued(meeting_id);
        let saved: Vec<(String, Option<String>, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT text, speaker, start_sample FROM meeting_transcript_chunks
                 WHERE history_entry_id = ?1 ORDER BY seq",
            )?;
            let rows = stmt
                .query_map([key], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        let same = |(text, speaker, _): &(String, Option<String>, i64), s: &SpokenSegment| {
            *text == s.text && *speaker == s.speaker
        };
        let kept = if saved.len() <= segments.len()
            && saved.iter().zip(segments).all(|(row, s)| same(row, s))
        {
            saved.len()
        } else {
            tx.execute(
                "DELETE FROM meeting_transcript_chunks WHERE history_entry_id = ?1",
                [key],
            )?;
            0
        };

        // Two segments can start on the same sample; the key needs them apart.
        let mut taken: std::collections::HashSet<i64> =
            saved[..kept].iter().map(|row| row.2).collect();
        let mut added = Vec::new();
        for (seq, segment) in segments.iter().enumerate().skip(kept) {
            let mut start = (segment.start.max(0.0) * CHUNK_RATE).round() as i64;
            while !taken.insert(start) {
                start += 1;
            }
            let end = ((segment.end * CHUNK_RATE).round() as i64).max(start);
            tx.execute(
                "INSERT INTO meeting_transcript_chunks
                     (history_entry_id, total_samples, start_sample, end_sample, text,
                      meeting_id, seq, speaker)
                 VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    key,
                    start,
                    end,
                    segment.text,
                    meeting_id,
                    seq as i64,
                    segment.speaker
                ],
            )?;
            added.push(MeetingTranscriptChunk {
                meeting_id,
                seq: seq as i64,
                start: start as f64 / CHUNK_RATE,
                end: end as f64 / CHUNK_RATE,
                text: segment.text.clone(),
                speaker: segment.speaker.clone(),
            });
        }
        tx.commit()?;
        Ok(added)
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

    fn save(&self, entry_id: i64, total: usize, chunk: &DoneChunk, text: &str) {
        if let Err(e) = self.save_chunk(entry_id, total, chunk, text) {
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
    fn local_bot_meetings_are_bot_meetings_without_a_vexa_target() {
        let (store, _dir) = store();
        let id = store.create_local_bot("", 1, "zoom", "812345678").unwrap();
        let meeting = store.get(id).unwrap().unwrap();
        assert_eq!(meeting.source, MeetingSource::Bot);
        assert_eq!(meeting.status, MeetingStatus::Joining);
        assert_eq!(meeting.platform.as_deref(), Some("zoom"));
        assert!(store.is_local_bot(id).unwrap());
        assert!(store.bot_target(id).unwrap().is_none());
        let vexa = store.create_bot("", 2, "zoom", "812345678").unwrap();
        assert!(!store.is_local_bot(vexa).unwrap());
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

        store.save(7, 1_000, &chunk(0, 400, "First part."), "First part.");
        store.save(7, 1_000, &chunk(400, 700, "Second part."), "Second part.");
        // Not a meeting's entry: nothing is kept.
        store.save(
            8,
            1_000,
            &chunk(0, 400, "A dropped file."),
            "A dropped file.",
        );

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

        store.save(7, 1_000, &chunk(0, 400, "Again."), "Again.");
        store.clear(7);
        assert!(store.load(7, 1_000).is_empty());
    }

    #[test]
    fn live_chunks_carry_over_into_the_final_transcription() {
        let (store, _dir) = store();
        let id = store.create("Standup", 1).unwrap();
        let first = store
            .add_live_chunk(id, &chunk(0, 320_000, "um so the plan"), "So the plan")
            .unwrap();
        assert_eq!(first.seq, 0);
        assert_eq!(first.start, 0.0);
        assert_eq!(first.end, 20.0);
        store
            .add_live_chunk(id, &chunk(320_000, 400_000, ""), "")
            .unwrap();
        let third = store
            .add_live_chunk(
                id,
                &chunk(400_000, 800_000, "ships friday"),
                "Ships Friday.",
            )
            .unwrap();
        assert_eq!(third.seq, 2);

        // Readers see the text as it reads, without the silent stretch.
        let texts: Vec<_> = store
            .transcript_chunks(id)
            .unwrap()
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(texts, vec!["So the plan", "Ships Friday."]);
        // Nothing to resume until the recording has an entry.
        assert!(store.load(5, 1_000_000).is_empty());

        store.finish_recording(id, 60, 5).unwrap();
        assert_eq!(store.adopt_live_chunks(id, 5, 1_000_000).unwrap(), 3);
        // The job resumes from the model's own text, and adds after it.
        assert_eq!(
            store.load(5, 1_000_000),
            vec![
                chunk(0, 320_000, "um so the plan"),
                chunk(320_000, 400_000, ""),
                chunk(400_000, 800_000, "ships friday"),
            ]
        );
        store.save(5, 1_000_000, &chunk(800_000, 1_000_000, "bye"), "Bye.");
        let chunks = store.transcript_chunks(id).unwrap();
        assert_eq!(
            chunks.last().map(|c| (c.seq, c.text.as_str())),
            Some((3, "Bye."))
        );

        // Once the transcription finishes, the history entry takes over.
        store.clear(5);
        assert!(store.transcript_chunks(id).unwrap().is_empty());
    }

    #[test]
    fn bot_chunks_follow_the_completed_segments() {
        let (store, _dir) = store();
        let id = store
            .create_bot("", 1, "google_meet", "abc-defg-hij")
            .unwrap();
        let segment = |speaker: &str, text: &str, start: f64| SpokenSegment {
            speaker: Some(speaker.into()),
            text: text.into(),
            start,
            end: start + 2.0,
        };
        let first = vec![segment("Alex", "Where are we?", 1.0)];
        assert_eq!(store.sync_bot_chunks(id, &first).unwrap().len(), 1);
        // Nothing new: nothing returned.
        assert!(store.sync_bot_chunks(id, &first).unwrap().is_empty());

        // Two segments on the same start both stay.
        let more = vec![
            segment("Alex", "Where are we?", 1.0),
            segment("Priya", "In QA.", 4.0),
            segment("Sam", "Same here.", 4.0),
        ];
        let added = store.sync_bot_chunks(id, &more).unwrap();
        assert_eq!(added.iter().map(|c| c.seq).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(added[0].speaker.as_deref(), Some("Priya"));
        assert_eq!(store.transcript_chunks(id).unwrap().len(), 3);

        // An earlier segment changed: everything is written again.
        let edited = vec![segment("Alex", "Where are we now?", 1.0)];
        assert_eq!(store.sync_bot_chunks(id, &edited).unwrap().len(), 1);
        assert_eq!(store.transcript_chunks(id).unwrap().len(), 1);

        store.clear_unqueued_chunks(id).unwrap();
        assert!(store.transcript_chunks(id).unwrap().is_empty());
    }

    #[test]
    fn deleting_a_meeting_drops_its_live_chunks() {
        let (store, _dir) = store();
        let id = store.create("Meeting", 1).unwrap();
        store
            .add_live_chunk(id, &chunk(0, 400, "Live."), "Live.")
            .unwrap();
        store.delete(id).unwrap();
        assert!(store.transcript_chunks(id).unwrap().is_empty());
    }

    #[test]
    fn deleting_a_meeting_drops_its_saved_chunks() {
        let (store, _dir) = store();
        let id = store.create("Meeting", 1).unwrap();
        store.finish_recording(id, 60, 9).unwrap();
        store.save(9, 1_000, &chunk(0, 400, "Kept."), "Kept.");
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
