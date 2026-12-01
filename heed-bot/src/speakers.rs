//! Who spoke when, from the platform's active-speaker indicator, and who
//! said a stretch of transcript.

use crate::bot::SpeakerChange;

#[derive(Clone, Debug, Default)]
pub struct SpeakerTimeline {
    /// In order of `at_ms`.
    changes: Vec<SpeakerChange>,
}

impl SpeakerTimeline {
    pub fn push(&mut self, change: SpeakerChange) {
        // The page reports in order; a late one goes where it belongs.
        let at = self.changes.partition_point(|c| c.at_ms <= change.at_ms);
        self.changes.insert(at, change);
    }

    /// Who was shown speaking for most of `start_ms..end_ms`.
    pub fn dominant(&self, start_ms: u64, end_ms: u64) -> Option<String> {
        if end_ms <= start_ms {
            return self.at(start_ms);
        }
        let mut totals: Vec<(String, u64)> = Vec::new();
        let first = self.changes.partition_point(|c| c.at_ms <= start_ms);
        let mut current = first
            .checked_sub(1)
            .and_then(|i| self.changes[i].name.clone());
        let mut from = start_ms;
        for change in self.changes[first..]
            .iter()
            .take_while(|c| c.at_ms < end_ms)
        {
            add(&mut totals, current.take(), change.at_ms - from);
            current = change.name.clone();
            from = change.at_ms;
        }
        add(&mut totals, current, end_ms - from);
        // Ties go to whoever spoke first.
        totals
            .into_iter()
            .fold(None::<(String, u64)>, |best, (name, ms)| match best {
                Some((_, best_ms)) if best_ms >= ms => best,
                _ => Some((name, ms)),
            })
            .map(|(name, _)| name)
    }

    /// Who was shown speaking at `ms`.
    pub fn at(&self, ms: u64) -> Option<String> {
        let i = self.changes.partition_point(|c| c.at_ms <= ms);
        i.checked_sub(1).and_then(|i| self.changes[i].name.clone())
    }
}

fn add(totals: &mut Vec<(String, u64)>, name: Option<String>, ms: u64) {
    let Some(name) = name else { return };
    match totals.iter_mut().find(|(n, _)| *n == name) {
        Some((_, total)) => *total += ms,
        None => totals.push((name, ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(at_ms: u64, name: Option<&str>) -> SpeakerChange {
        SpeakerChange {
            at_ms,
            name: name.map(str::to_string),
        }
    }

    #[test]
    fn finds_who_spoke_most_of_a_stretch() {
        let mut timeline = SpeakerTimeline::default();
        timeline.push(change(1_000, Some("Alex")));
        timeline.push(change(4_000, Some("Priya")));
        timeline.push(change(9_000, None));
        assert_eq!(timeline.dominant(0, 900), None);
        assert_eq!(timeline.dominant(0, 5_000), Some("Alex".into()));
        assert_eq!(timeline.dominant(3_000, 8_000), Some("Priya".into()));
        // After nobody is shown, the last speaker is gone.
        assert_eq!(timeline.dominant(9_500, 12_000), None);
        assert_eq!(timeline.at(4_000), Some("Priya".into()));
    }

    #[test]
    fn a_late_change_goes_in_order() {
        let mut timeline = SpeakerTimeline::default();
        timeline.push(change(5_000, Some("Priya")));
        timeline.push(change(1_000, Some("Alex")));
        assert_eq!(timeline.at(2_000), Some("Alex".into()));
        assert_eq!(timeline.dominant(4_000, 10_000), Some("Priya".into()));
    }
}
