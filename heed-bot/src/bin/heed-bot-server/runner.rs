//! One bot's run on the server: join, cut the audio into chunks, transcribe
//! them in order, store the segments, and report status as it goes.

use heed_bot::chunker::{Chunk, Chunker};
use heed_bot::speakers::SpeakerTimeline;
use heed_bot::{Bot, BotOptions, BotStatus, MeetingTarget};
use log::{error, info, warn};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

use crate::store::Segment;
use crate::AppState;

/// How far back from a chunk's target length to look for a pause to cut at.
const CUT_SEARCH: Duration = Duration::from_secs(3);

/// What the API knows about a bot while it runs.
pub struct Running {
    pub meeting_id: i64,
    pub status: Arc<Mutex<String>>,
    pub stop: watch::Sender<bool>,
}

pub struct Job {
    pub key: (String, String),
    pub meeting_id: i64,
    pub target: MeetingTarget,
    pub options: BotOptions,
    pub status: Arc<Mutex<String>>,
    pub stop: watch::Receiver<bool>,
}

pub async fn run(state: Arc<AppState>, job: Job) {
    let Job {
        key,
        meeting_id,
        target,
        options,
        status,
        mut stop,
    } = job;
    let report = |name: &str, reason: Option<&str>| {
        *status.lock().unwrap() = name.to_string();
        if let Err(e) = state.store.set_status(meeting_id, name, reason) {
            error!("Couldn't save meeting {meeting_id}'s status: {e}");
        }
    };
    report("joining", None);
    info!(
        "Meeting {meeting_id}: bot joining {} {}",
        target.platform, target.native_id
    );

    let mut bot = match Bot::join(target, options).await {
        Ok(bot) => bot,
        Err(e) => {
            warn!("Meeting {meeting_id}: bot couldn't start: {e:#}");
            report("failed", Some(&format!("browser: {e:#}")));
            state.bots.lock().unwrap().remove(&key);
            return;
        }
    };
    if *stop.borrow() {
        bot.leave();
    }

    let timeline = Arc::new(Mutex::new(SpeakerTimeline::default()));
    let (chunks, chunk_rx) = mpsc::channel::<Chunk>(256);
    let worker = tokio::spawn(transcribe_chunks(
        Arc::clone(&state),
        meeting_id,
        chunk_rx,
        Arc::clone(&timeline),
    ));
    let mut chunker = Chunker::new(state.config.chunk, CUT_SEARCH);
    let mut recording = state
        .config
        .keep_audio
        .then(|| open_recording(&state.config.data_dir, meeting_id))
        .flatten();
    let mut statuses = bot.status_changes();

    let mut take = |frame: heed_bot::AudioFrame, chunks: &mpsc::Sender<Chunk>| {
        if let Some(writer) = recording.as_mut() {
            for sample in &frame.samples {
                if writer.write_sample(*sample).is_err() {
                    break;
                }
            }
        }
        if let Some(chunk) = chunker.push(&frame) {
            // The worker is this far behind only if transcription is down.
            if chunks.try_send(chunk).is_err() {
                warn!("Meeting {meeting_id}: transcription is behind; a chunk was dropped");
            }
        }
    };

    loop {
        tokio::select! {
            frame = bot.audio.recv() => match frame {
                Some(frame) => take(frame, &chunks),
                None => break,
            },
            Some(change) = bot.speakers.recv() => timeline.lock().unwrap().push(change),
            changed = statuses.changed() => {
                let now = statuses.borrow().clone();
                if changed.is_err() || now.is_finished() {
                    break;
                }
                report(now.name(), None);
            }
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    bot.leave();
                }
            }
        }
    }

    report("stopping", None);
    let last = bot.status();
    // Frames already on their way still belong to the call.
    while let Ok(frame) = bot.audio.try_recv() {
        take(frame, &chunks);
    }
    let last = match last {
        status if status.is_finished() => status,
        _ => {
            bot.leave();
            bot.finished().await
        }
    };
    if let Some(chunk) = chunker.finish() {
        let _ = chunks.send(chunk).await;
    }
    drop(chunks);
    let _ = worker.await;
    if let Some(writer) = recording {
        if let Err(e) = writer.finalize() {
            warn!("Meeting {meeting_id}: couldn't finish its recording: {e}");
        }
    }

    match &last {
        BotStatus::Ended(reason) => report("completed", Some(&reason_name(reason))),
        BotStatus::Failed(reason) => report("failed", Some(&reason_name(reason))),
        _ => report("completed", None),
    }
    info!("Meeting {meeting_id}: bot finished, {last:?}");
    state.bots.lock().unwrap().remove(&key);
}

fn reason_name<T: serde::Serialize>(reason: &T) -> String {
    match serde_json::to_value(reason) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(value) => value.to_string(),
        Err(_) => "unknown".into(),
    }
}

fn open_recording(
    data_dir: &std::path::Path,
    meeting_id: i64,
) -> Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>> {
    let dir: PathBuf = data_dir.join("audio");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: heed_bot::SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    match std::fs::create_dir_all(&dir)
        .map_err(anyhow::Error::from)
        .and_then(|_| {
            Ok(hound::WavWriter::create(
                dir.join(format!("meeting-{meeting_id}.wav")),
                spec,
            )?)
        }) {
        Ok(writer) => Some(writer),
        Err(e) => {
            warn!("Meeting {meeting_id}: KEEP_AUDIO is on but the recording can't be written: {e}");
            None
        }
    }
}

/// Transcribes chunks in order and stores their segments, with the
/// speaker the page showed for most of each.
async fn transcribe_chunks(
    state: Arc<AppState>,
    meeting_id: i64,
    mut chunks: mpsc::Receiver<Chunk>,
    timeline: Arc<Mutex<SpeakerTimeline>>,
) {
    while let Some(chunk) = chunks.recv().await {
        if chunk.is_silent() {
            continue;
        }
        let seconds = chunk.end_secs() - chunk.start_secs();
        let pieces = match state.transcriber.transcribe(&chunk.samples, seconds).await {
            Ok(pieces) => pieces,
            Err(e) => {
                warn!(
                    "Meeting {meeting_id}: chunk at {:.0}s not transcribed: {e:#}",
                    chunk.start_secs()
                );
                continue;
            }
        };
        // The chunk's audio is gone once this returns; only text stays.
        let offset = chunk.start_secs();
        let segments: Vec<Segment> = {
            let timeline = timeline.lock().unwrap();
            pieces
                .into_iter()
                .map(|piece| {
                    let start = offset + piece.start;
                    let end = offset + piece.end;
                    Segment {
                        speaker: timeline.dominant((start * 1000.0) as u64, (end * 1000.0) as u64),
                        text: piece.text,
                        start,
                        end,
                        completed: true,
                    }
                })
                .collect()
        };
        if let Err(e) = state.store.add_segments(meeting_id, &segments) {
            error!("Meeting {meeting_id}: couldn't save segments: {e}");
        }
    }
}
