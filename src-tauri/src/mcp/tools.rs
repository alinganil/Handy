//! The MCP tools: thin wrappers over meetings, tasks and History.

use std::future::Future;
use std::sync::Arc;

use anyhow::Result;
use chrono::{Local, TimeZone};
use regex::{Regex, RegexBuilder};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::managers::history::{DictationStats, HistoryEntry, HistoryManager};
use crate::meetings::{Meeting, MeetingDetail, MeetingManager, MeetingTask};

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 200;
/// Characters of context on each side of a search match.
const SNIPPET_CONTEXT: usize = 80;

/// Where the tools read and write. The app's managers in the app; a temp
/// store in tests.
pub trait Library: Send + Sync + 'static {
    fn meetings(&self) -> Result<Vec<Meeting>>;
    fn meeting(&self, id: i64) -> impl Future<Output = Result<Option<MeetingDetail>>> + Send;
    fn tasks(&self) -> Result<Vec<MeetingTask>>;
    fn add_task(&self, meeting_id: i64, text: &str) -> Result<MeetingTask>;
    fn set_task_done(&self, task_id: i64, done: bool) -> Result<()>;
    fn search_dictations(&self, pattern: &Regex, limit: usize) -> Result<Vec<HistoryEntry>>;
    fn dictation_stats(&self) -> Result<DictationStats>;
}

pub struct AppLibrary(pub AppHandle);

impl AppLibrary {
    fn meetings_manager(&self) -> Arc<MeetingManager> {
        Arc::clone(&self.0.state::<Arc<MeetingManager>>())
    }

    fn history(&self) -> Arc<HistoryManager> {
        Arc::clone(&self.0.state::<Arc<HistoryManager>>())
    }
}

impl Library for AppLibrary {
    fn meetings(&self) -> Result<Vec<Meeting>> {
        self.meetings_manager().list()
    }

    fn meeting(&self, id: i64) -> impl Future<Output = Result<Option<MeetingDetail>>> + Send {
        let manager = self.meetings_manager();
        async move { manager.detail(id).await }
    }

    fn tasks(&self) -> Result<Vec<MeetingTask>> {
        self.meetings_manager().tasks(None)
    }

    fn add_task(&self, meeting_id: i64, text: &str) -> Result<MeetingTask> {
        self.meetings_manager().add_task(meeting_id, text)
    }

    fn set_task_done(&self, task_id: i64, done: bool) -> Result<()> {
        self.meetings_manager().set_task_done(task_id, done)
    }

    fn search_dictations(&self, pattern: &Regex, limit: usize) -> Result<Vec<HistoryEntry>> {
        self.history().search_dictations(pattern, limit)
    }

    fn dictation_stats(&self) -> Result<DictationStats> {
        self.history().dictation_stats()
    }
}

pub struct HeedMcp<L> {
    library: Arc<L>,
}

impl<L> HeedMcp<L> {
    pub fn new(library: Arc<L>) -> Self {
        Self { library }
    }
}

fn schema(value: Value) -> Arc<JsonObject> {
    match value {
        Value::Object(map) => Arc::new(map),
        _ => unreachable!("tool schemas are objects"),
    }
}

fn read_only(tool: Tool) -> Tool {
    tool.annotate(ToolAnnotations::new().read_only(true))
}

pub fn tools() -> Vec<Tool> {
    let limit = |what: &str| {
        json!({
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_LIMIT,
            "description": format!("Most {what} to return (default {DEFAULT_LIMIT})."),
        })
    };
    vec![
        read_only(Tool::new(
            "list_meetings",
            "List the user's recorded meetings, newest first: id, title, start time, \
             duration, status, open task count and summary. Use get_meeting for the \
             full notes and transcript.",
            schema(json!({
                "type": "object",
                "properties": { "limit": limit("meetings") },
            })),
        )),
        read_only(Tool::new(
            "get_meeting",
            "Get one meeting by id: summary, key points, decisions, tasks and the full \
             transcript.",
            schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "Meeting id from list_meetings or search." },
                },
                "required": ["id"],
            })),
        )),
        read_only(Tool::new(
            "search",
            "Case-insensitive text search across meeting titles, notes and transcripts, \
             and the user's dictation history. Returns matching snippets with the meeting \
             id or dictation id.",
            schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text to look for." },
                    "limit": limit("results"),
                },
                "required": ["query"],
            })),
        )),
        read_only(Tool::new(
            "list_tasks",
            "List tasks (action items) from all meetings, with the meeting they came from.",
            schema(json!({
                "type": "object",
                "properties": {
                    "include_done": {
                        "type": "boolean",
                        "description": "Include completed tasks (default false).",
                    },
                },
            })),
        )),
        Tool::new(
            "add_task",
            "Add a task to a meeting's action items.",
            schema(json!({
                "type": "object",
                "properties": {
                    "meeting_id": { "type": "integer", "description": "Meeting to add the task to." },
                    "text": { "type": "string", "description": "What needs doing." },
                },
                "required": ["meeting_id", "text"],
            })),
        )
        .annotate(ToolAnnotations::new().read_only(false).destructive(false)),
        Tool::new(
            "complete_task",
            "Mark a task done, or not done again.",
            schema(json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "integer", "description": "Task id from list_tasks or get_meeting." },
                    "done": { "type": "boolean", "description": "true to complete it, false to reopen it (default true)." },
                },
                "required": ["task_id"],
            })),
        )
        .annotate(
            ToolAnnotations::new()
                .read_only(false)
                .destructive(false)
                .idempotent(true),
        ),
        read_only(Tool::new(
            "get_dictation_stats",
            "The user's dictation totals: words dictated, words today, speaking speed, \
             minutes saved versus typing, and day streak.",
            schema(json!({ "type": "object", "properties": {} })),
        )),
    ]
}

/// A tool failure the agent should see.
struct ToolError(String);

impl From<anyhow::Error> for ToolError {
    fn from(e: anyhow::Error) -> Self {
        Self(e.to_string())
    }
}

type ToolResult = std::result::Result<Value, ToolError>;

fn fail<T>(message: impl Into<String>) -> std::result::Result<T, ToolError> {
    Err(ToolError(message.into()))
}

struct Args<'a>(Option<&'a JsonObject>);

impl Args<'_> {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.and_then(|a| a.get(key)).filter(|v| !v.is_null())
    }

    fn int(&self, key: &str) -> std::result::Result<Option<i64>, ToolError> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_i64()
                .map(Some)
                .ok_or_else(|| ToolError(format!("`{key}` must be an integer"))),
        }
    }

    fn required_int(&self, key: &str) -> std::result::Result<i64, ToolError> {
        self.int(key)?
            .ok_or_else(|| ToolError(format!("`{key}` is required")))
    }

    fn bool(&self, key: &str) -> std::result::Result<Option<bool>, ToolError> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_bool()
                .map(Some)
                .ok_or_else(|| ToolError(format!("`{key}` must be true or false"))),
        }
    }

    fn string(&self, key: &str) -> std::result::Result<String, ToolError> {
        match self.get(key).and_then(Value::as_str).map(str::trim) {
            Some(s) if !s.is_empty() => Ok(s.to_string()),
            _ => fail(format!("`{key}` must be a non-empty string")),
        }
    }

    fn limit(&self) -> std::result::Result<usize, ToolError> {
        Ok(self
            .int("limit")?
            .map_or(DEFAULT_LIMIT, |l| l.clamp(1, MAX_LIMIT as i64) as usize))
    }
}

fn date(unix_secs: i64) -> String {
    Local
        .timestamp_opt(unix_secs, 0)
        .single()
        .map(|d| d.to_rfc3339())
        .unwrap_or_default()
}

fn meeting_summary(m: &Meeting) -> Value {
    json!({
        "id": m.id,
        "title": m.title,
        "started_at": date(m.started_at),
        "duration_minutes": (m.duration_secs as f64 / 60.0).round() as i64,
        "status": m.status,
        "source": m.source,
        "open_tasks": m.open_tasks,
        "summary": m.summary,
    })
}

fn task_json(task: &MeetingTask, meeting_title: Option<&str>) -> Value {
    let mut value = json!({
        "id": task.id,
        "meeting_id": task.meeting_id,
        "text": task.text,
        "owner": task.owner,
        "done": task.done,
    });
    if let Some(title) = meeting_title {
        value["meeting_title"] = json!(title);
    }
    value
}

/// The first match of `pattern` in `text`, with some context either side.
fn snippet(text: &str, pattern: &Regex) -> Option<String> {
    let found = pattern.find(text)?;
    let mut start = found.start().saturating_sub(SNIPPET_CONTEXT);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (found.end() + SNIPPET_CONTEXT).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    let body = text[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!(
        "{}{body}{}",
        if start > 0 { "…" } else { "" },
        if end < text.len() { "…" } else { "" },
    ))
}

impl<L: Library> HeedMcp<L> {
    async fn run(&self, name: &str, args: Args<'_>) -> ToolResult {
        let lib = &self.library;
        match name {
            "list_meetings" => {
                let limit = args.limit()?;
                let meetings = lib.meetings()?;
                Ok(json!(meetings
                    .iter()
                    .take(limit)
                    .map(meeting_summary)
                    .collect::<Vec<_>>()))
            }
            "get_meeting" => {
                let id = args.required_int("id")?;
                let Some(detail) = lib.meeting(id).await? else {
                    return fail(format!("No meeting with id {id}"));
                };
                let mut value = meeting_summary(&detail.meeting);
                value["key_points"] = json!(detail.meeting.key_points);
                value["decisions"] = json!(detail.meeting.decisions);
                value["notes_error"] = json!(detail.meeting.notes_error);
                value["tasks"] = json!(detail
                    .tasks
                    .iter()
                    .map(|t| task_json(t, None))
                    .collect::<Vec<_>>());
                value["transcript"] = json!(detail.transcript);
                Ok(value)
            }
            "search" => {
                let query = args.string("query")?;
                let limit = args.limit()?;
                let pattern = RegexBuilder::new(&regex::escape(&query))
                    .case_insensitive(true)
                    .build()
                    .map_err(|e| ToolError(e.to_string()))?;
                self.search(&pattern, limit).await
            }
            "list_tasks" => {
                let include_done = args.bool("include_done")?.unwrap_or(false);
                let titles: std::collections::HashMap<i64, String> = lib
                    .meetings()?
                    .into_iter()
                    .map(|m| (m.id, m.title))
                    .collect();
                Ok(json!(lib
                    .tasks()?
                    .iter()
                    .filter(|t| include_done || !t.done)
                    .map(|t| task_json(t, titles.get(&t.meeting_id).map(String::as_str)))
                    .collect::<Vec<_>>()))
            }
            "add_task" => {
                let meeting_id = args.required_int("meeting_id")?;
                let text = args.string("text")?;
                if !lib.meetings()?.iter().any(|m| m.id == meeting_id) {
                    return fail(format!("No meeting with id {meeting_id}"));
                }
                Ok(task_json(&lib.add_task(meeting_id, &text)?, None))
            }
            "complete_task" => {
                let task_id = args.required_int("task_id")?;
                let done = args.bool("done")?.unwrap_or(true);
                let Some(mut task) = lib.tasks()?.into_iter().find(|t| t.id == task_id) else {
                    return fail(format!("No task with id {task_id}"));
                };
                lib.set_task_done(task_id, done)?;
                task.done = done;
                Ok(task_json(&task, None))
            }
            "get_dictation_stats" => Ok(json!(lib.dictation_stats()?)),
            _ => fail(format!("Unknown tool `{name}`")),
        }
    }

    async fn search(&self, pattern: &Regex, limit: usize) -> ToolResult {
        let mut results = Vec::new();
        for meeting in self.library.meetings()? {
            if results.len() >= limit {
                break;
            }
            let detail = self.library.meeting(meeting.id).await?;
            let transcript = detail.and_then(|d| d.transcript).unwrap_or_default();
            let fields = [
                ("title", meeting.title.clone()),
                ("summary", meeting.summary.clone().unwrap_or_default()),
                ("key_points", meeting.key_points.join("\n")),
                ("decisions", meeting.decisions.join("\n")),
                ("transcript", transcript),
            ];
            if let Some((field, snippet)) = fields
                .iter()
                .find_map(|(field, text)| snippet(text, pattern).map(|s| (*field, s)))
            {
                results.push(json!({
                    "type": "meeting",
                    "meeting_id": meeting.id,
                    "title": meeting.title,
                    "started_at": date(meeting.started_at),
                    "field": field,
                    "snippet": snippet,
                }));
            }
        }
        let remaining = limit.saturating_sub(results.len());
        if remaining > 0 {
            for entry in self.library.search_dictations(pattern, remaining)? {
                let text = entry
                    .post_processed_text
                    .as_deref()
                    .filter(|t| pattern.is_match(t))
                    .unwrap_or(&entry.transcription_text);
                results.push(json!({
                    "type": "dictation",
                    "dictation_id": entry.id,
                    "created_at": date(entry.timestamp),
                    "snippet": snippet(text, pattern),
                }));
            }
        }
        Ok(json!(results))
    }
}

impl<L: Library> ServerHandler for HeedMcp<L> {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("heed", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Heed records the user's meetings and dictation on their computer. Use \
                 list_meetings or search to find a meeting, then get_meeting for its notes \
                 and transcript. Tasks are the action items from meetings.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        let result = match self
            .run(&request.name, Args(request.arguments.as_ref()))
            .await
        {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&value).unwrap_or_default(),
            )]),
            Err(ToolError(message)) => CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        Ok(result.into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::meetings::MeetingStore;
    use std::sync::Mutex;

    /// Meetings in a temp store; dictations in memory.
    pub struct TestLibrary {
        pub store: MeetingStore,
        pub dictations: Mutex<Vec<HistoryEntry>>,
        _dir: tempfile::TempDir,
    }

    impl TestLibrary {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                store: MeetingStore::open(dir.path().join("meetings.db")).unwrap(),
                dictations: Mutex::new(Vec::new()),
                _dir: dir,
            }
        }
    }

    impl Library for TestLibrary {
        fn meetings(&self) -> Result<Vec<Meeting>> {
            self.store.list()
        }

        fn meeting(&self, id: i64) -> impl Future<Output = Result<Option<MeetingDetail>>> + Send {
            let detail = (|| {
                let Some(meeting) = self.store.get(id)? else {
                    return Ok(None);
                };
                Ok(Some(MeetingDetail {
                    tasks: self.store.tasks(Some(id))?,
                    transcript: self.store.transcript(id)?,
                    meeting,
                }))
            })();
            std::future::ready(detail)
        }

        fn tasks(&self) -> Result<Vec<MeetingTask>> {
            self.store.tasks(None)
        }

        fn add_task(&self, meeting_id: i64, text: &str) -> Result<MeetingTask> {
            self.store.add_task(meeting_id, text)
        }

        fn set_task_done(&self, task_id: i64, done: bool) -> Result<()> {
            self.store.set_task_done(task_id, done)
        }

        fn search_dictations(&self, pattern: &Regex, limit: usize) -> Result<Vec<HistoryEntry>> {
            Ok(self
                .dictations
                .lock()
                .unwrap()
                .iter()
                .filter(|e| pattern.is_match(&e.transcription_text))
                .take(limit)
                .cloned()
                .collect())
        }

        fn dictation_stats(&self) -> Result<DictationStats> {
            Ok(DictationStats {
                total_words: 1200,
                ..Default::default()
            })
        }
    }

    #[test]
    fn snippet_keeps_context_and_char_boundaries() {
        let pattern = RegexBuilder::new("budget")
            .case_insensitive(true)
            .build()
            .unwrap();
        let text = format!("{}The BUDGET is final{}", "é".repeat(100), "ü".repeat(100));
        let s = snippet(&text, &pattern).unwrap();
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains("The BUDGET is final"));
        assert_eq!(snippet("short budget", &pattern).unwrap(), "short budget");
        assert!(snippet("nothing", &pattern).is_none());
    }

    #[test]
    fn every_tool_has_an_object_schema() {
        for tool in tools() {
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
            assert!(tool.description.is_some());
        }
    }
}
