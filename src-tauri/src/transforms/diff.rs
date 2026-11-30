//! Word-level diff between a transform's input and output.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DiffKind {
    Same,
    Removed,
    Added,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiffSegment {
    pub kind: DiffKind,
    pub text: String,
}

/// Above this many token pairs the table gets large, so the change is shown
/// as one removal and one addition instead.
const MAX_CELLS: usize = 4_000_000;

/// Splits text into words and the whitespace between them, so joining the
/// tokens gives the text back.
fn tokenize(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut in_space = None;
    for (i, c) in text.char_indices() {
        let space = c.is_whitespace();
        if in_space.is_some_and(|s| s != space) {
            tokens.push(&text[start..i]);
            start = i;
        }
        in_space = Some(space);
    }
    if start < text.len() {
        tokens.push(&text[start..]);
    }
    tokens
}

fn push(segments: &mut Vec<DiffSegment>, kind: DiffKind, text: &str) {
    match segments.last_mut() {
        Some(last) if last.kind == kind => last.text.push_str(text),
        _ => segments.push(DiffSegment {
            kind,
            text: text.to_string(),
        }),
    }
}

/// The words of `before` and `after` in reading order, each marked as kept,
/// removed or added.
pub fn word_diff(before: &str, after: &str) -> Vec<DiffSegment> {
    let a = tokenize(before);
    let b = tokenize(after);
    let mut segments = Vec::new();

    if a.len().saturating_mul(b.len()) > MAX_CELLS {
        push(&mut segments, DiffKind::Removed, before);
        push(&mut segments, DiffKind::Added, after);
        return segments;
    }

    // lcs[i][j]: longest common subsequence of a[i..] and b[j..].
    let width = b.len() + 1;
    let mut lcs = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i * width + j] = if a[i] == b[j] {
                lcs[(i + 1) * width + j + 1] + 1
            } else {
                lcs[(i + 1) * width + j].max(lcs[i * width + j + 1])
            };
        }
    }

    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            push(&mut segments, DiffKind::Same, a[i]);
            i += 1;
            j += 1;
        } else if lcs[(i + 1) * width + j] >= lcs[i * width + j + 1] {
            push(&mut segments, DiffKind::Removed, a[i]);
            i += 1;
        } else {
            push(&mut segments, DiffKind::Added, b[j]);
            j += 1;
        }
    }
    for token in &a[i..] {
        push(&mut segments, DiffKind::Removed, token);
    }
    for token in &b[j..] {
        push(&mut segments, DiffKind::Added, token);
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(segments: &[DiffSegment]) -> String {
        segments
            .iter()
            .map(|s| match s.kind {
                DiffKind::Same => s.text.clone(),
                DiffKind::Removed => format!("[-{}]", s.text),
                DiffKind::Added => format!("[+{}]", s.text),
            })
            .collect()
    }

    fn side(segments: &[DiffSegment], skip: DiffKind) -> String {
        segments
            .iter()
            .filter(|s| s.kind != skip)
            .map(|s| s.text.as_str())
            .collect()
    }

    #[test]
    fn tokens_rejoin_to_the_text() {
        let text = "  hello,  world\nagain ";
        assert_eq!(tokenize(text).concat(), text);
        assert_eq!(tokenize("a b"), vec!["a", " ", "b"]);
        assert!(tokenize("").is_empty());
    }

    #[test]
    fn marks_replaced_words() {
        let diff = word_diff("the quick brown fox", "the slow brown fox");
        assert_eq!(render(&diff), "the [-quick][+slow] brown fox");
    }

    #[test]
    fn each_side_rebuilds_its_text() {
        let before = "we should probably maybe move the launch";
        let after = "We should move the launch to Monday.";
        let diff = word_diff(before, after);
        assert_eq!(side(&diff, DiffKind::Added), before);
        assert_eq!(side(&diff, DiffKind::Removed), after);
    }

    #[test]
    fn identical_text_is_one_kept_segment() {
        let diff = word_diff("same words", "same words");
        assert_eq!(
            diff,
            vec![DiffSegment {
                kind: DiffKind::Same,
                text: "same words".into()
            }]
        );
    }

    #[test]
    fn empty_sides() {
        assert_eq!(render(&word_diff("", "new text")), "[+new text]");
        assert_eq!(render(&word_diff("old text", "")), "[-old text]");
        assert!(word_diff("", "").is_empty());
    }

    #[test]
    fn handles_text_without_spaces() {
        let diff = word_diff("今日は晴れ", "今日は雨");
        assert_eq!(side(&diff, DiffKind::Added), "今日は晴れ");
        assert_eq!(side(&diff, DiffKind::Removed), "今日は雨");
    }
}
