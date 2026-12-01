//! Picks a default speech model for this machine and the user's languages.
//!
//! Pure over `ModelInfo` and a [`MachineProfile`], so the rules are
//! unit-testable without a catalog, an engine or real hardware. The
//! frontend's richer per-language grading (onboarding, Models page) stays
//! authoritative there; this is the one-click default used where there's no
//! room for a table, such as the footer's "Download" action, and the model a
//! stale selection migrates to at startup.

use super::{base_language, disk, supported_code, ModelInfo, ModelSource};
use serde::Serialize;
use specta::Type;

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// Largest default on an accelerated machine when no named rule applies:
/// turbo-class models (~0.7–1 GB) fit, multi-GB LLM-backed ones don't.
const ACCELERATED_MAX_MB: u64 = 1200;

/// Largest default on CPU only, where a medium-sized model is too slow to
/// dictate with.
const CPU_MAX_MB: u64 = 500;

/// A loaded model takes several times its file size in memory (weights,
/// compute buffers, the audio it holds), and the OS and the user's other
/// apps need room too.
const RUNTIME_MEMORY_FACTOR: u64 = 4;
const OS_MEMORY_RESERVE: u64 = 2 * GIB;

/// The English default: the most accurate English model, fast on any chip.
const ENGLISH_MODEL: &str = "parakeet-unified-en-0.6b";

/// Multilingual Whisper sizes, best first. Turbo matches large-v3 accuracy at
/// a fraction of its decode time and beats medium at the same size, so those
/// two are never the default; small is the size a CPU can dictate with.
const WHISPER_LARGE: &str = "whisper-large-v3-turbo";
const WHISPER_SMALL: &str = "whisper-small";

/// The processor family, which decides whether a GPU backend is worth using.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    /// Metal is always there and fast.
    AppleSilicon,
    /// Metal exists but transcribe.cpp gains little from it: treat as CPU.
    IntelMac,
    /// Windows or Linux: depends on a usable Vulkan GPU.
    Other,
}

impl Chip {
    /// The chip this build runs on.
    pub fn host() -> Self {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Self::AppleSilicon
        } else if cfg!(target_os = "macos") {
            Self::IntelMac
        } else {
            Self::Other
        }
    }
}

/// What the recommendation needs to know about the hardware. `None` means
/// "couldn't be read": the check it feeds is skipped rather than guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineProfile {
    pub chip: Chip,
    /// A GPU transcribe.cpp can use (Metal on Apple Silicon, Vulkan
    /// elsewhere), and the user hasn't forced CPU.
    pub gpu: bool,
    pub total_ram_bytes: Option<u64>,
    /// Free space where models are downloaded.
    pub free_disk_bytes: Option<u64>,
}

impl MachineProfile {
    fn accelerated(&self) -> bool {
        self.gpu && self.chip != Chip::IntelMac
    }

    fn fits_memory(&self, model: &ModelInfo) -> bool {
        self.total_ram_bytes.is_none_or(|ram| {
            model.size_mb * MIB * RUNTIME_MEMORY_FACTOR + OS_MEMORY_RESERVE <= ram
        })
    }

    /// A model already on disk always fits; otherwise the rest of its
    /// download, plus headroom, must.
    fn fits_disk(&self, model: &ModelInfo) -> bool {
        model.is_downloaded
            || self.free_disk_bytes.is_none_or(|free| {
                disk::shortfall(model.size_mb * MIB, model.partial_size, free).is_none()
            })
    }

    fn size_cap_mb(&self) -> u64 {
        if self.accelerated() {
            ACCELERATED_MAX_MB
        } else {
            CPU_MAX_MB
        }
    }
}

/// Why a model was suggested, short enough for the UI to show as a hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationReason {
    /// English dictation: Parakeet Unified is the most accurate English model.
    EnglishParakeet,
    /// Other languages: the largest multilingual Whisper this machine runs well.
    MultilingualWhisper,
    /// A smaller model, because the machine has little memory.
    LimitedMemory,
    /// A smaller model, because there's no GPU to run a larger one quickly.
    NoGpu,
    /// A smaller model, because the disk is nearly full.
    LimitedDisk,
    /// The suggested model doesn't fit on the disk either; free up space.
    InsufficientDisk,
    /// The model hearing the most of the user's languages, where neither the
    /// English nor the Whisper rule applies.
    LanguageCoverage,
}

/// The suggested model and why.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct ModelRecommendation {
    pub model_id: String,
    pub reason: RecommendationReason,
}

/// The languages the user dictates in: the pinned dictation language when
/// one is set, else every language they picked during onboarding.
pub fn dictation_languages(selected_language: &str, spoken_languages: &[String]) -> Vec<String> {
    if selected_language.is_empty() || selected_language == "auto" {
        spoken_languages.to_vec()
    } else {
        vec![selected_language.to_string()]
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

/// The catalog package a model comes from (`whisper-small` for
/// `handy-computer/whisper-small-gguf/…`), the name the rules match on.
fn package(model: &ModelInfo) -> Option<&str> {
    let ModelSource::HuggingFace { repo_id, .. } = &model.source else {
        return None;
    };
    let name = repo_id.rsplit('/').next()?;
    Some(name.strip_suffix("-gguf").unwrap_or(name))
}

fn find<'a>(pool: &[&'a ModelInfo], name: &str) -> Option<&'a ModelInfo> {
    pool.iter().copied().find(|m| package(m) == Some(name))
}

/// Higher is better: accuracy first, then speed, then the smaller download.
fn better(a: &ModelInfo, b: &ModelInfo) -> std::cmp::Ordering {
    a.accuracy_score
        .total_cmp(&b.accuracy_score)
        .then(a.speed_score.total_cmp(&b.speed_score))
        .then(b.size_mb.cmp(&a.size_mb))
}

/// Best of `pool` under `cap_mb`: the most accurate model that small, else
/// (nothing that small) the smallest one, faster on a tie.
fn best_under_cap<'a>(pool: &[&'a ModelInfo], cap_mb: u64) -> Option<&'a ModelInfo> {
    pool.iter()
        .copied()
        .filter(|m| m.size_mb <= cap_mb)
        .max_by(|a, b| better(a, b))
        .or_else(|| {
            pool.iter().copied().min_by(|a, b| {
                a.size_mb
                    .cmp(&b.size_mb)
                    .then(b.speed_score.total_cmp(&a.speed_score))
            })
        })
}

/// The general rule, for when no named model applies: models hearing the
/// most preferred languages, curated ones first, the best under the
/// machine's size cap.
fn best_by_coverage<'a>(
    eligible: &[&'a ModelInfo],
    preferred_languages: &[String],
    profile: &MachineProfile,
) -> Option<&'a ModelInfo> {
    let best_coverage = eligible
        .iter()
        .map(|m| coverage(m, preferred_languages))
        .max()?;
    let fitting: Vec<&ModelInfo> = eligible
        .iter()
        .copied()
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
    best_under_cap(pool, profile.size_cap_mb())
}

/// The model to suggest and why, or `None` when nothing in `models` fits.
///
/// Rules, in order:
/// 1. Only offerable models (catalog downloads or on disk; no custom files),
///    and English-only models only when every language is English.
/// 2. English: Parakeet Unified English, when it fits in memory and on disk.
/// 3. Other languages: multilingual Whisper — large-v3-turbo with a GPU
///    (Apple Silicon, or a usable Vulkan GPU) and the memory for it, else
///    small — when it hears every language.
/// 4. Otherwise the general rule: most languages covered, curated first, the
///    most accurate model up to ~1.2 GB with a GPU or 500 MB on CPU, among
///    the models that fit in memory and on disk.
///
/// A rule that steps down a size says why in the reason. When nothing fits
/// on the disk, the pick ignores disk and says [`InsufficientDisk`].
///
/// [`InsufficientDisk`]: RecommendationReason::InsufficientDisk
pub fn recommend_model(
    models: &[ModelInfo],
    preferred_languages: &[String],
    profile: &MachineProfile,
) -> Option<ModelRecommendation> {
    let allow_english_only = english_only(preferred_languages);
    let eligible: Vec<&ModelInfo> = models
        .iter()
        .filter(|m| is_offerable(m))
        .filter(|m| allow_english_only || !is_english_only_model(m))
        .collect();
    let pick = |model: &ModelInfo, reason| {
        Some(ModelRecommendation {
            model_id: model.id.clone(),
            reason,
        })
    };

    // Why a named model was passed over, for the reason of what replaces it.
    let mut stepped_down: Option<RecommendationReason> = None;

    if allow_english_only {
        if let Some(parakeet) = find(&eligible, ENGLISH_MODEL) {
            if !profile.fits_memory(parakeet) {
                stepped_down = Some(RecommendationReason::LimitedMemory);
            } else if !profile.fits_disk(parakeet) {
                stepped_down = Some(RecommendationReason::LimitedDisk);
            } else {
                return pick(parakeet, RecommendationReason::EnglishParakeet);
            }
        }
    } else {
        let hears_all =
            |m: &&ModelInfo| coverage(m, preferred_languages) == preferred_languages.len();
        let large = find(&eligible, WHISPER_LARGE).filter(hears_all);
        let small = find(&eligible, WHISPER_SMALL).filter(hears_all);
        if let Some(large) = large {
            if !profile.accelerated() {
                stepped_down = Some(RecommendationReason::NoGpu);
            } else if !profile.fits_memory(large) {
                stepped_down = Some(RecommendationReason::LimitedMemory);
            } else if !profile.fits_disk(large) {
                stepped_down = Some(RecommendationReason::LimitedDisk);
            } else {
                return pick(large, RecommendationReason::MultilingualWhisper);
            }
        }
        if let Some(small) = small {
            if profile.fits_memory(small) && profile.fits_disk(small) {
                let reason = stepped_down.unwrap_or(RecommendationReason::MultilingualWhisper);
                return pick(small, reason);
            }
            if !profile.fits_disk(small) {
                stepped_down = Some(RecommendationReason::LimitedDisk);
            }
        }
    }

    let fitting: Vec<&ModelInfo> = eligible
        .iter()
        .copied()
        .filter(|m| profile.fits_memory(m) && profile.fits_disk(m))
        .collect();
    if let Some(model) = best_by_coverage(&fitting, preferred_languages, profile) {
        let reason = stepped_down.unwrap_or(RecommendationReason::LanguageCoverage);
        return pick(model, reason);
    }

    // Nothing fits on the disk (or in memory): still name the best model,
    // so the UI can say what to free up space for.
    let in_memory: Vec<&ModelInfo> = eligible
        .iter()
        .copied()
        .filter(|m| profile.fits_memory(m))
        .collect();
    let pool = if in_memory.is_empty() {
        &eligible
    } else {
        &in_memory
    };
    let model = best_by_coverage(pool, preferred_languages, profile)?;
    let reason = if profile.fits_disk(model) {
        RecommendationReason::LimitedMemory
    } else {
        RecommendationReason::InsufficientDisk
    };
    pick(model, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use RecommendationReason::*;

    const GB: u64 = 1_000_000_000;

    fn model(
        package: &str,
        languages: &[&str],
        size_mb: u64,
        accuracy: f32,
        speed: f32,
    ) -> ModelInfo {
        ModelInfo {
            id: format!("handy-computer/{package}-gguf/{package}-Q8_0.gguf"),
            name: package.to_string(),
            description: String::new(),
            filename: format!("{package}-Q8_0.gguf"),
            source: ModelSource::HuggingFace {
                repo_id: format!("handy-computer/{package}-gguf"),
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

    const WHISPER_LANGS: &[&str] = &["en", "de", "fr", "es", "ja", "zh", "ru", "pt"];

    /// A slice of the real curated set, with its rough sizes and scores.
    fn catalog() -> Vec<ModelInfo> {
        vec![
            model(ENGLISH_MODEL, &["en"], 697, 0.92, 0.95),
            model("parakeet-tdt_ctc-110m", &["en"], 129, 0.80, 0.99),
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
            model("whisper-medium", WHISPER_LANGS, 793, 0.88, 0.50),
            model(WHISPER_LARGE, WHISPER_LANGS, 845, 0.91, 0.70),
            model(WHISPER_SMALL, WHISPER_LANGS, 257, 0.80, 0.85),
            model("gigaam-v3-e2e-ctc", &["ru"], 260, 0.93, 0.95),
            model(
                "sensevoice",
                &["zh", "yue", "ja", "ko", "en"],
                241,
                0.85,
                0.97,
            ),
        ]
    }

    fn mac(chip: Chip, ram_gb: u64) -> MachineProfile {
        MachineProfile {
            chip,
            gpu: true,
            total_ram_bytes: Some(ram_gb * GIB),
            free_disk_bytes: Some(500 * GB),
        }
    }

    fn pc(gpu: bool, ram_gb: u64) -> MachineProfile {
        MachineProfile {
            chip: Chip::Other,
            gpu,
            total_ram_bytes: Some(ram_gb * GIB),
            free_disk_bytes: Some(500 * GB),
        }
    }

    fn with_disk(mut profile: MachineProfile, free: u64) -> MachineProfile {
        profile.free_disk_bytes = Some(free);
        profile
    }

    fn recommend(
        models: &[ModelInfo],
        languages: &[&str],
        profile: MachineProfile,
    ) -> (String, RecommendationReason) {
        let r = recommend_model(models, &langs(languages), &profile).expect("a pick");
        let name = models
            .iter()
            .find(|m| m.id == r.model_id)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        (name, r.reason)
    }

    /// One row per machine profile: what it should be offered, and why.
    #[test]
    fn machine_profile_table() {
        let unknown = MachineProfile {
            chip: Chip::Other,
            gpu: false,
            total_ram_bytes: None,
            free_disk_bytes: None,
        };
        let table: Vec<(&str, MachineProfile, &[&str], &str, RecommendationReason)> = vec![
            (
                "M-series 16 GB, English",
                mac(Chip::AppleSilicon, 16),
                &["en"],
                ENGLISH_MODEL,
                EnglishParakeet,
            ),
            (
                "M-series 8 GB, English",
                mac(Chip::AppleSilicon, 8),
                &["en-US"],
                ENGLISH_MODEL,
                EnglishParakeet,
            ),
            (
                "M-series 8 GB, no language yet",
                mac(Chip::AppleSilicon, 8),
                &[],
                ENGLISH_MODEL,
                EnglishParakeet,
            ),
            (
                "M-series 16 GB, German",
                mac(Chip::AppleSilicon, 16),
                &["de"],
                WHISPER_LARGE,
                MultilingualWhisper,
            ),
            (
                "M-series 8 GB, English + Japanese",
                mac(Chip::AppleSilicon, 8),
                &["en", "ja"],
                WHISPER_LARGE,
                MultilingualWhisper,
            ),
            (
                "Intel Mac 16 GB, English",
                mac(Chip::IntelMac, 16),
                &["en"],
                ENGLISH_MODEL,
                EnglishParakeet,
            ),
            (
                "Intel Mac 16 GB, French",
                mac(Chip::IntelMac, 16),
                &["fr"],
                WHISPER_SMALL,
                NoGpu,
            ),
            (
                "Windows Vulkan 16 GB, Japanese",
                pc(true, 16),
                &["ja"],
                WHISPER_LARGE,
                MultilingualWhisper,
            ),
            (
                "Windows CPU 8 GB, Spanish",
                pc(false, 8),
                &["es"],
                WHISPER_SMALL,
                NoGpu,
            ),
            (
                "Linux Vulkan 4 GB, Spanish",
                pc(true, 4),
                &["es"],
                WHISPER_SMALL,
                LimitedMemory,
            ),
            (
                "Linux CPU 4 GB, English",
                pc(false, 4),
                &["en"],
                "canary-180m-flash",
                LimitedMemory,
            ),
            (
                "Unknown hardware, English",
                unknown,
                &["en"],
                ENGLISH_MODEL,
                EnglishParakeet,
            ),
            (
                "Unknown hardware, German",
                unknown,
                &["de"],
                WHISPER_SMALL,
                NoGpu,
            ),
            (
                "M-series, a language Whisper lacks",
                mac(Chip::AppleSilicon, 16),
                &["yue"],
                "sensevoice",
                LanguageCoverage,
            ),
        ];
        for (label, profile, languages, expected, reason) in table {
            let (name, got_reason) = recommend(&catalog(), languages, profile);
            assert_eq!((name.as_str(), got_reason), (expected, reason), "{label}");
        }
    }

    #[test]
    fn a_nearly_full_disk_steps_down_to_what_fits() {
        let profile = with_disk(mac(Chip::AppleSilicon, 16), 500 * MIB);
        assert_eq!(
            recommend(&catalog(), &["en"], profile),
            ("canary-180m-flash".to_string(), LimitedDisk)
        );
        assert_eq!(
            recommend(&catalog(), &["de"], profile),
            (WHISPER_SMALL.to_string(), LimitedDisk)
        );
    }

    #[test]
    fn a_downloaded_model_always_fits_the_disk() {
        let mut models = catalog();
        models[0].is_downloaded = true;
        let profile = with_disk(mac(Chip::AppleSilicon, 16), 0);
        assert_eq!(
            recommend(&models, &["en"], profile),
            (ENGLISH_MODEL.to_string(), EnglishParakeet)
        );
    }

    #[test]
    fn a_resumable_partial_counts_toward_the_disk_check() {
        let mut models = catalog();
        // 697 MB model, 600 MB already fetched: ~170 MB more is enough.
        models[0].partial_size = 600 * MIB;
        let profile = with_disk(mac(Chip::AppleSilicon, 16), 200 * MIB);
        assert_eq!(recommend(&models, &["en"], profile).1, EnglishParakeet);
    }

    #[test]
    fn a_full_disk_still_names_a_model_and_says_why() {
        let profile = with_disk(mac(Chip::AppleSilicon, 16), 0);
        let (_, reason) = recommend(&catalog(), &["en"], profile);
        assert_eq!(reason, InsufficientDisk);
    }

    #[test]
    fn any_non_english_language_rules_out_english_only_models() {
        let mut models = catalog();
        models[0].accuracy_score = 1.0;
        let (name, _) = recommend(&models, &["en", "de"], mac(Chip::AppleSilicon, 16));
        assert_eq!(name, WHISPER_LARGE);
    }

    #[test]
    fn the_pinned_dictation_language_wins_over_onboarding_languages() {
        assert_eq!(
            dictation_languages("auto", &langs(&["en", "de"])),
            langs(&["en", "de"])
        );
        assert_eq!(dictation_languages("", &langs(&["fr"])), langs(&["fr"]));
        assert_eq!(
            dictation_languages("en", &langs(&["en", "de"])),
            langs(&["en"])
        );
    }

    #[test]
    fn without_the_named_models_the_general_rule_applies() {
        let models: Vec<ModelInfo> = catalog()
            .into_iter()
            .filter(|m| package(m) != Some(ENGLISH_MODEL))
            .collect();
        let (name, reason) = recommend(&models, &["en"], mac(Chip::AppleSilicon, 16));
        assert_eq!((name.as_str(), reason), (WHISPER_LARGE, LanguageCoverage));
    }

    #[test]
    fn custom_and_missing_local_models_are_never_suggested() {
        let mut custom = model("my-finetune", &["en"], 100, 1.0, 1.0);
        custom.is_custom = true;
        let mut gone = model("gone", &["en"], 100, 1.0, 1.0);
        gone.source = ModelSource::Local;
        let pick = recommend_model(&[custom, gone], &langs(&["en"]), &pc(false, 8));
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
        let pick = |languages: &[&str], profile: MachineProfile| {
            let r = recommend_model(&models, &langs(languages), &profile).expect("a pick");
            let model = models.iter().find(|m| m.id == r.model_id).unwrap().clone();
            (package(&model).unwrap_or_default().to_string(), r.reason)
        };

        assert_eq!(
            pick(&["en"], mac(Chip::AppleSilicon, 16)),
            (ENGLISH_MODEL.to_string(), EnglishParakeet)
        );
        assert_eq!(
            pick(&["de"], mac(Chip::AppleSilicon, 16)),
            (WHISPER_LARGE.to_string(), MultilingualWhisper)
        );
        assert_eq!(
            pick(&["de", "en"], pc(false, 8)),
            (WHISPER_SMALL.to_string(), NoGpu)
        );
    }
}
