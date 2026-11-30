//! Turns a meeting transcript into structured notes with the user's
//! post-processing provider. A long transcript is written up in parts, and
//! the parts' notes are then merged.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::ops::Range;
use std::time::Duration;

use crate::actions::strip_think_block;
use crate::llm_client::{send_chat_completion, send_chat_completion_with_schema};
use crate::settings::{
    AppSettings, PostProcessApiFormat, PostProcessProvider, APPLE_INTELLIGENCE_PROVIDER_ID,
};

/// Returned as the error when no usable provider is configured, so the UI can
/// point the user at the provider settings instead of showing a raw message.
pub const NO_PROVIDER: &str = "no_provider";

const MAX_VOCABULARY: usize = 15;

/// One request. Long enough for a slow local model on a long part.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);
const TIMED_OUT: &str = "The AI provider didn't answer in time";
const EMPTY_REPLY: &str = "The AI provider returned an empty reply";
/// Before the one retry of a request that failed for a passing reason.
const RETRY_DELAY: Duration = Duration::from_secs(3);

/// Transcript sent in one request, in bytes: about 10k tokens of English,
/// which fits the context of most local models. Longer transcripts are
/// written up in parts.
const MAX_REQUEST_BYTES: usize = 40_000;

/// The notes' JSON format, shared by every prompt.
macro_rules! notes_format {
    () => {
        "Reply with a single JSON object and nothing else:
{
  \"title\": short title for the meeting, at most 8 words,
  \"summary\": 2-4 sentences on what the meeting was about and where it landed,
  \"key_points\": the main points discussed, one short sentence each,
  \"decisions\": things that were agreed or decided; empty if none,
  \"action_items\": [{\"text\": the task, starting with a verb, \"owner\": who will do it, or null}],
  \"vocabulary\": names, products, acronyms and jargon from the meeting that speech recognition is likely to misspell, spelled as the context implies; at most 15
}

"
    };
}

macro_rules! transcript_intro {
    () => {
        "You write notes from meeting transcripts. \
The transcript comes from speech recognition, so expect misheard words. \
Paragraphs may start with a speaker's name, as \"Name: what they said\"; when they do, \
use the names for owners and decisions. Otherwise there are no speaker labels.

"
    };
}

const SYSTEM_PROMPT: &str = concat!(
    transcript_intro!(),
    notes_format!(),
    "Only include what the transcript supports. Do not invent owners, dates or decisions. \
Write in the language of the transcript."
);

const PART_PROMPT: &str = concat!(
    transcript_intro!(),
    "The transcript is one part of a longer meeting. Write notes for this part only; \
they will be merged with the notes of the other parts.

",
    notes_format!(),
    "Only include what the transcript supports. Do not invent owners, dates or decisions. \
Write in the language of the transcript."
);

const MERGE_PROMPT: &str = concat!(
    "You merge notes written for consecutive parts of one meeting into notes for the \
whole meeting. The parts are a JSON array, in the order they happened. \
Combine points that repeat, keep owners and other names exactly as the parts give them, \
and keep things in the order they happened. The summary covers the whole meeting.

",
    notes_format!(),
    "Only include what the parts support. Do not invent owners, dates or decisions. \
Write in the language of the notes."
);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ActionItem {
    pub text: String,
    pub owner: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MeetingNotes {
    pub title: String,
    pub summary: String,
    pub key_points: Vec<String>,
    pub decisions: Vec<String>,
    pub action_items: Vec<ActionItem>,
    pub vocabulary: Vec<String>,
}

fn schema() -> Value {
    let strings = json!({ "type": "array", "items": { "type": "string" } });
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "summary": { "type": "string" },
            "key_points": strings,
            "decisions": strings,
            "action_items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "owner": { "type": ["string", "null"] }
                    },
                    "required": ["text", "owner"],
                    "additionalProperties": false
                }
            },
            "vocabulary": strings
        },
        "required": ["title", "summary", "key_points", "decisions", "action_items", "vocabulary"],
        "additionalProperties": false
    })
}

/// One request for notes: the system prompt, and what it is about.
#[derive(Clone, Debug)]
struct Request {
    system: &'static str,
    /// What `body` is, for providers that take one combined prompt.
    label: &'static str,
    body: String,
}

/// The user's post-processing provider, ready to ask.
struct Llm {
    provider: PostProcessProvider,
    model: String,
    api_key: String,
    disable_reasoning: bool,
}

impl Llm {
    fn from_settings(settings: &AppSettings) -> Result<Self, String> {
        let provider = settings
            .active_post_process_provider()
            .filter(|p| p.id != APPLE_INTELLIGENCE_PROVIDER_ID)
            .cloned()
            .ok_or_else(|| NO_PROVIDER.to_string())?;
        let model = settings
            .post_process_models
            .get(&provider.id)
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .ok_or_else(|| NO_PROVIDER.to_string())?;
        let api_key = settings
            .post_process_api_keys
            .get(&provider.id)
            .cloned()
            .unwrap_or_default();
        let disable_reasoning = matches!(provider.id.as_str(), "custom" | "openrouter");
        Ok(Self {
            provider,
            model,
            api_key,
            disable_reasoning,
        })
    }

    /// Asks once more if the first try failed for a passing reason.
    async fn ask(&self, request: Request) -> Result<String, String> {
        with_retry(RETRY_DELAY, || self.ask_once(request.clone())).await
    }

    async fn ask_once(&self, request: Request) -> Result<String, String> {
        let sent = async {
            if self.provider.supports_structured_output
                && self.provider.api_format != PostProcessApiFormat::Anthropic
            {
                send_chat_completion_with_schema(
                    &self.provider,
                    self.api_key.clone(),
                    &self.model,
                    request.body,
                    Some(request.system.to_string()),
                    Some(schema()),
                    self.disable_reasoning,
                )
                .await
            } else {
                let prompt = format!("{}\n\n{}:\n{}", request.system, request.label, request.body);
                send_chat_completion(
                    &self.provider,
                    self.api_key.clone(),
                    &self.model,
                    prompt,
                    self.disable_reasoning,
                )
                .await
            }
        };
        tokio::time::timeout(REQUEST_TIMEOUT, sent)
            .await
            .map_err(|_| TIMED_OUT.to_string())??
            .ok_or_else(|| EMPTY_REPLY.to_string())
    }
}

pub async fn generate(settings: &AppSettings, transcript: &str) -> Result<MeetingNotes, String> {
    let llm = Llm::from_settings(settings)?;
    let reply = write(transcript, MAX_REQUEST_BYTES, |request| llm.ask(request)).await?;
    parse(&reply, &settings.custom_words)
}

/// The notes reply for `transcript`: one request when it fits in
/// `max_bytes`, else notes for each part, merged.
async fn write<F, Fut>(transcript: &str, max_bytes: usize, ask: F) -> Result<String, String>
where
    F: Fn(Request) -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    let parts = split_transcript(transcript, max_bytes);
    if parts.len() <= 1 {
        return ask(Request {
            system: SYSTEM_PROMPT,
            label: "Transcript",
            body: transcript.to_string(),
        })
        .await;
    }

    // In order, one at a time: a local model serves one request anyway.
    let mut notes = Vec::with_capacity(parts.len());
    for part in parts {
        let reply = ask(Request {
            system: PART_PROMPT,
            label: "Transcript",
            body: part,
        })
        .await?;
        notes.push(parse(&reply, &[])?);
    }

    // Merge consecutive notes in groups that fit a request, until one group
    // holds them all.
    loop {
        let json: Vec<String> = notes
            .iter()
            .map(|n| serde_json::to_string(n).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        let groups = pack(&json, max_bytes);
        let merge = |range: Range<usize>| {
            ask(Request {
                system: MERGE_PROMPT,
                label: "Notes",
                body: format!("[{}]", json[range].join(",\n")),
            })
        };
        // A single part's notes that don't fit can't be merged smaller.
        if groups.len() == 1 || groups.iter().all(|g| g.len() == 1) {
            return merge(0..json.len()).await;
        }
        let mut merged = Vec::with_capacity(groups.len());
        for group in groups {
            if group.len() == 1 {
                merged.push(notes[group.start].clone());
            } else {
                merged.push(parse(&merge(group).await?, &[])?);
            }
        }
        notes = merged;
    }
}

/// Consecutive runs of `items` whose total fits in `max_bytes`; an item
/// too big on its own is a run of one.
fn pack(items: &[String], max_bytes: usize) -> Vec<Range<usize>> {
    let mut groups = Vec::new();
    let mut start = 0;
    let mut size = 0;
    for (i, item) in items.iter().enumerate() {
        let len = item.len() + 2;
        if i > start && size + len > max_bytes {
            groups.push(start..i);
            start = i;
            size = 0;
        }
        size += len;
    }
    if start < items.len() {
        groups.push(start..items.len());
    }
    groups
}

/// Cuts a transcript into parts of at most `max_bytes`, between paragraphs,
/// so a speaker's turn stays whole. A paragraph too long on its own is cut
/// between words, and each piece keeps the speaker's name.
fn split_transcript(transcript: &str, max_bytes: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut add = |paragraph: &str, parts: &mut Vec<String>| {
        if !part.is_empty() && part.len() + 2 + paragraph.len() > max_bytes {
            parts.push(std::mem::take(&mut part));
        }
        if !part.is_empty() {
            part.push_str("\n\n");
        }
        part.push_str(paragraph);
    };
    for paragraph in transcript.lines().map(str::trim).filter(|p| !p.is_empty()) {
        if paragraph.len() <= max_bytes {
            add(paragraph, &mut parts);
            continue;
        }
        let label = speaker(paragraph);
        let prefix = label.map(|name| format!("{name}: ")).unwrap_or_default();
        let mut piece = String::new();
        for word in paragraph.split_inclusive(char::is_whitespace) {
            if piece.len() > prefix.len() && piece.len() + word.len() > max_bytes {
                add(piece.trim_end(), &mut parts);
                piece = prefix.clone();
            }
            piece.push_str(word);
        }
        add(piece.trim_end(), &mut parts);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

/// The name a paragraph starts with, as "Name: what they said".
fn speaker(paragraph: &str) -> Option<&str> {
    let (name, _) = paragraph.split_once(": ")?;
    let plausible =
        !name.is_empty() && name.chars().count() <= 40 && !name.contains(['.', '!', '?', ',', ':']);
    plausible.then_some(name)
}

/// Runs `attempt`, and once more after `delay` if it failed for a reason
/// that may pass: a timeout, a dropped connection, rate limiting or a
/// server error.
async fn with_retry<F, Fut>(delay: Duration, attempt: F) -> Result<String, String>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    match attempt().await {
        Err(e) if is_transient(&e) => {
            log::warn!("The AI provider failed ({e}); trying once more");
            tokio::time::sleep(delay).await;
            attempt().await
        }
        result => result,
    }
}

fn is_transient(error: &str) -> bool {
    if error == TIMED_OUT || error == EMPTY_REPLY {
        return true;
    }
    if let Some(status) = error
        .strip_prefix("API request failed with status ")
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse::<u16>().ok())
    {
        return matches!(status, 408 | 409 | 425 | 429 | 500..=599);
    }
    // Network failures carry reqwest's kinds, as "(kind: request, timeout, url: ...)".
    let Some((_, rest)) = error.split_once("(kind: ") else {
        return false;
    };
    let kinds = rest.split([')', ':']).next().unwrap_or_default();
    let kinds: Vec<&str> = kinds.split(", ").map(str::trim).collect();
    !kinds.contains(&"builder")
        && kinds
            .iter()
            .any(|kind| matches!(*kind, "connect" | "request" | "timeout" | "body"))
}

/// Parses the model's reply, tolerating prose or code fences around the JSON.
fn parse(reply: &str, known_words: &[String]) -> Result<MeetingNotes, String> {
    let reply = strip_think_block(reply);
    let json = match (reply.find('{'), reply.rfind('}')) {
        (Some(start), Some(end)) if start < end => &reply[start..=end],
        _ => return Err("The AI provider didn't return notes".into()),
    };
    let mut notes: MeetingNotes = serde_json::from_str(json)
        .map_err(|e| format!("Couldn't read the notes the AI provider returned: {e}"))?;

    notes.title = notes.title.trim().to_string();
    notes.summary = notes.summary.trim().to_string();
    tidy(&mut notes.key_points);
    tidy(&mut notes.decisions);
    notes
        .action_items
        .retain(|item| !item.text.trim().is_empty());
    for item in &mut notes.action_items {
        item.text = item.text.trim().to_string();
        item.owner = item
            .owner
            .take()
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty());
    }

    // Only suggest words the user hasn't already taught Handy.
    tidy(&mut notes.vocabulary);
    notes
        .vocabulary
        .retain(|word| !known_words.iter().any(|k| k.eq_ignore_ascii_case(word)));
    let mut seen = Vec::<String>::new();
    notes.vocabulary.retain(|word| {
        let fresh = !seen.iter().any(|s| s.eq_ignore_ascii_case(word));
        if fresh {
            seen.push(word.clone());
        }
        fresh
    });
    notes.vocabulary.truncate(MAX_VOCABULARY);

    Ok(notes)
}

fn tidy(items: &mut Vec<String>) {
    for item in items.iter_mut() {
        *item = item.trim().to_string();
    }
    items.retain(|item| !item.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[test]
    fn parses_json_wrapped_in_prose_and_fences() {
        let reply = "Here are the notes:\n```json\n{\"title\":\" Sync \",\"summary\":\"s\",\
            \"key_points\":[\"a\",\" \"],\"decisions\":[],\
            \"action_items\":[{\"text\":\"Ship it\",\"owner\":\"\"},{\"text\":\" \",\"owner\":null}],\
            \"vocabulary\":[\"Tauri\",\"tauri\",\"Handy\"]}\n```";
        let notes = parse(reply, &["handy".to_string()]).unwrap();

        assert_eq!(notes.title, "Sync");
        assert_eq!(notes.key_points, vec!["a"]);
        assert_eq!(notes.action_items.len(), 1);
        assert_eq!(notes.action_items[0].owner, None);
        assert_eq!(notes.vocabulary, vec!["Tauri"]);
    }

    #[test]
    fn missing_fields_default_to_empty() {
        let notes = parse("{\"summary\":\"Short call.\"}", &[]).unwrap();
        assert_eq!(notes.summary, "Short call.");
        assert!(notes.action_items.is_empty());
    }

    #[test]
    fn rejects_a_reply_without_json() {
        assert!(parse("Sorry, I can't help with that.", &[]).is_err());
    }

    #[test]
    fn transcripts_split_between_turns_and_keep_the_speaker() {
        let transcript =
            "Ana: one two three\n\nBo: four five\n\nAna: six seven eight nine ten eleven twelve";
        assert_eq!(
            split_transcript(transcript, 34),
            vec![
                "Ana: one two three\n\nBo: four five",
                "Ana: six seven eight nine ten",
                "Ana: eleven twelve"
            ]
        );
        assert_eq!(split_transcript(transcript, 1_000).len(), 1);
    }

    #[test]
    fn packs_consecutive_items_that_fit() {
        let items: Vec<String> = ["aaaa", "bbbb", "cccccccccccc", "dd"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(pack(&items, 12), vec![0..2, 2..3, 3..4]);
    }

    /// Answers like a model would: a part's notes hold its first paragraph as
    /// their one key point, and a merge lists every part's points in the
    /// order given.
    fn fake_model(
        log: &Mutex<Vec<Request>>,
    ) -> impl Fn(Request) -> std::future::Ready<Result<String, String>> + '_ {
        move |request: Request| {
            let points: Vec<String> = if request.system == MERGE_PROMPT {
                let parts: Vec<MeetingNotes> = serde_json::from_str(&request.body).unwrap();
                parts.into_iter().flat_map(|n| n.key_points).collect()
            } else {
                request
                    .body
                    .split("\n\n")
                    .take(1)
                    .map(String::from)
                    .collect()
            };
            log.lock().unwrap().push(request);
            std::future::ready(Ok(json!({ "title": "T", "key_points": points }).to_string()))
        }
    }

    #[tokio::test]
    async fn a_short_transcript_is_one_request() {
        let log = Mutex::new(Vec::new());
        let reply = write("Ana: Hi.\n\nBo: Hello.", 1_000, fake_model(&log))
            .await
            .unwrap();
        let log = log.into_inner().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].system, SYSTEM_PROMPT);
        assert_eq!(log[0].body, "Ana: Hi.\n\nBo: Hello.");
        assert_eq!(parse(&reply, &[]).unwrap().key_points, vec!["Ana: Hi."]);
    }

    #[tokio::test]
    async fn a_long_transcript_is_summarized_in_parts_and_merged_in_order() {
        let transcript: String = (0..120)
            .map(|i| format!("Speaker {}: line {i:03}", i % 3))
            .collect::<Vec<_>>()
            .join("\n\n");
        let max_bytes = 260;
        let parts = split_transcript(&transcript, max_bytes);
        assert!(parts.len() > 4);

        let log = Mutex::new(Vec::new());
        let reply = write(&transcript, max_bytes, fake_model(&log))
            .await
            .unwrap();
        let log = log.into_inner().unwrap();

        // Parts are written up in the order they happened.
        let asked: Vec<&str> = log
            .iter()
            .filter(|r| r.system == PART_PROMPT)
            .map(|r| r.body.as_str())
            .collect();
        assert_eq!(asked, parts);
        // Too many for one merge: merged in rounds, and still in order.
        let merges = log.iter().filter(|r| r.system == MERGE_PROMPT).count();
        assert!(merges > 1, "{merges} merges");
        let firsts: Vec<String> = parts
            .iter()
            .map(|p| p.split("\n\n").next().unwrap().to_string())
            .collect();
        assert_eq!(parse(&reply, &[]).unwrap().key_points, firsts);
    }

    #[tokio::test]
    async fn retries_once_on_a_passing_failure_only() {
        let tries = AtomicUsize::new(0);
        let flaky = || {
            let n = tries.fetch_add(1, Ordering::SeqCst);
            std::future::ready(if n == 0 {
                Err("API request failed with status 503 Service Unavailable: busy".to_string())
            } else {
                Ok("notes".to_string())
            })
        };
        assert_eq!(with_retry(Duration::ZERO, flaky).await.unwrap(), "notes");
        assert_eq!(tries.load(Ordering::SeqCst), 2);

        let tries = AtomicUsize::new(0);
        let refused = || {
            tries.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Err::<String, _>(
                "API request failed with status 401 Unauthorized: bad key".to_string(),
            ))
        };
        assert!(with_retry(Duration::ZERO, refused).await.is_err());
        assert_eq!(tries.load(Ordering::SeqCst), 1);

        let tries = AtomicUsize::new(0);
        let down = || {
            tries.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Err::<String, _>(TIMED_OUT.to_string()))
        };
        assert!(with_retry(Duration::ZERO, down).await.is_err());
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn tells_passing_failures_from_lasting_ones() {
        assert!(is_transient(
            "HTTP request failed (kind: request, timeout, url: http://localhost/v1)"
        ));
        assert!(is_transient("HTTP request failed (kind: connect): refused"));
        assert!(is_transient(
            "API request failed with status 429 Too Many Requests: slow down"
        ));
        assert!(!is_transient(
            "API request failed with status 400 Bad Request: no"
        ));
        assert!(!is_transient("Failed to build HTTP client (kind: builder)"));
        assert!(!is_transient("Failed to parse API response (kind: decode)"));
        assert!(!is_transient(NO_PROVIDER));
    }
}
