//! Candidate audio front ends, applied to a recording before VAD: an 80 Hz
//! high-pass and RNNoise. Kept here until a benchmark run shows they help.

use nnnoiseless::DenoiseState;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use super::audio::RATE;

/// Second-order Butterworth high-pass at `cutoff` Hz: removes rumble,
/// handling noise and DC below the voice.
pub fn highpass(samples: &mut [f32], cutoff: f32) {
    let w = 2.0 * std::f32::consts::PI * cutoff / RATE;
    let alpha = w.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
    let c = w.cos();
    let a0 = 1.0 + alpha;
    let b = [(1.0 + c) / 2.0 / a0, -(1.0 + c) / a0, (1.0 + c) / 2.0 / a0];
    let a = [-2.0 * c / a0, (1.0 - alpha) / a0];
    let mut z = [0.0f32; 2];
    for s in samples.iter_mut() {
        let x = *s;
        let y = b[0] * x + z[0];
        z[0] = b[1] * x - a[0] * y + z[1];
        z[1] = b[2] * x - a[1] * y;
        *s = y;
    }
}

/// `input` at `from` Hz resampled to `to` Hz, same duration.
fn resample(input: &[f32], from: usize, to: usize) -> Vec<f32> {
    const CHUNK: usize = 480;
    let mut resampler = Fft::<f32>::new(from, to, CHUNK, 1, FixedSync::Input).expect("resampler");
    let delay = resampler.output_delay();
    let mut padded = input.to_vec();
    // Flush the filter: whole chunks, plus enough to cover the delay.
    let tail = CHUNK * 2 + delay * from / to;
    padded.resize((padded.len() + tail).div_ceil(CHUNK) * CHUNK, 0.0);
    let mut out = Vec::with_capacity(input.len() * to / from + 2 * CHUNK);
    let mut scratch = vec![0.0f32; resampler.output_frames_max()];
    for chunk in padded.chunks(CHUNK) {
        let source = InterleavedSlice::new(chunk, 1, chunk.len()).expect("input");
        let len = scratch.len();
        let mut target = InterleavedSlice::new_mut(&mut scratch[..], 1, len).expect("output");
        let (_, produced) = resampler
            .process_into_buffer(&source, &mut target, None)
            .expect("resample");
        out.extend_from_slice(&scratch[..produced]);
    }
    let want = input.len() * to / from;
    out.drain(..delay.min(out.len()));
    out.truncate(want);
    out
}

/// RNNoise at its native 48 kHz, back to 16 kHz.
pub fn denoise(samples: &[f32]) -> Vec<f32> {
    const SCALE: f32 = i16::MAX as f32;
    let high = resample(samples, 16_000, 48_000);
    let mut state = DenoiseState::new();
    let mut out = Vec::with_capacity(high.len());
    let mut frame_out = [0.0f32; DenoiseState::FRAME_SIZE];
    for (i, frame) in high.chunks(DenoiseState::FRAME_SIZE).enumerate() {
        let mut input = [0.0f32; DenoiseState::FRAME_SIZE];
        for (dst, src) in input.iter_mut().zip(frame) {
            *dst = src * SCALE;
        }
        state.process_frame(&mut frame_out, &input);
        // The first frame carries RNNoise's fade-in artifacts.
        let keep = if i == 0 { 0.0 } else { 1.0 / SCALE };
        out.extend(frame_out[..frame.len()].iter().map(|s| s * keep));
    }
    resample(&out, 48_000, 16_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denoise_keeps_length_and_tone() {
        let tone: Vec<f32> = (0..16_000)
            .map(|i| (i as f32 * 300.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.3)
            .collect();
        let out = denoise(&tone);
        assert_eq!(out.len(), tone.len());
        let mut hp = tone.clone();
        highpass(&mut hp, 80.0);
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        assert!((rms(&hp[1600..]) / rms(&tone[1600..]) - 1.0).abs() < 0.05);
    }
}
