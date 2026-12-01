//! Records a meeting straight to a 16 kHz mono WAV file, so a long meeting
//! never sits in memory. The microphone can be denoised with RNNoise and, on
//! macOS, mixed with what the computer plays (the other people on a call).

mod dsp;
mod system_audio;

use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crate::settings::get_settings;
use anyhow::{anyhow, Result};
use dsp::{Denoiser, Mixer, To16k, DENOISE_FRAME, DENOISE_RATE, SAMPLE_RATE};
use handy_recorder::{list_input_devices, AudioChunk, EndReason, Recorder, RecorderConfig, Sink};
use hound::{SampleFormat, WavSpec, WavWriter};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use system_audio::{SystemAudio, SystemFeed};

use super::live::LiveFeed;
use tauri::AppHandle;
use tauri_specta::Event;

/// One level update per 100 ms of audio.
const LEVEL_WINDOW: usize = SAMPLE_RATE as usize / 10;

/// Meeting loudness while it records, from 0 to 1.
#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingLevel {
    pub level: f32,
}

/// System audio on its way into the mix.
struct SystemMix {
    feed: SystemFeed,
    resampler: To16k,
    mixer: Mixer,
    raw: Vec<f32>,
    resampled: Vec<f32>,
}

impl SystemMix {
    fn new(feed: SystemFeed) -> Result<Self> {
        Ok(Self {
            resampler: To16k::new(feed.sample_rate)?,
            feed,
            mixer: Mixer::default(),
            raw: Vec::new(),
            resampled: Vec::new(),
        })
    }

    /// Mixes `mic` with whatever system audio arrived since the last chunk.
    fn mix(&mut self, mic: &[f32], out: &mut Vec<f32>) -> Result<()> {
        self.raw.clear();
        self.feed.drain_into(&mut self.raw);
        self.resampled.clear();
        self.resampler.process(&self.raw, &mut self.resampled)?;
        self.mixer.push_system(&self.resampled);
        self.mixer.mix(mic, out);
        Ok(())
    }
}

struct WavSink {
    writer: Option<WavWriter<BufWriter<File>>>,
    error: Option<String>,
    frames: u64,
    app: AppHandle,
    level_sum: f32,
    level_count: usize,
    /// RNNoise runs at 48 kHz, so with it the microphone opens at 48 kHz
    /// and comes down to 16 kHz afterwards.
    denoiser: Option<Denoiser>,
    mic_resampler: To16k,
    system: Option<SystemMix>,
    denoised: Vec<f32>,
    mic: Vec<f32>,
    mixed: Vec<f32>,
    /// Logged once; the recording carries on without the failed stage.
    dsp_failed: bool,
    /// The live transcript, which sees every sample written.
    live: Option<LiveFeed>,
}

impl WavSink {
    fn dsp_error(&mut self, stage: &str, e: anyhow::Error) {
        if !self.dsp_failed {
            error!("Meeting audio {stage} failed: {e}");
            self.dsp_failed = true;
        }
    }

    fn write(&mut self, samples: &[f32]) {
        if let Some(writer) = self.writer.as_mut() {
            for &sample in samples {
                let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                if let Err(e) = writer.write_sample(value) {
                    // Keep what was written; finish() reports the failure.
                    self.error = Some(e.to_string());
                    self.writer = None;
                    break;
                }
            }
        }
        self.frames += samples.len() as u64;
        if let Some(live) = &self.live {
            live.push(samples);
        }

        for &sample in samples {
            self.level_sum += sample * sample;
            self.level_count += 1;
            if self.level_count == LEVEL_WINDOW {
                let rms = (self.level_sum / LEVEL_WINDOW as f32).sqrt();
                // Speech RMS rarely passes 0.3; scale it to fill the meter.
                let level = (rms * 4.0).min(1.0);
                let _ = MeetingLevel { level }.emit(&self.app);
                self.level_sum = 0.0;
                self.level_count = 0;
            }
        }
    }
}

impl Sink for WavSink {
    fn process_chunk(&mut self, chunk: AudioChunk<'_>) {
        let input = &chunk.samples[..chunk.valid_frames];

        let mut denoised = std::mem::take(&mut self.denoised);
        denoised.clear();
        let mic_input = match self.denoiser.as_mut() {
            Some(denoiser) => {
                denoiser.process(input, &mut denoised);
                &denoised[..]
            }
            None => input,
        };
        let mut mic = std::mem::take(&mut self.mic);
        mic.clear();
        if let Err(e) = self.mic_resampler.process(mic_input, &mut mic) {
            self.dsp_error("resampling", e);
        }

        let mut mixed = std::mem::take(&mut self.mixed);
        mixed.clear();
        let mixed_ok = match self.system.as_mut() {
            Some(system) => system.mix(&mic, &mut mixed),
            None => Ok(()),
        };
        match mixed_ok {
            Ok(()) if self.system.is_some() => self.write(&mixed),
            Ok(()) => self.write(&mic),
            Err(e) => {
                self.dsp_error("mixing", e);
                self.write(&mic);
            }
        }

        self.denoised = denoised;
        self.mic = mic;
        self.mixed = mixed;
    }
}

/// The canonical 44-byte header hound writes for 16-bit mono PCM.
const WAV_HEADER: u64 = 44;

/// Writes the RIFF and data sizes of a WAV that was never finalized (the app
/// quit mid-recording), from the file's length. Returns the audio bytes.
pub fn repair_wav_header(path: &Path) -> Result<u64> {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let len = file.metadata()?.len();
    if len <= WAV_HEADER {
        return Err(anyhow!("No audio was recorded"));
    }
    // Whole 16-bit samples only.
    let data = (len - WAV_HEADER) & !1;
    let riff = u32::try_from(data + WAV_HEADER - 8)?;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&riff.to_le_bytes())?;
    file.seek(SeekFrom::Start(40))?;
    file.write_all(&u32::try_from(data)?.to_le_bytes())?;
    file.flush()?;
    Ok(data)
}

pub struct MeetingRecorder {
    recorder: Recorder<WavSink>,
    /// Stops system audio capture when dropped.
    system: Option<SystemAudio>,
    path: PathBuf,
}

/// Starts system audio capture, or says why it can't.
fn start_system_audio() -> Result<(SystemAudio, SystemMix)> {
    let (capture, feed) = SystemAudio::start()?;
    Ok((capture, SystemMix::new(feed)?))
}

/// A finished recording on disk.
pub struct Recording {
    pub path: PathBuf,
    pub duration_secs: i64,
    /// Samples written, at 16 kHz.
    pub samples: u64,
}

impl MeetingRecorder {
    /// Opens `microphone` (by name; `None` or a missing device uses the
    /// system default) and starts writing to `path`. System audio and noise
    /// suppression follow the meeting settings; if system audio can't start,
    /// the meeting records the microphone alone and raises a notice. Every
    /// sample written also goes to `live`, when given.
    pub fn start(
        app: &AppHandle,
        microphone: Option<&str>,
        path: &Path,
        live: Option<LiveFeed>,
    ) -> Result<Self> {
        let settings = get_settings(app);
        let device = microphone.and_then(|name| {
            list_input_devices()
                .ok()?
                .into_iter()
                .find(|d| d.name == name)
                .map(|d| d.id)
        });
        let denoise = settings.meeting_noise_suppression;
        let recorder = Recorder::open(RecorderConfig {
            device,
            ..if denoise {
                // 30 ms chunks, as `speech()` uses at 16 kHz.
                RecorderConfig {
                    sample_rate: Some(DENOISE_RATE),
                    frames_per_chunk: Some(DENOISE_FRAME * 3),
                    ..RecorderConfig::speech()
                }
            } else {
                RecorderConfig::speech()
            }
        })?;

        notices::clear(app, NoticeSource::Meeting);
        let (system, system_mix) =
            if cfg!(target_os = "macos") && settings.meeting_capture_system_audio {
                match start_system_audio() {
                    Ok((capture, mix)) => {
                        info!(
                            "Meeting records system audio at {} Hz",
                            mix.feed.sample_rate
                        );
                        (Some(capture), Some(mix))
                    }
                    Err(e) => {
                        warn!("Meeting falls back to the microphone alone: {e:#}");
                        notices::raise(
                            app,
                            Notice::new(NoticeCode::SystemAudioUnavailable, NoticeSource::Meeting)
                                .with_detail(format!("{e:#}")),
                        );
                        (None, None)
                    }
                }
            } else {
                (None, None)
            };

        let spec = WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mic_rate = if denoise { DENOISE_RATE } else { SAMPLE_RATE };
        let sink = WavSink {
            writer: Some(WavWriter::create(path, spec)?),
            error: None,
            frames: 0,
            app: app.clone(),
            level_sum: 0.0,
            level_count: 0,
            denoiser: denoise.then(Denoiser::default),
            mic_resampler: To16k::new(mic_rate)?,
            system: system_mix,
            denoised: Vec::new(),
            mic: Vec::new(),
            mixed: Vec::new(),
            dsp_failed: false,
            live,
        };
        if let Err(e) = recorder.start(sink) {
            let _ = std::fs::remove_file(path);
            return Err(e.error.into());
        }

        Ok(Self {
            recorder,
            system,
            path: path.to_path_buf(),
        })
    }

    /// Stops recording and closes the WAV file. Audio captured before a
    /// microphone failure is kept.
    pub fn finish(mut self) -> Result<Recording> {
        let stopped = self.recorder.stop()?;
        match &stopped.end_reason {
            EndReason::StopCalled => {}
            EndReason::RecorderFailed(e) => {
                warn!("Meeting recording cut short by a microphone failure: {e}")
            }
            EndReason::SinkPanicked(message) => {
                error!("Meeting recording cut short: {message}")
            }
        }
        if let Err(e) = self.recorder.close() {
            warn!("Failed to close the meeting microphone: {e}");
        }

        if let Some(system) = self.system.take() {
            let dropped = system.dropped();
            if dropped > 0 {
                warn!("System audio callback dropped {dropped} samples");
            }
        }

        let mut sink = stopped.sink;
        if let Some(mix) = &sink.system {
            if mix.mixer.dropped > 0 {
                info!(
                    "Dropped {} ms of system audio to stay aligned",
                    mix.mixer.dropped * 1000 / SAMPLE_RATE as u64
                );
            }
        }
        let writer = sink.writer.take();
        if let Some(writer) = writer {
            writer.finalize()?;
        }
        if let Some(e) = sink.error {
            error!("Meeting recording stopped writing early: {e}");
        }
        if sink.frames == 0 {
            let _ = std::fs::remove_file(&self.path);
            return Err(anyhow!("No audio was recorded"));
        }

        Ok(Recording {
            path: self.path,
            duration_secs: (sink.frames / SAMPLE_RATE as u64) as i64,
            samples: sink.frames,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_a_wav_cut_off_before_finalize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cut.wav");
        let spec = WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&path, spec).unwrap();
        for i in 0..16_000 {
            writer.write_sample((i % 100) as i16).unwrap();
        }
        writer.flush().unwrap();
        // Simulate a quit: the header still claims no data.
        std::mem::forget(writer);
        {
            use std::io::{Seek, SeekFrom, Write};
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.seek(SeekFrom::Start(40)).unwrap();
            f.write_all(&0u32.to_le_bytes()).unwrap();
        }

        assert_eq!(repair_wav_header(&path).unwrap(), 32_000);
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.len(), 16_000);
    }

    #[test]
    fn an_empty_recording_is_not_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.wav");
        std::fs::write(&path, [0u8; 44]).unwrap();
        assert!(repair_wav_header(&path).is_err());
    }
}
