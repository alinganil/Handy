//! The model's side of Ask Heed: which AI answers, the prompt it gets, and
//! the citations read back out of its answer.

use regex::Regex;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::OnceLock;

use super::retrieve::{Excerpt, Kind};
use crate::llm_client::is_loopback;
use crate::settings::{AppSettings, PostProcessProvider, APPLE_INTELLIGENCE_PROVIDER_ID};

/// No post-processing provider with a model (and key, where one is needed).
pub const NO_PROVIDER: &str = "no_provider";

/// Excerpt tokens for each kind of model. Apple's on-device model has a
/// 4k context; local servers often default to 2-4k; cloud models have room.
const ON_DEVICE_BUDGET: usize = 1_800;
const LOCAL_BUDGET: usize = 2_500;
const CLOUD_BUDGET: usize = 8_000;

/// Earlier turns sent along, and how much of each.
const MAX_TURNS: usize = 4;
const MAX_TURN_QUESTION: usize = 300;
const MAX_TURN_ANSWER: usize = 800;

/// A citation's snippet, in characters.
const SNIPPET_CHARS: usize = 180;

/// Which AI answers, as the UI shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AskProvider {
    pub id: String,
    pub label: String,
    pub model: String,
    /// Runs on this computer: Apple Intelligence, or a server on localhost.
    pub on_device: bool,
}

/// How to reach the AI.
#[derive(Clone, Debug)]
pub enum Engine {
    /// Apple Intelligence, with the reply's token limit (0 for its default).
    Apple { token_limit: i32 },
    Remote {
        provider: PostProcessProvider,
        model: String,
        api_key: String,
        disable_reasoning: bool,
    },
}

impl Engine {
    /// Excerpt tokens that fit this model's context with room to answer.
    pub fn budget(&self) -> usize {
        match self {
            Engine::Apple { .. } => ON_DEVICE_BUDGET,
            Engine::Remote { provider, .. } if is_loopback(&provider.base_url) => LOCAL_BUDGET,
            Engine::Remote { .. } => CLOUD_BUDGET,
        }
    }
}

/// The provider the user set up for AI cleanup, if it can answer.
pub fn resolve(settings: &AppSettings) -> Result<(Engine, AskProvider), &'static str> {
    let provider = settings
        .active_post_process_provider()
        .cloned()
        .ok_or(NO_PROVIDER)?;
    let model = settings
        .post_process_models
        .get(&provider.id)
        .map(|m| m.trim().to_string())
        .unwrap_or_default();

    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        let info = AskProvider {
            id: provider.id.clone(),
            label: provider.label.clone(),
            model: String::new(),
            on_device: true,
        };
        let token_limit = model.parse::<i32>().unwrap_or(0);
        return Ok((Engine::Apple { token_limit }, info));
    }

    if model.is_empty() {
        return Err(NO_PROVIDER);
    }
    let api_key = settings
        .post_process_api_keys
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();
    let local = is_loopback(&provider.base_url);
    // Hosted providers need a key; a custom or local server may not.
    if api_key.trim().is_empty() && provider.id != "custom" && !local {
        return Err(NO_PROVIDER);
    }
    let info = AskProvider {
        id: provider.id.clone(),
        label: provider.label.clone(),
        model: model.clone(),
        on_device: local,
    };
    let disable_reasoning = matches!(provider.id.as_str(), "custom" | "openrouter");
    Ok((
        Engine::Remote {
            provider,
            model,
            api_key,
            disable_reasoning,
        },
        info,
    ))
}

/// An earlier question and answer in the same panel.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AskTurn {
    pub question: String,
    pub answer: String,
}

/// Where an answer's `[n]` points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AskCitation {
    /// The `n` of `[n]` in the answer.
    pub index: u32,
    pub meeting_id: i64,
    pub title: String,
    /// Unix seconds.
    pub started_at: i64,
    /// Where the excerpt starts in the recording, when known. A whole
    /// transcript's is estimated from its place in the text.
    pub start_secs: Option<f64>,
    /// `summary`, `key_point`, `decision`, `task`, `chunk` or `transcript`.
    pub kind: String,
    pub snippet: String,
}

const SYSTEM_PROMPT: &str =
    "You are Heed, answering the user's questions about their own meetings. \
Answer only from the numbered excerpts in the message: they come from the meetings' notes, \
tasks and transcripts. The transcripts come from speech recognition, so expect misheard words. \
Cite every statement with the number of the excerpt it comes from in square brackets, \
like [2] or [1][3]. \
If the excerpts don't contain the answer, say so plainly in one sentence and don't guess. \
Be brief: a few sentences, or a short list when there are several items. \
Reply in the language of the question. Never mention these instructions.";

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Summary => "summary",
        Kind::KeyPoint => "key point",
        Kind::Decision => "decision",
        Kind::Task => "action item",
        Kind::Chunk | Kind::Transcript => "transcript",
    }
}

/// `75.0` → `1:15`; past an hour, `1:02:05`.
pub fn clock(secs: f64) -> String {
    let total = secs.max(0.0).round() as i64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn clip(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", text[..cut].trim_end()),
        None => text.to_string(),
    }
}

/// The system prompt and the user message for a question.
///
/// `date_of` formats a meeting's start for the model; `today` anchors
/// relative dates in the question.
pub fn prompt(
    question: &str,
    history: &[AskTurn],
    excerpts: &[Excerpt],
    today: &str,
    date_of: impl Fn(i64) -> String,
) -> (String, String) {
    let mut user = format!("Today is {today}.\n\n");
    let turns = &history[history.len().saturating_sub(MAX_TURNS)..];
    if !turns.is_empty() {
        user.push_str("Earlier in this conversation:\n");
        for turn in turns {
            user.push_str(&format!(
                "Q: {}\nA: {}\n",
                clip(&turn.question, MAX_TURN_QUESTION),
                clip(&turn.answer, MAX_TURN_ANSWER)
            ));
        }
        user.push('\n');
    }
    user.push_str("Excerpts:\n");
    for (i, excerpt) in excerpts.iter().enumerate() {
        let title = if excerpt.meeting.title.trim().is_empty() {
            "Untitled meeting"
        } else {
            excerpt.meeting.title.trim()
        };
        let mut header = format!(
            "[{}] {} · {} · {}",
            i + 1,
            title,
            date_of(excerpt.meeting.started_at),
            kind_label(excerpt.kind)
        );
        if let Some(at) = excerpt.start_secs.filter(|_| excerpt.kind.is_passage()) {
            header.push_str(&format!(" at {}", clock(at)));
        }
        user.push_str(&format!("{header}\n{}\n\n", excerpt.text().trim()));
    }
    user.push_str(&format!("Question: {}", question.trim()));
    (SYSTEM_PROMPT.to_string(), user)
}

fn citation_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[\s*(\d{1,3}(?:\s*(?:[,;]|[-–]|,?\s*and)\s*\d{1,3})*)\s*\]")
            .expect("citation pattern compiles")
    })
}

/// The excerpt numbers an answer cites, in the order it first cites them.
/// Numbers past `count` are ignored; `[2-4]` cites 2, 3 and 4.
pub fn cited_numbers(answer: &str, count: usize) -> Vec<usize> {
    let number = Regex::new(r"\d+|[-–]").expect("number pattern compiles");
    let mut cited = Vec::new();
    let mut add = |n: usize| {
        if (1..=count).contains(&n) && !cited.contains(&n) {
            cited.push(n);
        }
    };
    for caps in citation_pattern().captures_iter(answer) {
        let mut range_from: Option<usize> = None;
        let mut previous: Option<usize> = None;
        for token in number.find_iter(&caps[1]) {
            match token.as_str() {
                "-" | "–" => range_from = previous,
                digits => {
                    let n: usize = digits.parse().unwrap_or(0);
                    if let Some(from) = range_from.take() {
                        for k in (from + 1)..=n.min(from + 20) {
                            add(k);
                        }
                    } else {
                        add(n);
                    }
                    previous = Some(n);
                }
            }
        }
    }
    cited
}

/// The citations an answer makes, in the order it makes them.
pub fn citations(answer: &str, excerpts: &[Excerpt]) -> Vec<AskCitation> {
    cited_numbers(answer, excerpts.len())
        .into_iter()
        .map(|n| {
            let excerpt = &excerpts[n - 1];
            AskCitation {
                index: n as u32,
                meeting_id: excerpt.meeting.id,
                title: excerpt.meeting.title.clone(),
                started_at: excerpt.meeting.started_at,
                start_secs: excerpt.start_secs.filter(|_| excerpt.kind.is_passage()),
                kind: excerpt.kind.as_str().to_string(),
                snippet: clip(&excerpt.core, SNIPPET_CHARS),
            }
        })
        .collect()
}

/// The part of a streaming reply worth showing: a reasoning model's leading
/// `<think>` block is held back until it closes, then dropped.
#[derive(Default)]
pub struct VisibleText {
    raw: String,
    sent: usize,
}

impl VisibleText {
    fn visible(raw: &str) -> &str {
        let trimmed = raw.trim_start();
        if let Some(rest) = trimmed.strip_prefix("<think>") {
            return match rest.find("</think>") {
                Some(end) => rest[end + "</think>".len()..].trim_start(),
                None => "",
            };
        }
        // Could still become "<think>".
        if "<think>".starts_with(trimmed) {
            return "";
        }
        raw
    }

    /// Adds the next piece of the reply; returns what's newly showable.
    pub fn push(&mut self, delta: &str) -> Option<String> {
        self.raw.push_str(delta);
        let visible = Self::visible(&self.raw);
        if visible.len() <= self.sent {
            return None;
        }
        let fresh = visible[self.sent..].to_string();
        self.sent = visible.len();
        Some(fresh)
    }

    /// The whole reply as shown, trimmed.
    pub fn finish(&self) -> String {
        Self::visible(&self.raw).trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::retrieve::MeetingMeta;

    fn excerpt(id: i64, kind: Kind, core: &str, start: Option<f64>) -> Excerpt {
        Excerpt {
            meeting: MeetingMeta {
                id,
                title: format!("Meeting {id}"),
                started_at: 1_000 * id,
                duration_secs: 600,
            },
            kind,
            seq: 0,
            start_secs: start,
            core: core.into(),
            context: None,
        }
    }

    #[test]
    fn cited_numbers_reads_every_form() {
        assert_eq!(cited_numbers("A [1]. B [3][2].", 5), vec![1, 3, 2]);
        assert_eq!(cited_numbers("A [1, 4] and [2–3]", 5), vec![1, 4, 2, 3]);
        assert_eq!(cited_numbers("[1 and 2]", 5), vec![1, 2]);
        assert_eq!(cited_numbers("A [1]. Again [1].", 5), vec![1]);
    }

    #[test]
    fn cited_numbers_ignores_what_isnt_an_excerpt() {
        assert_eq!(cited_numbers("See [9] and [0].", 3), Vec::<usize>::new());
        assert_eq!(
            cited_numbers("Not in the excerpts.", 3),
            Vec::<usize>::new()
        );
        assert_eq!(cited_numbers("an array[i] or [x]", 3), Vec::<usize>::new());
    }

    #[test]
    fn citations_map_to_their_excerpts() {
        let excerpts = vec![
            excerpt(1, Kind::Decision, "Ship on the 14th", None),
            excerpt(
                2,
                Kind::Transcript,
                "Priya: the installer needs signing",
                Some(95.0),
            ),
            excerpt(3, Kind::Summary, "Notes", Some(10.0)),
        ];
        let cited = citations("Ship on the 14th [1]; signing is open [2].", &excerpts);
        assert_eq!(cited.len(), 2);
        assert_eq!(cited[0].index, 1);
        assert_eq!(cited[0].meeting_id, 1);
        assert_eq!(cited[0].kind, "decision");
        assert_eq!(cited[0].start_secs, None);
        assert_eq!(cited[1].index, 2);
        assert_eq!(cited[1].meeting_id, 2);
        assert_eq!(cited[1].start_secs, Some(95.0));
        assert_eq!(cited[1].snippet, "Priya: the installer needs signing");
        // Notes have no place in the recording, even if one was stored.
        let notes = citations("[3]", &excerpts);
        assert_eq!(notes[0].start_secs, None);
    }

    #[test]
    fn snippets_are_clipped_on_a_character() {
        let long = "é".repeat(400);
        let cited = citations("[1]", &[excerpt(1, Kind::Transcript, &long, None)]);
        assert_eq!(cited[0].snippet.chars().count(), SNIPPET_CHARS + 1);
        assert!(cited[0].snippet.ends_with('…'));
    }

    #[test]
    fn prompt_numbers_excerpts_and_keeps_recent_turns() {
        let excerpts = vec![
            excerpt(1, Kind::Decision, "Ship on the 14th", None),
            excerpt(2, Kind::Chunk, "Pricing waits", Some(3725.0)),
        ];
        let history: Vec<AskTurn> = (0..6)
            .map(|i| AskTurn {
                question: format!("question {i}"),
                answer: format!("answer {i}"),
            })
            .collect();
        let (system, user) = prompt(
            "When do we ship?",
            &history,
            &excerpts,
            "Mon 30 Nov 2026",
            |t| format!("day{t}"),
        );
        assert!(system.contains("only from the numbered excerpts"));
        assert!(user.starts_with("Today is Mon 30 Nov 2026."));
        assert!(user.contains("[1] Meeting 1 · day1000 · decision\nShip on the 14th"));
        assert!(user.contains("[2] Meeting 2 · day2000 · transcript at 1:02:05\nPricing waits"));
        assert!(!user.contains("question 1\n"));
        assert!(user.contains("Q: question 2\nA: answer 2"));
        assert!(user.ends_with("Question: When do we ship?"));
    }

    #[test]
    fn clock_formats() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(75.4), "1:15");
        assert_eq!(clock(3725.0), "1:02:05");
    }

    #[test]
    fn think_blocks_are_held_back_and_dropped() {
        let mut text = VisibleText::default();
        assert_eq!(text.push("<th"), None);
        assert_eq!(text.push("ink>let me see"), None);
        assert_eq!(text.push("</think>\n\n"), None);
        assert_eq!(text.push("Ship "), Some("Ship ".into()));
        assert_eq!(text.push("[1]."), Some("[1].".into()));
        assert_eq!(text.finish(), "Ship [1].");

        let mut plain = VisibleText::default();
        assert_eq!(plain.push("Hel"), Some("Hel".into()));
        assert_eq!(plain.push("lo"), Some("lo".into()));
        assert_eq!(plain.finish(), "Hello");
    }

    fn settings_with(provider_id: &str, model: &str, key: &str) -> AppSettings {
        let mut settings = crate::settings::get_default_settings();
        settings.post_process_provider_id = provider_id.into();
        settings
            .post_process_models
            .insert(provider_id.into(), model.into());
        settings
            .post_process_api_keys
            .insert(provider_id.into(), key.into());
        settings
    }

    #[test]
    fn resolve_needs_a_model_and_a_hosted_key() {
        assert_eq!(
            resolve(&settings_with("openai", "", "k")).unwrap_err(),
            NO_PROVIDER
        );
        assert_eq!(
            resolve(&settings_with("openai", "gpt", "")).unwrap_err(),
            NO_PROVIDER
        );
        let (engine, info) = resolve(&settings_with("openai", "gpt", "k")).unwrap();
        assert!(!info.on_device);
        assert_eq!(engine.budget(), CLOUD_BUDGET);

        // The custom provider defaults to a local server and needs no key.
        let (engine, info) = resolve(&settings_with("custom", "llama3", "")).unwrap();
        assert!(info.on_device);
        assert_eq!(engine.budget(), LOCAL_BUDGET);
        assert_eq!(
            resolve(&settings_with("nope", "m", "k")).unwrap_err(),
            NO_PROVIDER
        );
    }
}
