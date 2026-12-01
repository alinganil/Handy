//! Stream latency benchmark: how long a streaming model takes, after the key
//! is released, to finish dictations of different lengths. Short dictations
//! are the case that matters: the stream has decoded little or nothing of
//! them by then.
//!
//! Ignored by default. Run with
//! `cargo test --lib accuracy::bench::latency -- --ignored --nocapture`.
//! Environment:
//! - `HEED_LATENCY_MODEL`: the streaming model (default: Parakeet Unified EN
//!   from the Hugging Face cache)
//! - `HEED_LATENCY_WAV`: a 16 kHz mono speech recording to cut clips from
//!   (default: the accuracy corpus's US clips, joined)
//! - `HEED_LATENCY_THREADS`: CPU threads for the session (default: the
//!   library's)
//! - `HEED_LATENCY_IDLE_S`: also time a short dictation after the model sat
//!   idle this long, with and without the warm-up dictation does at record
//!   start

use std::path::{Path, PathBuf};
use std::time::Instant;

use transcribe_cpp::{Model, ModelOptions, RunOptions, Session, SessionOptions, StreamOptions};

use crate::engine_supervisor::warm_up;

const RATE: usize = 16_000;
/// What the recorder hands the stream at a time (its delivery chunk).
const FEED: usize = 512;

fn model_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("HEED_LATENCY_MODEL") {
        return Some(PathBuf::from(path));
    }
    let snapshots = PathBuf::from(std::env::var_os("HOME")?).join(
        ".cache/huggingface/hub/models--handy-computer--parakeet-unified-en-0.6b-gguf/snapshots",
    );
    std::fs::read_dir(snapshots)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join("parakeet-unified-en-0.6b-Q8_0.gguf"))
        .find(|path| path.exists())
}

/// At least `min_samples` of speech to cut clips from.
fn speech(min_samples: usize) -> Option<Vec<f32>> {
    if let Ok(path) = std::env::var("HEED_LATENCY_WAV") {
        return Some(read_wav(Path::new(&path)));
    }
    let clips = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/accuracy/clips/us");
    let mut wavs: Vec<PathBuf> = std::fs::read_dir(clips)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
        .collect();
    wavs.sort();
    let mut speech = Vec::new();
    for wav in wavs {
        if speech.len() >= min_samples {
            break;
        }
        speech.extend(read_wav(&wav));
    }
    (!speech.is_empty()).then_some(speech)
}

fn read_wav(path: &Path) -> Vec<f32> {
    let mut reader = hound::WavReader::open(path).expect("open wav");
    let spec = reader.spec();
    assert_eq!(spec.sample_rate as usize, RATE, "expects 16 kHz audio");
    assert_eq!(spec.channels, 1, "expects mono audio");
    reader
        .samples::<i16>()
        .map(|s| s.expect("sample") as f32 / i16::MAX as f32)
        .collect()
}

/// Streams `audio` as the recorder would and returns the milliseconds spent
/// feeding (while recording) and finalizing (after the key is released), and
/// the text.
fn stream_once(session: &mut Session, audio: &[f32], options: &RunOptions) -> (f64, f64, String) {
    let mut stream = session
        .stream(options, &StreamOptions::default())
        .expect("stream");
    let started = Instant::now();
    for piece in audio.chunks(FEED) {
        stream.feed(piece).expect("feed");
    }
    let fed = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    stream.finalize().expect("finalize");
    let finalized = started.elapsed().as_secs_f64() * 1000.0;
    (fed, finalized, stream.text().full)
}

#[test]
#[ignore = "needs a streaming model on disk; run by hand"]
fn latency() {
    let Some(model_path) = model_path() else {
        eprintln!("No streaming model found; set HEED_LATENCY_MODEL");
        return;
    };
    let Some(speech) = speech(12 * RATE) else {
        eprintln!("No speech found; run tests/accuracy/generate_clips.sh or set HEED_LATENCY_WAV");
        return;
    };
    let options = RunOptions {
        language: Some("en".to_string()),
        ..Default::default()
    };

    let started = Instant::now();
    let model = Model::load_with(&model_path, &ModelOptions::default()).expect("load model");
    let n_threads = std::env::var("HEED_LATENCY_THREADS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut session = model
        .session_with(&SessionOptions {
            n_threads,
            ..Default::default()
        })
        .expect("session");
    println!(
        "loaded {} in {:.0} ms",
        model_path.display(),
        started.elapsed().as_secs_f64() * 1000.0
    );

    // The second round warms up before each stream, as dictation does; the
    // warm-up must not change what the stream decodes.
    let lengths_ms = [800, 1_200, 1_400, 1_900, 2_600, 3_700, 6_000, 10_000];
    let mut texts = Vec::new();
    for round in 0..2 {
        for (i, &ms) in lengths_ms.iter().enumerate() {
            let n = (ms * RATE / 1000).min(speech.len());
            if round == 1 {
                warm_up(&mut session, &options);
            }
            let (fed, finalized, text) = stream_once(&mut session, &speech[..n], &options);
            println!(
                "round {round} {:>5} ms clip: feeds {:>6.0} ms, finalize {:>6.0} ms, {} chars",
                n * 1000 / RATE,
                fed,
                finalized,
                text.len()
            );
            if round == 0 {
                texts.push(text);
            } else {
                assert_eq!(text, texts[i], "the warm-up changed the transcript");
            }
        }
    }

    let Some(idle_s) = std::env::var("HEED_LATENCY_IDLE_S")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return;
    };
    let short = &speech[..(1_400 * RATE / 1000).min(speech.len())];
    for round in 0..2 {
        std::thread::sleep(std::time::Duration::from_secs(idle_s));
        let faults = major_faults();
        let (_, finalized, _) = stream_once(&mut session, short, &options);
        println!(
            "round {round} after {idle_s} s idle, cold: finalize {finalized:>6.0} ms, {} page-ins",
            major_faults() - faults
        );

        std::thread::sleep(std::time::Duration::from_secs(idle_s));
        let faults = major_faults();
        let started = Instant::now();
        warm_up(&mut session, &options);
        let warmed = started.elapsed().as_secs_f64() * 1000.0;
        let (_, finalized, _) = stream_once(&mut session, short, &options);
        println!(
            "round {round} after {idle_s} s idle, warmed in {warmed:.0} ms: finalize {finalized:>6.0} ms, {} page-ins",
            major_faults() - faults
        );
    }
}

/// Page faults that read from disk or the compressor, so far.
fn major_faults() -> i64 {
    // SAFETY: getrusage only writes the struct it is given.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage.ru_majflt as i64
    }
}
