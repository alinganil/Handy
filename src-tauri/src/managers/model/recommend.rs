//! Picks a default speech model for this machine and the user's languages.
//!
//! Pure over `ModelInfo`, so the rules are unit-testable without a catalog or
//! an engine. The frontend's richer per-language grading (onboarding, Models
//! page) stays authoritative there; this is the one-click default used where
//! there's no room for a table, such as the footer's "Download" action.

use super::{base_language, supported_code, ModelInfo, ModelSource};

/// Largest default on an accelerated machine: turbo-class models (~0.7–1 GB)
/// fit, multi-GB LLM-backed ones don't.
const ACCELERATED_MAX_MB: u64 = 1200;

/// Largest default on CPU only, where a medium-sized model is too slow to
/// dictate with.
const CPU_MAX_MB: u64 = 500;

/// What the recommendation needs to know about the hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineTier {
    /// Apple Silicon (Metal) or a usable GPU.
    Accelerated,
    Cpu,
}

impl MachineTier {
    fn size_cap_mb(self) -> u64 {
        match self {
            Self::Accelerated => ACCELERATED_MAX_MB,
            Self::Cpu => CPU_MAX_MB,
        }
    }
}

/// Whether every preferred language is English. Vacuously true when none are
/// set, so a fresh install may still get an English-only model.
fn english_only(preferred_languages: &[String]) -> bool {
    preferred_languages
        .iter()
        .all(|language| base_language(language) == "en")
}

/// How many of `preferred_languages` the model can transcribe.
fn coverage(model: &ModelInfo, preferred_languages: &[String]) -> usize {
    preferred_languages
        .iter()
        .filter(|language| supported_code(language, &model.supported_languages).is_some())
        .count()
}

fn is_english_only_model(model: &ModelInfo) -> bool {
    !model.supported_languages.is_empty()
        && model
            .supported_languages
            .iter()
            .all(|language| base_language(language) == "en")
}

/// A model Handy can actually offer: a catalog download or one already on
/// disk, never a user-dropped custom file.
fn is_offerable(model: &ModelInfo) -> bool {
    !model.is_custom && (model.is_downloaded || !matches!(model.source, ModelSource::Local))
}

/// Higher is better: accuracy first, then speed, then the smaller download.
fn better(a: &ModelInfo, b: &ModelInfo) -> std::cmp::Ordering {
    a.accuracy_score
        .total_cmp(&b.accuracy_score)
        .then(a.speed_score.total_cmp(&b.speed_score))
        .then(b.size_mb.cmp(&a.size_mb))
}

/// Best of `pool` for `tier`: the most accurate model under the tier's size
/// cap, else (nothing that small) the smallest one, faster on a tie.
fn best_for_tier<'a>(pool: &[&'a ModelInfo], tier: MachineTier) -> Option<&'a ModelInfo> {
    let cap = tier.size_cap_mb();
    pool.iter()
        .copied()
        .filter(|m| m.size_mb <= cap)
        .max_by(|a, b| better(a, b))
        .or_else(|| {
            pool.iter().copied().min_by(|a, b| {
                a.size_mb
                    .cmp(&b.size_mb)
                    .then(b.speed_score.total_cmp(&a.speed_score))
            })
        })
}

/// The id of the model to suggest, or `None` when nothing fits.
///
/// Rules, in order:
/// 1. Only offerable models (catalog downloads or on disk; no custom files).
/// 2. English-only models only when every preferred language is English.
/// 3. Models hearing every preferred language win; otherwise the ones hearing
///    the most of them.
/// 4. Curated ("Recommended") models are preferred over the rest of the
///    catalog when one qualifies.
/// 5. Accelerated machines get the most accurate model up to ~1.2 GB
///    (Parakeet / Whisper turbo class); CPU-only machines the most accurate
///    one up to 500 MB.
pub fn recommend_model(
    models: &[ModelInfo],
    preferred_languages: &[String],
    tier: MachineTier,
) -> Option<String> {
    let allow_english_only = english_only(preferred_languages);
    let eligible: Vec<&ModelInfo> = models
        .iter()
        .filter(|m| is_offerable(m))
        .filter(|m| allow_english_only || !is_english_only_model(m))
        .collect();

    let best_coverage = eligible
        .iter()
        .map(|m| coverage(m, preferred_languages))
        .max()?;
    let fitting: Vec<&ModelInfo> = eligible
        .into_iter()
        .filter(|m| coverage(m, preferred_languages) == best_coverage)
        .collect();

    let curated: Vec<&ModelInfo> = fitting
        .iter()
        .copied()
        .filter(|m| m.is_recommended)
        .collect();
    let pool = if curated.is_empty() {
        &fitting
    } else {
        &curated
    };

    best_for_tier(pool, tier).map(|m| m.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, languages: &[&str], size_mb: u64, accuracy: f32, speed: f32) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            name: id.to_string(),
            description: String::new(),
            filename: format!("{id}.gguf"),
            source: ModelSource::HuggingFace {
                repo_id: format!("handy-computer/{id}-gguf"),
                revision: "main".to_string(),
            },
            size_mb,
            is_downloaded: false,
            is_downloading: false,
            partial_size: 0,
            accuracy_score: accuracy,
            speed_score: speed,
            supports_translation: false,
            is_recommended: true,
            supported_languages: languages.iter().map(|l| l.to_string()).collect(),
            supports_language_selection: languages.len() > 1,
            is_custom: false,
            supports_streaming: false,
            supports_language_detection: languages.len() > 1,
        }
    }

    fn langs(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|c| c.to_string()).collect()
    }

    /// A slice of the real curated set, with its rough sizes and scores.
    fn catalog() -> Vec<ModelInfo> {
        vec![
            model("parakeet-unified-en", &["en"], 697, 0.92, 0.95),
            model(
                "nemotron-streaming",
                &["en-US", "es-US", "de-DE"],
                716,
                0.85,
                0.93,
            ),
            model(
                "canary-180m-flash",
                &["en", "de", "es", "fr"],
                208,
                0.89,
                0.97,
            ),
            model(
                "cohere-transcribe",
                &["en", "fr", "de", "ja"],
                2298,
                0.90,
                0.70,
            ),
            model(
                "whisper-medium",
                &["en", "de", "ja", "fr", "es"],
                793,
                0.91,
                0.50,
            ),
        ]
    }

    #[test]
    fn english_on_apple_silicon_gets_parakeet() {
        let pick = recommend_model(&catalog(), &langs(&["en"]), MachineTier::Accelerated);
        assert_eq!(pick.as_deref(), Some("parakeet-unified-en"));
    }

    #[test]
    fn english_on_cpu_gets_a_small_model() {
        let pick = recommend_model(&catalog(), &langs(&["en-US"]), MachineTier::Cpu);
        assert_eq!(pick.as_deref(), Some("canary-180m-flash"));
    }

    #[test]
    fn any_non_english_language_rules_out_english_only_models() {
        let mut models = catalog();
        // Even a perfect English-only model is skipped for an en+de speaker.
        models[0].accuracy_score = 1.0;
        let pick = recommend_model(&models, &langs(&["en", "de"]), MachineTier::Accelerated);
        assert_eq!(pick.as_deref(), Some("whisper-medium"));
    }

    #[test]
    fn no_languages_set_counts_as_english() {
        let pick = recommend_model(&catalog(), &[], MachineTier::Accelerated);
        assert_eq!(pick.as_deref(), Some("parakeet-unified-en"));
    }

    #[test]
    fn region_tags_match_their_base_language() {
        let models = vec![
            model("nemotron-streaming", &["en-US", "es-US"], 716, 0.85, 0.93),
            model("whisper-medium", &["en", "ja"], 793, 0.91, 0.50),
        ];
        let pick = recommend_model(&models, &langs(&["es"]), MachineTier::Accelerated);
        assert_eq!(pick.as_deref(), Some("nemotron-streaming"));
    }

    #[test]
    fn accelerated_machines_skip_multi_gigabyte_models() {
        let pick = recommend_model(&catalog(), &langs(&["ja"]), MachineTier::Accelerated);
        assert_eq!(pick.as_deref(), Some("whisper-medium"));
    }

    #[test]
    fn cpu_falls_back_to_the_smallest_when_nothing_is_small_enough() {
        let pick = recommend_model(&catalog(), &langs(&["ja"]), MachineTier::Cpu);
        // Both Japanese models are over the CPU cap; take the lighter one.
        assert_eq!(pick.as_deref(), Some("whisper-medium"));
    }

    #[test]
    fn partial_coverage_picks_the_model_hearing_the_most() {
        let pick = recommend_model(
            &catalog(),
            &langs(&["ja", "fr", "xx"]),
            MachineTier::Accelerated,
        );
        assert_eq!(pick.as_deref(), Some("whisper-medium"));
    }

    #[test]
    fn curated_models_beat_the_rest_of_the_catalog() {
        let mut models = catalog();
        let mut uncurated = model("whisper-turbo", &["en", "de"], 845, 0.99, 0.9);
        uncurated.is_recommended = false;
        models.push(uncurated);
        let pick = recommend_model(&models, &langs(&["de"]), MachineTier::Accelerated);
        assert_eq!(pick.as_deref(), Some("whisper-medium"));
    }

    #[test]
    fn uncurated_models_are_used_when_no_curated_one_fits() {
        let mut models = catalog();
        let mut russian = model("gigaam", &["ru"], 260, 0.8, 0.9);
        russian.is_recommended = false;
        models.push(russian);
        let pick = recommend_model(&models, &langs(&["ru"]), MachineTier::Cpu);
        assert_eq!(pick.as_deref(), Some("gigaam"));
    }

    #[test]
    fn custom_and_missing_local_models_are_never_suggested() {
        let mut custom = model("my-finetune", &["en"], 100, 1.0, 1.0);
        custom.is_custom = true;
        let mut gone = model("gone", &["en"], 100, 1.0, 1.0);
        gone.source = ModelSource::Local;
        let pick = recommend_model(&[custom, gone], &langs(&["en"]), MachineTier::Cpu);
        assert_eq!(pick, None);
    }

    /// The rules against the bundled catalog, not just the fixtures above.
    #[test]
    fn bundled_catalog_picks() {
        use crate::managers::model::DiskStatus;
        let models: Vec<ModelInfo> = crate::catalog::CATALOG
            .iter()
            .map(|d| d.to_model_info(&DiskStatus::default()))
            .collect();
        let pick = |languages: &[&str], tier| {
            let id = recommend_model(&models, &langs(languages), tier).expect("a pick");
            models.iter().find(|m| m.id == id).unwrap().clone()
        };

        let en_fast = pick(&["en"], MachineTier::Accelerated);
        assert!(en_fast.id.contains("parakeet"), "{}", en_fast.id);

        let en_cpu = pick(&["en"], MachineTier::Cpu);
        assert!(en_cpu.size_mb <= CPU_MAX_MB, "{}", en_cpu.id);

        for tier in [MachineTier::Accelerated, MachineTier::Cpu] {
            let de = pick(&["en", "de"], tier);
            assert!(!is_english_only_model(&de), "{}", de.id);
            assert_eq!(coverage(&de, &langs(&["en", "de"])), 2, "{}", de.id);
        }
    }
}
