//! Meeting audio processing: noise suppression, resampling to 16 kHz, and
//! mixing the microphone with system audio. Everything here runs on the
//! recorder's sink thread, never on a real-time audio callback.

use anyhow::{anyhow, Result};
use nnnoiseless::DenoiseState;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};
use std::collections::VecDeque;

/// The meeting WAV's rate.
pub const SAMPLE_RATE: u32 = 16_000;
/// RNNoise's native rate.
pub const DENOISE_RATE: u32 = 48_000;
/// RNNoise works on 10 ms frames.
pub const DENOISE_FRAME: usize = DenoiseState::FRAME_SIZE;

/// −3 dB, applied to each source before they are summed.
const SOURCE_GAIN: f32 = 0.707_945_8;
/// Below this the soft clipper is linear.
const CLIP_KNEE: f32 = 0.8;

/// System audio held before mixing starts, to absorb the jitter between the
/// tap callback and the microphone's chunks. This is also how far system
/// audio trails the microphone in the file.
const SYSTEM_TARGET: usize = SAMPLE_RATE as usize * 60 / 1000;
/// System audio allowed to pile up (a stalled sink, or clock drift) before
/// the oldest is dropped back to the target.
const SYSTEM_MAX: usize = SAMPLE_RATE as usize / 4;

/// Linear up to the knee, then eases toward ±1 with tanh, so a loud overlap
/// rounds off instead of wrapping or hard clipping.
pub fn soft_clip(x: f32) -> f32 {
    let magnitude = x.abs();
    if magnitude <= CLIP_KNEE {
        return x;
    }
    let headroom = 1.0 - CLIP_KNEE;
    let eased = CLIP_KNEE + headroom * ((magnitude - CLIP_KNEE) / headroom).tanh();
    eased.copysign(x)
}

/// Mixes 16 kHz microphone audio with 16 kHz system audio. The microphone is
/// the clock: each microphone sample takes the next system sample, or
/// silence when none is buffered.
pub struct Mixer {
    system: VecDeque<f32>,
    /// Whether the jitter buffer has filled since the last underrun.
    primed: bool,
    target: usize,
    max: usize,
    /// System samples dropped to stay aligned.
    pub dropped: u64,
}

impl Default for Mixer {
    fn default() -> Self {
        Self::with_buffer(SYSTEM_TARGET, SYSTEM_MAX)
    }
}

impl Mixer {
    fn with_buffer(target: usize, max: usize) -> Self {
        Self {
            system: VecDeque::with_capacity(max + DENOISE_FRAME),
            primed: false,
            target,
            max,
            dropped: 0,
        }
    }

    pub fn push_system(&mut self, samples: &[f32]) {
        self.system.extend(samples);
        if self.system.len() > self.max {
            // Cut back to the target, not the max, so a slow drift corrects
            // in one step instead of dropping a few samples every chunk.
            let excess = self.system.len() - self.target;
            self.system.drain(..excess);
            self.dropped += excess as u64;
        }
    }

    /// Appends one mixed sample per microphone sample to `out`.
    pub fn mix(&mut self, mic: &[f32], out: &mut Vec<f32>) {
        out.reserve(mic.len());
        for &sample in mic {
            if !self.primed && self.system.len() >= self.target {
                self.primed = true;
            }
            let system = if self.primed {
                self.system.pop_front().unwrap_or_else(|| {
                    // Wait for the buffer to refill rather than letting
                    // every late callback push system audio further behind.
                    self.primed = false;
                    0.0
                })
            } else {
                0.0
            };
            out.push(soft_clip(sample * SOURCE_GAIN + system * SOURCE_GAIN));
        }
    }
}

/// RNNoise over 48 kHz mono in [-1, 1]. Buffers partial frames, so it takes
/// any chunk size. Adds one frame (10 ms) of latency.
pub struct Denoiser {
    state: Box<DenoiseState<'static>>,
    pending: Vec<f32>,
    frame_out: [f32; DENOISE_FRAME],
    /// The first frame carries RNNoise's fade-in artifacts.
    warmed_up: bool,
}

impl Default for Denoiser {
    fn default() -> Self {
        Self {
            state: DenoiseState::new(),
            pending: Vec::with_capacity(DENOISE_FRAME * 2),
            frame_out: [0.0; DENOISE_FRAME],
            warmed_up: false,
        }
    }
}

impl Denoiser {
    /// Appends denoised audio to `out`, a whole frame at a time.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        // RNNoise expects 16-bit PCM magnitudes.
        const SCALE: f32 = i16::MAX as f32;
        self.pending.extend(input.iter().map(|s| s * SCALE));
        let mut taken = 0;
        while self.pending.len() - taken >= DENOISE_FRAME {
            let frame = &self.pending[taken..taken + DENOISE_FRAME];
            self.state.process_frame(&mut self.frame_out, frame);
            taken += DENOISE_FRAME;
            if self.warmed_up {
                out.extend(self.frame_out.iter().map(|s| s / SCALE));
            } else {
                // Keep the timeline intact: silence instead of the artifacts.
                out.extend(std::iter::repeat_n(0.0, DENOISE_FRAME));
                self.warmed_up = true;
            }
        }
        self.pending.drain(..taken);
    }
}

/// Streams mono audio at `rate` to 16 kHz. Passes 16 kHz through untouched.
pub struct To16k {
    stage: Option<Stage>,
}

struct Stage {
    resampler: Fft<f32>,
    pending: Vec<f32>,
    scratch: Vec<f32>,
    /// Output frames of the resampler's delay still to drop.
    delay_left: usize,
}

/// Input frames per resampler step: 10 ms at 48 kHz.
const RESAMPLER_CHUNK: usize = 480;

impl To16k {
    pub fn new(rate: u32) -> Result<Self> {
        if rate == SAMPLE_RATE {
            return Ok(Self { stage: None });
        }
        let resampler = Fft::<f32>::new(
            rate as usize,
            SAMPLE_RATE as usize,
            RESAMPLER_CHUNK,
            1,
            FixedSync::Input,
        )
        .map_err(|e| anyhow!("Can't resample from {rate} Hz: {e}"))?;
        Ok(Self {
            stage: Some(Stage {
                pending: Vec::with_capacity(2 * resampler.input_frames_max()),
                scratch: vec![0.0; resampler.output_frames_max()],
                delay_left: resampler.output_delay(),
                resampler,
            }),
        })
    }

    /// Appends whatever whole steps `input` completes to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        let Some(stage) = self.stage.as_mut() else {
            out.extend_from_slice(input);
            return Ok(());
        };
        stage.pending.extend_from_slice(input);
        let mut taken = 0;
        while stage.pending.len() - taken >= stage.resampler.input_frames_next() {
            taken += stage.step(taken, out)?;
        }
        stage.pending.drain(..taken);
        Ok(())
    }
}

impl Stage {
    fn step(&mut self, offset: usize, out: &mut Vec<f32>) -> Result<usize> {
        let input = InterleavedSlice::new(&self.pending[..], 1, self.pending.len())
            .map_err(|e| anyhow!("Failed to resample: {e}"))?;
        let scratch_len = self.scratch.len();
        let mut output = InterleavedSlice::new_mut(&mut self.scratch[..], 1, scratch_len)
            .map_err(|e| anyhow!("Failed to resample: {e}"))?;
        let indexing = Indexing::new().input_offset(offset);
        let (taken, produced) = self
            .resampler
            .process_into_buffer(&input, &mut output, Some(&indexing))
            .map_err(|e| anyhow!("Failed to resample: {e}"))?;
        let dropped = self.delay_left.min(produced);
        self.delay_left -= dropped;
        out.extend_from_slice(&self.scratch[dropped..produced]);
        Ok(taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn each_source_is_mixed_at_minus_3_db() {
        let mut mixer = Mixer::with_buffer(0, 1_000);
        mixer.push_system(&[0.2, 0.0]);
        let mut out = Vec::new();
        mixer.mix(&[0.0, 0.4], &mut out);
        assert!(close(out[0], 0.2 * SOURCE_GAIN));
        assert!(close(out[1], 0.4 * SOURCE_GAIN));

        mixer.push_system(&[0.5]);
        out.clear();
        mixer.mix(&[0.5], &mut out);
        assert!(close(out[0], 0.5 * SOURCE_GAIN * 2.0));
    }

    #[test]
    fn soft_clip_is_linear_below_the_knee_and_bounded_above_it() {
        for x in [-0.8, -0.3, 0.0, 0.25, 0.8] {
            assert_eq!(soft_clip(x), x);
        }
        // Two full-scale sources at -3 dB sum to about 1.42.
        let mut previous = soft_clip(CLIP_KNEE);
        for i in 1..=80 {
            let x = CLIP_KNEE + i as f32 * 0.01;
            let y = soft_clip(x);
            assert!(y > previous, "not monotonic at {x}");
            assert!(y < 1.0, "{x} clipped to {y}");
            assert_eq!(soft_clip(-x), -y);
            previous = y;
        }
        assert!(soft_clip(100.0) <= 1.0);
    }

    #[test]
    fn full_scale_overlap_stays_inside_full_scale() {
        let mut mixer = Mixer::with_buffer(0, 1_000);
        mixer.push_system(&[1.0, -1.0]);
        let mut out = Vec::new();
        mixer.mix(&[1.0, -1.0], &mut out);
        assert!(out[0] > CLIP_KNEE && out[0] < 1.0);
        assert_eq!(out[1], -out[0]);
    }

    /// Recovers which system sample landed in each output sample, with the
    /// microphone silent and system sample `i` set to `(i + 1) * STEP`.
    const STEP: f32 = 1e-4;
    fn system_indices(out: &[f32]) -> Vec<Option<usize>> {
        out.iter()
            .map(|&s| {
                let i = (s / SOURCE_GAIN / STEP).round() as usize;
                (i > 0).then(|| i - 1)
            })
            .collect()
    }

    #[test]
    fn uneven_chunks_stay_aligned_with_no_gaps_or_repeats() {
        let target = 64;
        let mut mixer = Mixer::with_buffer(target, 4_096);
        let system_chunks = [7usize, 130, 13, 96, 200, 250, 41, 64, 3, 180];
        let mic_chunks = [50usize, 3, 120, 77, 160, 9, 101, 64, 31, 140];
        let mut next = 0usize;
        let mut out = Vec::new();
        for (&s, &m) in system_chunks.iter().zip(&mic_chunks) {
            let chunk: Vec<f32> = (next..next + s).map(|i| (i + 1) as f32 * STEP).collect();
            next += s;
            mixer.push_system(&chunk);
            mixer.mix(&vec![0.0; m], &mut out);
        }
        assert_eq!(out.len(), mic_chunks.iter().sum::<usize>());

        // Silence until the jitter buffer fills, then every system sample in
        // order. The system side here always keeps ahead, so no re-priming.
        let indices = system_indices(&out);
        let start = indices.iter().position(Option::is_some).unwrap();
        assert!(indices[..start].iter().all(Option::is_none));
        for (offset, index) in indices[start..].iter().enumerate() {
            assert_eq!(*index, Some(offset), "at output {}", start + offset);
        }
        assert_eq!(mixer.dropped, 0);
    }

    #[test]
    fn an_underrun_waits_for_the_buffer_instead_of_drifting() {
        let target = 10;
        let mut mixer = Mixer::with_buffer(target, 1_000);
        let ramp = |from: usize, n: usize| -> Vec<f32> {
            (from..from + n).map(|i| (i + 1) as f32 * STEP).collect()
        };
        let mut out = Vec::new();
        mixer.push_system(&ramp(0, 12));
        mixer.mix(&[0.0; 15], &mut out);
        // 12 played, then 3 samples of silence and the buffer un-primes.
        let indices = system_indices(&out);
        assert_eq!(indices[11], Some(11));
        assert!(indices[12..].iter().all(Option::is_none));

        // A short refill stays silent until it reaches the target again.
        out.clear();
        mixer.push_system(&ramp(12, 5));
        mixer.mix(&[0.0; 5], &mut out);
        assert!(system_indices(&out).iter().all(Option::is_none));
        mixer.push_system(&ramp(17, 5));
        out.clear();
        mixer.mix(&[0.0; 1], &mut out);
        assert_eq!(system_indices(&out)[0], Some(12));
    }

    #[test]
    fn a_backlog_is_trimmed_to_the_target() {
        let mut mixer = Mixer::with_buffer(100, 400);
        mixer.push_system(&vec![0.1; 401]);
        assert_eq!(mixer.system.len(), 100);
        assert_eq!(mixer.dropped, 301);
    }

    #[test]
    fn resamples_48k_to_16k_in_any_chunk_size() {
        let mut resampler = To16k::new(48_000).unwrap();
        let tone: Vec<f32> = (0..48_000)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
            .collect();
        let mut out = Vec::new();
        let mut at = 0;
        for size in [1usize, 479, 1_000, 7, 2_048].iter().cycle() {
            if at >= tone.len() {
                break;
            }
            let end = (at + size).min(tone.len());
            resampler.process(&tone[at..end], &mut out).unwrap();
            at = end;
        }
        // Within the resampler's delay and one unfinished step of 16 000.
        assert!((15_500..=16_000).contains(&out.len()), "{}", out.len());
        let peak = out[1_000..].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((0.45..0.55).contains(&peak), "peak {peak}");
    }

    #[test]
    fn denoiser_keeps_the_timeline_and_quiets_noise() {
        let mut denoiser = Denoiser::default();
        // Deterministic white noise at about -30 dBFS.
        let mut seed = 0x1234_5678u32;
        let noise: Vec<f32> = (0..DENOISE_RATE as usize)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.06
            })
            .collect();
        let mut out = Vec::new();
        for chunk in noise.chunks(333) {
            denoiser.process(chunk, &mut out);
        }
        assert_eq!(out.len(), noise.len() / DENOISE_FRAME * DENOISE_FRAME);
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        let tail = out.len() / 2;
        let (before, after) = (rms(&noise[tail..]), rms(&out[tail..]));
        assert!(after < before * 0.75, "rms {before} -> {after}");
    }
}
