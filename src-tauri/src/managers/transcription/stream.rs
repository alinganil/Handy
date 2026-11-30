//! Streams a recording through background transcription a window at a time,
//! so memory follows the window, not the length of the recording. A meeting
//! of two hours would otherwise be held whole, at about 460 MB per copy.

use anyhow::{anyhow, Result};
use hound::WavReader;
use log::warn;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::audio_toolkit::audio::SpeechLevel;
use crate::audio_toolkit::chunking::Chunker;

const RATE: usize = 16_000;

/// Audio read from the source at a time. The first chunk is transcribed
/// without scoring the whole file first, and cuts match the whole-file plan
/// (a rare short blip at a feed boundary can nudge one within its pause).
pub(super) const FEED_SAMPLES: usize = 60 * RATE;

/// Once pauses can't be found (the VAD failed), the rest is cut into fixed
/// windows that overlap, so no word is lost at a cut.
const WINDOW_SAMPLES: usize = 30 * RATE;
const OVERLAP_SAMPLES: usize = RATE;

/// Most words two windows can share: about a second of fast speech.
const MAX_OVERLAP_WORDS: usize = 8;

/// 16 kHz mono audio read in order, a piece at a time.
pub trait SampleSource {
    /// Every sample in the source.
    fn len(&self) -> usize;
    /// Moves to sample `at`; the next read starts there.
    fn seek(&mut self, at: usize) -> Result<()>;
    /// Up to `max` samples from the current position; empty at the end.
    fn read(&mut self, max: usize) -> Result<Vec<f32>>;
}

/// A 16-bit PCM WAV file, as every recording Heed keeps is saved.
pub struct WavSource {
    reader: WavReader<BufReader<File>>,
    len: usize,
}

impl WavSource {
    pub fn open(path: &Path) -> Result<Self> {
        let reader = WavReader::open(path)?;
        let len = reader.len() as usize;
        Ok(Self { reader, len })
    }
}

impl SampleSource for WavSource {
    fn len(&self) -> usize {
        self.len
    }

    fn seek(&mut self, at: usize) -> Result<()> {
        let at = u32::try_from(at).map_err(|_| anyhow!("Seek past the end of the recording"))?;
        self.reader.seek(at)?;
        Ok(())
    }

    fn read(&mut self, max: usize) -> Result<Vec<f32>> {
        Ok(self
            .reader
            .samples::<i16>()
            .take(max)
            .map(|s| s.map(|v| v as f32 / i16::MAX as f32))
            .collect::<Result<_, _>>()?)
    }
}

/// Reads the whole source once for the gain that brings its speech up to
/// level, keeping only the first `head` samples (language detection's).
pub(super) fn measure(source: &mut dyn SampleSource, head: usize) -> Result<(f32, Vec<f32>)> {
    source.seek(0)?;
    let mut level = SpeechLevel::default();
    let mut kept = Vec::new();
    loop {
        let piece = source.read(FEED_SAMPLES)?;
        if piece.is_empty() {
            break;
        }
        level.push(&piece);
        let room = head.saturating_sub(kept.len()).min(piece.len());
        kept.extend_from_slice(&piece[..room]);
    }
    let gain = level.gain();
    scale(&mut kept, gain);
    Ok((gain, kept))
}

fn scale(audio: &mut [f32], gain: f32) {
    if gain != 1.0 {
        for sample in audio.iter_mut() {
            *sample *= gain;
        }
    }
}

/// A transcribed chunk, in samples of the whole recording. Kept as it
/// finishes, so a transcription cut short resumes after it.
#[derive(Clone, Debug, PartialEq)]
pub struct DoneChunk {
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// What the model detected, if it reported a language.
    pub language: Option<String>,
}

/// The chunks a resume can build on: from the start of the audio, in order,
/// each starting no later than the one before ended. Anything after a gap,
/// or past the end of the audio, is dropped.
pub fn resumable(mut chunks: Vec<DoneChunk>, total: usize) -> Vec<DoneChunk> {
    chunks.sort_by_key(|c| c.start);
    let mut end = 0;
    let keep = chunks
        .iter()
        .take_while(|c| {
            let follows = c.start <= end && c.end > end && c.end <= total;
            if follows {
                end = c.end;
            }
            follows
        })
        .count();
    chunks.truncate(keep);
    chunks
}

/// Audio to decode, starting at `start` in the whole recording.
pub(super) struct Chunk {
    pub start: usize,
    pub audio: Vec<f32>,
}

enum Cutter {
    /// Cut at pauses.
    Pauses(Chunker),
    /// Pause detection failed: fixed windows that overlap.
    Windows(Windows),
}

/// Reads a source a feed at a time and cuts it into chunks to decode.
pub(super) struct ChunkStream<'a> {
    source: &'a mut dyn SampleSource,
    gain: f32,
    cutter: Cutter,
    /// Where the next chunk the chunker hands back starts.
    next_start: usize,
}

impl<'a> ChunkStream<'a> {
    /// Streams `source` from sample `from`, scaled by `gain`.
    pub fn new(
        source: &'a mut dyn SampleSource,
        gain: f32,
        from: usize,
        chunker: Chunker,
    ) -> Result<Self> {
        source.seek(from)?;
        Ok(Self {
            source,
            gain,
            cutter: Cutter::Pauses(chunker),
            next_start: from,
        })
    }

    /// Reads the next feed. Returns the chunks it made certain, in order, and
    /// whether the source has ended (its last chunks are then included).
    pub fn feed(&mut self) -> Result<(Vec<Chunk>, bool)> {
        let mut pcm = self.source.read(FEED_SAMPLES)?;
        let last = pcm.is_empty();
        scale(&mut pcm, self.gain);

        let chunks = match &mut self.cutter {
            Cutter::Pauses(chunker) => {
                let cut = if last {
                    chunker.finish()
                } else {
                    chunker.push(pcm)
                };
                let mut chunks: Vec<Chunk> = cut
                    .into_iter()
                    .map(|audio| {
                        let start = self.next_start;
                        self.next_start += audio.len();
                        Chunk { start, audio }
                    })
                    .collect();
                if !last && !chunker.is_cutting() {
                    chunks.extend(self.switch_to_windows());
                }
                chunks
            }
            Cutter::Windows(windows) if last => windows.finish(),
            Cutter::Windows(windows) => windows.push(&pcm),
        };
        Ok((chunks, last))
    }

    /// Hands what the chunker holds to fixed windows.
    fn switch_to_windows(&mut self) -> Vec<Chunk> {
        warn!("Cutting the rest of the recording into fixed windows");
        let placeholder = Cutter::Windows(Windows::new(self.next_start));
        let Cutter::Pauses(chunker) = std::mem::replace(&mut self.cutter, placeholder) else {
            return Vec::new();
        };
        let pending = chunker.into_pending();
        match &mut self.cutter {
            Cutter::Windows(windows) => windows.push(&pending),
            Cutter::Pauses(_) => Vec::new(),
        }
    }

    /// Samples held between feeds.
    #[cfg(test)]
    fn held(&self) -> usize {
        match &self.cutter {
            Cutter::Pauses(chunker) => chunker.pending(),
            Cutter::Windows(windows) => windows.buf.len(),
        }
    }
}

/// Fixed windows, each starting a second before the last one ended.
struct Windows {
    buf: Vec<f32>,
    /// Where `buf` starts in the whole recording.
    start: usize,
    /// The front of `buf` is already in a window.
    started: bool,
}

impl Windows {
    fn new(start: usize) -> Self {
        Self {
            buf: Vec::new(),
            start,
            started: false,
        }
    }

    fn push(&mut self, pcm: &[f32]) -> Vec<Chunk> {
        self.buf.extend_from_slice(pcm);
        let mut chunks = Vec::new();
        while self.buf.len() >= WINDOW_SAMPLES {
            chunks.push(Chunk {
                start: self.start,
                audio: self.buf[..WINDOW_SAMPLES].to_vec(),
            });
            let step = WINDOW_SAMPLES - OVERLAP_SAMPLES;
            self.buf.drain(..step);
            self.start += step;
            self.started = true;
        }
        chunks
    }

    fn finish(&mut self) -> Vec<Chunk> {
        let already = if self.started { OVERLAP_SAMPLES } else { 0 };
        if self.buf.len() <= already {
            return Vec::new();
        }
        vec![Chunk {
            start: self.start,
            audio: std::mem::take(&mut self.buf),
        }]
    }
}

/// One paragraph per chunk, in order, with its detected language. Where two
/// windows overlap, the words both transcribed are kept once.
pub(super) fn paragraphs(chunks: &[DoneChunk]) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::with_capacity(chunks.len());
    let mut prev_end = 0;
    for chunk in chunks {
        let overlaps = chunk.start < prev_end;
        prev_end = chunk.end;
        match out.last_mut() {
            Some((prev, _)) if overlaps => {
                let (kept, rest) = stitch(prev, &chunk.text);
                let (keep, rest) = (kept.len(), rest.to_string());
                prev.truncate(keep);
                out.push((rest, chunk.language.clone()));
            }
            _ => out.push((chunk.text.clone(), chunk.language.clone())),
        }
    }
    out
}

/// Removes what two overlapping windows both transcribed: `prev` keeps the
/// shared words and `next` loses them. Either side may also hold a word the
/// cut garbled (the end of `prev`, the start of `next`), which goes too.
/// Words compare without case or punctuation. Text in scripts written without
/// spaces has no words to match and comes back whole.
pub(super) fn stitch<'p, 'n>(prev: &'p str, next: &'n str) -> (&'p str, &'n str) {
    let prev_words = words(prev);
    let next_words = words(next);
    // (shared words, garbled words skipped, trailing skipped in prev, leading skipped in next)
    let mut best: Option<(usize, usize, usize, usize)> = None;
    for skip_prev in 0..=1 {
        for skip_next in 0..=1 {
            let most = MAX_OVERLAP_WORDS
                .min(prev_words.len().saturating_sub(skip_prev))
                .min(next_words.len().saturating_sub(skip_next));
            let Some(shared) = (1..=most).rev().find(|&k| {
                let tail_end = prev_words.len() - skip_prev;
                let tail = &prev_words[tail_end - k..tail_end];
                let head = &next_words[skip_next..skip_next + k];
                tail.iter()
                    .zip(head)
                    .all(|(a, b)| !a.key.is_empty() && a.key == b.key)
            }) else {
                continue;
            };
            let skipped = skip_prev + skip_next;
            if best.is_none_or(|(k, s, _, _)| shared > k || (shared == k && skipped < s)) {
                best = Some((shared, skipped, skip_prev, skip_next));
            }
        }
    }
    let Some((shared, _, skip_prev, skip_next)) = best else {
        return (prev, next);
    };
    let kept = match skip_prev {
        0 => prev,
        _ => prev[..prev_words[prev_words.len() - skip_prev - 1].end].trim_end(),
    };
    let rest = next_words
        .get(skip_next + shared)
        .map_or("", |word| &next[word.start..]);
    (kept, rest)
}

struct Word {
    start: usize,
    end: usize,
    /// Lowercase letters and digits only.
    key: String,
}

fn words(text: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut start = None;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                let word = &text[s..i];
                words.push(Word {
                    start: s,
                    end: i,
                    key: word
                        .chars()
                        .filter(|c| c.is_alphanumeric())
                        .flat_map(char::to_lowercase)
                        .collect(),
                });
                start = None;
            }
            _ => {}
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_toolkit::vad::{SpeechScorer, VadFrame, VoiceActivityDetector};

    const FRAME: usize = 512;

    #[test]
    fn stitching_drops_words_repeated_at_the_edge() {
        assert_eq!(
            stitch("the quick brown fox", "brown fox jumps over"),
            ("the quick brown fox", "jumps over")
        );
        assert_eq!(
            stitch("We should ship it.", "Ship it, then test."),
            ("We should ship it.", "then test.")
        );
    }

    #[test]
    fn stitching_drops_a_word_the_cut_garbled() {
        // The end of the first window cut "brown" short.
        assert_eq!(
            stitch("the quick bro", "quick brown fox"),
            ("the quick", "brown fox")
        );
        // The second window started inside "brown".
        assert_eq!(
            stitch("the quick brown fox", "own fox jumps"),
            ("the quick brown fox", "jumps")
        );
    }

    #[test]
    fn stitching_leaves_text_that_does_not_overlap() {
        assert_eq!(
            stitch("hello there", "general kenobi"),
            ("hello there", "general kenobi")
        );
        assert_eq!(stitch("", "anything"), ("", "anything"));
        assert_eq!(stitch("all of it", "all of it"), ("all of it", ""));
    }

    #[test]
    fn paragraphs_stitch_only_overlapping_chunks() {
        let chunk = |start, end, text: &str| DoneChunk {
            start,
            end,
            text: text.into(),
            language: None,
        };
        let texts: Vec<String> = paragraphs(&[
            chunk(0, 30, "one two three"),
            chunk(30, 60, "three four"),
            chunk(59, 90, "four five six"),
        ])
        .into_iter()
        .map(|(text, _)| text)
        .collect();
        // Back to back at 30: a pause cut, nothing repeated. Overlap at 59.
        assert_eq!(texts, vec!["one two three", "three four", "five six"]);
    }

    #[test]
    fn resume_keeps_the_chunks_that_follow_on_from_the_start() {
        let chunk = |start, end| DoneChunk {
            start,
            end,
            text: format!("{start}-{end}"),
            language: None,
        };
        let saved = vec![chunk(40, 70), chunk(0, 40), chunk(69, 99), chunk(120, 150)];
        let kept = resumable(saved, 200);
        assert_eq!(
            kept.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(),
            vec![(0, 40), (40, 70), (69, 99)]
        );
        // A recording that is shorter than the chunks isn't this one.
        assert!(resumable(vec![chunk(0, 40)], 30).is_empty());
        assert!(resumable(vec![chunk(10, 40)], 100).is_empty());
    }

    /// Audio made up as it is read: each frame's samples hold its speech
    /// probability, with a second's pause every 25 s.
    struct Generated {
        len: usize,
        pos: usize,
        /// The largest read asked for.
        largest_read: usize,
    }

    impl Generated {
        fn new(seconds: usize) -> Self {
            Self {
                len: seconds * RATE,
                pos: 0,
                largest_read: 0,
            }
        }

        fn sample(at: usize) -> f32 {
            let second = at / RATE;
            if second % 25 == 24 {
                0.0
            } else {
                0.9
            }
        }
    }

    impl SampleSource for Generated {
        fn len(&self) -> usize {
            self.len
        }

        fn seek(&mut self, at: usize) -> Result<()> {
            self.pos = at.min(self.len);
            Ok(())
        }

        fn read(&mut self, max: usize) -> Result<Vec<f32>> {
            self.largest_read = self.largest_read.max(max);
            let end = (self.pos + max).min(self.len);
            let out = (self.pos..end).map(Self::sample).collect();
            self.pos = end;
            Ok(out)
        }
    }

    /// Scores a frame by its first sample; fails from the `fail_from`th call.
    struct Scripted {
        calls: usize,
        fail_from: Option<usize>,
    }

    impl VoiceActivityDetector for Scripted {
        fn push_frame<'a>(&'a mut self, _frame: &'a [f32]) -> Result<VadFrame<'a>> {
            unreachable!("chunking only scores")
        }

        fn frame_samples(&self) -> usize {
            FRAME
        }
    }

    impl SpeechScorer for Scripted {
        fn score(&mut self, frames: &[f32]) -> Result<Vec<f32>> {
            self.calls += 1;
            if self.fail_from.is_some_and(|from| self.calls > from) {
                anyhow::bail!("scripted VAD failure");
            }
            Ok(frames.chunks(FRAME).map(|frame| frame[0]).collect())
        }
    }

    fn chunker(fail_from: Option<usize>) -> Chunker {
        Chunker::new(Box::new(move || {
            Ok(Box::new(Scripted {
                calls: 0,
                fail_from,
            }) as Box<dyn SpeechScorer>)
        }))
    }

    /// Streams the source and checks what it holds after every feed. Returns
    /// each chunk's start and length.
    fn stream(
        source: &mut Generated,
        from: usize,
        chunker: Chunker,
        bound: usize,
    ) -> Vec<(usize, usize)> {
        let mut stream = ChunkStream::new(source, 1.0, from, chunker).unwrap();
        let mut chunks = Vec::new();
        loop {
            let (cut, last) = stream.feed().unwrap();
            assert!(
                stream.held() <= bound,
                "held {:.1}s",
                stream.held() as f64 / RATE as f64
            );
            chunks.extend(cut.into_iter().map(|c| (c.start, c.audio.len())));
            if last {
                return chunks;
            }
        }
    }

    /// The 45 s the chunker waits on before it cuts, a feed, and one more
    /// feed when the last one ended inside a pause.
    const HELD_AT_MOST: usize = 2 * FEED_SAMPLES + 46 * RATE;

    #[test]
    fn a_long_recording_is_read_a_feed_at_a_time() {
        // Half an hour, never held whole.
        let mut source = Generated::new(30 * 60);
        let chunks = stream(&mut source, 0, chunker(None), HELD_AT_MOST);

        assert_eq!(source.largest_read, FEED_SAMPLES);
        assert!(chunks.iter().all(|&(_, len)| len <= 40 * RATE));
        // Back to back and covering everything.
        let mut at = 0;
        for &(start, len) in &chunks {
            assert_eq!(start, at);
            at += len;
        }
        assert_eq!(at, source.len());
    }

    #[test]
    fn a_resumed_stream_starts_where_the_saved_chunks_end() {
        let mut source = Generated::new(10 * 60);
        let from = 4 * 60 * RATE + 123;
        let chunks = stream(&mut source, from, chunker(None), HELD_AT_MOST);
        assert_eq!(chunks.first().map(|c| c.0), Some(from));
        let covered: usize = chunks.iter().map(|c| c.1).sum();
        assert_eq!(from + covered, source.len());
    }

    #[test]
    fn a_vad_failure_falls_back_to_overlapping_windows() {
        let mut source = Generated::new(5 * 60);
        // Fails on the second scoring: the chunker would otherwise hold the
        // rest of the recording as one chunk.
        let chunks = stream(
            &mut source,
            0,
            chunker(Some(1)),
            FEED_SAMPLES + WINDOW_SAMPLES,
        );

        let windows: Vec<_> = chunks.iter().filter(|c| c.1 == WINDOW_SAMPLES).collect();
        assert!(windows.len() >= 5, "{chunks:?}");
        for pair in chunks.windows(2) {
            let (start, len) = pair[0];
            let next = pair[1].0;
            assert!(next == start + len || next == start + len - OVERLAP_SAMPLES);
        }
        let (start, len) = *chunks.last().unwrap();
        assert_eq!(start + len, source.len());
    }

    #[test]
    fn measuring_keeps_only_the_head() {
        let mut source = Generated::new(3 * 60);
        let (gain, head) = measure(&mut source, 10 * RATE).unwrap();
        assert_eq!(head.len(), 10 * RATE);
        assert_eq!(gain, 1.0);
        assert_eq!(source.largest_read, FEED_SAMPLES);
    }

    #[test]
    fn wav_source_reads_and_seeks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let samples: Vec<f32> = (0..1000).map(|i| (i % 100) as f32 / 200.0).collect();
        crate::audio_toolkit::save_wav_file(&path, &samples).unwrap();

        let mut source = WavSource::open(&path).unwrap();
        assert_eq!(source.len(), 1000);
        assert_eq!(source.read(300).unwrap().len(), 300);
        source.seek(950).unwrap();
        let rest = source.read(300).unwrap();
        assert_eq!(rest.len(), 50);
        assert!((rest[0] - samples[950]).abs() < 1e-3);
        assert!(source.read(10).unwrap().is_empty());
    }
}
