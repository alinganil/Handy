//! Snippets: saved text that a spoken trigger phrase inserts.
//!
//! A dictation that is only a trigger ("my LinkedIn", "insert my LinkedIn")
//! becomes the saved text, untouched. A trigger inside a longer dictation is
//! swapped for a placeholder so cleanup can't rewrite the saved text, then
//! the placeholder is swapped back.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct Snippet {
    pub id: String,
    /// What the user says, e.g. "my LinkedIn".
    pub trigger: String,
    /// What Heed types. May span lines.
    pub expansion: String,
}

/// Words a speaker may put before a trigger when it's the whole dictation.
const LEAD_INS: &[&str] = &["insert", "paste"];

/// Hesitations that never count against a match.
const FILLERS: &[&str] = &[
    "um", "umm", "uh", "uhh", "uhm", "er", "erm", "ah", "hmm", "mm",
];

/// What cleanup sees instead of an embedded expansion. Plain ASCII so models
/// copy it faithfully.
fn placeholder(index: usize) -> String {
    format!("[[SNIPPET_{}]]", index + 1)
}

const PLACEHOLDER_PREFIX: &str = "[[SNIPPET_";

/// A word of the dictation, lowercased, with its byte span in the original.
struct Word {
    norm: String,
    start: usize,
    end: usize,
}

/// Splits on anything that isn't a letter or digit, so punctuation and case
/// don't matter: "My LinkedIn," and "my linkedin" read the same.
fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push(Word {
                    norm: text[s..i].to_lowercase(),
                    start: s,
                    end: i,
                });
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(Word {
            norm: text[s..].to_lowercase(),
            start: s,
            end: text.len(),
        });
    }
    out
}

fn is_filler(word: &str) -> bool {
    FILLERS.contains(&word)
}

/// A trigger's words, fillers dropped.
fn trigger_words(trigger: &str) -> Vec<String> {
    words(trigger)
        .into_iter()
        .map(|w| w.norm)
        .filter(|w| !is_filler(w))
        .collect()
}

/// A trigger as matching sees it, for spotting two snippets that clash.
/// "Linked In" and "LinkedIn" clash: they match the same speech.
pub fn trigger_key(trigger: &str) -> String {
    trigger_words(trigger).concat()
}

/// The text with each embedded expansion held out of reach of cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protected {
    /// The dictation with placeholders where expansions go.
    pub text: String,
    expansions: Vec<String>,
}

impl Protected {
    fn untouched(text: &str) -> Self {
        Self {
            text: text.to_string(),
            expansions: Vec::new(),
        }
    }

    /// Puts the expansions back into `cleaned`. `None` when a placeholder was
    /// dropped, duplicated or invented, so the caller can fall back.
    pub fn restore(&self, cleaned: &str) -> Option<String> {
        if cleaned.matches(PLACEHOLDER_PREFIX).count() != self.expansions.len() {
            return None;
        }
        // Each placeholder once; with the count above, nothing else is left.
        let mut spans = Vec::with_capacity(self.expansions.len());
        for (i, expansion) in self.expansions.iter().enumerate() {
            let token = placeholder(i);
            let at = cleaned.find(&token)?;
            spans.push((at, at + token.len(), expansion.as_str()));
        }
        spans.sort_by_key(|(at, _, _)| *at);
        let mut out = String::with_capacity(cleaned.len());
        let mut copied = 0;
        for (start, end, expansion) in spans {
            out.push_str(&cleaned[copied..start]);
            out.push_str(expansion);
            copied = end;
        }
        out.push_str(&cleaned[copied..]);
        Some(out)
    }

    /// The dictation with expansions in place and no cleanup.
    pub fn plain(&self) -> String {
        self.restore(&self.text)
            .unwrap_or_else(|| self.text.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expanded {
    /// The whole dictation was a trigger: paste this as it is.
    Whole(String),
    /// Ordinary dictation, possibly with expansions held in placeholders.
    Text(Protected),
}

/// Finds the snippet a dictation calls for.
pub fn expand(snippets: &[Snippet], text: &str) -> Expanded {
    let triggers: Vec<Trigger> = snippets
        .iter()
        .filter(|s| !s.expansion.is_empty())
        .filter_map(Trigger::new)
        .collect();
    if triggers.is_empty() {
        return Expanded::Text(Protected::untouched(text));
    }

    let all = words(text);
    let spoken: Vec<&str> = all
        .iter()
        .map(|w| w.norm.as_str())
        .filter(|w| !is_filler(w))
        .collect();
    let bare = match spoken.first() {
        Some(first) if LEAD_INS.contains(first) => &spoken[1..],
        _ => &spoken[..],
    };
    if let Some(trigger) = triggers
        .iter()
        .find(|t| t.matches_all(bare) || t.matches_all(&spoken))
    {
        return Expanded::Whole(trigger.snippet.expansion.clone());
    }

    // Longest trigger first, so "my work email" wins over "my email".
    let mut ordered = triggers;
    ordered.sort_by_key(|t| std::cmp::Reverse(t.joined.len()));

    let mut protected = String::with_capacity(text.len());
    let mut expansions = Vec::new();
    let mut copied = 0;
    let mut i = 0;
    while i < all.len() {
        if is_filler(&all[i].norm) {
            i += 1;
            continue;
        }
        let found = ordered
            .iter()
            .find_map(|t| t.match_at(&all, i).map(|end| (end, t.snippet)));
        match found {
            Some((last, snippet)) => {
                protected.push_str(&text[copied..all[i].start]);
                protected.push_str(&placeholder(expansions.len()));
                expansions.push(snippet.expansion.clone());
                copied = all[last].end;
                i = last + 1;
            }
            None => i += 1,
        }
    }
    protected.push_str(&text[copied..]);
    Expanded::Text(Protected {
        text: protected,
        expansions,
    })
}

/// A trigger as matching sees it. Words are compared with the spaces between
/// them removed, because speech models split and join words unpredictably:
/// "linked in" and "LinkedIn" are the same trigger.
struct Trigger<'a> {
    joined: String,
    /// The most dictation words a match may span.
    max_words: usize,
    snippet: &'a Snippet,
}

impl<'a> Trigger<'a> {
    fn new(snippet: &'a Snippet) -> Option<Self> {
        let words = trigger_words(&snippet.trigger);
        if words.is_empty() {
            return None;
        }
        Some(Self {
            joined: words.concat(),
            max_words: words.len() + 2,
            snippet,
        })
    }

    fn matches_all(&self, spoken: &[&str]) -> bool {
        !spoken.is_empty() && spoken.len() <= self.max_words && spoken.concat() == self.joined
    }

    /// If the trigger starts at word `start`, the index of its last word. It
    /// starts and ends on word boundaries; fillers in between are skipped.
    fn match_at(&self, all: &[Word], start: usize) -> Option<usize> {
        let mut joined = String::new();
        let mut taken = 0;
        for (i, word) in all.iter().enumerate().skip(start) {
            if i > start && is_filler(&word.norm) {
                continue;
            }
            joined.push_str(&word.norm);
            taken += 1;
            if joined == self.joined {
                return Some(i);
            }
            if taken >= self.max_words || !self.joined.starts_with(&joined) {
                return None;
            }
        }
        None
    }
}

/// Tells cleanup to leave placeholders alone. Unchanged when there are none.
pub fn with_placeholder_rule(prompt: String, text: &str) -> String {
    if !text.contains(PLACEHOLDER_PREFIX) {
        return prompt;
    }
    format!(
        "{prompt}\n\nThe text contains placeholders like [[SNIPPET_1]]. Each stands for \
         text the speaker inserted. Keep every placeholder exactly as written, once, \
         in its place. Don't translate, reword or remove them."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(trigger: &str, expansion: &str) -> Snippet {
        Snippet {
            id: trigger.into(),
            trigger: trigger.into(),
            expansion: expansion.into(),
        }
    }

    fn library() -> Vec<Snippet> {
        vec![
            snippet("my LinkedIn", "https://www.linkedin.com/in/someone/"),
            snippet("my email", "me@example.com"),
            snippet("my work email", "me@work.example"),
            snippet("sign off", "Thanks,\nSam"),
        ]
    }

    fn whole(text: &str) -> Option<String> {
        match expand(&library(), text) {
            Expanded::Whole(s) => Some(s),
            Expanded::Text(_) => None,
        }
    }

    fn embedded(text: &str) -> Protected {
        match expand(&library(), text) {
            Expanded::Text(p) => p,
            Expanded::Whole(s) => panic!("expected embedded, got whole {s:?}"),
        }
    }

    #[test]
    fn exact_trigger_is_the_expansion_verbatim() {
        assert_eq!(
            whole("my LinkedIn").as_deref(),
            Some("https://www.linkedin.com/in/someone/")
        );
        assert_eq!(whole("Sign off.").as_deref(), Some("Thanks,\nSam"));
    }

    #[test]
    fn exact_match_ignores_case_punctuation_filler_and_lead_in() {
        let url = Some("https://www.linkedin.com/in/someone/".to_string());
        assert_eq!(whole("My LinkedIn."), url);
        assert_eq!(whole("MY, LINKEDIN!"), url);
        assert_eq!(whole("Um, my LinkedIn."), url);
        assert_eq!(whole("Insert my LinkedIn"), url);
        assert_eq!(whole("paste, uh, my linkedin?"), url);
        assert_eq!(whole("my LinkedIn please"), None);
    }

    #[test]
    fn embedded_trigger_becomes_a_placeholder() {
        let p = embedded("Here's my LinkedIn, take a look.");
        assert_eq!(p.text, "Here's [[SNIPPET_1]], take a look.");
        assert_eq!(
            p.plain(),
            "Here's https://www.linkedin.com/in/someone/, take a look."
        );
    }

    #[test]
    fn longest_trigger_wins_and_repeats_each_get_a_slot() {
        let p = embedded("Send it to my work email or my email.");
        assert_eq!(p.text, "Send it to [[SNIPPET_1]] or [[SNIPPET_2]].");
        assert_eq!(p.plain(), "Send it to me@work.example or me@example.com.");
    }

    #[test]
    fn filler_inside_a_trigger_is_swallowed() {
        let p = embedded("Reach me at my, um, email today");
        assert_eq!(p.text, "Reach me at [[SNIPPET_1]] today");
    }

    #[test]
    fn split_or_joined_words_still_match() {
        let snippets = vec![
            snippet("LinkedIn", "https://www.linkedin.com/in/someone/"),
            snippet("Postgres", "postgres://localhost:5432/app"),
            snippet("my GitHub", "https://github.com/someone"),
        ];
        let run = |text| expand(&snippets, text);
        assert_eq!(
            run("linked in"),
            Expanded::Whole("https://www.linkedin.com/in/someone/".into())
        );
        assert_eq!(
            run("Post gres."),
            Expanded::Whole("postgres://localhost:5432/app".into())
        );
        assert_eq!(
            run("my github"),
            Expanded::Whole("https://github.com/someone".into())
        );
        match run("Connect to post gres, um, then check my git hub.") {
            Expanded::Text(p) => {
                assert_eq!(
                    p.text,
                    "Connect to [[SNIPPET_1]], um, then check [[SNIPPET_2]]."
                )
            }
            other => panic!("expected embedded, got {other:?}"),
        }
    }

    #[test]
    fn joined_matching_keeps_word_boundaries() {
        let snippets = vec![snippet("kin", "KIN"), snippet("gres", "GRES")];
        for text in ["see you on linked in", "postgres is up", "skin care"] {
            match expand(&snippets, text) {
                Expanded::Text(p) => assert_eq!(p.text, text),
                other => panic!("{text:?} matched: {other:?}"),
            }
        }
    }

    #[test]
    fn partial_words_do_not_match() {
        let p = embedded("my emails are piling up");
        assert_eq!(p.text, "my emails are piling up");
    }

    #[test]
    fn restore_puts_expansions_back_after_cleanup() {
        let p = embedded("ok so heres my linkedin and sign off");
        assert_eq!(p.text, "ok so heres [[SNIPPET_1]] and [[SNIPPET_2]]");
        let cleaned = "OK, so here's [[SNIPPET_1]] and [[SNIPPET_2]].";
        assert_eq!(
            p.restore(cleaned).as_deref(),
            Some("OK, so here's https://www.linkedin.com/in/someone/ and Thanks,\nSam.")
        );
    }

    #[test]
    fn restore_fails_when_cleanup_loses_or_invents_a_placeholder() {
        let p = embedded("here's my linkedin and sign off");
        assert_eq!(p.restore("Here's my profile and [[SNIPPET_2]]."), None);
        assert_eq!(p.restore("[[SNIPPET_1]] [[SNIPPET_1]] [[SNIPPET_2]]"), None);
        assert_eq!(p.restore("[[SNIPPET_1]] [[SNIPPET_2]] [[SNIPPET_3]]"), None);
        let none = embedded("nothing here");
        assert_eq!(none.restore("Nothing here [[SNIPPET_1]]"), None);
        assert_eq!(
            none.restore("Nothing here.").as_deref(),
            Some("Nothing here.")
        );
    }

    #[test]
    fn empty_triggers_and_expansions_are_ignored() {
        let snippets = vec![snippet("  ", "x"), snippet("hello", "")];
        assert_eq!(
            expand(&snippets, "hello"),
            Expanded::Text(Protected::untouched("hello"))
        );
    }

    #[test]
    fn placeholder_rule_only_when_needed() {
        assert_eq!(with_placeholder_rule("P".into(), "plain"), "P");
        assert!(with_placeholder_rule("P".into(), "a [[SNIPPET_1]]").contains("exactly"));
    }
}
