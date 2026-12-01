//! Background transcription, always chunked: chunks are the unit of
//! progress, of yielding to dictation, and of retry.

use anyhow::Result;
use log::{debug, info, warn};
use std::time::Instant;

use super::cloud::{CloudSession, JobModel};
use super::stream::{self, Chunk, ChunkStream, DoneChunk, SampleSource};
use super::{
    agreed_language, engine_error, post_process_transcription_text, real_time_factor, BatchContext,
    RunSetup, Transcription, TranscriptionManager,
};
use crate::audio_toolkit::chunking::Chunker;
use crate::engine_supervisor::EngineError;
use crate::managers::audio::create_detector;
use crate::settings::{get_settings, AppSettings};

/// Tries per chunk when a dictation's cancel interrupts it.
const MAX_CHUNK_ATTEMPTS: usize = 3;

/// The start of the recording that language detection listens to; it takes
/// at most 30 s of speech from it.
const DETECTION_HEAD_SAMPLES: usize = 120 * 16_000;

/// What a background transcription asks of whoever runs it.
pub trait ChunkControl {
    /// Called before each feed to the chunker and before each chunk is
    /// decoded. Blocks while dictation is using the engine; `false` stops the
    /// transcription.
    fn proceed(&self) -> bool;
    /// `done` of `total` samples are transcribed.
    fn progress(&self, done: usize, total: usize);
    /// Chunks an earlier run of this transcription finished before it was
    /// cut short, to resume after.
    fn resumed(&self, _total: usize) -> Vec<DoneChunk> {
        Vec::new()
    }
    /// A chunk is transcribed; keeping it lets an interrupted run resume.
    /// `text` is the chunk as it reads in the transcript, post-processed.
    fn chunk_done(&self, _total: usize, _chunk: &DoneChunk, _text: &str) {}
}

/// Where a background transcription's chunks are decoded.
enum Decoder {
    /// On the engine, with the model loaded under this id.
    Local(String),
    Cloud(CloudSession),
}

/// What every chunk of one background transcription is decoded with: the
/// model, the settings and the language, read once before the first chunk.
/// A recording that is still going (a meeting's live transcript) keeps one
/// for as long as the model it names stays loaded.
pub struct ChunkDecoder {
    settings: AppSettings,
    setup: RunSetup,
    decoder: Decoder,
}

impl ChunkDecoder {
    /// The local model it decodes on; `None` for an online model.
    pub fn local_model(&self) -> Option<&str> {
        match &self.decoder {
            Decoder::Local(model) => Some(model),
            Decoder::Cloud(_) => None,
        }
    }
}

impl TranscriptionManager {
    /// Transcribe `source` chunk by chunk with the selected model, one
    /// paragraph per chunk, reading it a window at a time. A `meeting` stays
    /// on a local model when the user asked for that. `None` if `control`
    /// stopped it.
    pub fn transcribe_in_chunks(
        &self,
        source: &mut dyn SampleSource,
        control: &dyn ChunkControl,
        meeting: bool,
    ) -> Result<Option<Transcription>> {
        let started = Instant::now();
        let total = source.len();
        if total == 0 {
            return Ok(Some(Transcription {
                text: String::new(),
                language: None,
            }));
        }

        // One gain for the whole recording keeps chunks consistent. It takes
        // a pass of its own, so the recording is never held whole.
        let (gain, head) = stream::measure(source, DETECTION_HEAD_SAMPLES)?;
        if gain > 1.0 {
            debug!("Raising quiet speech by {gain:.1}x before decoding");
        }
        self.touch_activity();
        // Read once: the model can't change until the job ends.
        let decoder = self.chunk_decoder(meeting, &head)?;
        drop(head);

        let mut done_chunks = stream::resumable(control.resumed(total), total);
        let resume_at = done_chunks.last().map_or(0, |c| c.end);
        if resume_at > 0 {
            info!(
                "Resuming a background transcription at {:.1}s of {:.1}s",
                resume_at as f64 / 16_000.0,
                total as f64 / 16_000.0
            );
        }

        let backend = decoder.settings.vad_backend;
        let app_handle = self.app_handle.clone();
        let chunker = Chunker::new(Box::new(move || create_detector(backend, &app_handle)));
        let mut chunks = ChunkStream::new(source, gain, resume_at, chunker)?;

        control.progress(resume_at, total);
        loop {
            // Scoring waits out dictation too, and stops on cancel.
            if !control.proceed() {
                return Ok(None);
            }
            let (cut, last) = chunks.feed()?;
            for Chunk { start, audio } in cut {
                let end = start + audio.len();
                let Some((text, language)) = self.decode_chunk(&decoder, audio, control)? else {
                    return Ok(None);
                };
                let done = DoneChunk {
                    start,
                    end,
                    text,
                    language,
                };
                let shown = self.chunk_text(&decoder, done.text.clone(), done.language.clone());
                control.chunk_done(total, &done, &shown);
                done_chunks.push(done);
                control.progress(end, total);
            }
            if last {
                break;
            }
        }

        debug!("Transcribed {} chunks in the background", done_chunks.len());
        let detected = agreed_language(done_chunks.iter().map(|c| c.language.as_deref()));
        let language = decoder.setup.spoken_language(detected.as_deref());
        let paragraphs: Vec<String> = stream::paragraphs(&done_chunks)
            .into_iter()
            .map(|(text, language)| self.chunk_text(&decoder, text, language))
            .filter(|p| !p.trim().is_empty())
            .collect();

        let elapsed_secs = started.elapsed().as_secs_f64();
        let audio_secs = total as f64 / 16_000.0;
        info!(
            "Background transcription of {:.1}s of audio in {} paragraphs took {:.1}s ({:.1}x real time)",
            audio_secs,
            paragraphs.len(),
            elapsed_secs,
            real_time_factor(audio_secs, elapsed_secs)
        );
        Ok(Some(Transcription {
            text: paragraphs.join("\n\n"),
            language: Some(language),
        }))
    }

    /// Reads the model a background transcription decodes on, loading it if
    /// it must, and resolves its language from `head`, the start of the
    /// audio. A `meeting` stays on a local model when the user asked for that.
    pub fn chunk_decoder(&self, meeting: bool, head: &[f32]) -> Result<ChunkDecoder> {
        match self.job_model(meeting)? {
            JobModel::Cloud(model) => {
                let settings = get_settings(&self.app_handle);
                let session = CloudSession::new(&self.app_handle, &settings, &model)?;
                info!(
                    "Transcribing in the background with online model '{}'",
                    model.id()
                );
                Ok(ChunkDecoder {
                    settings,
                    setup: session.setup(),
                    decoder: Decoder::Cloud(session),
                })
            }
            JobModel::Local(model_id) => {
                self.initiate_load(model_id, false);
                let BatchContext {
                    settings,
                    active_model,
                    setup,
                    ..
                } = self.batch_context(head)?;
                Ok(ChunkDecoder {
                    settings,
                    setup,
                    decoder: Decoder::Local(active_model),
                })
            }
        }
    }

    /// Decodes one chunk: its raw text and the language the model reported.
    /// A dictation's cancel that catches a local chunk runs it again. `None`
    /// if `control` stopped it.
    pub fn decode_chunk(
        &self,
        decoder: &ChunkDecoder,
        audio: Vec<f32>,
        control: &dyn ChunkControl,
    ) -> Result<Option<(String, Option<String>)>> {
        match &decoder.decoder {
            Decoder::Local(active_model) => {
                let mut attempts = 0;
                loop {
                    if !control.proceed() {
                        return Ok(None);
                    }
                    attempts += 1;
                    // A fresh mark per chunk: a dictation's cancel stops only
                    // the chunk it caught, which is then tried again.
                    let mark = self.engine.cancel_mark();
                    match self.run_batch(
                        mark,
                        audio.clone(),
                        &decoder.setup.run_options,
                        active_model,
                    ) {
                        Ok(transcript) => return Ok(Some((transcript.text, transcript.language))),
                        Err(EngineError::Cancelled) if attempts < MAX_CHUNK_ATTEMPTS => {
                            warn!("A background chunk was cancelled; trying it again");
                        }
                        Err(e) => return Err(engine_error(e)),
                    }
                }
            }
            Decoder::Cloud(session) => {
                // Chunks are cut at 40 s at most, far inside any provider's
                // limit; split anyway if one isn't.
                let mut texts = Vec::new();
                let mut languages = Vec::new();
                for piece in
                    crate::managers::cloud_stt::split_to_fit(&audio, session.max_request_samples())
                {
                    let Some(transcript) = session.transcribe_chunk(piece, control)? else {
                        return Ok(None);
                    };
                    texts.push(transcript.text);
                    languages.push(transcript.language);
                }
                Ok(Some((
                    crate::audio_toolkit::chunking::join_transcripts(&texts),
                    agreed_language(languages.iter().map(|l| l.as_deref())),
                )))
            }
        }
    }

    /// A chunk's raw text as it reads in the transcript: its output language
    /// resolved, then post-processed (custom words, fillers, script).
    pub fn chunk_text(
        &self,
        decoder: &ChunkDecoder,
        raw: String,
        language: Option<String>,
    ) -> String {
        let ChunkDecoder {
            settings, setup, ..
        } = decoder;
        let output_language = setup.output_language(settings, language);
        post_process_transcription_text(
            raw,
            settings,
            setup.custom_words_prompted(),
            &output_language,
            &setup.languages,
        )
    }
}
