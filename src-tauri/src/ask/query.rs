//! Turns a question into what retrieval needs: search words, a safe FTS5
//! query, the kinds of notes it asks about, and a time window.

use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;

use super::dates::{self, DateRange};

/// At most this many search words; long questions keep their first ones.
const MAX_KEYWORDS: usize = 12;

/// Words that say nothing about what to look for.
const STOPWORDS: &[&str] = &[
    "a",
    "about",
    "above",
    "after",
    "again",
    "all",
    "also",
    "am",
    "an",
    "and",
    "any",
    "anything",
    "are",
    "as",
    "at",
    "be",
    "been",
    "before",
    "being",
    "between",
    "both",
    "but",
    "by",
    "can",
    "could",
    "did",
    "do",
    "does",
    "doing",
    "done",
    "during",
    "each",
    "else",
    "ever",
    "every",
    "few",
    "for",
    "from",
    "get",
    "got",
    "had",
    "has",
    "have",
    "having",
    "he",
    "her",
    "here",
    "hers",
    "him",
    "his",
    "how",
    "i",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "just",
    "know",
    "let",
    "like",
    "me",
    "mention",
    "mentioned",
    "more",
    "most",
    "much",
    "my",
    "no",
    "nor",
    "not",
    "now",
    "of",
    "off",
    "on",
    "once",
    "only",
    "or",
    "other",
    "our",
    "ours",
    "out",
    "over",
    "own",
    "please",
    "same",
    "say",
    "said",
    "says",
    "she",
    "should",
    "so",
    "some",
    "someone",
    "something",
    "such",
    "talk",
    "talked",
    "talking",
    "tell",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "things",
    "this",
    "those",
    "through",
    "to",
    "too",
    "under",
    "until",
    "up",
    "us",
    "very",
    "was",
    "we",
    "were",
    "what",
    "whats",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
    "yours",
    "meeting",
    "meetings",
    "call",
    "calls",
    "discuss",
    "discussed",
    "discussion",
    "anyone",
    "everyone",
];

/// Title words too generic to pick out a meeting by.
const GENERIC_TITLE_WORDS: &[&str] = &["untitled", "chat", "notes", "quick"];

/// Kinds of indexed text a question can ask for without naming a topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Intent {
    Decisions,
    Tasks,
    Summary,
}

/// Everything retrieval needs to know about a question.
#[derive(Debug, Default)]
pub struct QueryPlan {
    /// Lowercased search words, stopwords and date words removed.
    pub keywords: Vec<String>,
    /// An FTS5 MATCH expression, or `None` when there's nothing to search.
    pub fts: Option<String>,
    pub intents: Vec<Intent>,
    /// Meetings must have started in this window.
    pub range: Option<DateRange>,
    /// "The last 10 minutes": only the end of a meeting.
    pub last_minutes: Option<u32>,
}

impl QueryPlan {
    pub fn new<Tz: chrono::TimeZone>(question: &str, now: &chrono::DateTime<Tz>) -> Self {
        let dated = dates::parse(question, now);
        let keywords = keywords(&dated.rest);
        QueryPlan {
            fts: fts_query(&keywords),
            intents: intents(question),
            range: dated.range,
            last_minutes: last_minutes(question),
            keywords,
        }
    }
}

/// The words of `text` worth searching for, lowercased, in order, once each.
pub fn keywords(text: &str) -> Vec<String> {
    let stop: HashSet<&str> = STOPWORDS.iter().copied().collect();
    let mut seen = HashSet::new();
    text.split(|c: char| !c.is_alphanumeric())
        .map(|w| w.to_lowercase())
        .filter(|w| {
            let has_digit = w.chars().any(|c| c.is_ascii_digit());
            // One letter is noise; "q3" or "v2" are not.
            (w.chars().count() > 1 || has_digit) && !stop.contains(w.as_str())
        })
        .filter(|w| seen.insert(w.clone()))
        .take(MAX_KEYWORDS)
        .collect()
}

/// An FTS5 MATCH expression that finds rows with any of `keywords`.
///
/// Every word is a quoted string, so nothing the user types (quotes,
/// `NEAR`, `*`, `-`, column filters) is read as query syntax.
pub fn fts_query(keywords: &[String]) -> Option<String> {
    let terms: Vec<String> = keywords
        .iter()
        .filter(|k| !k.trim().is_empty())
        .map(|k| format!("\"{}\"", k.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

fn intent_patterns() -> &'static [(Intent, Regex)] {
    static PATTERNS: OnceLock<Vec<(Intent, Regex)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("intent pattern compiles");
        vec![
            (
                Intent::Decisions,
                re(r"(?i)\b(decid\w*|decision\w*|agree\w*|conclu\w*|settled|landed)\b"),
            ),
            (
                Intent::Tasks,
                re(r"(?i)\b(action\s+items?|to-?dos?|tasks?|follow[- ]?ups?|next\s+steps?|assigned|owe|owns?|responsible)\b"),
            ),
            (
                Intent::Summary,
                re(r"(?i)\b(summar\w*|recap\w*|overview|gist|tl;?dr|catch\s+me\s+up|what\s+happened|what\s+was\s+.+\s+about|key\s+points?)\b"),
            ),
        ]
    })
}

/// The kinds of notes the question asks for, if any.
pub fn intents(question: &str) -> Vec<Intent> {
    intent_patterns()
        .iter()
        .filter(|(_, re)| re.is_match(question))
        .map(|(intent, _)| *intent)
        .collect()
}

/// "the last 10 minutes" → 10.
pub fn last_minutes(question: &str) -> Option<u32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:last|past|previous)\s+(\d{1,3})\s+min(?:ute)?s?\b")
            .expect("minutes pattern compiles")
    });
    re.captures(question)
        .and_then(|c| c[1].parse().ok())
        .filter(|n| *n > 0)
}

/// How well a meeting's title is named by the question's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleMatch {
    None,
    /// One word in common: a hint, not a filter.
    Partial,
    /// Most of the title's words are in the question ("in the Q3 sync").
    Strong,
}

pub fn title_match(keywords: &[String], title: &str) -> TitleMatch {
    let words: Vec<String> = self::keywords(title)
        .into_iter()
        .filter(|w| !GENERIC_TITLE_WORDS.contains(&w.as_str()))
        .collect();
    if words.is_empty() {
        return TitleMatch::None;
    }
    let hits = words.iter().filter(|w| keywords.contains(w)).count();
    if hits >= 2 && hits * 3 >= words.len() * 2 {
        TitleMatch::Strong
    } else if hits >= 1 {
        TitleMatch::Partial
    } else {
        TitleMatch::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn words(text: &str) -> Vec<String> {
        keywords(text)
    }

    #[test]
    fn keywords_drop_filler_and_keep_short_codes() {
        assert_eq!(
            words("What did Priya say about the Windows installer?"),
            vec!["priya", "windows", "installer"]
        );
        assert_eq!(words("Q3 plan, v2 or v3?"), vec!["q3", "plan", "v2", "v3"]);
        assert_eq!(words("Pricing pricing PRICING"), vec!["pricing"]);
        assert!(words("what did we say?").is_empty());
    }

    #[test]
    fn keywords_keep_accents_and_non_latin_words() {
        assert_eq!(words("Siobhán's café"), vec!["siobhán", "café"]);
        assert_eq!(words("会議 予算"), vec!["会議", "予算"]);
    }

    #[test]
    fn fts_query_quotes_every_word() {
        assert_eq!(
            fts_query(&["pricing".into(), "legal".into()]).as_deref(),
            Some("\"pricing\" OR \"legal\"")
        );
        assert_eq!(fts_query(&[]), None);
    }

    #[test]
    fn fts_query_escapes_syntax_from_the_user() {
        // keywords() already splits these out; fts_query must still be safe
        // with anything it's handed.
        let hostile = vec![
            "a\"b".to_string(),
            "NEAR".to_string(),
            "title:x".to_string(),
            "*".to_string(),
        ];
        assert_eq!(
            fts_query(&hostile).as_deref(),
            Some("\"a\"\"b\" OR \"NEAR\" OR \"title:x\" OR \"*\"")
        );
    }

    #[test]
    fn hostile_input_is_a_valid_match_expression() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE VIRTUAL TABLE t USING fts5(text);")
            .unwrap();
        conn.execute("INSERT INTO t (text) VALUES ('near the title')", [])
            .unwrap();
        for question in [
            "\"unbalanced",
            "NEAR(a b) AND OR NOT",
            "title:near* -x ^y",
            "a\"b\" OR \"",
            "()",
        ] {
            let mut terms = keywords(question);
            terms.push(question.to_string());
            let fts = fts_query(&terms).unwrap();
            let count: i64 = conn
                .query_row("SELECT count(*) FROM t WHERE t MATCH ?1", [&fts], |r| {
                    r.get(0)
                })
                .unwrap_or_else(|e| panic!("{question:?} -> {fts:?}: {e}"));
            assert!(count <= 1);
        }
    }

    #[test]
    fn intents_from_plain_questions() {
        assert_eq!(intents("What did we decide?"), vec![Intent::Decisions]);
        assert_eq!(intents("What are my action items?"), vec![Intent::Tasks]);
        assert_eq!(
            intents("Summarise the last 10 minutes"),
            vec![Intent::Summary]
        );
        assert!(intents("Who is Priya?").is_empty());
    }

    #[test]
    fn last_minutes_reads_the_window() {
        assert_eq!(last_minutes("Summarise the last 10 minutes"), Some(10));
        assert_eq!(last_minutes("past 5 mins"), Some(5));
        assert_eq!(last_minutes("last week"), None);
    }

    #[test]
    fn titles_match_by_their_words() {
        let q = words("What did we decide in the Q3 sync?");
        assert_eq!(title_match(&q, "Q3 launch sync"), TitleMatch::Strong);
        assert_eq!(title_match(&q, "Weekly sync"), TitleMatch::Partial);
        assert_eq!(title_match(&q, "1:1 with Sam"), TitleMatch::None);
        assert_eq!(title_match(&q, ""), TitleMatch::None);
    }

    #[test]
    fn plan_takes_dates_out_of_the_search_words() {
        let now = Utc.with_ymd_and_hms(2026, 11, 18, 15, 0, 0).unwrap();
        let plan = QueryPlan::new("What did we decide last week about pricing?", &now);
        assert_eq!(plan.keywords, vec!["decide", "pricing"]);
        assert!(plan.range.is_some());
        assert_eq!(plan.intents, vec![Intent::Decisions]);
        assert_eq!(plan.fts.as_deref(), Some("\"decide\" OR \"pricing\""));
    }
}
