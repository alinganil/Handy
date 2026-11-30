//! Writing styles: how formal dictation reads, chosen per kind of app.
//!
//! With cleanup on, the chosen style goes into the cleanup prompt. Without
//! it, a light pass does what can be done safely by rule.

use crate::app_context::StyleCategory;
use serde::{Deserialize, Serialize};
use specta::Type;

/// Longest custom instruction passed on to cleanup, in characters.
const MAX_CUSTOM_CHARS: usize = 500;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Type)]
#[serde(rename_all = "snake_case")]
pub enum StylePreset {
    /// Full punctuation and capitals.
    Formal,
    /// Capitals, light punctuation.
    #[default]
    Casual,
    /// Lowercase, minimal punctuation.
    VeryCasual,
    /// The user's own instructions.
    Custom,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default, Type)]
pub struct WritingStyle {
    pub preset: StylePreset,
    /// Instructions for `Custom`. Kept when another preset is picked, so
    /// switching back doesn't lose them.
    #[serde(default)]
    pub custom: String,
}

impl WritingStyle {
    pub fn preset(preset: StylePreset) -> Self {
        Self {
            preset,
            custom: String::new(),
        }
    }

    /// The line cleanup is given. `None` for a custom style left blank.
    pub fn instruction(&self) -> Option<String> {
        let line = match self.preset {
            StylePreset::Formal => {
                "Formal: complete sentences, standard capitalization and full punctuation."
                    .to_string()
            }
            StylePreset::Casual => {
                "Casual: normal capitalization, light punctuation, and no period at the end."
                    .to_string()
            }
            StylePreset::VeryCasual => {
                "Very casual: all lowercase except \"I\" and acronyms, minimal punctuation, \
                 and no period at the end."
                    .to_string()
            }
            StylePreset::Custom => {
                let custom: String = self.custom.trim().chars().take(MAX_CUSTOM_CHARS).collect();
                if custom.is_empty() {
                    return None;
                }
                format!("The speaker's own instructions: {custom}")
            }
        };
        Some(format!(
            "Writing style. {line} Change only form, never meaning or wording."
        ))
    }

    /// The part of the style that holds without a model. Formal and custom
    /// leave the text as it is.
    pub fn apply_without_llm(&self, text: &str) -> String {
        match self.preset {
            StylePreset::Casual => drop_final_period(text),
            StylePreset::VeryCasual => lowercase_first_word(&drop_final_period(text)),
            StylePreset::Formal | StylePreset::Custom => text.to_string(),
        }
    }
}

/// "See you then." → "See you then". An ellipsis stays.
fn drop_final_period(text: &str) -> String {
    let body = text.trim_end();
    match body.strip_suffix('.') {
        Some(rest) if !rest.ends_with('.') => format!("{rest}{}", &text[body.len()..]),
        _ => text.to_string(),
    }
}

/// "Sounds good" → "sounds good". Leaves "I", "I'm" and acronyms like "OK".
fn lowercase_first_word(text: &str) -> String {
    let lead = text.len() - text.trim_start().len();
    let rest = &text[lead..];
    let word = rest.split_whitespace().next().unwrap_or("");
    let mut chars = word.chars();
    let (Some(first), second) = (chars.next(), chars.next()) else {
        return text.to_string();
    };
    let is_i = first == 'I' && second.is_none_or(|c| !c.is_alphabetic());
    let is_acronym = second.is_some_and(char::is_uppercase);
    if !first.is_uppercase() || is_i || is_acronym {
        return text.to_string();
    }
    let lowered: String = first.to_lowercase().collect();
    format!("{}{lowered}{}", &text[..lead], &rest[first.len_utf8()..])
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
#[serde(default)]
pub struct WritingStyles {
    pub personal: WritingStyle,
    pub work: WritingStyle,
    pub email: WritingStyle,
    pub other: WritingStyle,
}

impl Default for WritingStyles {
    fn default() -> Self {
        Self {
            personal: WritingStyle::preset(StylePreset::Casual),
            work: WritingStyle::preset(StylePreset::Casual),
            email: WritingStyle::preset(StylePreset::Formal),
            other: WritingStyle::preset(StylePreset::Formal),
        }
    }
}

impl WritingStyles {
    pub fn get(&self, category: StyleCategory) -> &WritingStyle {
        match category {
            StyleCategory::Personal => &self.personal,
            StyleCategory::Work => &self.work,
            StyleCategory::Email => &self.email,
            StyleCategory::Other => &self.other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(preset: StylePreset) -> WritingStyle {
        WritingStyle::preset(preset)
    }

    #[test]
    fn defaults_follow_the_kind_of_app() {
        let styles = WritingStyles::default();
        assert_eq!(
            styles.get(StyleCategory::Personal).preset,
            StylePreset::Casual
        );
        assert_eq!(styles.get(StyleCategory::Work).preset, StylePreset::Casual);
        assert_eq!(styles.get(StyleCategory::Email).preset, StylePreset::Formal);
        assert_eq!(styles.get(StyleCategory::Other).preset, StylePreset::Formal);
    }

    #[test]
    fn partial_store_keeps_the_other_defaults() {
        let styles: WritingStyles =
            serde_json::from_str(r#"{"work":{"preset":"very_casual"}}"#).unwrap();
        assert_eq!(styles.work.preset, StylePreset::VeryCasual);
        assert_eq!(styles.email.preset, StylePreset::Formal);
    }

    #[test]
    fn formal_without_a_model_changes_nothing() {
        let text = "Sounds good. See you at noon.";
        assert_eq!(style(StylePreset::Formal).apply_without_llm(text), text);
    }

    #[test]
    fn casual_drops_only_the_final_period() {
        let casual = style(StylePreset::Casual);
        assert_eq!(
            casual.apply_without_llm("Sounds good. See you at noon."),
            "Sounds good. See you at noon"
        );
        assert_eq!(casual.apply_without_llm("Wait for it..."), "Wait for it...");
        assert_eq!(casual.apply_without_llm("Really?"), "Really?");
        assert_eq!(casual.apply_without_llm("Done. "), "Done ");
    }

    #[test]
    fn very_casual_lowercases_the_first_word() {
        let loose = style(StylePreset::VeryCasual);
        assert_eq!(loose.apply_without_llm("Sounds good."), "sounds good");
        assert_eq!(loose.apply_without_llm("I'm in."), "I'm in");
        assert_eq!(loose.apply_without_llm("I think so."), "I think so");
        assert_eq!(loose.apply_without_llm("OK, see you."), "OK, see you");
        assert_eq!(loose.apply_without_llm("Élan."), "élan");
        assert_eq!(loose.apply_without_llm("[[SNIPPET_1]]"), "[[SNIPPET_1]]");
        assert_eq!(loose.apply_without_llm(""), "");
    }

    #[test]
    fn instructions_name_the_style() {
        assert!(style(StylePreset::Formal)
            .instruction()
            .unwrap()
            .contains("Formal"));
        assert!(style(StylePreset::VeryCasual)
            .instruction()
            .unwrap()
            .contains("lowercase"));
        assert_eq!(style(StylePreset::Custom).instruction(), None);
        let custom = WritingStyle {
            preset: StylePreset::Custom,
            custom: "  Use British spelling.  ".into(),
        };
        assert!(custom
            .instruction()
            .unwrap()
            .contains("own instructions: Use British spelling."));
    }
}
