//! Recording conditions derived from clean TTS clips, deterministically.

use std::f32::consts::PI;

pub const RATE: f32 = 16_000.0;

/// xorshift64*: reproducible noise without a dependency.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [-1, 1).
    pub fn white(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// Pink noise (Paul Kellet's filter), unit-ish RMS.
pub fn pink(len: usize, rng: &mut Rng) -> Vec<f32> {
    let (mut b0, mut b1, mut b2, mut b3, mut b4, mut b5, mut b6) =
        (0f32, 0f32, 0f32, 0f32, 0f32, 0f32, 0f32);
    let mut out: Vec<f32> = (0..len)
        .map(|_| {
            let w = rng.white();
            b0 = 0.99886 * b0 + w * 0.0555179;
            b1 = 0.99332 * b1 + w * 0.0750759;
            b2 = 0.96900 * b2 + w * 0.153_852;
            b3 = 0.86650 * b3 + w * 0.3104856;
            b4 = 0.55000 * b4 + w * 0.5329522;
            b5 = -0.7616 * b5 - w * 0.0168980;
            let y = b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362;
            b6 = w * 0.115926;
            y
        })
        .collect();
    scale_to_rms(&mut out, 1.0);
    out
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// RMS over the frames that carry the voice (within ~16 dB of the loudest).
pub fn speech_rms(samples: &[f32]) -> f32 {
    let frames: Vec<f32> = samples.chunks(480).map(rms).collect();
    let loudest = frames.iter().copied().fold(0.0, f32::max);
    let voiced: Vec<f32> = frames
        .into_iter()
        .filter(|&f| f >= loudest * 0.15)
        .collect();
    if voiced.is_empty() {
        return 0.0;
    }
    (voiced.iter().map(|f| f * f).sum::<f32>() / voiced.len() as f32).sqrt()
}

fn scale_to_rms(samples: &mut [f32], target: f32) {
    let current = rms(samples);
    if current > 0.0 {
        let gain = target / current;
        samples.iter_mut().for_each(|s| *s *= gain);
    }
}

/// Second-order Butterworth section (RBJ cookbook).
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    pub fn lowpass(cutoff: f32) -> Self {
        let w = 2.0 * PI * cutoff / RATE;
        let alpha = w.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let c = w.cos();
        let a0 = 1.0 + alpha;
        Self {
            b: [(1.0 - c) / 2.0 / a0, (1.0 - c) / a0, (1.0 - c) / 2.0 / a0],
            a: [-2.0 * c / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    pub fn run(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            let x = *s;
            let y = self.b[0] * x + self.z[0];
            self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
            self.z[1] = self.b[2] * x - self.a[1] * y;
            *s = y;
        }
    }
}

/// Babble: three other utterances at once, plus pink noise of equal power.
pub fn babble(len: usize, others: &[&[f32]], rng: &mut Rng) -> Vec<f32> {
    let mut out = pink(len, rng);
    for other in others.iter().filter(|o| !o.is_empty()) {
        let mut talker = vec![0.0f32; len];
        let offset = rng.below(other.len());
        for (i, s) in talker.iter_mut().enumerate() {
            *s = other[(offset + i) % other.len()];
        }
        scale_to_rms(&mut talker, 1.0);
        out.iter_mut().zip(&talker).for_each(|(o, t)| *o += t);
    }
    scale_to_rms(&mut out, 1.0);
    out
}

/// Adds `noise` under `speech` at `snr_db`, measured against the voiced part.
pub fn mix_at_snr(speech: &mut [f32], noise: &[f32], snr_db: f32) {
    let gain = speech_rms(speech) / rms(noise) / 10f32.powf(snr_db / 20.0);
    speech
        .iter_mut()
        .zip(noise)
        .for_each(|(s, n)| *s += n * gain);
}

/// Sets the voiced level to `dbfs` (RMS).
pub fn set_speech_level(samples: &mut [f32], dbfs: f32) {
    let current = speech_rms(samples);
    if current > 0.0 {
        let gain = 10f32.powf(dbfs / 20.0) / current;
        samples.iter_mut().for_each(|s| *s *= gain);
    }
}

/// Room tone before and after the speech, as a push-to-talk recording has.
pub fn pad_with_room_tone(speech: &[f32], lead: f32, tail: f32, rng: &mut Rng) -> Vec<f32> {
    let lead = (lead * RATE) as usize;
    let tail = (tail * RATE) as usize;
    let mut out = vec![0.0; lead];
    out.extend_from_slice(speech);
    out.extend(std::iter::repeat_n(0.0, tail));
    add_floor(&mut out, -66.0, rng);
    out
}

/// A pink noise floor at `dbfs` RMS: no real microphone is digitally silent.
pub fn add_floor(samples: &mut [f32], dbfs: f32, rng: &mut Rng) {
    let floor = pink(samples.len(), rng);
    let gain = 10f32.powf(dbfs / 20.0);
    samples
        .iter_mut()
        .zip(&floor)
        .for_each(|(s, n)| *s += n * gain);
}

/// Non-speech recordings: what a stray key press or an open mic sends.
pub fn non_speech(kind: usize, rng: &mut Rng) -> (String, Vec<f32>) {
    let len = |secs: f32| (secs * RATE) as usize;
    match kind {
        0 => {
            let mut s = vec![0.0; len(3.0)];
            add_floor(&mut s, -60.0, rng);
            ("room tone".into(), s)
        }
        1 => {
            let mut s = vec![0.0; len(4.0)];
            add_floor(&mut s, -42.0, rng);
            ("fan noise".into(), s)
        }
        2 => {
            let mut s: Vec<f32> = (0..len(2.0)).map(|_| rng.white() * 0.01).collect();
            Biquad::lowpass(3000.0).run(&mut s);
            ("hiss".into(), s)
        }
        3 => {
            // Key clicks: short decaying bursts every ~180 ms.
            let mut s = vec![0.0; len(3.0)];
            let mut at = len(0.2);
            while at + 400 < s.len() {
                for i in 0..400 {
                    s[at + i] += rng.white() * 0.3 * (-(i as f32) / 60.0).exp();
                }
                at += len(0.12) + rng.below(len(0.12));
            }
            add_floor(&mut s, -62.0, rng);
            ("typing".into(), s)
        }
        4 => {
            // Breaths: lowpassed noise swells.
            let mut s = vec![0.0; len(3.0)];
            for (i, x) in s.iter_mut().enumerate() {
                let t = i as f32 / RATE;
                let env = (PI * t / 1.5).sin().powi(2) * 0.05;
                *x = rng.white() * env;
            }
            Biquad::lowpass(1200.0).run(&mut s);
            add_floor(&mut s, -62.0, rng);
            ("breathing".into(), s)
        }
        _ => {
            let mut s = vec![0.0; len(1.0)];
            add_floor(&mut s, -70.0, rng);
            ("short silence".into(), s)
        }
    }
}

pub const NON_SPEECH_KINDS: usize = 6;
