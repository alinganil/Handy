//! Date phrases in a question ("yesterday", "last week", "on Monday"), turned
//! into the span of time a meeting has to start in.

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Weekday};
use regex::Regex;
use std::sync::OnceLock;

/// Meetings that started in `[start, end)`, in Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateRange {
    pub start: i64,
    pub end: i64,
}

impl DateRange {
    pub fn contains(&self, at: i64) -> bool {
        (self.start..self.end).contains(&at)
    }
}

/// A date phrase found in a question, and the question without it.
#[derive(Debug, PartialEq, Eq)]
pub struct Dated {
    pub range: Option<DateRange>,
    /// The question with the phrase removed, so "last" and "week" don't end
    /// up as search words.
    pub rest: String,
}

const WEEKDAYS: [(&str, Weekday); 7] = [
    ("monday", Weekday::Mon),
    ("tuesday", Weekday::Tue),
    ("wednesday", Weekday::Wed),
    ("thursday", Weekday::Thu),
    ("friday", Weekday::Fri),
    ("saturday", Weekday::Sat),
    ("sunday", Weekday::Sun),
];

fn pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?ix)
            \b(?:
                (?P<today>today|this\s+(?:morning|afternoon|evening))
              | (?P<yesterday>yesterday)
              | (?P<this_week>this\s+week)
              | (?P<last_week>last\s+week|the\s+week\s+before)
              | (?P<this_month>this\s+month)
              | (?P<last_month>last\s+month)
              | (?:in\s+)?(?:the\s+)?(?:last|past)\s+(?P<span_n>\d{1,3})\s+(?P<span_unit>days?|weeks?)
              | (?P<ago_n>\d{1,3}|a|one|two|three)\s+(?P<ago_unit>days?|weeks?)\s+ago
              | (?:on\s+)?(?P<last>last\s+)?(?P<weekday>monday|tuesday|wednesday|thursday|friday|saturday|sunday)(?:'s)?
            )\b",
        )
        .expect("date pattern compiles")
    })
}

fn number(word: &str) -> Option<i64> {
    match word.to_ascii_lowercase().as_str() {
        "a" | "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        n => n.parse().ok(),
    }
}

/// Finds the first date phrase in `question`, read against `now`'s calendar.
pub fn parse<Tz: TimeZone>(question: &str, now: &DateTime<Tz>) -> Dated {
    let Some(caps) = pattern().captures(question) else {
        return Dated {
            range: None,
            rest: question.to_string(),
        };
    };
    let whole = caps.get(0).expect("a match has a whole");
    let tz = now.timezone();
    let today = now.date_naive();
    let day_start = |date: NaiveDate| -> i64 {
        let midnight = date.and_hms_opt(0, 0, 0).expect("midnight exists");
        // A midnight skipped by a DST change: the earliest time that day.
        tz.from_local_datetime(&midnight)
            .earliest()
            .map(|t| t.timestamp())
            .unwrap_or_else(|| midnight.and_utc().timestamp())
    };
    let days = |from: NaiveDate, to: NaiveDate| DateRange {
        start: day_start(from),
        end: day_start(to),
    };
    let week_start = today - Duration::days(today.weekday().num_days_from_monday() as i64);
    let month_start = today.with_day(1).expect("every month has a first");
    let previous_month_start = (month_start - Duration::days(1))
        .with_day(1)
        .expect("every month has a first");
    let tomorrow = today + Duration::days(1);

    let range = if caps.name("today").is_some() {
        Some(days(today, tomorrow))
    } else if caps.name("yesterday").is_some() {
        Some(days(today - Duration::days(1), today))
    } else if caps.name("this_week").is_some() {
        Some(days(week_start, tomorrow))
    } else if caps.name("last_week").is_some() {
        Some(days(week_start - Duration::days(7), week_start))
    } else if caps.name("this_month").is_some() {
        Some(days(month_start, tomorrow))
    } else if caps.name("last_month").is_some() {
        Some(days(previous_month_start, month_start))
    } else if let (Some(n), Some(unit)) = (caps.name("span_n"), caps.name("span_unit")) {
        let n = number(n.as_str()).unwrap_or(1).max(1);
        let n_days = if unit.as_str().to_ascii_lowercase().starts_with("week") {
            n * 7
        } else {
            n
        };
        Some(days(today - Duration::days(n_days - 1), tomorrow))
    } else if let (Some(n), Some(unit)) = (caps.name("ago_n"), caps.name("ago_unit")) {
        let n = number(n.as_str()).unwrap_or(1);
        if unit.as_str().to_ascii_lowercase().starts_with("week") {
            let start = week_start - Duration::days(7 * n);
            Some(days(start, start + Duration::days(7)))
        } else {
            let day = today - Duration::days(n);
            Some(days(day, day + Duration::days(1)))
        }
    } else if let Some(name) = caps.name("weekday") {
        let wanted = WEEKDAYS
            .iter()
            .find(|(n, _)| name.as_str().eq_ignore_ascii_case(n))
            .map(|(_, d)| *d)
            .expect("the pattern only matches weekday names");
        // The most recent such day; "last Monday" never means today.
        let mut back = (7 + today.weekday().num_days_from_monday() as i64
            - wanted.num_days_from_monday() as i64)
            % 7;
        if back == 0 && caps.name("last").is_some() {
            back = 7;
        }
        let day = today - Duration::days(back);
        Some(days(day, day + Duration::days(1)))
    } else {
        None
    };

    let rest = format!(
        "{} {}",
        &question[..whole.start()],
        &question[whole.end()..]
    )
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
    Dated { range, rest }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    /// Wednesday 2026-11-18, 15:00 UTC.
    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 18, 15, 0, 0).unwrap()
    }

    fn day(y: i32, m: u32, d: u32) -> i64 {
        Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap().timestamp()
    }

    fn range(q: &str) -> Option<DateRange> {
        parse(q, &now()).range
    }

    #[test]
    fn relative_days() {
        assert_eq!(
            range("what did we say today?"),
            Some(DateRange {
                start: day(2026, 11, 18),
                end: day(2026, 11, 19)
            })
        );
        assert_eq!(
            range("Yesterday's standup"),
            Some(DateRange {
                start: day(2026, 11, 17),
                end: day(2026, 11, 18)
            })
        );
        assert_eq!(
            range("pricing, 3 days ago"),
            Some(DateRange {
                start: day(2026, 11, 15),
                end: day(2026, 11, 16)
            })
        );
        assert_eq!(
            range("anything in the last 7 days"),
            Some(DateRange {
                start: day(2026, 11, 12),
                end: day(2026, 11, 19)
            })
        );
    }

    #[test]
    fn weeks_and_months() {
        // Weeks start on Monday the 16th.
        assert_eq!(
            range("this week"),
            Some(DateRange {
                start: day(2026, 11, 16),
                end: day(2026, 11, 19)
            })
        );
        assert_eq!(
            range("What did we decide last week?"),
            Some(DateRange {
                start: day(2026, 11, 9),
                end: day(2026, 11, 16)
            })
        );
        assert_eq!(
            range("last month"),
            Some(DateRange {
                start: day(2026, 10, 1),
                end: day(2026, 11, 1)
            })
        );
        assert_eq!(
            range("a week ago"),
            Some(DateRange {
                start: day(2026, 11, 9),
                end: day(2026, 11, 16)
            })
        );
    }

    #[test]
    fn weekdays_are_the_most_recent_one() {
        assert_eq!(
            range("on Monday"),
            Some(DateRange {
                start: day(2026, 11, 16),
                end: day(2026, 11, 17)
            })
        );
        // Today is Wednesday: plain "Wednesday" is today, "last" a week back.
        assert_eq!(range("wednesday").unwrap().start, day(2026, 11, 18));
        assert_eq!(range("last Wednesday").unwrap().start, day(2026, 11, 11));
        assert_eq!(range("Thursday's call").unwrap().start, day(2026, 11, 12));
    }

    #[test]
    fn the_phrase_is_removed_from_the_question() {
        let dated = parse("What did we decide last week about pricing?", &now());
        assert_eq!(dated.rest, "What did we decide about pricing?");
        let plain = parse("Who owns the installer?", &now());
        assert_eq!(plain.range, None);
        assert_eq!(plain.rest, "Who owns the installer?");
    }

    #[test]
    fn days_follow_the_local_calendar() {
        // 01:00 on the 19th in UTC+2 is still the 18th in UTC.
        let tz = FixedOffset::east_opt(2 * 3600).unwrap();
        let late = tz.with_ymd_and_hms(2026, 11, 19, 1, 0, 0).unwrap();
        let today = parse("today", &late).range.unwrap();
        assert_eq!(
            today.start,
            tz.with_ymd_and_hms(2026, 11, 19, 0, 0, 0)
                .unwrap()
                .timestamp()
        );
        assert!(today.contains(late.timestamp()));
    }

    #[test]
    fn words_inside_other_words_are_not_dates() {
        assert_eq!(range("the todayish plan"), None);
        assert_eq!(range("mondays are hard"), None);
    }
}
