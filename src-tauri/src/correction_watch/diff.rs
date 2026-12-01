//! Which of the user's edits to a pasted dictation are worth learning.
//!
//! Everything here is a pure function of text, so the rules are tested
//! without a desktop. The watcher hands over what Heed pasted and what the
//! field held when the watch ended; this finds the pasted span in it, diffs
//! the two word by word and keeps only edits that look like a fixed
//! mis-hearing: a short phrase swapped for a name or term that sounds or
//! looks like it.

use std::ops::Range;

use natural::phonetics::soundex;
use strsim::levenshtein;

use crate::accuracy::vocabulary::is_common_word;

/// The longest phrase, in words, on either side of a learned correction.
pub const MAX_PHRASE_WORDS: usize = 3;

/// Most corrections learned from one dictation.
pub const MAX_LEARNED_PER_DICTATION: usize = 3;

/// Words of context kept on each side of the pasted text, so a short paste
/// is found again by its neighbours rather than by any word that resembles it.
const CONTEXT_WORDS: usize = 3;

/// How far, in words, the pasted span may drift between two reads (text the
/// user typed or deleted before it) and still be found.
const DRIFT_WORDS: usize = 200;

/// Pastes longer than this aren't watched: aligning them costs more than a
/// correction is worth, and long text is rarely fixed word by word.
pub const MAX_PASTED_WORDS: usize = 400;

/// A misheard phrase and the way the user wrote it instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Correction {
    pub heard: String,
    pub written: String,
}

/// A whitespace-separated word, with its byte span in the source text.
#[derive(Clone, Debug)]
struct Token<'a> {
    raw: &'a str,
    span: Range<usize>,
    /// Lowercase letters and digits only: what alignment compares.
    key: String,
}

fn match_key(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Words with at least one letter or digit; bare punctuation such as a dash
/// is skipped so it can't throw off the alignment.
fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (index, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        match (start, c.is_whitespace()) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                let raw = &text[from..index];
                let key = match_key(raw);
                if !key.is_empty() {
                    tokens.push(Token {
                        raw,
                        span: from..index,
                        key,
                    });
                }
                start = None;
            }
            _ => {}
        }
    }
    tokens
}

/// A word with the punctuation around it removed; inner marks such as an
/// apostrophe or a hyphen stay.
fn strip_edges(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric())
}

/// One step of a word alignment, in order. Indices are into the pattern
/// (`a`) and the text (`b`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// The same word, by key.
    Keep(usize, usize),
    Swap(usize, usize),
    /// A pattern word with nothing in the text.
    Drop(usize),
    /// A text word with nothing in the pattern.
    Add(usize),
}

/// Word-level edit distance between `a` and `b`. With `fit`, `a` is matched
/// against the best-fitting stretch of `b` and the rest of `b` costs nothing;
/// otherwise both are aligned end to end. Returns the cost and the steps.
fn align(a: &[&str], b: &[&str], fit: bool) -> (usize, Vec<Op>) {
    let (n, m) = (a.len(), b.len());
    let width = m + 1;
    let mut cost = vec![0usize; (n + 1) * width];
    for (j, cell) in cost.iter_mut().enumerate().take(width) {
        *cell = if fit { 0 } else { j };
    }
    for i in 1..=n {
        cost[i * width] = i;
        for j in 1..=m {
            let swap = cost[(i - 1) * width + j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let drop = cost[(i - 1) * width + j] + 1;
            let add = cost[i * width + j - 1] + 1;
            cost[i * width + j] = swap.min(drop).min(add);
        }
    }

    // A fit ends wherever the last pattern word lands cheapest; the earliest
    // such end keeps trailing text the user typed out of the span.
    let mut j = if fit {
        (0..=m).min_by_key(|&j| cost[n * width + j]).unwrap_or(m)
    } else {
        m
    };
    let total = cost[n * width + j];

    let mut i = n;
    let mut ops = Vec::with_capacity(n.max(m));
    while i > 0 || (j > 0 && !fit) {
        let here = cost[i * width + j];
        if i > 0 && j > 0 {
            let same = a[i - 1] == b[j - 1];
            if here == cost[(i - 1) * width + j - 1] + usize::from(!same) {
                ops.push(if same {
                    Op::Keep(i - 1, j - 1)
                } else {
                    Op::Swap(i - 1, j - 1)
                });
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && here == cost[(i - 1) * width + j] + 1 {
            ops.push(Op::Drop(i - 1));
            i -= 1;
        } else {
            ops.push(Op::Add(j - 1));
            j -= 1;
        }
    }
    ops.reverse();
    (total, ops)
}

/// The pasted text as it was right after the paste, with a few words either
/// side of it to find it again later.
#[derive(Clone, Debug)]
pub struct Anchor {
    /// Keys of the context before, the pasted words, then the context after.
    keys: Vec<String>,
    /// Which of `keys` are the pasted words.
    pasted: Range<usize>,
}

/// Where the pasted span sits in one read of the field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    /// Byte range of the span in the value.
    pub bytes: Range<usize>,
    /// Word range of the span, the hint for the next read.
    words: Range<usize>,
}

impl Located {
    /// The span's text in the value it was located in.
    pub fn text<'a>(&self, value: &'a str) -> &'a str {
        value.get(self.bytes.clone()).unwrap_or_default()
    }
}

/// Finds `pasted` in the field right after the paste. `caret` is the byte
/// offset of the insertion point if the field reported one: the paste ends
/// there. Otherwise the last occurrence counts, since a paste usually lands
/// at the end of what's been written.
pub fn anchor(value: &str, pasted: &str, caret: Option<usize>) -> Option<(Anchor, Located)> {
    let pasted = pasted.trim();
    let pasted_tokens = tokenize(pasted);
    if pasted_tokens.is_empty() || pasted_tokens.len() > MAX_PASTED_WORDS {
        return None;
    }
    let tokens = tokenize(value);
    let (first, last) = exact_span(value, pasted, caret, &tokens)
        .or_else(|| fuzzy_span(&pasted_tokens, &tokens))?;

    let from = first.saturating_sub(CONTEXT_WORDS);
    let to = (last + 1 + CONTEXT_WORDS).min(tokens.len());
    let keys = tokens[from..to].iter().map(|t| t.key.clone()).collect();
    Some((
        Anchor {
            keys,
            pasted: first - from..last + 1 - from,
        },
        Located {
            bytes: tokens[first].span.start..tokens[last].span.end,
            words: first..last + 1,
        },
    ))
}

/// First and last word of the pasted text where it appears verbatim.
fn exact_span(
    value: &str,
    pasted: &str,
    caret: Option<usize>,
    tokens: &[Token<'_>],
) -> Option<(usize, usize)> {
    let at_caret = caret.and_then(|caret| {
        let before = value.get(..caret)?.trim_end();
        before
            .ends_with(pasted)
            .then(|| before.len() - pasted.len())
    });
    let start = at_caret.or_else(|| value.rfind(pasted))?;
    let end = start + pasted.len();
    let first = tokens.iter().position(|t| t.span.end > start)?;
    let last = tokens.iter().rposition(|t| t.span.start < end)?;
    (first <= last).then_some((first, last))
}

/// Most words aligned at once while looking for a reformatted paste.
const MAX_FUZZY_CELLS: usize = 2_000_000;

/// First and last word of the pasted text when the app changed it on the way
/// in, such as curling quotes or capitalising the first letter: the closest
/// stretch that differs in at most a fifth of its words.
fn fuzzy_span(pasted: &[Token<'_>], tokens: &[Token<'_>]) -> Option<(usize, usize)> {
    if pasted.len() * tokens.len() > MAX_FUZZY_CELLS {
        return None;
    }
    let pattern: Vec<&str> = pasted.iter().map(|t| t.key.as_str()).collect();
    let text: Vec<&str> = tokens.iter().map(|t| t.key.as_str()).collect();
    let (cost, ops) = align(&pattern, &text, true);
    if cost > pattern.len() / 5 {
        return None;
    }
    let mut aligned = ops.iter().filter_map(|op| match *op {
        Op::Keep(_, j) | Op::Swap(_, j) | Op::Add(j) => Some(j),
        Op::Drop(_) => None,
    });
    let first = aligned.next()?;
    Some((first, aligned.next_back().unwrap_or(first)))
}

/// Finds the pasted span in a later read of the field, near where it was
/// last seen (`hint`). The user may have typed before, inside or after it.
/// `None` once nothing close to it is left, such as after the field is
/// cleared or the text rewritten.
pub fn locate(value: &str, anchor: &Anchor, hint: &Located) -> Option<Located> {
    let tokens = tokenize(value);
    let reach = anchor.keys.len() + DRIFT_WORDS;
    let from = hint.words.start.saturating_sub(reach);
    let to = (hint.words.end + reach).min(tokens.len());
    if from >= to {
        return None;
    }
    let window = &tokens[from..to];
    let pattern: Vec<&str> = anchor.keys.iter().map(String::as_str).collect();
    let text: Vec<&str> = window.iter().map(|t| t.key.as_str()).collect();
    let (cost, ops) = align(&pattern, &text, true);

    // Half the words may differ, and at least one must still be there, or
    // any word would do as a match for a short paste.
    let kept = ops.iter().any(|op| matches!(op, Op::Keep(..)));
    if cost > (pattern.len() / 2).max(1) || (pattern.len() > 1 && !kept) {
        return None;
    }

    // The span runs from the text word for the first pasted word to the one
    // for the last, with whatever the user put between them.
    let mut first = None;
    let mut last = None;
    let mut next_pattern = 0;
    for op in &ops {
        match *op {
            Op::Keep(i, j) | Op::Swap(i, j) => {
                if anchor.pasted.contains(&i) {
                    first.get_or_insert(j);
                    last = Some(j);
                }
                next_pattern = i + 1;
            }
            Op::Drop(i) => next_pattern = i + 1,
            Op::Add(j) => {
                let inside = next_pattern > anchor.pasted.start && next_pattern < anchor.pasted.end;
                if inside {
                    first.get_or_insert(j);
                    last = Some(j);
                }
            }
        }
    }
    let (first, last) = (first?, last?);
    Some(Located {
        bytes: window[first].span.start..window[last].span.end,
        words: from + first..from + last + 1,
    })
}

/// A run of changed words: what was pasted, and what replaced it.
struct Hunk {
    old: Vec<usize>,
    new: Vec<usize>,
}

/// The corrections worth learning from the user turning `pasted` into
/// `edited`, at most [`MAX_LEARNED_PER_DICTATION`]. Each is a swap of one to
/// three words for one to three words that:
///
/// - isn't an insertion, a deletion, or a change of punctuation or spacing
///   alone;
/// - writes something other than common English words (so "the" to "a" is
///   a change of mind, not a mis-hearing);
/// - either keeps the letters and changes their case ("kubernetes" to
///   "Kubernetes", "linked in" to "LinkedIn"), except capitalising the first
///   word of a sentence;
/// - or sounds or looks like what was heard: a normalized edit distance of at
///   most 0.4, or the same Soundex code within 0.75 ("Shivan" to "Siobhán");
///
/// and none count when more than half of a dictation of four or more words
/// changed, which is a rewrite.
pub fn learnable_corrections(pasted: &str, edited: &str) -> Vec<Correction> {
    let old = tokenize(pasted);
    let new = tokenize(edited);
    if old.is_empty() || new.is_empty() || old.len() > MAX_PASTED_WORDS {
        return Vec::new();
    }
    let old_keys: Vec<&str> = old.iter().map(|t| t.key.as_str()).collect();
    let new_keys: Vec<&str> = new.iter().map(|t| t.key.as_str()).collect();
    let (_, ops) = align(&old_keys, &new_keys, false);

    // A kept word whose case changed is an edit too; one whose punctuation
    // changed isn't.
    let recased = |i: usize, j: usize| strip_edges(old[i].raw) != strip_edges(new[j].raw);
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut open = false;
    for op in ops {
        let (old_word, new_word) = match op {
            Op::Keep(i, j) if !recased(i, j) => {
                open = false;
                continue;
            }
            Op::Keep(i, j) | Op::Swap(i, j) => (Some(i), Some(j)),
            Op::Drop(i) => (Some(i), None),
            Op::Add(j) => (None, Some(j)),
        };
        if !open {
            hunks.push(Hunk {
                old: Vec::new(),
                new: Vec::new(),
            });
            open = true;
        }
        if let Some(hunk) = hunks.last_mut() {
            hunk.old.extend(old_word);
            hunk.new.extend(new_word);
        }
    }

    let changed: usize = hunks.iter().map(|h| h.old.len()).sum();
    if old.len() >= 4 && changed * 2 > old.len() {
        return Vec::new();
    }

    let sentence_start = |j: usize| {
        j == 0
            || new[j - 1]
                .raw
                .trim_end_matches(['"', '\'', ')', '”', '’'])
                .ends_with(['.', '!', '?'])
    };
    let mut learned: Vec<Correction> = Vec::new();
    let mut keep = |correction: Correction| {
        let duplicate = learned
            .iter()
            .any(|c| c.written.to_lowercase() == correction.written.to_lowercase());
        if !duplicate && learned.len() < MAX_LEARNED_PER_DICTATION {
            learned.push(correction);
        }
    };
    for hunk in &hunks {
        let Some(&first_new) = hunk.new.first() else {
            continue;
        };
        // Neighbouring fixes, such as two names in a list, are learned one
        // by one when each stands on its own.
        if hunk.old.len() == hunk.new.len() && hunk.old.len() > 1 {
            let pairs: Option<Vec<Correction>> = hunk
                .old
                .iter()
                .zip(&hunk.new)
                .map(|(&i, &j)| judge(&[old[i].raw], &[new[j].raw], sentence_start(j)))
                .collect();
            if let Some(pairs) = pairs {
                pairs.into_iter().for_each(&mut keep);
                continue;
            }
        }
        // A phrase doesn't run across punctuation on either side.
        let crosses = |side: &[usize], tokens: &[Token<'_>]| {
            side.split_last().is_some_and(|(_, inner)| {
                inner
                    .iter()
                    .any(|&k| tokens[k].raw.ends_with(|c: char| !c.is_alphanumeric()))
            })
        };
        if crosses(&hunk.old, &old) || crosses(&hunk.new, &new) {
            continue;
        }
        let heard: Vec<&str> = hunk.old.iter().map(|&i| old[i].raw).collect();
        let written: Vec<&str> = hunk.new.iter().map(|&j| new[j].raw).collect();
        if let Some(correction) = judge(&heard, &written, sentence_start(first_new)) {
            keep(correction);
        }
    }
    learned
}

/// Whether swapping `heard` for `written` looks like a fixed mis-hearing.
fn judge(heard: &[&str], written: &[&str], sentence_start: bool) -> Option<Correction> {
    if heard.is_empty()
        || written.is_empty()
        || heard.len() > MAX_PHRASE_WORDS
        || written.len() > MAX_PHRASE_WORDS
    {
        return None;
    }
    let join = |words: &[&str]| {
        words
            .iter()
            .map(|w| strip_edges(w))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let heard_text = join(heard);
    let written_text = join(written);
    let heard_key: String = heard.iter().map(|w| match_key(w)).collect();
    let written_key: String = written.iter().map(|w| match_key(w)).collect();
    if heard_key.is_empty() || !written_key.chars().any(char::is_alphabetic) {
        return None;
    }
    if written.iter().all(|w| is_common_word(&match_key(w))) {
        return None;
    }

    if heard_key == written_key {
        // Same letters: only a change of case teaches anything. Spacing alone
        // ("every day" to "everyday") is a matter of grammar.
        let letters = |text: &str| {
            text.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        };
        if letters(&heard_text) == letters(&written_text) {
            return None;
        }
        let capitalised_only =
            heard.len() == 1 && written.len() == 1 && capitalise(&heard_text) == written_text;
        if capitalised_only && sentence_start {
            return None;
        }
    } else if !sounds_or_looks_alike(&heard_key, &written_key) {
        return None;
    }

    Some(Correction {
        heard: heard_text,
        written: written_text,
    })
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Close in spelling, or the same Soundex code and not far apart. Accents
/// are folded first so "Siobhán" is compared as "siobhan".
fn sounds_or_looks_alike(heard: &str, written: &str) -> bool {
    let heard = fold_accents(heard);
    let written = fold_accents(written);
    let (short, long) = {
        let (a, b) = (heard.chars().count(), written.chars().count());
        (a.min(b), a.max(b))
    };
    if long == 0 || short * 2 < long {
        return false;
    }
    let distance = levenshtein(&heard, &written) as f64 / long as f64;
    let alphabetic = |key: &str| !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic());
    let same_sound = alphabetic(&heard) && alphabetic(&written) && soundex(&heard, &written);
    distance <= 0.4 || (same_sound && distance <= 0.75)
}

/// Latin letters with accents to their plain form; anything else unchanged.
fn fold_accents(key: &str) -> String {
    key.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ğ' => 'g',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => 'i',
            'ł' | 'ľ' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' => 's',
            'ť' | 'ţ' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn learns(pasted: &str, edited: &str) -> Vec<(String, String)> {
        learnable_corrections(pasted, edited)
            .into_iter()
            .map(|c| (c.heard, c.written))
            .collect()
    }

    fn pair(heard: &str, written: &str) -> Vec<(String, String)> {
        vec![(heard.to_string(), written.to_string())]
    }

    #[test]
    fn a_misheard_name_is_learned() {
        assert_eq!(
            learns(
                "Can you send the deck to Shivan before Friday?",
                "Can you send the deck to Siobhán before Friday?"
            ),
            pair("Shivan", "Siobhán")
        );
        assert_eq!(learns("Shivan", "Siobhán"), pair("Shivan", "Siobhán"));
    }

    #[test]
    fn a_common_word_swap_is_not_learned() {
        assert!(learns("I read the report today", "I read a report today").is_empty());
        assert!(learns("their going home", "there going home").is_empty());
        assert!(learns("send it to the team", "send it to the group").is_empty());
    }

    #[test]
    fn a_rewritten_sentence_is_not_learned() {
        assert!(learns(
            "Let's meet with Shivan on Tuesday to go over it",
            "Actually Siobhán, can we push our sync to next week instead"
        )
        .is_empty());
        assert!(learns(
            "the deployment to Kubernetes failed again",
            "rollout to Kubernetes broke once more today"
        )
        .is_empty());
    }

    #[test]
    fn a_change_of_case_is_learned_for_terms() {
        assert_eq!(
            learns(
                "we deploy on kubernetes today",
                "we deploy on Kubernetes today"
            ),
            pair("kubernetes", "Kubernetes")
        );
        assert_eq!(
            learns("ping me on linked in later", "ping me on LinkedIn later"),
            pair("linked in", "LinkedIn")
        );
        assert_eq!(
            learns("it runs on Postgres QL", "it runs on PostgreSQL"),
            pair("Postgres QL", "PostgreSQL")
        );
    }

    #[test]
    fn sentence_case_and_spacing_are_not_learned() {
        // Capitalising the start of a sentence says nothing about the word.
        assert!(learns("done. zoom tomorrow", "done. Zoom tomorrow").is_empty());
        assert!(learns("zoom tomorrow", "Zoom tomorrow").is_empty());
        // Mid-sentence it's a name.
        assert_eq!(
            learns("call me on zoom tomorrow", "call me on Zoom tomorrow"),
            pair("zoom", "Zoom")
        );
        // Joining words without a change of case is grammar.
        assert!(learns("see you every day", "see you everyday").is_empty());
        assert!(learns("so", "So").is_empty());
    }

    #[test]
    fn punctuation_insertions_and_deletions_are_not_learned() {
        assert!(learns("ask Priya about it", "ask Priya about it.").is_empty());
        assert!(learns("ask Priya about it", "ask Priya, about it!").is_empty());
        assert!(learns("ask Priya about it", "ask Priya Nair about it").is_empty());
        assert!(learns("ask Priya about it", "ask about it").is_empty());
        assert!(learns("ask Priya about it", "ask Priya about it").is_empty());
    }

    #[test]
    fn unrelated_replacements_are_not_learned() {
        // Nothing alike in sound or spelling.
        assert!(learns("ping Marcus about it", "ping Siobhán about it").is_empty());
        // Too long a replacement.
        assert!(learns(
            "send it to Shivan today",
            "send it to Siobhán Murphy O'Neill today"
        )
        .is_empty());
        // Numbers aren't words to learn.
        assert!(learns("we need 15 of them", "we need 50 of them").is_empty());
    }

    #[test]
    fn punctuation_around_a_fix_is_dropped() {
        assert_eq!(
            learns("Thanks, Shivan!", "Thanks, Siobhán!"),
            pair("Shivan", "Siobhán")
        );
    }

    #[test]
    fn at_most_three_are_learned() {
        let learned = learns(
            "Shivan and Sersha met Tadg, Grainya and Nieve at the office today for a long lunch",
            "Siobhán and Saoirse met Tadhg, Gráinne and Niamh at the office today for a long lunch",
        );
        assert_eq!(
            learned,
            vec![
                ("Shivan".to_string(), "Siobhán".to_string()),
                ("Sersha".to_string(), "Saoirse".to_string()),
                ("Tadg".to_string(), "Tadhg".to_string()),
            ]
        );
    }

    #[test]
    fn the_span_is_found_where_the_caret_is() {
        let value = "Notes: hello there. More: hello there";
        let (_, located) = anchor(value, "hello there", Some(18)).expect("found");
        assert_eq!(located.text(value), "hello there.");
        let (_, located) = anchor(value, "hello there", None).expect("found");
        assert_eq!(located.text(value), "hello there");
        assert!(anchor(value, "goodbye", None).is_none());
        // Reformatted on the way in.
        let value = "He said \u{201c}it\u{2019}s fine\u{201d} and left";
        let (_, located) = anchor(value, "it's fine and left", None).expect("found");
        assert_eq!(
            located.text(value),
            "\u{201c}it\u{2019}s fine\u{201d} and left"
        );
    }

    #[test]
    fn the_span_is_followed_through_edits_around_it() {
        let pasted = "Can you send the deck to Shivan before Friday?";
        let value = format!("Hi team,\n{pasted}\nThanks");
        let (anchor, mut seen) = anchor(&value, pasted, None).expect("anchored");

        // Typing before and after it, and fixing the name inside it.
        let value = "Hi team and Priya,\nCan you send the deck to Siobhán before Friday? \
                     It's in the drive.\nThanks";
        seen = locate(value, &anchor, &seen).expect("still there");
        assert_eq!(
            seen.text(value),
            "Can you send the deck to Siobhán before Friday?"
        );
        assert_eq!(
            learnable_corrections(pasted, seen.text(value)),
            vec![Correction {
                heard: "Shivan".into(),
                written: "Siobhán".into()
            }]
        );

        // Text added inside it belongs to it.
        let value = "Hi team and Priya,\nCan you please send the deck to Siobhán before \
                     Friday?\nThanks";
        let inside = locate(value, &anchor, &seen).expect("still there");
        assert_eq!(
            inside.text(value),
            "Can you please send the deck to Siobhán before Friday?"
        );

        // Cleared, as a chat box is once the message is sent.
        assert!(locate("", &anchor, &seen).is_none());
        assert!(locate("Something else entirely now", &anchor, &seen).is_none());
    }

    #[test]
    fn a_one_word_paste_is_found_by_its_neighbours() {
        let value = "Meeting with Shivan at noon";
        let (anchor, seen) = anchor(value, "Shivan", None).expect("anchored");
        let value = "Meeting with Siobhán at noon";
        let seen = locate(value, &anchor, &seen).expect("found");
        assert_eq!(seen.text(value), "Siobhán");
    }
}
