//! Heed's meeting bot on this computer: the `heed-bot` core joins the call
//! in a headless Chrome (or Chromium, Edge, Brave) and its audio becomes
//! the meeting's audio source in place of the microphone.
//!
//! A local bot meeting is a bot meeting to the UI (`MeetingSource::Bot`)
//! and a recording to the pipeline: its audio goes to the same WAV a
//! microphone meeting writes, through the same live transcript
//! ([`LiveTranscript`]), and is queued for the same final transcription
//! when the bot leaves. Notes, tasks and the live chunks then work as they
//! do for a recording.

use anyhow::{anyhow, Result};
use heed_bot::{
    disclosure_message, Bot, BotOptions, BotStatus, EndReason, FailReason, Leaver, MeetingTarget,
};
use hound::{SampleFormat, WavSpec, WavWriter};
use log::{info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tauri_specta::Event;

use super::live::{LiveFeed, LiveTranscript};
use super::{Meeting, MeetingManager, MeetingStatus, BOT_FAILED};
use crate::managers::history::HistoryManager;
use crate::managers::transcription_jobs::TranscriptionJobManager;
use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crate::settings::{get_settings, AppSettings};

/// Where a bot on this computer is in its call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BotPhase {
    Joining,
    /// Asked to join; waiting for someone to let it in.
    WaitingRoom,
    InCall,
    Left,
    Failed,
}

/// A local bot's status. Also the `meeting-bot-status` event.
#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingBotStatus {
    pub meeting_id: i64,
    pub phase: BotPhase,
    /// Why it left or failed, as a code the UI translates: `stopped`,
    /// `stopped_from_chat`, `removed`, `meeting_ended`, `alone`,
    /// `not_admitted`, `lobby_timeout`, `join_timeout`, `guests_blocked`,
    /// `no_meeting`, `cancelled`, `browser`.
    pub reason: Option<String>,
    /// A participant ended the bot's stay: from the chat, or by removing it.
    pub by_participant: bool,
}

impl MeetingBotStatus {
    fn new(meeting_id: i64, status: &BotStatus) -> Self {
        let (phase, reason, by_participant) = match status {
            BotStatus::Joining => (BotPhase::Joining, None, false),
            BotStatus::WaitingRoom => (BotPhase::WaitingRoom, None, false),
            BotStatus::Active => (BotPhase::InCall, None, false),
            BotStatus::Ended(reason) => {
                (BotPhase::Left, Some(code(reason)), reason.by_participant())
            }
            BotStatus::Failed(reason) => (BotPhase::Failed, Some(fail_code(reason)), false),
        };
        Self {
            meeting_id,
            phase,
            reason,
            by_participant,
        }
    }
}

fn code<T: Serialize>(reason: &T) -> String {
    match serde_json::to_value(reason) {
        Ok(serde_json::Value::String(name)) => name,
        _ => "unknown".into(),
    }
}

fn fail_code(reason: &FailReason) -> String {
    match reason {
        FailReason::Browser(_) => "browser".into(),
        other => code(other),
    }
}

struct Running {
    leaver: Option<Leaver>,
    /// Told to leave before the browser was up.
    leave_requested: bool,
    finished: bool,
    status: MeetingBotStatus,
}

/// The bots running on this computer, by meeting.
#[derive(Default)]
pub struct LocalBots {
    running: Mutex<HashMap<i64, Running>>,
}

impl LocalBots {
    pub fn status(&self, meeting_id: i64) -> Option<MeetingBotStatus> {
        self.running
            .lock()
            .unwrap()
            .get(&meeting_id)
            .map(|r| r.status.clone())
    }
}

/// The browser the bot would use, by name, or `None` if none is installed.
pub fn browser_name() -> Option<String> {
    heed_bot::browser::find().map(|b| b.name)
}

/// The name the call shows: the user's choice, or "<first name>'s
/// Notetaker".
pub fn bot_name(settings: &AppSettings) -> String {
    let chosen = settings.meeting_bot_name.trim();
    if chosen.is_empty() {
        default_bot_name()
    } else {
        chosen.chars().take(60).collect()
    }
}

pub fn default_bot_name() -> String {
    match first_name() {
        Some(first) => format!("{first}'s Notetaker"),
        None => "Heed Notetaker".into(),
    }
}

#[cfg(target_os = "macos")]
fn first_name() -> Option<String> {
    let full = objc2_foundation::NSFullUserName().to_string();
    full.split_whitespace()
        .next()
        .filter(|first| first.chars().any(char::is_alphabetic))
        .map(str::to_string)
}

#[cfg(not(target_os = "macos"))]
fn first_name() -> Option<String> {
    None
}

/// Keeps the Mac from sleeping while the bot is in a call: an idle system
/// sleep would drop the call. The display may still sleep.
struct KeepAwake {
    #[cfg(target_os = "macos")]
    id: u32,
}

#[cfg(target_os = "macos")]
mod power {
    use std::ffi::c_void;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        pub fn IOPMAssertionCreateWithName(
            assertion_type: *const c_void,
            level: u32,
            name: *const c_void,
            id: *mut u32,
        ) -> i32;
        pub fn IOPMAssertionRelease(id: u32) -> i32;
    }

    pub const ON: u32 = 255;
}

impl KeepAwake {
    #[cfg(target_os = "macos")]
    fn new() -> Option<Self> {
        use objc2_core_foundation::CFString;
        let kind = CFString::from_str("PreventUserIdleSystemSleep");
        let name = CFString::from_str("Heed's meeting bot is in a call");
        let mut id = 0u32;
        // SAFETY: both strings outlive the call, and `id` is a valid out
        // pointer. The assertion is released in `drop`.
        let result = unsafe {
            power::IOPMAssertionCreateWithName(
                &*kind as *const CFString as *const _,
                power::ON,
                &*name as *const CFString as *const _,
                &mut id,
            )
        };
        if result == 0 {
            Some(Self { id })
        } else {
            warn!("Couldn't keep the Mac awake for the meeting bot ({result})");
            None
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn new() -> Option<Self> {
        Some(Self {})
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        // SAFETY: `id` came from a successful IOPMAssertionCreateWithName.
        unsafe {
            power::IOPMAssertionRelease(self.id);
        }
    }
}

type Wav = WavWriter<std::io::BufWriter<std::fs::File>>;

/// The bot's audio on its way to the meeting's recording and live transcript.
struct Capture {
    wav: Wav,
    live: LiveTranscript,
    feed: LiveFeed,
    samples: u64,
    scratch: Vec<f32>,
    _awake: Option<KeepAwake>,
}

impl Capture {
    fn write(&mut self, frame: &heed_bot::AudioFrame) {
        self.scratch.clear();
        for &sample in &frame.samples {
            if self.wav.write_sample(sample).is_err() {
                break;
            }
            self.scratch.push(sample as f32 / 32768.0);
        }
        self.feed.push(&self.scratch);
        self.samples += frame.samples.len() as u64;
    }
}

impl MeetingManager {
    /// Sends Heed's bot from this computer to the call at `link`.
    pub(super) async fn send_local_bot(
        self: &Arc<Self>,
        link: &str,
        title: Option<String>,
    ) -> Result<Meeting> {
        let target = MeetingTarget::from_link(link).map_err(|e| anyhow!(e.to_string()))?;
        if heed_bot::browser::find().is_none() {
            return Err(anyhow!(
                "The bot needs Google Chrome, Chromium, Microsoft Edge or Brave installed"
            ));
        }
        let settings = get_settings(&self.app);
        let name = bot_name(&settings);
        let options = BotOptions {
            disclosure: settings
                .meeting_bot_disclosure
                .then(|| disclosure_message(&name)),
            name,
            ..BotOptions::default()
        };

        let title = title.map(|t| t.trim().to_string()).unwrap_or_default();
        let started_at = chrono::Utc::now().timestamp();
        let id = self.store.create_local_bot(
            &title,
            started_at,
            target.platform.as_str(),
            &target.native_id,
        )?;
        let status = MeetingBotStatus::new(id, &BotStatus::Joining);
        self.local_bots.running.lock().unwrap().insert(
            id,
            Running {
                leaver: None,
                leave_requested: false,
                finished: false,
                status: status.clone(),
            },
        );
        let _ = status.emit(&self.app);
        info!(
            "Sending the bot on this Mac to meeting {id} ({})",
            target.platform
        );

        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(
            async move { manager.run_local_bot(id, target, options).await },
        );
        self.changed(Some(id));
        self.store
            .get(id)?
            .ok_or_else(|| anyhow!("Meeting not found"))
    }

    /// Asks a bot on this computer to leave. Returns false if the meeting
    /// has none running.
    pub(super) fn stop_local_bot(&self, id: i64) -> bool {
        let mut running = self.local_bots.running.lock().unwrap();
        let Some(bot) = running.get_mut(&id).filter(|bot| !bot.finished) else {
            return false;
        };
        match &bot.leaver {
            Some(leaver) => leaver.leave(),
            None => bot.leave_requested = true,
        }
        true
    }

    pub(super) fn is_local_bot(&self, id: i64) -> bool {
        self.store.is_local_bot(id).unwrap_or(false)
    }

    fn publish_bot_status(&self, id: i64, status: &BotStatus) {
        let status = MeetingBotStatus::new(id, status);
        if let Some(bot) = self.local_bots.running.lock().unwrap().get_mut(&id) {
            bot.status = status.clone();
        }
        let _ = status.emit(&self.app);
    }

    async fn run_local_bot(self: Arc<Self>, id: i64, target: MeetingTarget, options: BotOptions) {
        let mut bot = match Bot::join(target, options).await {
            Ok(bot) => bot,
            Err(e) => {
                warn!("The bot for meeting {id} couldn't start: {e:#}");
                self.local_bot_failed(id, &BotStatus::Failed(FailReason::Browser(e.to_string())));
                return;
            }
        };
        {
            let mut running = self.local_bots.running.lock().unwrap();
            if let Some(entry) = running.get_mut(&id) {
                if entry.leave_requested {
                    bot.leave();
                }
                entry.leaver = Some(bot.leaver());
            }
        }

        let mut statuses = bot.status_changes();
        let mut capture: Option<Capture> = None;
        loop {
            tokio::select! {
                frame = bot.audio.recv() => match frame {
                    Some(frame) => {
                        if let Some(capture) = capture.as_mut() {
                            capture.write(&frame);
                        }
                    }
                    None => break,
                },
                // TODO: name the speakers in the transcript. A recording's
                // chunks carry no speaker today (see MeetingTranscriptChunk).
                Some(_change) = bot.speakers.recv() => {}
                changed = statuses.changed() => {
                    let status = statuses.borrow().clone();
                    if changed.is_err() || status.is_finished() {
                        break;
                    }
                    if status == BotStatus::Active && capture.is_none() {
                        match self.start_capture(id) {
                            Ok(started) => capture = Some(started),
                            Err(e) => {
                                warn!("Couldn't record the bot's audio for meeting {id}: {e}");
                                bot.leave();
                            }
                        }
                    }
                    self.publish_bot_status(id, &status);
                }
            }
        }
        while let Ok(frame) = bot.audio.try_recv() {
            if let Some(capture) = capture.as_mut() {
                capture.write(&frame);
            }
        }
        let last = match bot.status() {
            status if status.is_finished() => status,
            _ => {
                bot.leave();
                bot.finished().await
            }
        };
        info!("The bot for meeting {id} finished: {last:?}");
        self.publish_bot_status(id, &last);

        let manager = Arc::clone(&self);
        let finished = tauri::async_runtime::spawn_blocking(move || match capture {
            Some(capture) if capture.samples > 0 => manager.finish_local_bot(id, capture),
            Some(capture) => {
                capture.live.stop();
                manager.local_bot_failed(id, &last);
            }
            None => manager.local_bot_failed(id, &last),
        })
        .await;
        if let Err(e) = finished {
            warn!("Finishing the bot meeting {id} failed: {e}");
        }
        // The last status stays for the UI (who ended the call, and why)
        // until Heed quits; there's nothing left to stop.
        if let Some(bot) = self.local_bots.running.lock().unwrap().get_mut(&id) {
            bot.leaver = None;
            bot.finished = true;
        }
        self.changed(Some(id));
    }

    fn start_capture(&self, id: i64) -> Result<Capture> {
        let path = self.recording_path(id)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let spec = WavSpec {
            channels: 1,
            sample_rate: heed_bot::SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let wav = WavWriter::create(&path, spec)?;
        let feed = LiveFeed::default();
        let live = LiveTranscript::start(&self.app, self.store.clone(), id, feed.clone());
        self.store.set_status(id, MeetingStatus::Recording, None)?;
        self.changed(Some(id));
        Ok(Capture {
            wav,
            live,
            feed,
            samples: 0,
            scratch: Vec::new(),
            _awake: KeepAwake::new(),
        })
    }

    /// Queues the call's audio for transcription, as `stop()` does for a
    /// recording. Blocks while the file is copied.
    fn finish_local_bot(&self, id: i64, capture: Capture) {
        let Capture {
            wav, live, samples, ..
        } = capture;
        live.stop();
        let path = match self.recording_path(id) {
            Ok(path) => path,
            Err(e) => {
                let _ = self
                    .store
                    .set_status(id, MeetingStatus::Failed, Some(&e.to_string()));
                return;
            }
        };
        if let Err(e) = wav.finalize() {
            warn!("Couldn't close the bot recording of meeting {id}: {e}");
        }
        let duration_secs = (samples / heed_bot::SAMPLE_RATE as u64) as i64;
        let jobs = self.app.state::<Arc<TranscriptionJobManager>>();
        let queued = jobs.transcribe_meeting_file(path.clone(), |entry| {
            self.link_recording(id, duration_secs, samples, entry.id)
        });
        let _ = std::fs::remove_file(&path);
        if let Err(e) = queued {
            let _ = self.store.clear_unqueued_chunks(id);
            let _ = self
                .store
                .set_status(id, MeetingStatus::Failed, Some(&e.to_string()));
        }
    }

    /// The bot never captured anything: the meeting fails, with a notice
    /// when it didn't get in.
    fn local_bot_failed(&self, id: i64, status: &BotStatus) {
        let _ = self.store.clear_unqueued_chunks(id);
        let _ = self
            .store
            .set_status(id, MeetingStatus::Failed, Some(BOT_FAILED));
        if let BotStatus::Failed(reason) = status {
            if *reason != FailReason::Cancelled {
                notices::raise(
                    &self.app,
                    Notice::new(NoticeCode::MeetingBotFailed, NoticeSource::Meeting)
                        .with_detail(fail_code(reason)),
                );
            }
        }
        if matches!(status, BotStatus::Ended(EndReason::Stopped)) {
            info!("The bot for meeting {id} left before anyone spoke");
        }
        self.changed(Some(id));
    }

    /// Deletes the copy of a bot meeting's audio once its transcript is
    /// written: only the text is kept.
    pub(super) fn forget_local_bot_audio(&self, entry_id: i64) {
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            let history = app.state::<Arc<HistoryManager>>();
            if let Ok(Some(entry)) = history.get_entry_by_id(entry_id).await {
                let path = history.get_audio_file_path(&entry.file_name);
                if let Err(e) = std::fs::remove_file(&path) {
                    warn!("Couldn't delete the bot's audio {}: {e}", path.display());
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_read_as_the_ui_expects() {
        let left = MeetingBotStatus::new(3, &BotStatus::Ended(EndReason::StoppedFromChat));
        assert_eq!(left.phase, BotPhase::Left);
        assert_eq!(left.reason.as_deref(), Some("stopped_from_chat"));
        assert!(left.by_participant);

        let failed = MeetingBotStatus::new(3, &BotStatus::Failed(FailReason::Browser("x".into())));
        assert_eq!(failed.reason.as_deref(), Some("browser"));
        let lobby = MeetingBotStatus::new(3, &BotStatus::Failed(FailReason::LobbyTimeout));
        assert_eq!(lobby.reason.as_deref(), Some("lobby_timeout"));
        assert_eq!(
            MeetingBotStatus::new(3, &BotStatus::WaitingRoom).phase,
            BotPhase::WaitingRoom
        );
    }

    #[test]
    fn the_default_name_belongs_to_someone() {
        let name = default_bot_name();
        assert!(name.ends_with("'s Notetaker") || name == "Heed Notetaker");
    }
}
