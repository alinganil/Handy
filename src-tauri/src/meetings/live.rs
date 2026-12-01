//! A meeting's transcript while it records. The recorder hands every sample
//! it writes to a [`LiveFeed`]; a worker cuts the feed into chunks of 15-30 s
//! at the quietest moment it can find, transcribes each on the model the
//! meeting would use, and keeps it in `meeting_transcript_chunks` (see
//! [`MeetingTranscriptChunk`]). When the meeting stops, those chunks carry
//! into its final transcription, which resumes after the last one instead of
//! transcribing the whole recording again.
//!
//! Dictation goes first: a chunk waits while the user dictates, and a
//! dictation's cancel that catches one runs it again. If the live transcript
//! falls behind, fails, or the model can't load, it stops quietly; the final
//! transcription covers whatever it didn't.

use log::{info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use super::store::{MeetingStore, MeetingTranscriptChunk};
use crate::audio_toolkit::audio::SpeechLevel;
use crate::managers::transcription::{ChunkControl, ChunkDecoder, DoneChunk, TranscriptionManager};

const RATE: usize = 16_000;
/// A chunk is cut no sooner than this, once a pause is found.
const MIN_CHUNK: usize = 15 * RATE;
/// Without a pause, a chunk is cut at its quietest moment by this length.
const MAX_CHUNK: usize = 30 * RATE;
/// Loudness is measured over windows this long when looking for a pause.
const WINDOW: usize = RATE / 10;
/// A cut never lands in the last moment of what has arrived: a word may be
/// starting there.
const TAIL_GUARD: usize = 3 * WINDOW;
/// RMS below this is silence whatever the rest sounds like.
const SILENCE_RMS: f32 = 0.003;
/// A window this much quieter than the chunk's median is a pause.
const PAUSE_RATIO: f32 = 0.25;
/// How often the worker looks for new audio.
const POLL: Duration = Duration::from_secs(2);
/// How often a waiting chunk checks whether dictation has finished.
const DICTATION_POLL: Duration = Duration::from_millis(200);
/// Audio waiting to be transcribed past which the live transcript gives up
/// rather than holding the meeting in memory; the final transcription does
/// the rest.
const MAX_BACKLOG: usize = 3 * 60 * RATE;

/// Samples on their way from the recorder to the live transcript.
#[derive(Clone, Default)]
pub struct LiveFeed {
    inner: Arc<FeedInner>,
}

#[derive(Default)]
struct FeedInner {
    pending: Mutex<Vec<f32>>,
    /// Set once the live transcript stops; the recorder then drops samples
    /// instead of keeping them.
    closed: AtomicBool,
}

impl LiveFeed {
    /// Called on the recorder's thread with every 16 kHz sample it writes.
    pub fn push(&self, samples: &[f32]) {
        if self.inner.closed.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut pending) = self.inner.pending.lock() {
            pending.extend_from_slice(samples);
        }
    }

    fn take(&self) -> Vec<f32> {
        self.inner
            .pending
            .lock()
            .map(|mut pending| std::mem::take(&mut *pending))
            .unwrap_or_default()
    }

    fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        self.take();
    }
}

/// Audio cut for the live transcript, starting at `start` in the recording.
#[derive(Debug, PartialEq)]
pub(super) struct LiveChunk {
    pub start: usize,
    pub audio: Vec<f32>,
}

/// Cuts a recording into chunks as it arrives: each 15-30 s long, ending in
/// the middle of the quietest 100 ms it can find, so words aren't split.
/// Chunks are back to back from the start of the recording, as a resumed
/// transcription needs them.
#[derive(Default)]
pub(super) struct LiveCutter {
    pending: Vec<f32>,
    /// Where `pending` starts in the recording.
    start: usize,
}

impl LiveCutter {
    pub fn push(&mut self, pcm: &[f32]) -> Vec<LiveChunk> {
        self.pending.extend_from_slice(pcm);
        let mut chunks = Vec::new();
        while let Some(cut) = cut_point(&self.pending) {
            let audio: Vec<f32> = self.pending.drain(..cut).collect();
            chunks.push(LiveChunk {
                start: self.start,
                audio,
            });
            self.start += cut;
        }
        chunks
    }

    /// Samples received and not yet in a chunk.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

fn rms(window: &[f32]) -> f32 {
    if window.is_empty() {
        return 0.0;
    }
    (window.iter().map(|s| s * s).sum::<f32>() / window.len() as f32).sqrt()
}

/// Where to end the next chunk of `pending`, if it is time: past 15 s at a
/// pause, or by 30 s at the quietest window there is.
fn cut_point(pending: &[f32]) -> Option<usize> {
    if pending.len() < MIN_CHUNK + TAIL_GUARD {
        return None;
    }
    let windows: Vec<f32> = pending.chunks(WINDOW).map(rms).collect();
    let mut sorted = windows.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let pause = SILENCE_RMS.max(median * PAUSE_RATIO);

    // Candidate windows lie wholly between 15 s and 30 s, clear of the tail.
    let first = MIN_CHUNK / WINDOW;
    let last = (MAX_CHUNK.min(pending.len() - TAIL_GUARD)) / WINDOW;
    let (quietest, level) = (first..last)
        .map(|i| (i, windows[i]))
        // The earliest of equally quiet windows: shorter chunks show sooner.
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?;
    let cut = quietest * WINDOW + WINDOW / 2;
    (level <= pause || pending.len() >= MAX_CHUNK + TAIL_GUARD).then_some(cut)
}

/// Whether a chunk has nothing in it worth sending to the model, which
/// tends to invent words for silence.
fn is_silent(audio: &[f32]) -> bool {
    audio.chunks(WINDOW).all(|window| rms(window) < SILENCE_RMS)
}

/// The live transcript of one recording. Stopping it waits for the chunk in
/// hand, so no chunk lands after the recording is handed on.
pub struct LiveTranscript {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    feed: LiveFeed,
}

impl LiveTranscript {
    pub fn start(app: &AppHandle, store: MeetingStore, meeting_id: i64, feed: LiveFeed) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            app: app.clone(),
            store,
            meeting_id,
            feed: feed.clone(),
            stop: Arc::clone(&stop),
        };
        let worker = thread::Builder::new()
            .name("meeting-live".into())
            .spawn(move || worker.run())
            .map_err(|e| warn!("Couldn't start the live transcript: {e}"))
            .ok();
        if worker.is_none() {
            feed.close();
        }
        Self { stop, worker, feed }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        self.feed.close();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                warn!("The live transcript worker panicked");
            }
        }
    }
}

struct Worker {
    app: AppHandle,
    store: MeetingStore,
    meeting_id: i64,
    feed: LiveFeed,
    stop: Arc<AtomicBool>,
}

impl ChunkControl for Worker {
    fn proceed(&self) -> bool {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            if !crate::tray::dictation_in_progress(&self.app) {
                return true;
            }
            thread::sleep(DICTATION_POLL);
        }
    }

    fn progress(&self, _done: usize, _total: usize) {}
}

/// Why the worker stopped early.
enum Halt {
    /// The meeting stopped.
    Stopped,
    /// Something went wrong; the final transcription does the rest.
    GaveUp(String),
}

impl Worker {
    fn run(self) {
        let tm = Arc::clone(&self.app.state::<Arc<TranscriptionManager>>());
        tm.set_meeting_hold(true);
        let mut cutter = LiveCutter::default();
        let mut level = SpeechLevel::default();
        let mut decoder: Option<ChunkDecoder> = None;

        let halt = 'outer: loop {
            if !self.wait() {
                break Halt::Stopped;
            }
            let pcm = self.feed.take();
            if pcm.len() + cutter.pending() > MAX_BACKLOG {
                break Halt::GaveUp("it fell too far behind the recording".into());
            }
            for chunk in cutter.push(&pcm) {
                if let Err(halt) = self.transcribe(&tm, &mut decoder, &mut level, chunk) {
                    break 'outer halt;
                }
            }
        };

        self.feed.close();
        drop(decoder);
        tm.set_meeting_hold(false);
        if let Halt::GaveUp(why) = halt {
            warn!(
                "Live transcript of meeting {} stopped: {why}; it will be transcribed when it ends",
                self.meeting_id
            );
        }
    }

    /// Sleeps until the next look at the feed; `false` once stopped.
    fn wait(&self) -> bool {
        let step = Duration::from_millis(100);
        let mut slept = Duration::ZERO;
        while slept < POLL {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            thread::sleep(step);
            slept += step;
        }
        !self.stop.load(Ordering::Acquire)
    }

    fn transcribe(
        &self,
        tm: &TranscriptionManager,
        decoder: &mut Option<ChunkDecoder>,
        level: &mut SpeechLevel,
        chunk: LiveChunk,
    ) -> Result<(), Halt> {
        let LiveChunk { start, mut audio } = chunk;
        let end = start + audio.len();
        level.push(&audio);

        let (raw, language) = if is_silent(&audio) {
            (String::new(), None)
        } else {
            // The level so far, as the final pass levels the whole recording.
            let gain = level.gain();
            if gain != 1.0 {
                audio.iter_mut().for_each(|s| *s *= gain);
            }
            if !self.proceed() {
                return Err(Halt::Stopped);
            }
            // The user can switch models mid-meeting; follow them.
            let stale = decoder.as_ref().is_some_and(|d| {
                d.local_model().is_some_and(|model| {
                    !tm.is_model_loaded() || tm.get_current_model().as_deref() != Some(model)
                })
            });
            if decoder.is_none() || stale {
                *decoder = None;
                let made = tm
                    .chunk_decoder(true, &audio)
                    .map_err(|e| Halt::GaveUp(format!("the model isn't ready ({e})")))?;
                *decoder = Some(made);
            }
            let Some(ready) = decoder.as_ref() else {
                return Err(Halt::GaveUp("no model".into()));
            };
            match tm.decode_chunk(ready, audio, self) {
                Ok(Some(decoded)) => decoded,
                Ok(None) => return Err(Halt::Stopped),
                Err(e) => return Err(Halt::GaveUp(e.to_string())),
            }
        };

        let shown = match decoder.as_ref() {
            Some(ready) if !raw.trim().is_empty() => {
                tm.chunk_text(ready, raw.clone(), language.clone())
            }
            _ => String::new(),
        };
        let done = DoneChunk {
            start,
            end,
            text: raw,
            language,
        };
        let saved = self
            .store
            .add_live_chunk(self.meeting_id, &done, &shown)
            .map_err(|e| Halt::GaveUp(format!("couldn't save a chunk ({e})")))?;
        if !saved.text.trim().is_empty() {
            info!(
                "Meeting {} live chunk {} ({:.0}s-{:.0}s)",
                saved.meeting_id, saved.seq, saved.start, saved.end
            );
            emit(&self.app, saved);
        }
        Ok(())
    }
}

/// Tells the UI about a new piece of a meeting's transcript.
pub fn emit(app: &AppHandle, chunk: MeetingTranscriptChunk) {
    if let Err(e) = chunk.emit(app) {
        warn!("Failed to emit a meeting transcript chunk: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech at 0.2 RMS with a pause (near silence) for `pause` windows
    /// starting at `at` seconds.
    fn speech(seconds: f32, pauses: &[(f32, usize)]) -> Vec<f32> {
        let len = (seconds * RATE as f32) as usize;
        let mut audio: Vec<f32> = (0..len)
            .map(|i| if i % 2 == 0 { 0.2 } else { -0.2 })
            .collect();
        for &(at, windows) in pauses {
            let from = (at * RATE as f32) as usize;
            for sample in &mut audio[from..(from + windows * WINDOW).min(len)] {
                *sample *= 0.001;
            }
        }
        audio
    }

    #[test]
    fn nothing_is_cut_before_fifteen_seconds() {
        let mut cutter = LiveCutter::default();
        assert!(cutter.push(&speech(12.0, &[(5.0, 5)])).is_empty());
        assert_eq!(cutter.pending(), 12 * RATE);
    }

    #[test]
    fn a_pause_after_fifteen_seconds_ends_the_chunk() {
        let mut cutter = LiveCutter::default();
        let chunks = cutter.push(&speech(22.0, &[(18.0, 4)]));
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].start, 0);
        let cut = chunks[0].audio.len();
        // In the middle of the pause's first window.
        assert_eq!(cut, 18 * RATE + WINDOW / 2);
        assert_eq!(cutter.pending(), 22 * RATE - cut);
    }

    #[test]
    fn without_a_pause_the_chunk_waits_for_thirty_seconds() {
        let mut cutter = LiveCutter::default();
        // Steady speech: no window is quiet enough before 30 s.
        assert!(cutter.push(&speech(25.0, &[])).is_empty());
        let chunks = cutter.push(&speech(10.0, &[]));
        assert_eq!(chunks.len(), 1);
        let len = chunks[0].audio.len();
        assert!((MIN_CHUNK..=MAX_CHUNK).contains(&len), "{len}");
    }

    #[test]
    fn chunks_are_back_to_back_from_the_start() {
        let mut cutter = LiveCutter::default();
        let mut chunks = Vec::new();
        // Two minutes arriving every two seconds, a pause every 20 s.
        let pauses: Vec<(f32, usize)> = (1..6).map(|i| (i as f32 * 20.0, 3)).collect();
        let audio = speech(120.0, &pauses);
        for piece in audio.chunks(2 * RATE) {
            chunks.extend(cutter.push(piece));
        }
        let mut at = 0;
        for chunk in &chunks {
            assert_eq!(chunk.start, at);
            assert!(chunk.audio.len() >= MIN_CHUNK && chunk.audio.len() <= MAX_CHUNK);
            at += chunk.audio.len();
        }
        assert_eq!(at + cutter.pending(), audio.len());
        // Every pause after the first 15 s was used.
        assert!(chunks.len() >= 5, "{}", chunks.len());
    }

    #[test]
    fn a_pause_at_the_very_end_waits_for_more_audio() {
        let mut cutter = LiveCutter::default();
        // The only quiet window is in the last 300 ms: a word may be starting.
        let audio = speech(16.0, &[(15.9, 1)]);
        assert!(cutter.push(&audio).is_empty());
    }

    #[test]
    fn silence_is_not_sent_to_the_model() {
        assert!(is_silent(&vec![0.0005; 5 * RATE]));
        assert!(!is_silent(&speech(5.0, &[])));
    }
}
