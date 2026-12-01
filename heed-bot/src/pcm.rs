//! The audio frames the page sends through the CDP binding.
//!
//! Each binding call carries one frame as base64: a little-endian `u32`
//! sequence number, then 16 kHz mono PCM16 samples, little-endian. A frame
//! is normally 100 ms (1600 samples). A frame lost on the way is replaced
//! with silence, so a frame's position always matches time in the call.

use anyhow::{anyhow, Result};
use base64::Engine;

pub const SAMPLE_RATE: u32 = 16_000;
/// Samples in one frame from the page: 100 ms.
pub const FRAME_SAMPLES: usize = SAMPLE_RATE as usize / 10;
/// A longer gap than this is the page restarting its counter, not loss.
const MAX_GAP_FRAMES: u32 = 50;

/// A frame as the page sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFrame {
    pub seq: u32,
    pub samples: Vec<i16>,
}

/// Decodes one binding payload.
pub fn decode(payload: &str) -> Result<RawFrame> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|e| anyhow!("audio frame isn't base64: {e}"))?;
    if bytes.len() < 4 || (bytes.len() - 4) % 2 != 0 {
        return Err(anyhow!("audio frame has {} bytes", bytes.len()));
    }
    let seq = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let samples = bytes[4..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect();
    Ok(RawFrame { seq, samples })
}

/// Encodes a frame the way the page does. For tests and tools.
pub fn encode(frame: &RawFrame) -> String {
    let mut bytes = Vec::with_capacity(4 + frame.samples.len() * 2);
    bytes.extend_from_slice(&frame.seq.to_le_bytes());
    for sample in &frame.samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Audio from the call, 16 kHz mono.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFrame {
    /// Where the frame starts, in samples from the start of capture.
    pub position: u64,
    pub samples: Vec<i16>,
}

impl AudioFrame {
    /// Where the frame starts, in milliseconds from the start of capture.
    pub fn start_ms(&self) -> u64 {
        self.position * 1000 / SAMPLE_RATE as u64
    }
}

/// Puts frames in order on one timeline: drops repeats and stale frames,
/// and fills short gaps with silence.
#[derive(Debug, Default)]
pub struct Assembler {
    next_seq: Option<u32>,
    position: u64,
    /// Samples of silence put in for lost frames.
    pub filled: u64,
}

impl Assembler {
    /// Samples on the timeline so far.
    pub fn position(&self) -> u64 {
        self.position
    }

    pub fn position_ms(&self) -> u64 {
        self.position * 1000 / SAMPLE_RATE as u64
    }

    /// Takes the next frame from the page; returns what goes on the
    /// timeline, silence first if frames were lost.
    pub fn push(&mut self, frame: RawFrame) -> Vec<AudioFrame> {
        let mut out = Vec::new();
        if let Some(expected) = self.next_seq {
            let gap = frame.seq.wrapping_sub(expected);
            let behind = expected.wrapping_sub(frame.seq);
            if gap > u32::MAX / 2 && behind <= MAX_GAP_FRAMES {
                // A repeat or a straggler: its time is already filled.
                return out;
            }
            // Further off either way is the page counting afresh (a reload).
            if gap > 0 && gap <= MAX_GAP_FRAMES {
                let silence = gap as usize * FRAME_SAMPLES;
                out.push(self.place(vec![0; silence]));
                self.filled += silence as u64;
            }
        }
        self.next_seq = Some(frame.seq.wrapping_add(1));
        if !frame.samples.is_empty() {
            out.push(self.place(frame.samples));
        }
        out
    }

    fn place(&mut self, samples: Vec<i16>) -> AudioFrame {
        let frame = AudioFrame {
            position: self.position,
            samples,
        };
        self.position += frame.samples.len() as u64;
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u32, value: i16) -> RawFrame {
        RawFrame {
            seq,
            samples: vec![value; FRAME_SAMPLES],
        }
    }

    #[test]
    fn round_trips_a_frame() {
        let sent = RawFrame {
            seq: 7,
            samples: vec![0, 1, -1, i16::MAX, i16::MIN],
        };
        assert_eq!(decode(&encode(&sent)).unwrap(), sent);
    }

    #[test]
    fn reads_the_pages_byte_order() {
        // seq 1, samples 0x0102 and -2, as the page's DataView writes them.
        let payload =
            base64::engine::general_purpose::STANDARD.encode([1, 0, 0, 0, 0x02, 0x01, 0xfe, 0xff]);
        let decoded = decode(&payload).unwrap();
        assert_eq!(decoded.seq, 1);
        assert_eq!(decoded.samples, vec![0x0102, -2]);
    }

    #[test]
    fn rejects_broken_payloads() {
        assert!(decode("not base64!").is_err());
        let odd = base64::engine::general_purpose::STANDARD.encode([0, 0, 0, 0, 1]);
        assert!(decode(&odd).is_err());
        assert!(decode("").is_err());
    }

    #[test]
    fn keeps_frames_on_one_timeline() {
        let mut timeline = Assembler::default();
        let first = timeline.push(frame(10, 1));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].position, 0);

        // Frames 11 and 12 were lost: 200 ms of silence goes in first.
        let next = timeline.push(frame(13, 2));
        assert_eq!(next.len(), 2);
        assert_eq!(next[0].samples, vec![0; 2 * FRAME_SAMPLES]);
        assert_eq!(next[1].position, 3 * FRAME_SAMPLES as u64);
        assert_eq!(next[1].start_ms(), 300);
        assert_eq!(timeline.filled, 2 * FRAME_SAMPLES as u64);

        // A repeat is dropped.
        assert!(timeline.push(frame(13, 2)).is_empty());
        assert!(timeline.push(frame(5, 2)).is_empty());
        assert_eq!(timeline.position_ms(), 400);
    }

    #[test]
    fn a_restarted_counter_is_not_a_gap() {
        let mut timeline = Assembler::default();
        timeline.push(frame(1000, 1));
        // The page reloaded and counts from 0 again: carry on from there.
        let restarted = timeline.push(frame(0, 1));
        assert_eq!(restarted.len(), 1);
        assert_eq!(restarted[0].position, FRAME_SAMPLES as u64);
        assert_eq!(timeline.push(frame(1, 1)).len(), 1);
        assert_eq!(timeline.filled, 0);
    }

    #[test]
    fn the_sequence_wraps() {
        let mut timeline = Assembler::default();
        timeline.push(frame(u32::MAX, 1));
        let next = timeline.push(frame(0, 1));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].position, FRAME_SAMPLES as u64);
    }
}
