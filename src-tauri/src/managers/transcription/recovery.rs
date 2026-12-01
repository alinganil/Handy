//! What happens when the selected model won't load: check its file once,
//! fall back to another downloaded model, and say so.

use super::TranscriptionManager;
use crate::managers::model::{dictation_languages, FileCheck};
use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crate::settings::{get_settings, write_settings};
use log::{error, info, warn};

impl TranscriptionManager {
    /// Recovers from `failed` not loading. Blocking (it may hash the file and
    /// load another model), so call it off the event loop; callers that hold
    /// the loading flag keep holding it, so a dictation waiting on the load
    /// gets the fallback instead of nothing.
    ///
    /// 1. Re-verifies the file once. A damaged catalog file is deleted, so it
    ///    reads as not downloaded and the Models page offers it again.
    /// 2. Unless `failed` is itself the model a previous failure fell back to
    ///    (one fallback per selection, never a loop), loads the best other
    ///    downloaded model ([`ModelManager::choose_fallback`], `prefer`
    ///    first), selects it, and raises [`NoticeCode::ModelFallback`].
    /// 3. Otherwise raises [`NoticeCode::ModelLoadFailed`] when
    ///    `raise_failure` is set.
    ///
    /// Returns whether a fallback model is now loaded and selected.
    ///
    /// [`ModelManager::choose_fallback`]: crate::managers::model::ModelManager::choose_fallback
    pub fn recover_from_load_failure(
        &self,
        failed: &str,
        error: &anyhow::Error,
        source: NoticeSource,
        prefer: Option<&str>,
        raise_failure: bool,
    ) -> bool {
        if failed.is_empty() {
            return false;
        }
        self.model_manager.record_load_failure(failed);
        let failed_name = self.model_name(failed);

        let error = match self.model_manager.recheck_model_file(failed) {
            FileCheck::Corrupt(why) => {
                warn!(
                    "Model {} failed verification after a failed load: {}",
                    failed, why
                );
                if let Err(e) = self.model_manager.discard_corrupt_model(failed) {
                    error!("Couldn't delete the damaged model {}: {}", failed, e);
                }
                anyhow::anyhow!(
                    "the model file is damaged ({why}) and was removed; download it again in Models"
                )
            }
            FileCheck::Missing => {
                anyhow::anyhow!("the model file is missing; download it again in Models ({error})")
            }
            FileCheck::Intact | FileCheck::Unverified => anyhow::anyhow!("{error}"),
        };

        let already_fell_back = {
            let target = self
                .fallback_target
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            target.as_deref() == Some(failed)
        };
        let settings = get_settings(&self.app_handle);
        let languages =
            dictation_languages(&settings.selected_language, &settings.spoken_languages);
        let candidate = if already_fell_back {
            info!("{} was already a fallback; not falling back again", failed);
            None
        } else {
            self.model_manager
                .choose_fallback(failed, prefer, &languages)
        };

        if let Some(fallback) = candidate {
            info!("Falling back from {} to {}", failed, fallback);
            match self.load_model(&fallback) {
                Ok(()) => {
                    *self
                        .fallback_target
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(fallback.clone());
                    let mut settings = get_settings(&self.app_handle);
                    settings.selected_model = fallback.clone();
                    settings.last_local_model = fallback.clone();
                    write_settings(&self.app_handle, settings);
                    let notice = Notice::new(NoticeCode::ModelFallback, source).with_detail(
                        format!("{} → {}: {error}", failed_name, self.model_name(&fallback)),
                    );
                    self.raise_notice_for(source, notice);
                    return true;
                }
                Err(e) => {
                    error!("Fallback model {} failed to load too: {}", fallback, e);
                    self.model_manager.record_load_failure(&fallback);
                }
            }
        }

        if raise_failure {
            let notice = self.model_load_notice(failed, &error, source);
            self.raise_notice_for(source, notice);
        }
        false
    }

    /// The user picked a model: its failure may fall back again.
    pub fn reset_fallback_guard(&self) {
        *self
            .fallback_target
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn model_name(&self, model_id: &str) -> String {
        self.model_manager
            .get_model_info(model_id)
            .map_or_else(|| model_id.to_string(), |m| m.name)
    }

    fn raise_notice_for(&self, source: NoticeSource, notice: Notice) {
        if source == NoticeSource::Dictation {
            self.raise_dictation_notice(notice);
        } else {
            notices::raise(&self.app_handle, notice);
        }
    }
}
