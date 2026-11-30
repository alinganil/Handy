//! Inverse text normalization for English transcripts: the spoken forms a
//! speech model writes out ("fifteen percent", "john dot smith at gmail dot
//! com") become the written forms people type ("15%", "john.smith@gmail.com").
//!
//! Rules follow common style guides: numbers from ten up are digits, smaller
//! ones stay words in prose unless a unit, time, date or money needs digits.
//! Every rule needs an unambiguous spoken pattern; anything else is left as
//! the model wrote it.

use once_cell::sync::Lazy;
use regex::Regex;

/// Rewrites spoken numbers, times, dates, money, percentages, phone numbers,
/// emails and URLs in `text` into their written forms.
pub fn apply(text: &str) -> String {
    let tokens = tokenize(text);
    if tokens.is_empty() {
        return text.to_string();
    }
    let tokens = web_addresses(tokens);
    let tokens = numbers(tokens);
    let text = tokens
        .iter()
        .map(Token::render)
        .collect::<Vec<_>>()
        .join(" ");
    clock_separator(&phone_groups(&text))
}

/// "3.30pm" -> "3:30pm": a clock time takes a colon before "am"/"pm".
fn clock_separator(text: &str) -> String {
    static DOTTED: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"(?i)\b(1[0-2]|0?[1-9])\.([0-5]\d)(\s?[ap]\.?m\b)").unwrap());
    DOTTED.replace_all(text, "$1:$2$3").into_owned()
}

/// "415, 555, 0132" (a number read in groups) -> "415-555-0132".
fn phone_groups(text: &str) -> String {
    static GROUPS: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"\b(\d{3})[,.]? (\d{3})[,.]? (\d{4})\b").unwrap());
    GROUPS.replace_all(text, "$1-$2-$3").into_owned()
}

/// A whitespace-separated word with its surrounding punctuation split off.
#[derive(Clone, Debug, PartialEq)]
struct Token {
    lead: String,
    core: String,
    trail: String,
}

impl Token {
    fn render(&self) -> String {
        format!("{}{}{}", self.lead, self.core, self.trail)
    }

    fn lower(&self) -> String {
        self.core.to_lowercase()
    }

    /// Punctuation after this word ends any span that would run past it.
    fn closes(&self) -> bool {
        !self.trail.is_empty()
    }
}

fn tokenize(text: &str) -> Vec<Token> {
    text.split_whitespace()
        .map(|word| {
            let start = word
                .char_indices()
                .find(|&(_, c)| c.is_alphanumeric() || c == '$')
                .map_or(word.len(), |(i, _)| i);
            let end = word
                .char_indices()
                .rev()
                .find(|&(_, c)| c.is_alphanumeric() || c == '%')
                .map_or(start, |(i, c)| i + c.len_utf8())
                .max(start);
            Token {
                lead: word[..start].to_string(),
                core: word[start..end].to_string(),
                trail: word[end..].to_string(),
            }
        })
        .collect()
}

/// Joins `parts` into one token: the first part's leading and the last
/// part's trailing punctuation around `core`.
fn merged(parts: &[Token], core: String) -> Token {
    Token {
        lead: parts.first().map(|t| t.lead.clone()).unwrap_or_default(),
        core,
        trail: parts.last().map(|t| t.trail.clone()).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------- web ----

/// Top-level domains that end a spoken address. Ones that are also common
/// English words ("in", "it", "me", "so", "us") are left out on purpose.
const TOP_LEVEL_DOMAINS: &[&str] = &[
    "com", "org", "net", "io", "ai", "app", "dev", "co", "uk", "edu", "gov", "xyz", "info", "biz",
    "ca", "au", "fr", "nl", "tv", "gg", "sh", "ly",
];

/// Words that come before a spoken "at" in a sentence far more often than
/// as a mailbox name: "the docs are at heed dot app".
const NOT_MAILBOXES: &[&str] = &[
    "a",
    "am",
    "an",
    "and",
    "are",
    "be",
    "been",
    "is",
    "it",
    "its",
    "me",
    "us",
    "you",
    "we",
    "they",
    "them",
    "him",
    "her",
    "i",
    "was",
    "were",
    "here",
    "there",
    "now",
    "up",
    "out",
    "back",
    "home",
    "live",
    "hosted",
    "available",
    "found",
    "find",
    "see",
    "look",
    "meet",
    "stay",
    "work",
    "or",
    "but",
    "so",
    "then",
    "only",
    "also",
    "just",
    "still",
    "site",
    "page",
    "docs",
    "link",
    "online",
    "both",
    "all",
    "everything",
    "anything",
    "something",
    "that",
    "this",
    "what",
    "which",
    "who",
];

fn separator(word: &str) -> Option<char> {
    match word {
        "dot" => Some('.'),
        "at" => Some('@'),
        "underscore" => Some('_'),
        "dash" | "hyphen" => Some('-'),
        "slash" => Some('/'),
        _ => None,
    }
}

/// A word that can be part of an address: letters, digits, and the address
/// punctuation a model may already have written ("gmail.com").
fn address_atom(token: &Token) -> bool {
    !token.core.is_empty()
        && token.lead.is_empty()
        && separator(&token.lower()).is_none()
        && token
            .core
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '@'))
}

fn ends_with_domain(address: &str) -> bool {
    let host = address.split('/').next().unwrap_or(address);
    host.rsplit_once('.').is_some_and(|(name, tld)| {
        !name.is_empty() && !name.ends_with('.') && TOP_LEVEL_DOMAINS.contains(&tld)
    })
}

/// "john dot smith at gmail dot com" -> "john.smith@gmail.com",
/// "w w w dot example dot com slash pricing" -> "www.example.com/pricing".
fn web_addresses(tokens: Vec<Token>) -> Vec<Token> {
    let tokens = join_dangling_paths(merge_www(tokens));
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if let Some((end, address)) = address_at(&tokens, i) {
            out.push(merged(&tokens[i..end], address));
            i = end;
        } else {
            out.push(tokens[i].clone());
            i += 1;
        }
    }
    out
}

/// A model that formatted the domain but not the rest can leave
/// "example.com/slash pricing"; the path word belongs after the slash.
fn join_dangling_paths(tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    for token in tokens {
        if let Some(prev) = out.last_mut() {
            let core = prev.core.to_lowercase();
            let stem = core
                .strip_suffix("/slash")
                .map(|stem| stem.len() + 1)
                .or_else(|| core.ends_with('/').then_some(core.len()));
            if let Some(stem) = stem.filter(|_| prev.trail.is_empty()) {
                if ends_with_domain(&core[..stem - 1]) && address_atom(&token) {
                    prev.core = format!("{}{}", &prev.core[..stem], token.core.to_lowercase());
                    prev.trail = token.trail;
                    continue;
                }
            }
        }
        out.push(token);
    }
    out
}

fn merge_www(tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let spelled = i + 2 < tokens.len()
            && tokens[i..i + 3]
                .iter()
                .all(|t| t.lower() == "w" && (t.trail.is_empty() || t.trail == "."))
            && tokens.get(i + 3).is_some_and(|t| t.lower() == "dot");
        if spelled {
            out.push(merged(&tokens[i..i + 3], "www".into()));
            i += 3;
        } else {
            out.push(tokens[i].clone());
            i += 1;
        }
    }
    out
}

/// The address starting at `start`, if one does: atoms joined by spoken
/// separators, ending in a known top-level domain (plus an optional path).
fn address_at(tokens: &[Token], start: usize) -> Option<(usize, String)> {
    if !address_atom(&tokens[start]) {
        return None;
    }
    let mut address = tokens[start].lower();
    let mut end = start + 1;
    let mut spoken = false;
    let mut best: Option<(usize, String)> = None;
    while end + 1 < tokens.len() && !tokens[end - 1].closes() {
        let Some(sep) = separator(&tokens[end].lower()) else {
            break;
        };
        let next = &tokens[end + 1];
        if tokens[end].closes() || !address_atom(next) {
            break;
        }
        // One "@", after a plausible mailbox; a path only after the domain.
        if (sep == '@' && (address.contains('@') || NOT_MAILBOXES.contains(&address.as_str())))
            || (sep == '/' && !ends_with_domain(&address))
        {
            break;
        }
        address.push(sep);
        address.push_str(&next.lower());
        spoken = true;
        end += 2;
        if ends_with_domain(&address) {
            best = Some((end, address.clone()));
        }
    }
    let (end, address) = best?;
    // An "@" needs a dotted domain after it; "meet at noon" never gets here,
    // since "noon" is not followed by a spoken top-level domain.
    let valid = spoken
        && match address.split_once('@') {
            Some((local, domain)) => !local.is_empty() && ends_with_domain(domain),
            None => true,
        };
    valid.then_some((end, address))
}

// ------------------------------------------------------------ numbers ----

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
const TENS: [&str; 8] = [
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const ORDINAL_UNITS: [&str; 20] = [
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
const ORDINAL_TENS: [&str; 8] = [
    "twentieth",
    "thirtieth",
    "fortieth",
    "fiftieth",
    "sixtieth",
    "seventieth",
    "eightieth",
    "ninetieth",
];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Word {
    Unit(u64),
    Tens(u64),
    Hundred,
    Thousand,
    /// "and" inside "two hundred and fifty".
    And,
    /// A number the model already wrote in digits.
    Digits(u64),
}

fn number_word(token: &Token) -> Option<Word> {
    let word = token.lower();
    if let Some(n) = UNITS.iter().position(|&u| u == word) {
        return Some(Word::Unit(n as u64));
    }
    if let Some(n) = TENS.iter().position(|&t| t == word) {
        return Some(Word::Tens((n as u64 + 2) * 10));
    }
    match word.as_str() {
        "hundred" => Some(Word::Hundred),
        "thousand" => Some(Word::Thousand),
        "and" => Some(Word::And),
        _ if !word.is_empty() && word.len() <= 9 && word.chars().all(|c| c.is_ascii_digit()) => {
            word.parse().ok().map(Word::Digits)
        }
        // "twenty-five"
        _ => {
            let (tens, unit) = word.split_once('-')?;
            let tens = TENS.iter().position(|&t| t == tens)? as u64 * 10 + 20;
            let unit = UNITS[1..10].iter().position(|&u| u == unit)? as u64 + 1;
            Some(Word::Unit(tens + unit))
        }
    }
}

fn ordinal_word(word: &str) -> Option<u64> {
    ORDINAL_UNITS
        .iter()
        .position(|&u| u == word)
        .map(|n| n as u64)
        .or_else(|| {
            ORDINAL_TENS
                .iter()
                .position(|&t| t == word)
                .map(|n| (n as u64 + 2) * 10)
        })
}

/// Numbers spoken in one breath: "four one five" is three of them,
/// "twenty twenty five" two, "two hundred and fifty" one.
#[derive(Debug, Default)]
struct Spoken {
    groups: Vec<u64>,
    /// Every group was a single word below ten ("four one five").
    digit_by_digit: bool,
    /// Some group came from words, not digits the model wrote.
    from_words: bool,
}

/// Parses the number words starting at `start`; returns where they end.
fn spoken_number(tokens: &[Token], start: usize) -> Option<(usize, Spoken)> {
    #[derive(PartialEq, Clone, Copy)]
    enum Last {
        None,
        Unit,
        Teen,
        Tens,
        Scale,
        Digits,
    }
    let mut spoken = Spoken {
        digit_by_digit: true,
        ..Default::default()
    };
    let (mut total, mut current, mut last, mut words_in_group) = (0u64, 0u64, Last::None, 0);
    let mut end = start;
    let flush = |spoken: &mut Spoken,
                 total: &mut u64,
                 current: &mut u64,
                 last: &mut Last,
                 words: &mut usize| {
        if *last != Last::None {
            spoken.groups.push(*total + *current);
            if *words > 1
                || *last == Last::Teen
                || *last == Last::Tens
                || *last == Last::Digits && *current >= 10
            {
                spoken.digit_by_digit = false;
            }
        }
        *total = 0;
        *current = 0;
        *last = Last::None;
        *words = 0;
    };
    while end < tokens.len() {
        let Some(word) = number_word(&tokens[end]) else {
            break;
        };
        match word {
            Word::Unit(n) => {
                let joins = last == Last::Scale || (last == Last::Tens && n < 10);
                if !joins {
                    flush(
                        &mut spoken,
                        &mut total,
                        &mut current,
                        &mut last,
                        &mut words_in_group,
                    );
                }
                current += n;
                last = if n >= 10 { Last::Teen } else { Last::Unit };
                spoken.from_words = true;
            }
            Word::Tens(n) => {
                if last != Last::Scale {
                    flush(
                        &mut spoken,
                        &mut total,
                        &mut current,
                        &mut last,
                        &mut words_in_group,
                    );
                }
                current += n;
                last = Last::Tens;
                spoken.from_words = true;
            }
            Word::Hundred
                if matches!(last, Last::Unit | Last::Teen | Last::Tens | Last::Digits) =>
            {
                current *= 100;
                last = Last::Scale;
            }
            Word::Thousand if last != Last::None => {
                total += current.max(1) * 1000;
                current = 0;
                last = Last::Scale;
            }
            Word::And
                if last == Last::Scale
                    && tokens
                        .get(end + 1)
                        .and_then(number_word)
                        .is_some_and(|w| matches!(w, Word::Unit(_) | Word::Tens(_))) => {}
            Word::Digits(n) if last == Last::None => {
                current = n;
                last = Last::Digits;
            }
            _ => break,
        }
        words_in_group += 1;
        end += 1;
        if tokens[end - 1].closes() {
            break;
        }
    }
    flush(
        &mut spoken,
        &mut total,
        &mut current,
        &mut last,
        &mut words_in_group,
    );
    (end > start).then_some((end, spoken))
}

/// Digits with thousands separators from 10,000 up; four-digit numbers are
/// mostly years in dictation and stay bare.
fn cardinal(n: u64) -> String {
    if n < 10_000 {
        n.to_string()
    } else {
        with_commas(n)
    }
}

fn with_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn ordinal_suffix(n: u64) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

/// A year spoken in two halves: "twenty twenty five", "nineteen ninety nine".
fn year(spoken: &Spoken) -> Option<u64> {
    match spoken.groups[..] {
        [high @ 19..=20, low @ 10..=99] if spoken.from_words => Some(high * 100 + low),
        [y @ 1900..=2099] => Some(y),
        _ => None,
    }
}

fn meridiem(tokens: &[Token], at: usize) -> Option<(usize, &'static str)> {
    let word = |i: usize| tokens.get(i).map(|t| t.lower()).unwrap_or_default();
    match word(at).as_str() {
        "am" | "a.m" => Some((at + 1, "AM")),
        "pm" | "p.m" => Some((at + 1, "PM")),
        "a" if word(at + 1) == "m" && !tokens[at].closes() => Some((at + 2, "AM")),
        "p" if word(at + 1) == "m" && !tokens[at].closes() => Some((at + 2, "PM")),
        _ => None,
    }
}

/// "three thirty" as hours and minutes.
fn clock(spoken: &Spoken) -> Option<(u64, u64)> {
    match spoken.groups[..] {
        [h @ 1..=12] => Some((h, 0)),
        [h @ 1..=12, m @ 10..=59] => Some((h, m)),
        _ => None,
    }
}

fn is_month(token: &Token) -> bool {
    MONTHS.contains(&token.lower().as_str())
}

fn numbers(tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if let Some((end, token)) = number_at(&tokens, i, out.last()) {
            out.push(token);
            i = end;
        } else {
            out.push(tokens[i].clone());
            i += 1;
        }
    }
    out
}

/// The written form of the number starting at `i`, and where it ends.
fn number_at(tokens: &[Token], i: usize, previous: Option<&Token>) -> Option<(usize, Token)> {
    let after_month = previous.is_some_and(|p| is_month(p) && !p.closes());
    let word = tokens[i].lower();

    // Dates: "March third", "June fourteenth, twenty twenty five",
    // "the sixth of May".
    let ordinal = ordinal_word(&word).or_else(|| {
        // "thirty first"
        let tens = TENS.iter().position(|&t| t == word)? as u64 * 10 + 20;
        let unit = ordinal_word(&tokens.get(i + 1)?.lower()).filter(|&u| (1..10).contains(&u))?;
        (!tokens[i].closes()).then_some(tens + unit)
    });
    if let Some(day) = ordinal.filter(|d| (1..=31).contains(d)) {
        let words = if ordinal_word(&word).is_some() { 1 } else { 2 };
        let end = i + words;
        let before_month = previous.is_some_and(|p| p.lower() == "the")
            && tokens.get(end).is_some_and(|t| t.lower() == "of")
            && tokens.get(end + 1).is_some_and(is_month);
        if after_month || before_month {
            let mut written = merged(&tokens[i..end], format!("{day}{}", ordinal_suffix(day)));
            if after_month && written.trail == "," {
                if let Some((year_end, spoken)) = spoken_number(tokens, end) {
                    if let Some(year) = year(&spoken) {
                        written.core = format!("{}, {year}", written.core);
                        written.trail = tokens[year_end - 1].trail.clone();
                        return Some((year_end, written));
                    }
                }
            }
            return Some((end, written));
        }
        return None;
    }

    // "Q three" -> "Q3"
    if word == "q" && !tokens[i].closes() {
        if let Some(Word::Unit(n @ 1..=4)) = tokens.get(i + 1).and_then(number_word) {
            return Some((
                i + 2,
                merged(&tokens[i..i + 2], format!("{}{n}", tokens[i].core)),
            ));
        }
    }

    let (mut end, spoken) = spoken_number(tokens, i)?;
    // A lone "and" is a word, not a number.
    if spoken.groups.is_empty() {
        return None;
    }
    let span = &tokens[i..end];
    let next = tokens.get(end).map(Token::lower).unwrap_or_default();
    let open = !span.last().is_some_and(Token::closes);

    // Decimals: "four point five"
    let mut decimal = None;
    if open && next == "point" && spoken.groups.len() == 1 {
        let mut j = end + 1;
        let mut digits = String::new();
        while let Some(Word::Unit(d @ 0..=9)) = tokens.get(j).and_then(number_word) {
            digits.push_str(&d.to_string());
            j += 1;
            if tokens[j - 1].closes() {
                break;
            }
        }
        if !digits.is_empty() {
            decimal = Some(format!("{}.{digits}", spoken.groups[0]));
            end = j;
        }
    }
    let span = &tokens[i..end];
    let next = tokens.get(end).map(Token::lower).unwrap_or_default();
    let open = !span.last().is_some_and(Token::closes);
    let single = match (&decimal, &spoken.groups[..]) {
        (Some(d), _) => Some(d.clone()),
        (None, [n]) => Some(n.to_string()),
        _ => None,
    };

    if open {
        if let Some(amount) = &single {
            // "fifteen percent"
            if next == "percent" {
                return Some((end + 1, merged(&tokens[i..end + 1], format!("{amount}%"))));
            }
            // "eighty five dollars", "four point five million dollars"
            let scale = matches!(next.as_str(), "million" | "billion" | "trillion")
                && !tokens[end].closes();
            let unit_at = if scale { end + 1 } else { end };
            if tokens
                .get(unit_at)
                .is_some_and(|t| matches!(t.lower().as_str(), "dollars" | "dollar" | "bucks"))
            {
                let amount = match amount.parse::<u64>() {
                    Ok(n) => with_commas(n),
                    Err(_) => amount.clone(),
                };
                let core = if scale {
                    format!("${amount} {next}")
                } else {
                    format!("${amount}")
                };
                return Some((unit_at + 1, merged(&tokens[i..unit_at + 1], core)));
            }
        }
        // "three thirty p m", "nine am"
        if let (Some((h, m)), true) = (clock(&spoken), decimal.is_none()) {
            if let Some((after, suffix)) = meridiem(tokens, end) {
                let time = if m == 0 && spoken.groups.len() == 1 {
                    format!("{h} {suffix}")
                } else {
                    format!("{h}:{m:02} {suffix}")
                };
                let mut written = merged(&tokens[i..after], time);
                // The dot of a mid-sentence "p.m." belongs to the abbreviation.
                if after < tokens.len() && tokens[after - 1].core.contains('.') {
                    written.trail = written.trail.replacen('.', "", 1);
                }
                return Some((after, written));
            }
        }
    }
    if let Some(d) = decimal {
        return Some((end, merged(span, d)));
    }
    if !spoken.from_words {
        return None;
    }

    // Phone numbers and codes read digit by digit.
    if spoken.digit_by_digit && spoken.groups.len() >= 3 {
        let digits: String = spoken.groups.iter().map(u64::to_string).collect();
        let written = match digits.len() {
            10 => format!("{}-{}-{}", &digits[..3], &digits[3..6], &digits[6..]),
            7 => format!("{}-{}", &digits[..3], &digits[3..]),
            _ => digits,
        };
        return Some((end, merged(span, written)));
    }
    if let Some(year) = year(&spoken).filter(|_| spoken.groups.len() == 2) {
        return Some((end, merged(span, year.to_string())));
    }
    // Phone numbers read in groups: "four one five, five five five, ..."
    // land here one group at a time and stay words; that is acceptable.
    match spoken.groups[..] {
        [n] if n >= 10 => Some((end, merged(span, cardinal(n)))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::apply;

    #[test]
    fn emails_and_urls() {
        assert_eq!(
            apply("Send the deck to john dot smith at gmail dot com by tonight."),
            "Send the deck to john.smith@gmail.com by tonight."
        );
        assert_eq!(
            apply("My email is Priya underscore r at outlook dot com."),
            "My email is priya_r@outlook.com."
        );
        assert_eq!(
            apply("The docs are at heed dot app slash docs slash setup."),
            "The docs are at heed.app/docs/setup."
        );
        assert_eq!(
            apply("Check w w w dot example dot com slash pricing for the plans."),
            "Check www.example.com/pricing for the plans."
        );
        assert_eq!(
            apply("The docs are at heed.app slash doc slash setup"),
            "The docs are at heed.app/doc/setup"
        );
        assert_eq!(
            apply("Check www.example.com/slash pricing for the new plans"),
            "Check www.example.com/pricing for the new plans"
        );
        assert_eq!(
            apply("Write to john.smith at gmail.com today"),
            "Write to john.smith@gmail.com today"
        );
    }

    #[test]
    fn ordinary_words_near_addresses_stay() {
        for text in [
            "Meet me at the office dot by noon.",
            "We met at Google last year.",
            "Look at that dot on the map.",
            "Node dot js is fine.",
        ] {
            assert_eq!(apply(text), text);
        }
    }

    #[test]
    fn money_percent_and_decimals() {
        assert_eq!(
            apply("The total is twelve hundred dollars."),
            "The total is $1,200."
        );
        assert_eq!(
            apply("Revenue grew fifteen percent to four point five million dollars this quarter."),
            "Revenue grew 15% to $4.5 million this quarter."
        );
        assert_eq!(
            apply("It costs 85 dollars an hour."),
            "It costs $85 an hour."
        );
        assert_eq!(apply("Up 15 percent."), "Up 15%.");
    }

    #[test]
    fn times_and_dates() {
        assert_eq!(
            apply("Let's meet at three thirty p m on Tuesday."),
            "Let's meet at 3:30 PM on Tuesday."
        );
        assert_eq!(apply("Call at nine am."), "Call at 9 AM.");
        assert_eq!(
            apply("Book it for June fourteenth, twenty twenty five at seven forty five a m."),
            "Book it for June 14th, 2025 at 7:45 AM."
        );
        assert_eq!(
            apply("It is due on March third."),
            "It is due on March 3rd."
        );
        assert_eq!(
            apply("The deadline is the fifth, no wait, the sixth of May."),
            "The deadline is the fifth, no wait, the 6th of May."
        );
        assert_eq!(apply("Due March thirty first."), "Due March 31st.");
    }

    #[test]
    fn cardinals_and_phone_numbers() {
        assert_eq!(
            apply("We need two hundred and fifty licenses."),
            "We need 250 licenses."
        );
        assert_eq!(
            apply("Call four one five five five five zero one three two."),
            "Call 415-555-0132."
        );
        assert_eq!(
            apply("The room fits twelve people."),
            "The room fits 12 people."
        );
        assert_eq!(
            apply("Review the OKRs for Q three."),
            "Review the OKRs for Q3."
        );
        assert_eq!(
            apply("Call me back at four one five, five five five, zero one three two."),
            "Call me back at 415-555-0132."
        );
        assert_eq!(apply("About twenty-five people."), "About 25 people.");
        assert_eq!(apply("Over fifty thousand users."), "Over 50,000 users.");
        assert_eq!(apply("Back in twenty twenty two."), "Back in 2022.");
    }

    #[test]
    fn dotted_clock_times_take_a_colon() {
        assert_eq!(
            apply("Meet at 3.30pm on Tuesday."),
            "Meet at 3:30pm on Tuesday."
        );
        assert_eq!(apply("Fly at 7.45 am."), "Fly at 7:45 am.");
        assert_eq!(apply("Version 3.30 is out."), "Version 3.30 is out.");
    }

    #[test]
    fn meridiem_abbreviation_keeps_its_sentence() {
        assert_eq!(apply("At three p.m. we ship."), "At 3 PM we ship.");
        assert_eq!(apply("We ship at three p.m."), "We ship at 3 PM.");
    }

    #[test]
    fn common_words_are_not_domains() {
        for text in [
            "Look at that dot in the corner.",
            "Put a dot so it is clear.",
        ] {
            assert_eq!(apply(text), text);
        }
    }

    #[test]
    fn prose_numbers_stay_words() {
        for text in [
            "We need three things: a plan, a team, and time.",
            "The new one is faster than the old one.",
            "First, update the README. Second, tag the release.",
            "Wait a second.",
            "Me and you and him.",
            "It was one of those days.",
        ] {
            assert_eq!(apply(text), text);
        }
    }

    #[test]
    fn written_forms_pass_through() {
        for text in [
            "Let's meet at 3:30 PM on Tuesday.",
            "The invoice total is $1,200 and it is due on March 3rd.",
            "Send it to john.smith@gmail.com by tonight.",
            "Revenue grew 15% to $4.5 million.",
            "",
        ] {
            assert_eq!(apply(text), text);
        }
    }
}
