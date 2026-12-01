//! Cuts the call's audio into chunks for transcription: about every
//! `target` of audio, at the quietest moment in the last few seconds before
//! it, so a cut rarely lands in the middle of a word.

use crate::pcm::{AudioFrame, FRAME_SAMPLES, SAMPLE_RATE};
use std::time::Duration;

/// A stretch of audio ready to transcribe.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    /// Where it starts, in samples from the start of capture.
    pub position: u64,
    pub samples: Vec<i16>,
}

impl Chunk {
    pub fn start_secs(&self) -> f64 {
        self.position as f64 / SAMPLE_RATE as f64
    }

    pub fn end_secs(&self) -> f64 {
        (self.position + self.samples.len() as u64) as f64 / SAMPLE_RATE as f64
    }

    /// Root mean square loudness, 0 to 1.
    pub fn rms(&self) -> f64 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let sum: f64 = self
            .samples
            .iter()
            .map(|s| (*s as f64 / 32768.0).powi(2))
            .sum();
        (sum / self.samples.len() as f64).sqrt()
    }

    /// Nobody said anything: not worth a transcription request.
    pub fn is_silent(&self) -> bool {
        self.rms() < 0.002
    }
}

pub struct Chunker {
    target: usize,
    search: usize,
    position: u64,
    buffer: Vec<i16>,
}

impl Chunker {
    /// Chunks of about `target`, cut within the `search` before it.
    pub fn new(target: Duration, search: Duration) -> Self {
        let samples = |d: Duration| (d.as_secs_f64() * SAMPLE_RATE as f64) as usize;
        let target = samples(target).max(FRAME_SAMPLES);
        Self {
            target,
            search: samples(search).min(target / 2),
            position: 0,
            buffer: Vec::new(),
        }
    }

    /// Takes a frame; returns a chunk once there's enough audio.
    pub fn push(&mut self, frame: &AudioFrame) -> Option<Chunk> {
        if self.buffer.is_empty() {
            self.position = frame.position;
        }
        self.buffer.extend_from_slice(&frame.samples);
        if self.buffer.len() < self.target {
            return None;
        }
        let cut = quietest_cut(&self.buffer[..self.target], self.search);
        let rest = self.buffer.split_off(cut);
        let chunk = Chunk {
            position: self.position,
            samples: std::mem::replace(&mut self.buffer, rest),
        };
        self.position += cut as u64;
        Some(chunk)
    }

    /// Whatever is left, at the end of the call.
    pub fn finish(&mut self) -> Option<Chunk> {
        if self.buffer.is_empty() {
            return None;
        }
        let chunk = Chunk {
            position: self.position,
            samples: std::mem::take(&mut self.buffer),
        };
        self.position += chunk.samples.len() as u64;
        Some(chunk)
    }
}

/// Where to cut `samples`: the start of the quietest 100 ms window in its
/// last `search` samples, or its end.
fn quietest_cut(samples: &[i16], search: usize) -> usize {
    let window = FRAME_SAMPLES;
    let len = samples.len();
    if search < window || len < search {
        return len;
    }
    let energy = |at: usize| -> u64 {
        samples[at..at + window]
            .iter()
            .map(|s| (*s as i64 * *s as i64) as u64)
            .sum()
    };
    let step = window / 4;
    (len - search..=len - window)
        .step_by(step)
        .min_by_key(|at| energy(*at))
        .map(|at| at + window / 2)
        .unwrap_or(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(samples: &[i16]) -> Vec<AudioFrame> {
        samples
            .chunks(FRAME_SAMPLES)
            .enumerate()
            .map(|(i, chunk)| AudioFrame {
                position: (i * FRAME_SAMPLES) as u64,
                samples: chunk.to_vec(),
            })
            .collect()
    }

    #[test]
    fn cuts_at_the_pause_before_the_target() {
        // 10 s of "speech" with a pause from 8.5 s to 8.7 s.
        let mut audio = vec![8000i16; 10 * 16_000];
        audio[136_000..139_200].fill(0);
        let mut chunker = Chunker::new(Duration::from_secs(10), Duration::from_secs(3));
        let chunks: Vec<Chunk> = frames(&audio)
            .iter()
            .filter_map(|f| chunker.push(f))
            .collect();
        assert_eq!(chunks.len(), 1);
        let cut = chunks[0].samples.len();
        assert!((136_000..=139_200).contains(&cut), "cut at {cut}");
        assert_eq!(chunks[0].position, 0);

        let rest = chunker.finish().unwrap();
        assert_eq!(rest.position, cut as u64);
        assert_eq!(cut + rest.samples.len(), audio.len());
        assert!(chunker.finish().is_none());
    }

    #[test]
    fn chunks_follow_on_without_gaps() {
        let audio: Vec<i16> = (0..40 * 16_000).map(|i| ((i % 50) * 100) as i16).collect();
        let mut chunker = Chunker::new(Duration::from_secs(15), Duration::from_secs(3));
        let mut chunks: Vec<Chunk> = frames(&audio)
            .iter()
            .filter_map(|f| chunker.push(f))
            .collect();
        chunks.extend(chunker.finish());
        let mut next = 0u64;
        for chunk in &chunks {
            assert_eq!(chunk.position, next);
            assert!(chunk.samples.len() <= 15 * 16_000);
            next += chunk.samples.len() as u64;
        }
        assert_eq!(next, audio.len() as u64);
    }

    #[test]
    fn knows_silence() {
        let quiet = Chunk {
            position: 0,
            samples: vec![3; 16_000],
        };
        assert!(quiet.is_silent());
        let loud = Chunk {
            position: 16_000,
            samples: vec![4000; 16_000],
        };
        assert!(!loud.is_silent());
        assert_eq!(loud.start_secs(), 1.0);
        assert_eq!(loud.end_secs(), 2.0);
    }
}
