//! Brings quiet speech up to a level speech models hear well. Mumbling, a
//! distant microphone or a soft voice otherwise reach the model near the
//! noise floor, where it drops words.

/// 30 ms at 16 kHz.
const FRAME: usize = 480;
/// About -20 dBFS, where speech models are trained to expect speech.
const TARGET_RMS: f32 = 0.1;
/// More than this mostly amplifies noise.
const MAX_GAIN: f32 = 6.0;
const PEAK_CEILING: f32 = 0.95;
/// Frames within this fraction of the loudest one (about 16 dB) carry the
/// voice; quieter ones are pauses and don't count.
const VOICED_SHARE: f32 = 0.15;
/// Below this the clip is silence, and there's nothing to bring up.
const SILENCE_RMS: f32 = 1e-4;

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Boosts quiet speech toward a standard level, never past clipping, and
/// never turns loud speech down. Returns the gain applied.
pub fn normalize_speech_level(audio: &mut [f32]) -> f32 {
    let mut level = SpeechLevel::default();
    level.push(audio);
    let gain = level.gain();
    if gain > 1.0 {
        for sample in audio.iter_mut() {
            *sample *= gain;
        }
    }
    gain
}

/// Measures a recording's speech level as it streams past, so a long one
/// gets the gain [`normalize_speech_level`] would give it without being held
/// in memory. Keeps one value per 30 ms frame.
#[derive(Default)]
pub struct SpeechLevel {
    frames: Vec<f32>,
    /// The start of a frame the next push completes.
    partial: Vec<f32>,
    peak: f32,
}

impl SpeechLevel {
    pub fn push(&mut self, mut audio: &[f32]) {
        self.peak = audio.iter().fold(self.peak, |max, s| max.max(s.abs()));
        if !self.partial.is_empty() {
            let take = (FRAME - self.partial.len()).min(audio.len());
            self.partial.extend_from_slice(&audio[..take]);
            audio = &audio[take..];
            if self.partial.len() < FRAME {
                return;
            }
            self.frames.push(rms(&self.partial));
            self.partial.clear();
        }
        let whole = audio.len() / FRAME * FRAME;
        self.frames.extend(audio[..whole].chunks(FRAME).map(rms));
        self.partial.extend_from_slice(&audio[whole..]);
    }

    /// The gain to apply to everything pushed; 1.0 leaves it as it is.
    pub fn gain(&self) -> f32 {
        let last = (!self.partial.is_empty()).then(|| rms(&self.partial));
        let frames = || self.frames.iter().copied().chain(last);
        let loudest = frames().fold(0.0f32, f32::max);
        if loudest < SILENCE_RMS {
            return 1.0;
        }
        let (sum, count) = frames()
            .filter(|&frame| frame >= loudest * VOICED_SHARE)
            .fold((0.0f32, 0usize), |(sum, count), frame| {
                (sum + frame, count + 1)
            });
        let speech = sum / count as f32;

        let gain = (TARGET_RMS / speech)
            .min(MAX_GAIN)
            .min(PEAK_CEILING / self.peak.max(f32::EPSILON));
        if gain <= 1.05 {
            1.0
        } else {
            gain
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| amplitude * (i as f32 * 0.05).sin())
            .collect()
    }

    #[test]
    fn brings_quiet_speech_up_without_clipping() {
        let mut audio = tone(0.02, 16_000);
        let gain = normalize_speech_level(&mut audio);
        assert!(gain > 4.0, "gain {gain}");
        assert!(audio.iter().all(|s| s.abs() <= PEAK_CEILING));
    }

    #[test]
    fn leaves_loud_speech_and_silence_alone() {
        let mut loud = tone(0.5, 16_000);
        assert_eq!(normalize_speech_level(&mut loud), 1.0);
        let mut silence = vec![0.0; 16_000];
        assert_eq!(normalize_speech_level(&mut silence), 1.0);
        assert_eq!(normalize_speech_level(&mut []), 1.0);
    }

    #[test]
    fn pauses_do_not_inflate_the_gain() {
        // Quiet speech followed by a long pause: judged by the speech.
        let mut audio = tone(0.05, 8_000);
        audio.extend(vec![0.0; 40_000]);
        let gain = normalize_speech_level(&mut audio);
        assert!(gain < 3.0, "gain {gain}");
    }

    #[test]
    fn streamed_level_matches_the_whole_clip() {
        let mut audio = tone(0.03, 20_000);
        audio.extend(vec![0.0; 7_001]);
        let mut level = SpeechLevel::default();
        for piece in audio.chunks(777) {
            level.push(piece);
        }
        assert_eq!(level.gain(), normalize_speech_level(&mut audio.clone()));
    }

    #[test]
    fn a_spike_caps_the_gain() {
        let mut audio = tone(0.01, 16_000);
        audio[100] = 0.5;
        normalize_speech_level(&mut audio);
        assert!(audio.iter().all(|s| s.abs() <= PEAK_CEILING + 1e-6));
    }
}
