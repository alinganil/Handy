//! Transcription with an online model: a dictation in one request (or a few,
//! cut at pauses, when it's long), and background jobs a chunk at a time
//! through the same chunker local jobs use.

use anyhow::{anyhow, Result};
use log::{info, warn};
use std::thread;
use std::time::Duration;
use transcribe_cpp::RunOptions;

use super::job::ChunkControl;
use super::{agreed_language, echoes_vocabulary, RunOutcome, RunSetup, TranscriptionManager};
use crate::audio_toolkit::chunking::{self, Chunker};
use crate::language_detection::{LanguageDecision, LanguageSource};
use crate::managers::audio::create_detector;
use crate::managers::cloud_stt::{
    self, CancelToken, CloudFailure, CloudModelId, CloudSttError, CloudTarget, CloudTranscript,
};
use crate::settings::{get_settings, AppSettings};

/// Tries per request for a background chunk: a rate limit or dropped
/// connection shouldn't fail an hour-long meeting.
const MAX_CHUNK_ATTEMPTS: u32 = 4;
/// Tries per request for a dictation, where someone is waiting.
const MAX_DICTATION_ATTEMPTS: u32 = 2;

/// Which model a background job runs on.
pub(super) enum JobModel {
    /// The engine: the selected model (`None`), or a given local one.
    Local(Option<String>),
    Cloud(CloudModelId),
}

impl TranscriptionManager {
    /// The online model dictation uses, or `None` for a local one. An online
    /// id that no longer names a usable model is an error, so a stale
    /// selection never falls through to "no model loaded".
    pub fn selected_cloud_model(&self) -> Result<Option<CloudModelId>> {
        let selected = get_settings(&self.app_handle).selected_model;
        if !cloud_stt::is_cloud_id(&selected) {
            return Ok(None);
        }
        CloudModelId::parse(&selected).map(Some).ok_or_else(|| {
            anyhow!("The selected online model '{selected}' isn't available; pick another")
        })
    }

    /// The model a background job runs on. With an online model selected, a
    /// meeting still stays on this device when the user asked for that.
    pub(super) fn job_model(&self, meeting: bool) -> Result<JobModel> {
        let Some(model) = self.selected_cloud_model()? else {
            return Ok(JobModel::Local(None));
        };
        let settings = get_settings(&self.app_handle);
        if meeting && settings.meetings_use_local_model {
            let local = self.local_model_for_meetings(&settings)?;
            info!("Meetings stay on this device; transcribing with '{local}'");
            return Ok(JobModel::Local(Some(local)));
        }
        Ok(JobModel::Cloud(model))
    }

    /// The local model chosen last, or else the first one on disk.
    fn local_model_for_meetings(&self, settings: &AppSettings) -> Result<String> {
        let last = settings.last_local_model.as_str();
        if !last.is_empty()
            && self
                .model_manager
                .get_model_info(last)
                .is_some_and(|m| m.is_downloaded)
        {
            return Ok(last.to_string());
        }
        self.model_manager
            .get_available_models()
            .into_iter()
            .find(|m| m.is_downloaded)
            .map(|m| m.id)
            .ok_or_else(|| {
                anyhow!(
                    "Meetings are set to use a local model, but none is downloaded. \
                     Download one, or turn off \"Use local model for meetings\"."
                )
            })
    }

    /// Transcribes a whole dictation online. Audio that fits one request is
    /// sent as is; longer audio is cut at pauses into as few requests as fit.
    pub(super) fn decode_cloud(
        &self,
        model: &CloudModelId,
        mut audio: Vec<f32>,
    ) -> Result<RunOutcome> {
        let settings = get_settings(&self.app_handle);
        // A cancel from here on stops every request of this dictation.
        let started = CancelToken::current();
        let session = CloudSession::new(&self.app_handle, &settings, model)?;
        crate::audio_toolkit::audio::normalize_speech_level(&mut audio);

        let max = session.target.max_request_samples();
        let pieces = if audio.len() <= max {
            vec![audio]
        } else {
            let backend = settings.vad_backend;
            let app = self.app_handle.clone();
            let mut chunker = Chunker::new(Box::new(move || create_detector(backend, &app)));
            let mut cut = chunker.push(audio);
            cut.extend(chunker.finish());
            pack(cut, max)
        };

        let mut texts = Vec::with_capacity(pieces.len());
        let mut languages = Vec::with_capacity(pieces.len());
        for piece in &pieces {
            let transcript =
                session.transcribe(piece, MAX_DICTATION_ATTEMPTS, Some(started), || true)?;
            texts.push(transcript.text);
            languages.push(transcript.language);
        }
        let text = match texts.len() {
            1 => texts.pop().unwrap_or_default(),
            _ => chunking::join_transcripts(&texts),
        };
        Ok(RunOutcome {
            setup: session.setup(),
            text,
            model_detected_language: agreed_language(languages.iter().map(|l| l.as_deref())),
        })
    }
}

/// An online model resolved for one transcription: its key, endpoint,
/// language and vocabulary, read once.
pub(super) struct CloudSession {
    target: CloudTarget,
    language: Option<String>,
    vocabulary: Vec<String>,
}

impl CloudSession {
    pub(super) fn new(
        app: &tauri::AppHandle,
        settings: &AppSettings,
        model: &CloudModelId,
    ) -> Result<Self> {
        let target = CloudTarget::resolve(app, settings, model)
            .map_err(|e| CloudFailure::wrap(model.provider, e))?;
        // Newest first, as for local models.
        let vocabulary = if model.provider.supports_vocabulary() {
            settings.custom_words.iter().rev().cloned().collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            target,
            language: cloud_stt::request_language(settings),
            vocabulary,
        })
    }

    /// How post-processing should treat the text: the language asked for,
    /// and whether the custom words were already sent.
    pub(super) fn setup(&self) -> RunSetup {
        let language = match &self.language {
            Some(code) => LanguageDecision {
                language: Some(code.clone()),
                source: LanguageSource::Selected,
            },
            None => LanguageDecision {
                language: None,
                source: LanguageSource::Model,
            },
        };
        RunSetup {
            run_options: RunOptions {
                language: self.language.clone(),
                vocabulary: self.vocabulary.clone(),
                ..Default::default()
            },
            language,
            languages: self.language.iter().cloned().collect(),
            applied_language_hint: self.language.clone(),
            output_was_translated: false,
        }
    }

    /// One request, tried again after a transient failure. A cancel since
    /// `since` stops it, or since each attempt began when `None`. `proceed`
    /// is asked before each retry; `false` gives up with a cancel.
    fn transcribe(
        &self,
        audio: &[f32],
        max_attempts: u32,
        since: Option<CancelToken>,
        proceed: impl Fn() -> bool,
    ) -> Result<CloudTranscript> {
        let provider = self.target.provider;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let token = since.unwrap_or_else(CancelToken::current);
            match self.target.transcribe_blocking(
                audio,
                self.language.as_deref(),
                &self.vocabulary,
                token,
            ) {
                Ok(mut transcript) => {
                    if echoes_vocabulary(&transcript.text, &self.vocabulary) {
                        info!(
                            "The online model returned the custom words, not speech; dropping them"
                        );
                        transcript.text.clear();
                    }
                    return Ok(transcript);
                }
                Err(e) if e.is_transient() && attempt < max_attempts => {
                    let pause = Duration::from_secs(2u64.pow(attempt));
                    warn!(
                        "{} request failed ({e}); trying again in {}s",
                        provider.display_name(),
                        pause.as_secs()
                    );
                    thread::sleep(pause);
                    if token.is_cancelled() || !proceed() {
                        return Err(CloudFailure::wrap(provider, CloudSttError::Cancelled));
                    }
                }
                Err(e) => return Err(CloudFailure::wrap(provider, e)),
            }
        }
    }

    /// One background chunk. A dictation's cancel can catch it in flight;
    /// like a local chunk, it's then tried again. `None` if the job stopped.
    pub(super) fn transcribe_chunk(
        &self,
        audio: &[f32],
        control: &dyn ChunkControl,
    ) -> Result<Option<CloudTranscript>> {
        let mut cancels = 0;
        loop {
            if !control.proceed() {
                return Ok(None);
            }
            match self.transcribe(audio, MAX_CHUNK_ATTEMPTS, None, || control.proceed()) {
                Ok(transcript) => return Ok(Some(transcript)),
                Err(e) if is_cancel(&e) && cancels < 2 => {
                    cancels += 1;
                    warn!("An online background chunk was cancelled; trying it again");
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Longest piece one request takes, which also bounds a chunk.
    pub(super) fn max_request_samples(&self) -> usize {
        self.target.max_request_samples()
    }
}

fn is_cancel(e: &anyhow::Error) -> bool {
    e.downcast_ref::<CloudFailure>()
        .is_some_and(|f| f.error == CloudSttError::Cancelled)
}

/// Joins consecutive pieces cut at pauses into as few as fit `max` samples
/// each. A piece over `max` on its own (pause detection failed) is split.
fn pack(pieces: Vec<Vec<f32>>, max: usize) -> Vec<Vec<f32>> {
    let mut packed: Vec<Vec<f32>> = Vec::new();
    for piece in pieces {
        for part in cloud_stt::split_to_fit(&piece, max) {
            match packed.last_mut() {
                Some(last) if last.len() + part.len() <= max => last.extend_from_slice(part),
                _ => packed.push(part.to_vec()),
            }
        }
    }
    packed
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16_000;

    #[test]
    fn pieces_are_packed_up_to_the_request_limit() {
        let pieces = vec![vec![0.0; 30 * RATE]; 5];
        let packed = pack(pieces, 70 * RATE);
        let lens: Vec<usize> = packed.iter().map(Vec::len).collect();
        assert_eq!(lens, vec![60 * RATE, 60 * RATE, 30 * RATE]);
    }

    #[test]
    fn a_piece_over_the_limit_is_split() {
        let packed = pack(vec![vec![0.0; 25 * RATE]], 10 * RATE);
        assert!(packed.iter().all(|p| p.len() <= 10 * RATE));
        assert_eq!(packed.iter().map(Vec::len).sum::<usize>(), 25 * RATE);
    }

    #[test]
    fn background_chunks_always_fit_one_request() {
        // The chunker never cuts more than 40 s; every provider takes that.
        for provider in cloud_stt::CloudProvider::ALL {
            assert!(provider.max_request_samples() >= 40 * RATE);
        }
    }
}
