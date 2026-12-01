//! Ask Heed: questions about the current meeting or past ones, answered by
//! the AI the user set up for cleanup, from excerpts found in the meetings'
//! notes, tasks and transcripts.
//!
//! Privacy: no question, excerpt or answer is logged. With a cloud provider
//! the excerpts go to that provider, which the user agrees to once per
//! provider (`ask_cloud_consented`).

mod answer;
mod dates;
mod query;
mod retrieve;

use anyhow::Result;
use log::{info, warn};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;
use tokio_util::sync::CancellationToken;

use crate::llm_client::{
    send_chat_completion, send_chat_completion_with_schema, stream_chat_completion, StreamError,
};
use crate::managers::history::HistoryManager;
use crate::settings::{get_settings, write_settings, PostProcessApiFormat};
use answer::{Engine, VisibleText};
use query::QueryPlan;
use retrieve::{Excerpt, StaleTranscript, TranscriptSource};

pub use answer::{AskCitation, AskProvider, AskTurn};

/// Error codes the UI translates. Anything else is the provider's error.
const APPLE_UNAVAILABLE: &str = "apple_unavailable";
const CONSENT_REQUIRED: &str = "consent_required";
const CANCELLED: &str = "cancelled";
const EMPTY_QUESTION: &str = "empty_question";
const TIMED_OUT: &str = "timed_out";

/// One answer, start to finish. Long enough for a slow local model.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(180);

/// What to search: one meeting, or all of them.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct AskScope {
    pub meeting_id: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AskAnswer {
    pub request_id: String,
    /// Empty when nothing in the meetings matched; see `found`.
    pub answer: String,
    pub citations: Vec<AskCitation>,
    pub provider: AskProvider,
    /// Whether any excerpts were found. When none are, the AI isn't asked.
    pub found: bool,
}

/// A piece of an answer as it streams in.
#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct AskToken {
    pub request_id: String,
    pub delta: String,
}

/// Who would answer a question now.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AskProviderStatus {
    /// `None` until a provider and model are set up.
    pub provider: Option<AskProvider>,
    /// The user agreed to send excerpts to this provider, or it's on-device.
    pub consented: bool,
}

/// Ask Heed's managed state: where the meetings are, and the questions
/// being answered, so they can be cancelled.
pub struct AskState {
    db_path: PathBuf,
    running: Mutex<HashMap<String, CancellationToken>>,
}

impl AskState {
    pub fn new(app: &AppHandle) -> Result<Arc<Self>> {
        let data_dir = crate::portable::app_data_dir(app)?;
        Ok(Arc::new(Self {
            db_path: data_dir.join("meetings.db"),
            running: Mutex::new(HashMap::new()),
        }))
    }

    fn conn(&self) -> Result<Connection> {
        let conn = Connection::open(&self.db_path)?;
        // The meetings manager writes to the same file.
        conn.busy_timeout(Duration::from_secs(3))?;
        Ok(conn)
    }

    fn track(&self, request_id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut running) = self.running.lock() {
            if let Some(old) = running.insert(request_id.to_string(), token.clone()) {
                old.cancel();
            }
        }
        token
    }

    fn untrack(&self, request_id: &str) {
        if let Ok(mut running) = self.running.lock() {
            running.remove(request_id);
        }
    }

    fn cancel(&self, request_id: &str) {
        if let Ok(running) = self.running.lock() {
            if let Some(token) = running.get(request_id) {
                token.cancel();
            }
        }
    }
}

fn consented(settings: &crate::settings::AppSettings, provider: &AskProvider) -> bool {
    provider.on_device || settings.ask_cloud_consented.contains(&provider.id)
}

/// Indexes the whole transcripts that changed since the last question.
async fn sync_transcripts(app: &AppHandle, state: &AskState) -> Result<()> {
    let stale = {
        let conn = state.conn()?;
        retrieve::stale_transcripts(&conn)?
    };
    if stale.is_empty() {
        return Ok(());
    }
    let history = app.state::<Arc<HistoryManager>>();
    let mut found: Vec<(StaleTranscript, String)> = Vec::new();
    for item in stale {
        let text = match &item.source {
            TranscriptSource::Bot => retrieve::bot_transcript(&state.conn()?, item.meeting_id)?,
            TranscriptSource::History(entry) => history
                .get_entry_by_id(*entry)
                .await?
                .map(|e| e.transcription_text),
        };
        found.push((item, text.unwrap_or_default()));
    }
    let mut conn = state.conn()?;
    for (item, text) in &found {
        retrieve::index_transcript(&mut conn, item, text)?;
    }
    info!("Ask Heed indexed {} transcript(s)", found.len());
    Ok(())
}

/// Finds the excerpts for a question.
fn retrieve_excerpts(
    state: &AskState,
    question: &str,
    scope: &AskScope,
    budget: usize,
) -> Result<Vec<Excerpt>> {
    let conn = state.conn()?;
    let now = chrono::Local::now();
    let plan = QueryPlan::new(question, &now);
    match scope.meeting_id {
        Some(id) => retrieve::search_meeting(&conn, id, &plan, budget),
        None => retrieve::search_all(&conn, &plan, budget, now.timestamp()),
    }
}

fn date_of(started_at: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(started_at, 0)
        .single()
        .map(|t| t.format("%a %-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// Asks the model, streaming what it shows to the UI as `ask-token`.
async fn generate(
    app: &AppHandle,
    request_id: &str,
    engine: Engine,
    system: String,
    user: String,
) -> Result<String, String> {
    let mut shown = VisibleText::default();
    let emit = |delta: String| {
        let token = AskToken {
            request_id: request_id.to_string(),
            delta,
        };
        if let Err(e) = token.emit(app) {
            warn!("Couldn't send an Ask Heed token: {e}");
        }
    };

    let whole = match engine {
        Engine::Apple { token_limit } => apple(system, user, token_limit).await?,
        Engine::Remote {
            provider,
            model,
            api_key,
            disable_reasoning,
        } => {
            if provider.api_format == PostProcessApiFormat::Anthropic {
                send_chat_completion(
                    &provider,
                    api_key,
                    &model,
                    format!("{system}\n\n{user}"),
                    false,
                )
                .await?
                .unwrap_or_default()
            } else {
                let streamed = stream_chat_completion(
                    &provider,
                    api_key.clone(),
                    &model,
                    system.clone(),
                    user.clone(),
                    disable_reasoning,
                    |delta| {
                        if let Some(fresh) = shown.push(delta) {
                            emit(fresh);
                        }
                    },
                )
                .await;
                match streamed {
                    Ok(_) => return Ok(shown.finish()),
                    // Some servers refuse `stream`; ask once more without it.
                    Err(StreamError::Rejected(reason)) => {
                        info!("Streaming refused, asking without it: {reason}");
                        send_chat_completion_with_schema(
                            &provider,
                            api_key,
                            &model,
                            user,
                            Some(system),
                            None,
                            disable_reasoning,
                        )
                        .await?
                        .unwrap_or_default()
                    }
                    Err(StreamError::Failed(e)) => return Err(e),
                }
            }
        }
    };
    if let Some(fresh) = shown.push(&whole) {
        emit(fresh);
    }
    Ok(shown.finish())
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
async fn apple(system: String, user: String, token_limit: i32) -> Result<String, String> {
    if !crate::apple_intelligence::check_apple_intelligence_availability() {
        return Err(APPLE_UNAVAILABLE.to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        crate::apple_intelligence::process_text_with_system_prompt(&system, &user, token_limit)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
async fn apple(_system: String, _user: String, _token_limit: i32) -> Result<String, String> {
    Err(APPLE_UNAVAILABLE.to_string())
}

async fn answer_question(
    app: &AppHandle,
    state: &AskState,
    question: String,
    scope: AskScope,
    history: Vec<AskTurn>,
    request_id: &str,
) -> Result<AskAnswer, String> {
    let settings = get_settings(app);
    let (engine, provider) = answer::resolve(&settings).map_err(str::to_string)?;
    if !consented(&settings, &provider) {
        return Err(CONSENT_REQUIRED.to_string());
    }

    // A stale index still answers; the next question tries again.
    if let Err(e) = sync_transcripts(app, state).await {
        warn!("Couldn't index meeting transcripts for Ask Heed: {e}");
    }
    let budget = engine.budget();
    let excerpts =
        retrieve_excerpts(state, &question, &scope, budget).map_err(|e| e.to_string())?;
    info!(
        "Ask Heed: {} excerpt(s) within {budget} tokens, scope {}, provider {}",
        excerpts.len(),
        if scope.meeting_id.is_some() {
            "meeting"
        } else {
            "all"
        },
        provider.id
    );
    if excerpts.is_empty() {
        return Ok(AskAnswer {
            request_id: request_id.to_string(),
            answer: String::new(),
            citations: Vec::new(),
            provider,
            found: false,
        });
    }

    let today = chrono::Local::now().format("%A %-d %B %Y").to_string();
    let (system, user) = answer::prompt(&question, &history, &excerpts, &today, date_of);
    let text = generate(app, request_id, engine, system, user).await?;
    Ok(AskAnswer {
        request_id: request_id.to_string(),
        citations: answer::citations(&text, &excerpts),
        answer: text,
        provider,
        found: true,
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_ask_provider(app: AppHandle) -> AskProviderStatus {
    let settings = get_settings(&app);
    match answer::resolve(&settings) {
        Ok((_, provider)) => AskProviderStatus {
            consented: consented(&settings, &provider),
            provider: Some(provider),
        },
        Err(_) => AskProviderStatus {
            provider: None,
            consented: false,
        },
    }
}

/// Records that the user agreed to send meeting excerpts to a provider.
#[tauri::command]
#[specta::specta]
pub fn consent_ask_provider(app: AppHandle, provider_id: String) {
    let mut settings = get_settings(&app);
    if !settings.ask_cloud_consented.contains(&provider_id) {
        settings.ask_cloud_consented.push(provider_id);
        write_settings(&app, settings);
    }
}

/// Answers a question about one meeting (`scope.meeting_id`) or all of them.
/// `history` is the panel's earlier turns, oldest first. The answer streams
/// as `ask-token` events carrying `request_id`, then comes back whole with
/// its citations. Errors are codes the UI knows (`no_provider`,
/// `consent_required`, `apple_unavailable`, `cancelled`, `timed_out`,
/// `empty_question`) or the provider's own message.
#[tauri::command]
#[specta::specta]
pub async fn ask_question(
    app: AppHandle,
    state: State<'_, Arc<AskState>>,
    question: String,
    scope: AskScope,
    history: Vec<AskTurn>,
    request_id: String,
) -> Result<AskAnswer, String> {
    let question = question.trim().to_string();
    if question.is_empty() {
        return Err(EMPTY_QUESTION.to_string());
    }
    let state = Arc::clone(&state);
    let token = state.track(&request_id);
    let work = answer_question(&app, &state, question, scope, history, &request_id);
    let result = tokio::select! {
        result = tokio::time::timeout(ANSWER_TIMEOUT, work) => {
            result.unwrap_or_else(|_| Err(TIMED_OUT.to_string()))
        }
        _ = token.cancelled() => Err(CANCELLED.to_string()),
    };
    state.untrack(&request_id);
    result
}

/// Stops an answer in progress. Its `ask_question` returns `cancelled`.
#[tauri::command]
#[specta::specta]
pub fn cancel_ask(state: State<'_, Arc<AskState>>, request_id: String) {
    state.cancel(&request_id);
}

#[cfg(test)]
mod tests {
    //! Retrieval against a real schema in memory, with the model mocked by
    //! reading back which excerpts it would have been given.

    use super::*;
    use crate::meetings::MeetingStore;
    use chrono::{TimeZone, Utc};
    use rusqlite::params;

    /// Wednesday 2026-11-18, 15:00 UTC.
    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 18, 15, 0, 0).unwrap()
    }

    fn db() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        MeetingStore::migrate(&mut conn).unwrap();
        conn
    }

    fn meeting(conn: &Connection, title: &str, days_ago: i64, duration: i64) -> i64 {
        conn.execute(
            "INSERT INTO meetings (title, started_at, duration_secs, status) VALUES (?1, ?2, ?3, 'ready')",
            params![title, now().timestamp() - days_ago * 86_400, duration],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn notes(conn: &Connection, id: i64, summary: &str, decisions: &[&str]) {
        conn.execute(
            "UPDATE meetings SET summary = ?2, key_points = '[]', decisions = ?3 WHERE id = ?1",
            params![id, summary, serde_json::to_string(decisions).unwrap()],
        )
        .unwrap();
    }

    fn task(conn: &Connection, id: i64, text: &str, owner: Option<&str>) {
        conn.execute(
            "INSERT INTO meeting_tasks (meeting_id, text, owner, created_at) VALUES (?1, ?2, ?3, 0)",
            params![id, text, owner],
        )
        .unwrap();
    }

    /// A live chunk, as the recorder writes it: keyed by `-meeting_id`
    /// until the recording has a history entry.
    fn chunk(conn: &Connection, id: i64, seq: i64, start_secs: f64, text: &str) {
        conn.execute(
            "INSERT INTO meeting_transcript_chunks
                 (history_entry_id, total_samples, start_sample, end_sample, text, meeting_id, seq)
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6)",
            params![
                -id,
                (start_secs * 16_000.0) as i64,
                ((start_secs + 20.0) * 16_000.0) as i64,
                text,
                id,
                seq
            ],
        )
        .unwrap();
    }

    fn plan(q: &str) -> QueryPlan {
        QueryPlan::new(q, &now())
    }

    fn all(conn: &Connection, q: &str) -> Vec<Excerpt> {
        retrieve::search_all(conn, &plan(q), 4_000, now().timestamp()).unwrap()
    }

    fn texts(excerpts: &[Excerpt]) -> Vec<String> {
        excerpts.iter().map(|e| e.core.clone()).collect()
    }

    #[test]
    fn notes_tasks_and_chunks_are_indexed_by_triggers() {
        let conn = db();
        let q3 = meeting(&conn, "Q3 launch sync", 1, 1800);
        notes(
            &conn,
            q3,
            "We planned the launch.",
            &["Ship onboarding on the 14th"],
        );
        task(&conn, q3, "Sign the Windows installer", Some("Priya"));
        chunk(&conn, q3, 0, 0.0, "The installer still needs signing.");

        let found = all(&conn, "Who is signing the installer?");
        let found = texts(&found);
        assert!(
            found.contains(&"Priya: Sign the Windows installer".to_string()),
            "{found:?}"
        );
        assert!(
            found.contains(&"The installer still needs signing.".to_string()),
            "{found:?}"
        );

        // Renaming and ticking off follow through.
        conn.execute("UPDATE meetings SET title = 'Launch' WHERE id = ?1", [q3])
            .unwrap();
        conn.execute("UPDATE meeting_tasks SET done = 1", [])
            .unwrap();
        let found = all(&conn, "installer");
        assert!(found.iter().all(|e| e.meeting.title == "Launch"));
        assert!(texts(&found).contains(&"[done] Priya: Sign the Windows installer".to_string()));

        // Deleting the meeting empties its rows.
        conn.execute("DELETE FROM meeting_tasks WHERE meeting_id = ?1", [q3])
            .unwrap();
        conn.execute("DELETE FROM meeting_transcript_chunks", [])
            .unwrap();
        conn.execute("DELETE FROM meetings WHERE id = ?1", [q3])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT count(*) FROM ask_index", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn dates_and_titles_narrow_the_meetings() {
        let conn = db();
        let old = meeting(&conn, "Pricing review", 9, 1800);
        notes(&conn, old, "Pricing stays the same.", &["Keep pricing"]);
        let recent = meeting(&conn, "Q3 launch sync", 1, 1800);
        notes(
            &conn,
            recent,
            "Launch plans.",
            &["Pricing change waits until after launch"],
        );

        // Yesterday: only the recent meeting.
        let yesterday = all(&conn, "What did we decide about pricing yesterday?");
        assert!(!yesterday.is_empty());
        assert!(
            yesterday.iter().all(|e| e.meeting.id == recent),
            "{:?}",
            texts(&yesterday)
        );

        // Last week (9-15 Nov): only the old one.
        let last_week = all(&conn, "pricing last week");
        assert!(last_week.iter().all(|e| e.meeting.id == old));

        // Named by title: only that meeting, though both mention pricing.
        let named = all(&conn, "What about pricing in the Q3 sync?");
        assert!(named.iter().all(|e| e.meeting.id == recent));

        // Nothing that day.
        assert!(all(&conn, "pricing 5 days ago").is_empty());
    }

    #[test]
    fn topic_less_questions_read_the_notes_they_ask_for() {
        let conn = db();
        let a = meeting(&conn, "Standup", 0, 600);
        notes(&conn, a, "Short standup.", &["Freeze the release branch"]);
        task(&conn, a, "Write release notes", None);

        let decisions = all(&conn, "What did we decide?");
        assert_eq!(texts(&decisions)[0], "Freeze the release branch");
        assert!(decisions.iter().all(|e| e.kind == retrieve::Kind::Decision));

        let tasks = all(&conn, "What are my action items?");
        assert!(texts(&tasks).contains(&"Write release notes".to_string()));

        let overview = all(&conn, "Anything from today?");
        assert!(texts(&overview).contains(&"Short standup.".to_string()));
    }

    #[test]
    fn matches_rank_above_recency() {
        let conn = db();
        let old = meeting(&conn, "Infra", 20, 600);
        notes(&conn, old, "Kubernetes upgrade plan for the cluster.", &[]);
        let new = meeting(&conn, "Design", 0, 600);
        notes(
            &conn,
            new,
            "Colours, and a passing mention of a cluster.",
            &[],
        );
        let found = all(&conn, "kubernetes cluster upgrade");
        assert_eq!(found[0].meeting.id, old);
    }

    #[test]
    fn whole_transcripts_are_indexed_once_and_neighbours_come_along() {
        let mut conn = db();
        let id = meeting(&conn, "Planning", 2, 600);
        conn.execute(
            "UPDATE meetings SET source = 'bot', transcript = ?2 WHERE id = ?1",
            params![
                id,
                "Alex: We should look at the budget first.\n\nPriya: The vendor quote came in at forty thousand.\n\nAlex: That is over what finance approved.\n\nPriya: Then we push the rollout to March."
            ],
        )
        .unwrap();
        let stale = retrieve::stale_transcripts(&conn).unwrap();
        assert_eq!(stale.len(), 1);
        let text = retrieve::bot_transcript(&conn, id).unwrap().unwrap();
        retrieve::index_transcript(&mut conn, &stale[0], &text).unwrap();
        assert!(retrieve::stale_transcripts(&conn).unwrap().is_empty());

        let found = all(&conn, "vendor quote");
        assert_eq!(found.len(), 1, "{:?}", texts(&found));
        assert!(found[0].core.contains("vendor quote"));
        assert_eq!(found[0].kind, retrieve::Kind::Transcript);
    }

    #[test]
    fn this_meeting_keeps_the_newest_chunks_when_over_budget() {
        let conn = db();
        let id = meeting(&conn, "Live", 0, 0);
        for i in 0..40 {
            chunk(
                &conn,
                id,
                i,
                i as f64 * 20.0,
                &format!("Chunk number {i} talks about nothing much at all, really, for a while."),
            );
        }
        let excerpts = retrieve::search_meeting(&conn, id, &plan("Summarise"), 300).unwrap();
        assert!(!excerpts.is_empty());
        let last = excerpts.last().unwrap();
        assert!(last.core.contains("number 39"), "{}", last.core);
        assert!(!texts(&excerpts).iter().any(|t| t.contains("number 0 ")));
        // In the order they were said.
        let starts: Vec<f64> = excerpts.iter().filter_map(|e| e.start_secs).collect();
        assert!(starts.windows(2).all(|w| w[0] < w[1]));

        // "The last 2 minutes" is just the end.
        let recent =
            retrieve::search_meeting(&conn, id, &plan("Summarise the last 2 minutes"), 4_000)
                .unwrap();
        assert!(recent
            .iter()
            .all(|e| e.start_secs.unwrap() >= 780.0 - 120.0));
    }

    #[test]
    fn this_meeting_finds_an_early_match_over_budget() {
        let conn = db();
        let id = meeting(&conn, "Live", 0, 0);
        chunk(
            &conn,
            id,
            0,
            0.0,
            "The budget for the offsite is twelve thousand.",
        );
        for i in 1..40 {
            chunk(
                &conn,
                id,
                i,
                i as f64 * 20.0,
                &format!("Filler sentence {i} about other matters entirely."),
            );
        }
        let excerpts =
            retrieve::search_meeting(&conn, id, &plan("What's the offsite budget?"), 300).unwrap();
        assert!(texts(&excerpts)[0].contains("twelve thousand"));
    }

    #[test]
    fn the_mocked_model_cites_the_retrieved_excerpts() {
        let conn = db();
        let id = meeting(&conn, "Q3 launch sync", 1, 1800);
        notes(
            &conn,
            id,
            "Launch planning.",
            &["Ship onboarding on the 14th"],
        );
        let excerpts = all(&conn, "When do we ship onboarding?");
        let (_, user) = answer::prompt(
            "When do we ship onboarding?",
            &[],
            &excerpts,
            "today",
            |_| "a day".into(),
        );
        // The mock answers from whichever excerpt holds the date.
        let n = excerpts
            .iter()
            .position(|e| e.core.contains("14th"))
            .unwrap()
            + 1;
        assert!(user.contains(&format!("[{n}] Q3 launch sync")));
        let reply = format!("On the 14th [{n}].");
        let cited = answer::citations(&reply, &excerpts);
        assert_eq!(cited.len(), 1);
        assert_eq!(cited[0].meeting_id, id);
        assert_eq!(cited[0].title, "Q3 launch sync");
        assert_eq!(cited[0].kind, "decision");
    }
}
