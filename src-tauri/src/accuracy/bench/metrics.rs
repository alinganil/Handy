//! Word error rate and entity accuracy for the accuracy benchmark.
//!
//! WER is scored on a lenient normal form (lowercase, no punctuation, number
//! words and digits mapped to the same tokens, spoken and written emails and
//! URLs alike), so it measures recognition rather than formatting. Entity
//! accuracy is strict: the target term has to appear exactly as written.

use once_cell::sync::Lazy;
use regex::Regex;

/// Tokens of `text` in the normal form both sides of a WER are scored on.
pub fn normalize(text: &str) -> Vec<String> {
    static DOLLARS: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"\$(\d[\d,]*(?:\.\d+)?)(\s*(?:million|billion|thousand|k)\b)?").unwrap()
    });
    static PERCENT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d)\s*%").unwrap());
    static THOUSANDS: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d),(\d{3})").unwrap());
    static DECIMAL: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d)\.(\d)").unwrap());
    static ORDINAL: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d+)(?:st|nd|rd|th)\b").unwrap());
    static MERIDIEM: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b([ap])\.?\s?m\b\.?").unwrap());
    static WEB: Lazy<Regex> = Lazy::new(|| Regex::new(r"([a-z0-9])([.@/_])([a-z0-9])").unwrap());

    let mut s = text.to_lowercase().replace(['’', '‘'], "'");
    s = DOLLARS.replace_all(&s, "$1$2 dollars").into_owned();
    s = PERCENT.replace_all(&s, "$1 percent").into_owned();
    while THOUSANDS.is_match(&s) {
        s = THOUSANDS.replace_all(&s, "$1$2").into_owned();
    }
    s = DECIMAL.replace_all(&s, "$1 point $2").into_owned();
    s = ORDINAL.replace_all(&s, "$1").into_owned();
    s = MERIDIEM.replace_all(&s, "${1}m").into_owned();
    // Twice, since one match consumes the character the next one starts at.
    for _ in 0..2 {
        s = WEB
            .replace_all(&s, |c: &regex::Captures| {
                let word = match &c[2] {
                    "." => "dot",
                    "@" => "at",
                    "/" => "slash",
                    _ => "underscore",
                };
                format!("{} {} {}", &c[1], word, &c[3])
            })
            .into_owned();
    }
    s.retain(|c| c != '\'');
    let words: Vec<String> = s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    merge_digit_runs(merge_spelled_letters(numbers_to_digits(words)))
}

/// "w w w" -> "www", "a p i" -> "api", "q 3" -> "q3".
fn merge_spelled_letters(words: Vec<String>) -> Vec<String> {
    let single = |w: &str| w.len() == 1 && w.chars().all(|c| c.is_ascii_alphabetic());
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut run = String::new();
    for word in words {
        if single(&word) {
            run.push_str(&word);
            continue;
        }
        if run.len() == 1 && word.chars().all(|c| c.is_ascii_digit()) {
            out.push(format!("{run}{word}"));
            run.clear();
            continue;
        }
        if !run.is_empty() {
            out.push(std::mem::take(&mut run));
        }
        out.push(word);
    }
    if !run.is_empty() {
        out.push(run);
    }
    out
}

fn unit(word: &str) -> Option<u64> {
    const UNITS: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const ORDINALS: [&str; 20] = [
        "zeroth",
        "first",
        "second",
        "third",
        "fourth",
        "fifth",
        "sixth",
        "seventh",
        "eighth",
        "ninth",
        "tenth",
        "eleventh",
        "twelfth",
        "thirteenth",
        "fourteenth",
        "fifteenth",
        "sixteenth",
        "seventeenth",
        "eighteenth",
        "nineteenth",
    ];
    UNITS
        .iter()
        .position(|&u| u == word)
        .or_else(|| ORDINALS.iter().position(|&u| u == word))
        .map(|i| i as u64)
}

fn tens(word: &str) -> Option<u64> {
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    const ORDINALS: [&str; 8] = [
        "twentieth",
        "thirtieth",
        "fortieth",
        "fiftieth",
        "sixtieth",
        "seventieth",
        "eightieth",
        "ninetieth",
    ];
    TENS.iter()
        .position(|&t| t == word)
        .or_else(|| ORDINALS.iter().position(|&t| t == word))
        .map(|i| (i as u64 + 2) * 10)
}

/// Spelled-out numbers become digits. A run like "four one five" stays three
/// numbers and "twenty twenty five" two, as a reader would split them.
fn numbers_to_digits(words: Vec<String>) -> Vec<String> {
    #[derive(PartialEq, Clone, Copy)]
    enum Last {
        None,
        Unit,
        Teen,
        Tens,
        Hundred,
    }
    let mut out = Vec::with_capacity(words.len());
    let mut total = 0u64;
    let mut current = 0u64;
    let mut last = Last::None;
    let flush = |out: &mut Vec<String>, total: &mut u64, current: &mut u64, last: &mut Last| {
        if *last != Last::None {
            out.push((*total + *current).to_string());
        }
        *total = 0;
        *current = 0;
        *last = Last::None;
    };
    let mut i = 0;
    while i < words.len() {
        let word = words[i].as_str();
        if let Some(n) = unit(word) {
            let kind = if n >= 10 { Last::Teen } else { Last::Unit };
            let joins = matches!(last, Last::Hundred) || (last == Last::Tens && n < 10);
            if !joins {
                flush(&mut out, &mut total, &mut current, &mut last);
            }
            current += n;
            last = kind;
        } else if let Some(n) = tens(word) {
            if !matches!(last, Last::Hundred) {
                flush(&mut out, &mut total, &mut current, &mut last);
            }
            current += n;
            last = Last::Tens;
        } else if word == "hundred" && last != Last::None && last != Last::Hundred {
            current *= 100;
            last = Last::Hundred;
        } else if word == "thousand" && last != Last::None {
            total += current.max(1) * 1000;
            current = 0;
            last = Last::Hundred;
        } else if word == "and"
            && last == Last::Hundred
            && words
                .get(i + 1)
                .is_some_and(|w| unit(w).is_some() || tens(w).is_some())
        {
            // "two hundred and fifty"
        } else {
            flush(&mut out, &mut total, &mut current, &mut last);
            out.push(word.to_string());
        }
        i += 1;
    }
    flush(&mut out, &mut total, &mut current, &mut last);
    out
}

/// "415 555 0132" and "4 1 5 5 5 5 0 1 3 2" both become one token.
fn merge_digit_runs(words: Vec<String>) -> Vec<String> {
    let digits = |w: &str| w.chars().all(|c| c.is_ascii_digit());
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    for word in words {
        match out.last_mut() {
            Some(prev) if digits(prev) && digits(&word) => prev.push_str(&word),
            _ => out.push(word),
        }
    }
    out
}

/// Word-level Levenshtein distance.
pub fn edit_distance(reference: &[String], hypothesis: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=hypothesis.len()).collect();
    let mut row = vec![0; hypothesis.len() + 1];
    for (i, r) in reference.iter().enumerate() {
        row[0] = i + 1;
        for (j, h) in hypothesis.iter().enumerate() {
            let substitution = prev[j] + usize::from(r != h);
            row[j + 1] = substitution.min(prev[j + 1] + 1).min(row[j] + 1);
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev[hypothesis.len()]
}

/// Whether `text` contains one of the entity's accepted spellings exactly,
/// as a whole term.
pub fn has_entity(text: &str, spellings: &[String]) -> bool {
    spellings.iter().any(|spelling| {
        text.match_indices(spelling.as_str()).any(|(at, m)| {
            let before = text[..at].chars().next_back();
            let after = text[at + m.len()..].chars().next();
            let open = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            // A trailing "." ends the sentence, not the term.
            let after_ok = open(after)
                || (after == Some('.')
                    && text[at + m.len() + 1..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric()));
            open(before) && after_ok
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> String {
        normalize(s).join(" ")
    }

    #[test]
    fn numbers_match_both_ways() {
        assert_eq!(n("$1,200"), n("twelve hundred dollars"));
        assert_eq!(
            n("We need 250 licenses"),
            n("we need two hundred and fifty licenses")
        );
        assert_eq!(n("3:30 PM"), n("three thirty p.m."));
        assert_eq!(
            n("June 14th, 2025"),
            n("June fourteenth twenty twenty five")
        );
        assert_eq!(
            n("415-555-0132"),
            n("four one five five five five zero one three two")
        );
        assert_eq!(n("15%"), n("fifteen percent"));
        assert_eq!(n("$4.5 million"), n("four point five million dollars"));
        assert_eq!(n("p99"), n("P ninety nine"));
    }

    #[test]
    fn web_addresses_match_spoken_forms() {
        assert_eq!(
            n("john.smith@gmail.com"),
            n("john dot smith at gmail dot com")
        );
        assert_eq!(
            n("heed.app/docs/setup."),
            n("heed dot app slash docs slash setup")
        );
        assert_eq!(
            n("priya_r@outlook.com"),
            n("Priya underscore R at outlook dot com")
        );
        assert_eq!(n("www.example.com"), n("w w w dot example dot com"));
    }

    #[test]
    fn edit_distance_counts_word_edits() {
        let a = normalize("the cat sat on the mat");
        let b = normalize("the cat sat on mat today");
        assert_eq!(edit_distance(&a, &b), 2);
    }

    #[test]
    fn entities_match_whole_terms_only() {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(has_entity("Ask Priya.", &s(&["Priya"])));
        assert!(!has_entity("Ask Priyanka.", &s(&["Priya"])));
        assert!(has_entity(
            "at heed.app/docs/setup.",
            &s(&["heed.app/docs/setup"])
        ));
        assert!(!has_entity("ask priya", &s(&["Priya"])));
    }
}
