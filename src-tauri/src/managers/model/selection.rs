//! Pure decisions about which model is selected: what replaces a model that
//! failed to load, and what a stale selection migrates to at startup.

use super::{supported_code, ModelInfo};
use std::collections::HashSet;

/// The downloaded model to use when `failed` can't load, or `None` when
/// there is nothing else worth trying.
///
/// Candidates are downloaded (and not mid-download), aren't `failed`, and
/// haven't failed to load this session. Among them, in order: `prefer` (the
/// model the user had before an explicit switch), then models hearing every
/// one of the user's languages, then models known to load on this machine,
/// then the order of `models` (the ranked order the UI shows).
pub fn choose_fallback(
    models: &[ModelInfo],
    failed: &str,
    prefer: Option<&str>,
    languages: &[String],
    known_good: &HashSet<String>,
    failed_before: &HashSet<String>,
) -> Option<String> {
    let hears_all = |m: &ModelInfo| {
        languages
            .iter()
            .all(|language| supported_code(language, &m.supported_languages).is_some())
    };
    models
        .iter()
        .enumerate()
        .filter(|(_, m)| m.is_downloaded && !m.is_downloading)
        .filter(|(_, m)| m.id != failed && !failed_before.contains(&m.id))
        .min_by_key(|(rank, m)| {
            (
                prefer != Some(m.id.as_str()),
                !hears_all(m),
                !known_good.contains(&m.id),
                *rank,
            )
        })
        .map(|(_, m)| m.id.clone())
}

/// What to do with the persisted selection at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionFix {
    Keep,
    Replace(String),
    Clear,
}

/// A retired model the selection may still name.
#[derive(Debug, Clone)]
pub struct RetiredSelection {
    /// Its files are still on disk, so the frontend's migration screen can
    /// offer the replacement.
    pub on_disk: bool,
    /// The catalog model replacing it, when that one is downloaded.
    pub downloaded_replacement: Option<String>,
}

/// Repairs a selection that no longer points at a usable model: a deleted
/// file, an id the catalog dropped, or a retired model.
///
/// - Empty, online (`cloud:`) and downloaded selections are kept.
/// - A retired model moves to its replacement when that is downloaded; while
///   its own files remain it is kept, so the migration screen can run.
/// - Anything else moves to `recommended` (the recommendation among the
///   downloaded models), or is cleared when nothing is downloaded, and the
///   UI asks for a download.
pub fn fix_selection(
    selected: &str,
    is_cloud: bool,
    is_available: bool,
    retired: Option<&RetiredSelection>,
    recommended: Option<&str>,
) -> SelectionFix {
    if selected.is_empty() || is_cloud || is_available {
        return SelectionFix::Keep;
    }
    if let Some(retired) = retired {
        if let Some(replacement) = &retired.downloaded_replacement {
            return SelectionFix::Replace(replacement.clone());
        }
        if retired.on_disk {
            return SelectionFix::Keep;
        }
    }
    match recommended {
        Some(id) if id != selected => SelectionFix::Replace(id.to_string()),
        _ => SelectionFix::Clear,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managers::model::ModelSource;

    fn model(id: &str, languages: &[&str], downloaded: bool) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            name: id.to_string(),
            description: String::new(),
            filename: format!("{id}.gguf"),
            source: ModelSource::Local,
            size_mb: 100,
            is_downloaded: downloaded,
            is_downloading: false,
            partial_size: 0,
            accuracy_score: 0.9,
            speed_score: 0.9,
            supports_translation: false,
            is_recommended: true,
            supported_languages: languages.iter().map(|l| l.to_string()).collect(),
            supports_language_selection: false,
            is_custom: false,
            supports_streaming: false,
            supports_language_detection: false,
        }
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn langs(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|c| c.to_string()).collect()
    }

    fn ranked() -> Vec<ModelInfo> {
        vec![
            model("parakeet", &["en"], true),
            model("whisper-turbo", &["en", "de"], true),
            model("whisper-small", &["en", "de"], true),
            model("not-downloaded", &["en", "de"], false),
        ]
    }

    #[test]
    fn falls_back_to_the_best_ranked_other_downloaded_model() {
        let pick = choose_fallback(&ranked(), "parakeet", None, &[], &set(&[]), &set(&[]));
        assert_eq!(pick.as_deref(), Some("whisper-turbo"));
    }

    #[test]
    fn never_picks_the_failed_model_or_one_that_failed_before() {
        let pick = choose_fallback(
            &ranked(),
            "parakeet",
            None,
            &[],
            &set(&[]),
            &set(&["whisper-turbo"]),
        );
        assert_eq!(pick.as_deref(), Some("whisper-small"));
        let none = choose_fallback(
            &ranked(),
            "parakeet",
            None,
            &[],
            &set(&[]),
            &set(&["whisper-turbo", "whisper-small"]),
        );
        assert_eq!(none, None, "nothing else downloaded: no fallback");
    }

    #[test]
    fn prefers_the_previous_model_then_language_fit_then_known_good() {
        let models = ranked();
        // The model the user switched away from comes first.
        let pick = choose_fallback(
            &models,
            "whisper-turbo",
            Some("whisper-small"),
            &[],
            &set(&[]),
            &set(&[]),
        );
        assert_eq!(pick.as_deref(), Some("whisper-small"));
        // A German speaker isn't moved to an English-only model.
        let pick = choose_fallback(
            &models,
            "whisper-turbo",
            None,
            &langs(&["de"]),
            &set(&[]),
            &set(&[]),
        );
        assert_eq!(pick.as_deref(), Some("whisper-small"));
        // A model that loaded before beats a better-ranked unknown one.
        let pick = choose_fallback(
            &models,
            "whisper-turbo",
            None,
            &langs(&["en"]),
            &set(&["whisper-small"]),
            &set(&[]),
        );
        assert_eq!(pick.as_deref(), Some("whisper-small"));
    }

    #[test]
    fn skips_downloads_in_progress() {
        let mut models = ranked();
        models[1].is_downloading = true;
        let pick = choose_fallback(&models, "parakeet", None, &[], &set(&[]), &set(&[]));
        assert_eq!(pick.as_deref(), Some("whisper-small"));
    }

    #[test]
    fn usable_selections_are_kept() {
        assert_eq!(
            fix_selection("", false, false, None, Some("x")),
            SelectionFix::Keep
        );
        assert_eq!(
            fix_selection("cloud:openai/whisper-1", true, false, None, Some("x")),
            SelectionFix::Keep
        );
        assert_eq!(
            fix_selection("parakeet", false, true, None, Some("x")),
            SelectionFix::Keep
        );
    }

    #[test]
    fn a_missing_model_migrates_to_the_recommendation_or_clears() {
        assert_eq!(
            fix_selection("gone", false, false, None, Some("whisper-small")),
            SelectionFix::Replace("whisper-small".to_string())
        );
        assert_eq!(
            fix_selection("gone", false, false, None, None),
            SelectionFix::Clear
        );
    }

    #[test]
    fn a_retired_model_moves_to_its_downloaded_replacement() {
        let retired = RetiredSelection {
            on_disk: true,
            downloaded_replacement: Some("parakeet-gguf".to_string()),
        };
        assert_eq!(
            fix_selection("parakeet-onnx", false, false, Some(&retired), Some("other")),
            SelectionFix::Replace("parakeet-gguf".to_string())
        );
    }

    #[test]
    fn a_retired_model_on_disk_waits_for_the_migration_screen() {
        let retired = RetiredSelection {
            on_disk: true,
            downloaded_replacement: None,
        };
        assert_eq!(
            fix_selection("parakeet-onnx", false, false, Some(&retired), Some("other")),
            SelectionFix::Keep
        );
        let gone = RetiredSelection {
            on_disk: false,
            downloaded_replacement: None,
        };
        assert_eq!(
            fix_selection("parakeet-onnx", false, false, Some(&gone), Some("other")),
            SelectionFix::Replace("other".to_string())
        );
    }
}
