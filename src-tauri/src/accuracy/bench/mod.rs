//! Dictation accuracy benchmark: TTS clips under recording conditions, run
//! through the same VAD, level, decode and post-processing steps dictation
//! uses, scored for WER and entity accuracy.
//!
//! Ignored by default. `tests/accuracy/run.sh` renders the clips and runs it.
//! Environment:
//! - `HEED_BENCH_MODELS`: `name=path.gguf,...` (default: the models found on disk)
//! - `HEED_BENCH_VARIANTS`: variant names, see [`Variant::named`] (default `base,vocab`)
//! - `HEED_BENCH_CLIPS`, `HEED_BENCH_OUT`: clip and result directories
//! - `HEED_BENCH_QUICK=1`: one voice per condition
//! - `HEED_BENCH_CONDITIONS`: only these conditions (`clean,noise10,...`)
//! - `HEED_BENCH_SENTENCES`: only sentences whose id starts with these

mod audio;
mod frontend;
mod latency;
mod metrics;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use transcribe_cpp::{
    Feature, Model, ModelOptions, RunExtension, RunOptions, Session, StreamOptions,
    WhisperRunOptions,
};

use crate::accuracy::Stages;
use crate::audio_toolkit::vad::{
    frames_for_duration_ms, SileroVad, SmoothedVad, VadFrame, VoiceActivityDetector,
    VAD_OFFLINE_HANGOVER_MS, VAD_ONSET_MS, VAD_PREFILL_MS, VAD_STREAMING_HANGOVER_MS,
};
use crate::audio_toolkit::OutputLanguageEvidence;
use audio::Rng;

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

struct Sentence {
    id: String,
    tags: Vec<String>,
    reference: String,
    entities: Vec<Vec<String>>,
}

struct Clip {
    sentence: Option<usize>,
    condition: &'static str,
    voice: String,
    samples: Vec<f32>,
    /// Non-speech clips: what they simulate.
    label: String,
}

/// One way of running the pipeline. Fields default to what dictation does
/// today.
#[derive(Clone, Debug)]
struct Variant {
    name: String,
    /// Custom words go to the model and to fuzzy correction.
    vocabulary: bool,
    /// Send only the newest this-many custom words to the model.
    prompt_limit: Option<usize>,
    /// Decode in batch even when the model streams during dictation.
    force_batch: bool,
    /// Scales the fuzzy-correction threshold (1.0 = the app's default).
    correction_scale: f64,
    whisper: Option<WhisperRunOptions>,
    /// Front end applied to the recording before VAD.
    highpass: bool,
    denoise: bool,
    /// Post-processing stages; all off is the app before this work.
    stages: Stages,
    /// Fuzzy correction uses the full threshold when the model never saw the
    /// custom words (a stream ignores them).
    honest_prompt: bool,
}

impl Variant {
    /// The part of the name that changes decoding; post-processing-only
    /// variants are rescored from this run's raw output.
    fn decode_name(&self) -> String {
        self.name
            .split('+')
            .filter(|p| !POST_PARTS.contains(p))
            .collect::<Vec<_>>()
            .join("+")
    }
}

const POST_PARTS: &[&str] = &["protect", "itn", "honest", "new"];

impl Variant {
    fn named(name: &str) -> Self {
        let mut v = Variant {
            name: name.to_string(),
            vocabulary: false,
            force_batch: false,
            correction_scale: 1.0,
            prompt_limit: None,
            whisper: None,
            stages: Stages {
                protect_common_words: false,
                itn: false,
            },
            honest_prompt: false,
            highpass: false,
            denoise: false,
        };
        for part in name.split('+') {
            match part {
                "base" => {}
                "vocab" => v.vocabulary = true,
                p if p.starts_with("prompt") => {
                    v.prompt_limit = Some(p[6..].parse().expect("promptN"));
                }
                "batch" => v.force_batch = true,
                "hpf" => v.highpass = true,
                "denoise" => v.denoise = true,
                "protect" => v.stages.protect_common_words = true,
                "itn" => v.stages.itn = true,
                "honest" => v.honest_prompt = true,
                "new" => {
                    v.stages = Stages::default();
                    v.honest_prompt = true;
                }
                p if p.starts_with("corr") => {
                    v.correction_scale = p[4..].parse().expect("corrN.N");
                }
                p if p.starts_with("temp0") => {
                    v.whisper
                        .get_or_insert_with(Default::default)
                        .temperature_inc = Some(0.0);
                }
                other => panic!("unknown variant part '{other}'"),
            }
        }
        v
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Record {
    model: String,
    variant: String,
    sentence: String,
    tags: Vec<String>,
    condition: String,
    voice: String,
    reference: String,
    hypothesis: String,
    raw: String,
    edits: usize,
    ref_words: usize,
    entities: Vec<(String, bool, bool)>,
    /// Felt latency: stream finalize or batch run, after key release.
    decode_ms: f64,
    /// The text came from a stream, which ignores custom words.
    #[serde(default)]
    streamed: bool,
    post_ms: f64,
    audio_secs: f64,
}

fn env_path(key: &str, default: &str) -> PathBuf {
    std::env::var(key)
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(MANIFEST).join(default))
}

fn load_corpus() -> (Vec<Sentence>, Vec<String>) {
    let dir = Path::new(MANIFEST).join("tests/accuracy");
    let corpus = fs::read_to_string(dir.join("corpus.tsv")).expect("corpus.tsv");
    let sentences = corpus
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            Sentence {
                id: cols[0].to_string(),
                tags: cols[1].split(',').map(str::to_string).collect(),
                reference: cols[2].to_string(),
                entities: cols
                    .get(4)
                    .map(|e| {
                        e.split(';')
                            .filter(|e| !e.trim().is_empty())
                            .map(|e| e.split('|').map(str::to_string).collect())
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();
    let vocabulary = fs::read_to_string(dir.join("vocabulary.txt"))
        .expect("vocabulary.txt")
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.trim().to_string())
        .collect();
    (sentences, vocabulary)
}

/// `HEED_BENCH_SENTENCES`: only sentences whose id starts with one of these.
fn sentence_wanted(id: &str) -> bool {
    std::env::var("HEED_BENCH_SENTENCES")
        .map(|prefixes| prefixes.split(',').any(|p| id.starts_with(p)))
        .unwrap_or(true)
}

/// Every clip of the benchmark, conditions applied, in a fixed order.
fn build_clips(sentences: &[Sentence], dir: &Path, quick: bool) -> Vec<Clip> {
    let read = |voice: &str, id: &str| -> Vec<f32> {
        let path = dir.join(voice).join(format!("{id}.wav"));
        crate::audio_toolkit::read_wav_samples(&path).unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run tests/accuracy/generate_clips.sh)",
                path.display()
            )
        })
    };
    let pick = |voices: &'static [&'static str]| -> &'static [&'static str] {
        if quick {
            &voices[..1]
        } else {
            voices
        }
    };
    let mut clips = Vec::new();
    let mut rng = Rng::new(7);
    // condition, voices, transform
    type Transform = fn(&mut Vec<f32>, &mut Rng, &[&[f32]]);
    let conditions: [(&'static str, &'static [&'static str], Transform); 8] = [
        ("clean", &["us", "gb", "in", "au", "ie", "za"], |_, _, _| {}),
        ("nonnative", &["hi", "de"], |_, _, _| {}),
        ("fast", &["us_fast", "gb_fast"], |_, _, _| {}),
        ("mumble", &["in_230", "ie_230"], |s, _, _| {
            audio::Biquad::lowpass(2500.0).run(s);
            audio::set_speech_level(s, -42.0);
        }),
        ("noise20", &["us", "za", "in"], |s, rng, others| {
            let noise = audio::babble(s.len(), others, rng);
            audio::mix_at_snr(s, &noise, 20.0);
        }),
        ("noise10", &["us", "za", "in"], |s, rng, others| {
            let noise = audio::babble(s.len(), others, rng);
            audio::mix_at_snr(s, &noise, 10.0);
        }),
        ("low", &["au"], |s, _, _| audio::set_speech_level(s, -48.0)),
        ("lowfast", &["gb_fast"], |s, _, _| {
            audio::set_speech_level(s, -45.0)
        }),
    ];
    let only: Option<Vec<String>> = std::env::var("HEED_BENCH_CONDITIONS")
        .ok()
        .map(|c| c.split(',').map(str::to_string).collect());
    let wanted = |c: &str| only.as_ref().is_none_or(|o| o.iter().any(|w| w == c));
    for (condition, voices, transform) in conditions {
        if !wanted(condition) {
            continue;
        }
        for &voice in pick(voices) {
            for (index, sentence) in sentences.iter().enumerate() {
                if !sentence_wanted(&sentence.id) {
                    continue;
                }
                let clean = read(voice, &sentence.id);
                let mut samples = audio::pad_with_room_tone(&clean, 0.4, 0.6, &mut rng);
                // Babble talkers: other sentences in other voices.
                let others: Vec<Vec<f32>> = (1..=3)
                    .map(|k| {
                        let other = &sentences[(index + 7 * k) % sentences.len()];
                        read(["gb", "au", "ie"][k - 1], &other.id)
                    })
                    .collect();
                let refs: Vec<&[f32]> = others.iter().map(Vec::as_slice).collect();
                transform(&mut samples, &mut rng, &refs);
                clips.push(Clip {
                    sentence: Some(index),
                    condition,
                    voice: voice.to_string(),
                    samples,
                    label: sentence.id.clone(),
                });
            }
        }
    }
    for kind in (0..audio::NON_SPEECH_KINDS).filter(|_| wanted("nonspeech")) {
        let (label, samples) = audio::non_speech(kind, &mut rng);
        clips.push(Clip {
            sentence: None,
            condition: "nonspeech",
            voice: "-".into(),
            samples,
            label,
        });
    }
    clips
}

struct Engine {
    session: Session,
    streams: bool,
    vocabulary: bool,
    language: Option<String>,
}

impl Engine {
    fn load(path: &Path) -> Engine {
        let model = Model::load_with(path, &ModelOptions::default())
            .unwrap_or_else(|e| panic!("load {}: {e}", path.display()));
        let caps = model.capabilities().expect("capabilities");
        let language = caps
            .languages
            .iter()
            .any(|l| l == "en")
            .then(|| "en".to_string());
        Engine {
            streams: caps.supports_streaming,
            vocabulary: model.supports(Feature::Vocabulary),
            language,
            session: model.session().expect("session"),
        }
    }
}

fn vad() -> SmoothedVad {
    let path = Path::new(MANIFEST).join("resources/models/silero-vad-v6.2-F32.gguf");
    let silero = SileroVad::new(path, 0.3).expect("silero vad");
    let frame = silero.frame_samples();
    SmoothedVad::new(
        Box::new(silero),
        frames_for_duration_ms(VAD_PREFILL_MS, frame),
        frames_for_duration_ms(VAD_OFFLINE_HANGOVER_MS, frame),
        frames_for_duration_ms(VAD_ONSET_MS, frame),
    )
}

/// What the recorder keeps of `samples`: the frames its VAD passes.
fn capture(vad: &mut SmoothedVad, samples: &[f32], streaming: bool) -> Vec<f32> {
    let frame = vad.frame_samples();
    let hangover = if streaming {
        VAD_STREAMING_HANGOVER_MS
    } else {
        VAD_OFFLINE_HANGOVER_MS
    };
    vad.set_hangover_frames(frames_for_duration_ms(hangover, frame));
    vad.reset();
    let mut kept = Vec::with_capacity(samples.len());
    for chunk in samples.chunks(frame) {
        let mut padded = chunk.to_vec();
        padded.resize(frame, 0.0);
        if let Ok(VadFrame::Speech(speech)) = vad.push_frame(&padded) {
            kept.extend_from_slice(speech);
        }
    }
    kept
}

/// Decode as dictation does: stream for a streaming model (batch retry on
/// empty), otherwise batch with the speech level raised. Returns the text and
/// the time spent after the key is released (stream finalize, batch run).
fn decode(
    engine: &mut Engine,
    variant: &Variant,
    mut audio: Vec<f32>,
    options: &RunOptions,
) -> (String, f64) {
    let mut latency = 0.0;
    if engine.streams && !variant.force_batch {
        let text = {
            let mut stream = engine
                .session
                .stream(options, &StreamOptions::default())
                .expect("stream");
            // Fed while recording; only the finalize is felt.
            for chunk in audio.chunks(4096) {
                stream.feed(chunk).expect("feed");
            }
            let started = Instant::now();
            stream.finalize().expect("finalize");
            latency += started.elapsed().as_secs_f64() * 1000.0;
            stream.text().full
        };
        if !text.trim().is_empty() {
            return (text, latency);
        }
    }
    let started = Instant::now();
    crate::audio_toolkit::audio::normalize_speech_level(&mut audio);
    let transcript = engine.session.run(&audio, options).expect("run");
    latency += started.elapsed().as_secs_f64() * 1000.0;
    if crate::managers::transcription::echoes_vocabulary(&transcript.text, &options.vocabulary) {
        return (String::new(), latency);
    }
    (transcript.text, latency)
}

/// What one clip decoded to, before post-processing.
struct Decoded {
    raw: String,
    decode_ms: f64,
    streamed: bool,
}

fn decode_clips(
    engine: &mut Engine,
    variant: &Variant,
    vocabulary: &[String],
    clips: &[Clip],
    vad: &mut SmoothedVad,
) -> Vec<Decoded> {
    let options = RunOptions {
        language: engine.language.clone(),
        vocabulary: if variant.vocabulary && engine.vocabulary {
            vocabulary
                .iter()
                .rev()
                .take(variant.prompt_limit.unwrap_or(usize::MAX))
                .cloned()
                .collect()
        } else {
            Vec::new()
        },
        family: variant.whisper.clone().map(RunExtension::Whisper),
        ..Default::default()
    };
    let streaming_path = engine.streams && !variant.force_batch;
    clips
        .iter()
        .map(|clip| {
            let mut samples = clip.samples.clone();
            if variant.highpass {
                frontend::highpass(&mut samples, 80.0);
            }
            if variant.denoise {
                samples = frontend::denoise(&samples);
            }
            let captured = capture(vad, &samples, streaming_path);
            let (raw, decode_ms) = if captured.is_empty() {
                (String::new(), 0.0)
            } else {
                decode(engine, variant, captured, &options)
            };
            Decoded {
                raw,
                decode_ms,
                streamed: streaming_path,
            }
        })
        .collect()
}

/// Post-processes one decoded clip as `variant` and scores it.
#[allow(clippy::too_many_arguments)]
fn score_clip(
    model: &str,
    variant: &Variant,
    vocabulary: &[String],
    sentence: Option<&Sentence>,
    clip: (&str, &str, &str, f64),
    decoded: &Decoded,
    prompted: bool,
) -> Record {
    let (label, condition, voice, audio_secs) = clip;
    let mut settings = crate::settings::get_default_settings();
    if variant.vocabulary {
        settings.custom_words = vocabulary.to_vec();
    }
    settings.word_correction_threshold *= variant.correction_scale;
    let prompted = prompted && !(variant.honest_prompt && decoded.streamed);
    let started = Instant::now();
    let text = crate::managers::transcription::post_process_with(
        decoded.raw.clone(),
        &settings,
        prompted,
        &OutputLanguageEvidence::ModelConstrained("en".into()),
        &["en".to_string()],
        variant.stages,
    );
    let post_ms = started.elapsed().as_secs_f64() * 1000.0;
    let reference = sentence.map(|s| s.reference.clone()).unwrap_or_default();
    let ref_tokens = metrics::normalize(&reference);
    let hyp_tokens = metrics::normalize(&text);
    Record {
        model: model.to_string(),
        variant: variant.name.clone(),
        sentence: label.to_string(),
        tags: sentence.map(|s| s.tags.clone()).unwrap_or_default(),
        condition: condition.to_string(),
        voice: voice.to_string(),
        entities: sentence
            .map(|s| {
                s.entities
                    .iter()
                    .map(|e| {
                        let in_vocab = vocabulary.iter().any(|v| e.contains(v));
                        (e[0].clone(), metrics::has_entity(&text, e), in_vocab)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        edits: metrics::edit_distance(&ref_tokens, &hyp_tokens),
        ref_words: ref_tokens.len(),
        reference,
        hypothesis: text,
        raw: decoded.raw.clone(),
        decode_ms: decoded.decode_ms,
        streamed: decoded.streamed,
        post_ms,
        audio_secs,
    }
}

fn write_records(out: &Path, model: &str, variant: &str, records: &[Record]) {
    let file = out.join(format!("{model}__{variant}.jsonl"));
    let mut f = fs::File::create(&file).expect("results file");
    for r in records {
        writeln!(f, "{}", serde_json::to_string(r).expect("record json")).expect("write");
    }
}

/// Re-runs post-processing as `variant` over the raw text a decode-only
/// variant saved, for every model that has one.
fn rescore(out: &Path, variant: &Variant, sentences: &[Sentence], vocabulary: &[String]) {
    let source = variant.decode_name();
    let suffix = format!("__{source}.jsonl");
    let Ok(entries) = fs::read_dir(out) else {
        return;
    };
    for path in entries.filter_map(Result::ok).map(|e| e.path()) {
        let Some(model) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(&suffix))
            .map(str::to_string)
        else {
            continue;
        };
        let records: Vec<Record> = fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .map(|old: Record| {
                let sentence = sentences.iter().find(|s| s.id == old.sentence);
                let decoded = Decoded {
                    raw: old.raw.clone(),
                    decode_ms: old.decode_ms,
                    // Records from before `streamed` was saved: only
                    // Parakeet streams, and only off the batch path.
                    streamed: old.streamed
                        || (model.starts_with("parakeet") && !source.contains("batch")),
                };
                // Every model benchmarked here accepts a vocabulary, so the
                // app sends one exactly when the variant has custom words.
                let prompted = variant.vocabulary;
                score_clip(
                    &model,
                    variant,
                    vocabulary,
                    sentence,
                    (&old.sentence, &old.condition, &old.voice, old.audio_secs),
                    &decoded,
                    prompted,
                )
            })
            .collect();
        write_records(out, &model, &variant.name, &records);
        eprintln!(
            "{model} / {}: rescored {} clips",
            variant.name,
            records.len()
        );
    }
}

fn discover_models() -> Vec<(String, PathBuf)> {
    if let Ok(spec) = std::env::var("HEED_BENCH_MODELS") {
        return spec
            .split(',')
            .filter_map(|item| item.split_once('='))
            .map(|(name, path)| (name.to_string(), PathBuf::from(path)))
            .collect();
    }
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let app = home.join("Library/Application Support/io.github.alinganil.heed/models");
    let hf = home.join(".cache/huggingface/hub");
    let candidates = [
        (
            "parakeet-unified-en",
            hf.join("models--handy-computer--parakeet-unified-en-0.6b-gguf/snapshots/7e948f21b7bdbac698d3318db9d350f1096f3b6c/parakeet-unified-en-0.6b-Q8_0.gguf"),
        ),
        ("whisper-small", app.join("whisper-small-Q8_0.gguf")),
        ("whisper-large-v3-turbo", app.join("whisper-large-v3-turbo-Q8_0.gguf")),
    ];
    candidates
        .into_iter()
        .filter(|(_, path)| path.exists())
        .map(|(name, path)| (name.to_string(), path))
        .collect()
}

#[test]
#[ignore = "accuracy benchmark: needs models and rendered clips; see tests/accuracy/run.sh"]
fn accuracy_benchmark() {
    let out = env_path("HEED_BENCH_OUT", "target/accuracy/results");
    fs::create_dir_all(&out).expect("results dir");
    if std::env::var("HEED_BENCH_REPORT_ONLY").is_err() {
        transcribe_cpp::init_backends_default().expect("backends");
        let (sentences, vocabulary) = load_corpus();
        let quick = std::env::var("HEED_BENCH_QUICK").is_ok();
        let clips = build_clips(
            &sentences,
            &env_path("HEED_BENCH_CLIPS", "target/accuracy/clips"),
            quick,
        );
        let variants: Vec<Variant> = std::env::var("HEED_BENCH_VARIANTS")
            .unwrap_or_else(|_| "base,vocab".into())
            .split(',')
            .map(Variant::named)
            .collect();
        let mut vad = vad();
        for (name, path) in discover_models() {
            let mut engine = Engine::load(&path);
            // Warm up so the first clip's timing is not the model's.
            let _ = engine
                .session
                .run(&vec![0.0; 16_000], &RunOptions::default());
            for variant in variants.iter().filter(|v| v.decode_name() == v.name) {
                let started = Instant::now();
                let decoded = decode_clips(&mut engine, variant, &vocabulary, &clips, &mut vad);
                // As the app: custom words count as prompted whenever the
                // model supports a vocabulary, streamed or not.
                let prompted = variant.vocabulary && engine.vocabulary;
                let records: Vec<Record> = clips
                    .iter()
                    .zip(&decoded)
                    .map(|(clip, decoded)| {
                        score_clip(
                            &name,
                            variant,
                            &vocabulary,
                            clip.sentence.map(|i| &sentences[i]),
                            (
                                &clip.label,
                                clip.condition,
                                &clip.voice,
                                clip.samples.len() as f64 / 16_000.0,
                            ),
                            decoded,
                            prompted,
                        )
                    })
                    .collect();
                write_records(&out, &name, &variant.name, &records);
                eprintln!(
                    "{name} / {}: {} clips in {:.0}s",
                    variant.name,
                    records.len(),
                    started.elapsed().as_secs_f64()
                );
            }
        }
    }
    // Post-processing-only variants reuse the raw text of their decode run.
    if let Ok(spec) = std::env::var("HEED_BENCH_VARIANTS") {
        let (sentences, vocabulary) = load_corpus();
        for variant in spec.split(',').map(Variant::named) {
            if variant.decode_name() != variant.name {
                rescore(&out, &variant, &sentences, &vocabulary);
            }
        }
    }
    let report = report(&out);
    fs::write(out.join("summary.md"), &report).expect("summary");
    println!("{report}");
}

/// Picks entities by (term, spelled right, in the custom vocabulary).
type EntityFilter = fn(&(String, bool, bool)) -> bool;

/// Aggregates of one slice of records.
#[derive(Default, Clone, Copy)]
struct Score {
    edits: usize,
    words: usize,
    hits: usize,
    entities: usize,
    clips: usize,
}

impl Score {
    fn add(&mut self, r: &Record, entities: impl Fn(&(String, bool, bool)) -> bool) {
        self.edits += r.edits;
        self.words += r.ref_words;
        self.clips += 1;
        for e in r.entities.iter().filter(|e| entities(e)) {
            self.entities += 1;
            self.hits += usize::from(e.1);
        }
    }

    fn cell(&self, entities: bool) -> String {
        if self.clips == 0 {
            return "–".into();
        }
        let wer = 100.0 * self.edits as f64 / self.words.max(1) as f64;
        if entities && self.entities > 0 {
            format!(
                "{wer:.1} / {:.0}",
                100.0 * self.hits as f64 / self.entities as f64
            )
        } else {
            format!("{wer:.1}")
        }
    }
}

/// Markdown tables, one per model, of every result file in `dir`.
fn report(dir: &Path) -> String {
    let mut runs: BTreeMap<String, BTreeMap<String, Vec<Record>>> = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir(dir)
        .expect("results dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    files.sort();
    for file in files {
        let records: Vec<Record> = fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if let Some(first) = records.first() {
            runs.entry(first.model.clone())
                .or_default()
                .insert(first.variant.clone(), records);
        }
    }

    type Filter = Box<dyn Fn(&Record) -> bool>;
    let speech: fn(&Record) -> bool = |r| r.condition != "nonspeech";
    let mut rows: Vec<(String, Filter, bool)> = vec![
        (
            "**All speech** (WER % / entity %)".into(),
            Box::new(speech),
            true,
        ),
        (
            "Clean, native accents".into(),
            Box::new(|r| r.condition == "clean"),
            true,
        ),
    ];
    for (voice, label) in [
        ("us", "en-US"),
        ("gb", "en-GB"),
        ("in", "en-IN"),
        ("au", "en-AU"),
        ("ie", "en-IE"),
        ("za", "en-ZA"),
    ] {
        rows.push((
            format!("  Accent {label}"),
            Box::new(move |r| r.condition == "clean" && r.voice == voice),
            false,
        ));
    }
    for (condition, label) in [
        ("nonnative", "Non-native (hi-IN, de-DE voices)"),
        ("fast", "Fast speech (270 wpm)"),
        ("mumble", "Mumbled (muffled, quiet, 230 wpm)"),
        ("noise20", "Babble noise 20 dB SNR"),
        ("noise10", "Babble noise 10 dB SNR"),
        ("low", "Low volume (-48 dBFS)"),
        ("lowfast", "Low volume + fast"),
    ] {
        rows.push((
            label.into(),
            Box::new(move |r| r.condition == condition),
            true,
        ));
    }
    for (tag, label) in [
        ("names", "Names"),
        ("jargon", "Jargon"),
        ("numbers", "Numbers, dates, money"),
        ("email", "Emails and URLs"),
        ("selfcorrect", "Self-corrections"),
        ("list", "Lists"),
        ("general", "General (no rare terms)"),
        ("distractor", "Distractors (common words near custom words)"),
        ("short", "Short replies (\"Thank you.\", \"Okay.\")"),
    ] {
        rows.push((
            format!("Tag: {label}"),
            Box::new(move |r| speech(r) && r.tags.iter().any(|t| t == tag)),
            true,
        ));
    }

    let mut md = String::from("# Dictation accuracy benchmark\n\n");
    md.push_str("Cells are WER % (lower is better) / entity accuracy % (share of target terms spelled exactly right). Generated by `tests/accuracy/run.sh`.\n");
    for (model, variants) in &runs {
        md.push_str(&format!("\n## {model}\n\n| Slice |"));
        for name in variants.keys() {
            md.push_str(&format!(" {name} |"));
        }
        md.push_str("\n|---|");
        md.push_str(&"---|".repeat(variants.len()));
        md.push('\n');
        for (label, filter, entities) in &rows {
            md.push_str(&format!("| {label} |"));
            for records in variants.values() {
                let mut score = Score::default();
                records
                    .iter()
                    .filter(|r| filter(r))
                    .for_each(|r| score.add(r, |_| true));
                md.push_str(&format!(" {} |", score.cell(*entities)));
            }
            md.push('\n');
        }
        let entity_rows: [(&str, EntityFilter); 2] = [
            ("Entity accuracy: custom-vocabulary terms", |e| e.2),
            ("Entity accuracy: other terms and formats", |e| !e.2),
        ];
        for (label, which) in entity_rows {
            md.push_str(&format!("| {label} |"));
            for records in variants.values() {
                let mut score = Score::default();
                records
                    .iter()
                    .filter(|r| speech(r))
                    .for_each(|r| score.add(r, which));
                let pct = 100.0 * score.hits as f64 / score.entities.max(1) as f64;
                md.push_str(&format!(" {pct:.0}% |"));
            }
            md.push('\n');
        }
        md.push_str("| Non-speech clips with output (of 6) |");
        for records in variants.values() {
            let n = records
                .iter()
                .filter(|r| r.condition == "nonspeech" && !r.hypothesis.trim().is_empty())
                .count();
            md.push_str(&format!(" {n} |"));
        }
        md.push_str("\n| Mean decode latency ms after key release |");
        for records in variants.values() {
            let mean =
                records.iter().map(|r| r.decode_ms).sum::<f64>() / records.len().max(1) as f64;
            md.push_str(&format!(" {mean:.0} |"));
        }
        md.push_str("\n| Mean post-processing ms per clip |");
        for records in variants.values() {
            let mean = records.iter().map(|r| r.post_ms).sum::<f64>() / records.len().max(1) as f64;
            md.push_str(&format!(" {mean:.2} |"));
        }
        md.push('\n');
    }
    md
}
