//! Meeting notes: record a meeting (or send a bot to it), transcribe it,
//! then write notes and tasks from the transcript. A bot runs on this
//! computer (`local_bot`), or on a server that speaks Vexa's API: Vexa's
//! own, or the user's heed-bot-server (`vexa`).

pub mod detect;
mod live;
mod local_bot;
mod notes;
mod prompt;
mod recorder;
mod store;
mod vexa;

use anyhow::{anyhow, Result};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_specta::Event;

use crate::managers::history::HistoryManager;
use crate::managers::transcription_jobs::{
    TranscriptionJob, TranscriptionJobManager, TranscriptionJobStatus,
};
use crate::settings::{get_settings, write_settings, AppSettings, MeetingBotMode};
use live::{LiveFeed, LiveTranscript};
use recorder::MeetingRecorder;
pub(crate) use store::MeetingStore;
use vexa::{BotMeeting, BotState, Vexa};

pub use local_bot::MeetingBotStatus;
pub use prompt::MeetingPrompt;
pub use recorder::MeetingLevel;
pub use store::{Meeting, MeetingSource, MeetingStatus, MeetingTask, MeetingTranscriptChunk};
pub use vexa::DEFAULT_URL as VEXA_DEFAULT_URL;

/// `notes_error` codes the UI translates. Anything else is a raw error.
const INTERRUPTED: &str = "interrupted";
const NO_SPEECH: &str = "no_speech";
const BOT_FAILED: &str = "bot_failed";

/// How often bot meetings are checked for new transcript.
const POLL_INTERVAL: Duration = Duration::from_secs(8);
/// Polls after "Stop bot" before the transcript is taken as final, in case
/// Vexa doesn't report the meeting as completed.
const POLLS_AFTER_STOP: u32 = 3;
/// Failed polls in a row (about 4 minutes) before a bot meeting fails.
const MAX_POLL_ERRORS: u32 = 30;
/// Vexa ends bots after four hours in a call; past this, stop waiting.
const MAX_BOT_SECS: i64 = 4 * 60 * 60 + 15 * 60;

/// Something about a meeting or its tasks changed; the UI reloads.
#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingsChanged {
    pub meeting_id: Option<i64>,
}

/// How meeting bots are set up, without the keys.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct MeetingBotConfig {
    pub mode: MeetingBotMode,
    /// The name the user chose; empty for the default.
    pub name: String,
    /// The name used when `name` is empty: "<first name>'s Notetaker".
    pub default_name: String,
    pub disclosure: bool,
    /// The browser a bot on this computer would use; `None` if none is
    /// installed.
    pub browser: Option<String>,
    pub server_url: String,
    pub server_has_key: bool,
    pub vexa_url: String,
    pub vexa_has_key: bool,
    /// The chosen mode has what it needs to send a bot.
    pub ready: bool,
}

/// Changes to the bot setup. A `None` key keeps the saved one.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct MeetingBotConfigUpdate {
    pub mode: MeetingBotMode,
    pub name: String,
    pub disclosure: bool,
    pub server_url: String,
    pub server_key: Option<String>,
    pub vexa_url: String,
    pub vexa_key: Option<String>,
}

/// Whether the chosen bot mode has what it needs to send a bot.
pub fn bot_ready(settings: &AppSettings) -> bool {
    match settings.meeting_bot_mode {
        MeetingBotMode::Local => local_bot::browser_name().is_some(),
        MeetingBotMode::Server => {
            !settings.meeting_bot_server_url.trim().is_empty()
                && !settings.meeting_bot_server_key.trim().is_empty()
        }
        MeetingBotMode::Vexa => !settings.vexa_api_key.trim().is_empty(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct MeetingDetail {
    pub meeting: Meeting,
    pub tasks: Vec<MeetingTask>,
    pub transcript: Option<String>,
}

struct ActiveMeeting {
    id: i64,
    recorder: MeetingRecorder,
    live: LiveTranscript,
}

pub struct MeetingManager {
    app: AppHandle,
    store: MeetingStore,
    active: Mutex<Option<ActiveMeeting>>,
    /// The bot poller is running.
    polling: AtomicBool,
    /// Bot meetings told to stop, with the polls since.
    stopping: Mutex<HashMap<i64, u32>>,
    /// Failed polls in a row, per bot meeting.
    poll_errors: Mutex<HashMap<i64, u32>>,
    /// Bots running on this computer.
    local_bots: local_bot::LocalBots,
}

impl MeetingManager {
    pub fn new(app: &AppHandle) -> Result<Arc<Self>> {
        let data_dir = crate::portable::app_data_dir(app)?;
        let store = MeetingStore::open(data_dir.join("meetings.db"))?;
        // A meeting's transcription resumes from its last chunk after a quit.
        app.state::<Arc<TranscriptionJobManager>>()
            .set_checkpoints(Arc::new(store.clone()));
        let manager = Arc::new(Self {
            app: app.clone(),
            store,
            active: Mutex::new(None),
            polling: AtomicBool::new(false),
            stopping: Mutex::new(HashMap::new()),
            poll_errors: Mutex::new(HashMap::new()),
            local_bots: local_bot::LocalBots::default(),
        });

        let listener = Arc::clone(&manager);
        TranscriptionJob::listen_any(app, move |event| {
            listener.on_transcription_job(event.payload);
        });

        manager.recover();
        Ok(manager)
    }

    fn changed(&self, meeting_id: Option<i64>) {
        if let Err(e) = (MeetingsChanged { meeting_id }).emit(&self.app) {
            error!("Failed to emit meetings event: {e}");
        }
    }

    /// Settles meetings the app quit in the middle of.
    fn recover(self: &Arc<Self>) {
        let interrupted = |status| self.store.with_status(status).unwrap_or_default();

        // Bots keep going on the server's side; pick their transcripts back
        // up. A bot on this computer quit with Heed: keep what it recorded.
        if !self.remote_bots().is_empty() {
            self.start_polling();
        }
        let mut cut_short: Vec<i64> = interrupted(MeetingStatus::Recording)
            .into_iter()
            .filter(|m| m.source == MeetingSource::Microphone || self.is_local_bot(m.id))
            .map(|m| m.id)
            .collect();
        cut_short.extend(
            interrupted(MeetingStatus::Joining)
                .into_iter()
                .filter(|m| self.is_local_bot(m.id))
                .map(|m| m.id),
        );
        if !cut_short.is_empty() {
            let manager = Arc::clone(self);
            // Copying a long recording takes a while; startup doesn't wait.
            std::thread::spawn(move || {
                for id in cut_short {
                    manager.salvage(id);
                }
            });
        }
        // The job queue lives in memory, so these need queueing again.
        for meeting in interrupted(MeetingStatus::Transcribing) {
            self.retry(meeting.id);
        }
        for meeting in interrupted(MeetingStatus::Summarizing) {
            self.summarize(meeting.id);
        }
    }

    fn recording_path(&self, id: i64) -> Result<std::path::PathBuf> {
        Ok(crate::portable::app_data_dir(&self.app)?
            .join("meetings")
            .join(format!("meeting-{id}.wav")))
    }

    /// Queues what a quit or crash left of a meeting's recording. The WAV
    /// was never finalized, so its header sizes are written from the file.
    fn salvage(&self, id: i64) {
        warn!("Meeting {id} was still recording when Heed quit");
        let queued = self.recording_path(id).and_then(|path| {
            let bytes = recorder::repair_wav_header(&path)?;
            self.app
                .state::<Arc<TranscriptionJobManager>>()
                .transcribe_meeting_file(path.clone(), |entry| {
                    self.link_recording(id, (bytes / 32_000) as i64, bytes / 2, entry.id)
                })?;
            let _ = std::fs::remove_file(&path);
            Ok(())
        });
        if let Err(e) = queued {
            warn!("Couldn't recover meeting {id}: {e}");
            let _ = self
                .store
                .set_status(id, MeetingStatus::Failed, Some(INTERRUPTED));
        }
        self.changed(Some(id));
    }

    /// Stops a meeting that's recording, so quitting doesn't lose it.
    pub fn stop_for_exit(&self) {
        if self.active.lock().unwrap().is_some() {
            if let Err(e) = self.stop() {
                error!("Couldn't save the meeting on quit: {e}");
            }
        }
    }

    /// Whether a meeting records on this computer.
    pub fn is_recording(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }

    /// Whether a meeting bot is joining or in a call.
    pub fn bot_in_call(&self) -> bool {
        !self.active_bots().is_empty()
    }

    pub fn active_meeting(&self) -> Option<Meeting> {
        let id = self.active.lock().unwrap().as_ref()?.id;
        self.store.get(id).ok().flatten()
    }

    pub fn start(&self, title: Option<String>) -> Result<Meeting> {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return Err(anyhow!("A meeting is already recording"));
        }

        let started_at = chrono::Utc::now().timestamp();
        let title = title.map(|t| t.trim().to_string()).unwrap_or_default();
        let id = self.store.create(&title, started_at)?;

        let dir = crate::portable::app_data_dir(&self.app)?.join("meetings");
        std::fs::create_dir_all(&dir)?;
        let path = self.recording_path(id)?;
        let microphone = get_settings(&self.app).selected_microphone;

        let feed = LiveFeed::default();
        match MeetingRecorder::start(&self.app, microphone.as_deref(), &path, Some(feed.clone())) {
            Ok(recorder) => {
                let live = LiveTranscript::start(&self.app, self.store.clone(), id, feed);
                *active = Some(ActiveMeeting { id, recorder, live });
                crate::tray::set_meeting_recording(&self.app, true);
            }
            Err(e) => {
                let _ = self.store.delete(id);
                return Err(e);
            }
        }
        drop(active);

        info!("Meeting {id} started recording");
        self.changed(Some(id));
        self.store
            .get(id)?
            .ok_or_else(|| anyhow!("Meeting not found"))
    }

    /// Stops the recording and queues its transcription. Blocks while the
    /// recording is decoded, so call it off the async runtime.
    pub fn stop(&self) -> Result<Meeting> {
        let ActiveMeeting { id, recorder, live } = self
            .active
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| anyhow!("No meeting is recording"))?;
        crate::tray::set_meeting_recording(&self.app, false);

        let recording = recorder.finish();
        // Waits out the chunk in hand, so none lands after the hand-over.
        live.stop();
        let recording = match recording {
            Ok(recording) => recording,
            Err(e) => {
                let _ = self.store.clear_unqueued_chunks(id);
                let _ = self
                    .store
                    .set_status(id, MeetingStatus::Failed, Some(&e.to_string()));
                self.changed(Some(id));
                return Err(e);
            }
        };

        // The job manager keeps its own copy in the recordings folder. The
        // meeting links to it before its job starts, so the job resumes
        // after the chunks already transcribed live.
        let jobs = self.app.state::<Arc<TranscriptionJobManager>>();
        let queued = jobs.transcribe_meeting_file(recording.path.clone(), |entry| {
            self.link_recording(id, recording.duration_secs, recording.samples, entry.id)
        });
        match queued {
            Ok(entry) => {
                let _ = std::fs::remove_file(&recording.path);
                info!(
                    "Meeting {id} queued for transcription as history entry {}",
                    entry.id
                );
            }
            Err(e) => {
                self.store
                    .set_status(id, MeetingStatus::Failed, Some(&e.to_string()))?;
            }
        }
        self.changed(Some(id));
        self.store
            .get(id)?
            .ok_or_else(|| anyhow!("Meeting not found"))
    }

    /// Links a stopped meeting to the history entry that transcribes its
    /// recording, and hands that entry the chunks transcribed live.
    fn link_recording(&self, id: i64, duration_secs: i64, samples: u64, entry_id: i64) {
        if let Err(e) = self.store.finish_recording(id, duration_secs, entry_id) {
            error!("Couldn't link meeting {id} to its recording: {e}");
        }
        match self.store.adopt_live_chunks(id, entry_id, samples) {
            Ok(0) => {}
            Ok(n) => info!("Meeting {id} resumes after {n} chunks transcribed live"),
            Err(e) => warn!("Meeting {id} will be transcribed whole: {e}"),
        }
    }

    /// The meeting's transcript so far, while it records or its bot is in
    /// the call.
    pub fn transcript_chunks(&self, id: i64) -> Result<Vec<MeetingTranscriptChunk>> {
        self.store.transcript_chunks(id)
    }

    fn on_transcription_job(self: &Arc<Self>, job: TranscriptionJob) {
        let meeting = self
            .store
            .with_status(MeetingStatus::Transcribing)
            .unwrap_or_default()
            .into_iter()
            .find(|m| m.history_entry_id == Some(job.entry_id));
        let Some(meeting) = meeting else {
            return;
        };

        match job.status {
            TranscriptionJobStatus::Finished => {
                if self.is_local_bot(meeting.id) {
                    self.forget_local_bot_audio(job.entry_id);
                }
                self.summarize(meeting.id)
            }
            TranscriptionJobStatus::Failed { error } => {
                let _ = self
                    .store
                    .set_status(meeting.id, MeetingStatus::Failed, Some(&error));
                self.changed(Some(meeting.id));
            }
            TranscriptionJobStatus::Queued | TranscriptionJobStatus::Running { .. } => {}
        }
    }

    async fn transcript(&self, meeting: &Meeting) -> Option<String> {
        // A bot on this computer records; its transcript is in History.
        if meeting.source == MeetingSource::Bot && meeting.history_entry_id.is_none() {
            return self
                .store
                .transcript(meeting.id)
                .ok()
                .flatten()
                .filter(|t| !t.trim().is_empty());
        }
        let entry_id = meeting.history_entry_id?;
        let history = self.app.state::<Arc<HistoryManager>>();
        let entry = history.get_entry_by_id(entry_id).await.ok()??;
        Some(entry.transcription_text).filter(|t| !t.trim().is_empty())
    }

    /// Writes notes for a transcribed meeting in the background.
    pub fn summarize(self: &Arc<Self>, id: i64) {
        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            if let Err(e) = manager.write_notes(id).await {
                error!("Failed to write notes for meeting {id}: {e}");
            }
            manager.changed(Some(id));
        });
    }

    async fn write_notes(&self, id: i64) -> Result<()> {
        let meeting = self
            .store
            .get(id)?
            .ok_or_else(|| anyhow!("Meeting not found"))?;
        let Some(transcript) = self.transcript(&meeting).await else {
            self.store
                .set_status(id, MeetingStatus::Failed, Some(NO_SPEECH))?;
            return Ok(());
        };

        self.store
            .set_status(id, MeetingStatus::Summarizing, None)?;
        self.changed(Some(id));

        // Each request to the provider has its own timeout and one retry.
        let settings = get_settings(&self.app);
        match notes::generate(&settings, &transcript).await {
            Ok(notes) => self.store.save_notes(id, &notes, !meeting.title.is_empty()),
            // The transcript is still worth reading without notes.
            Err(e) => self.store.set_status(id, MeetingStatus::Ready, Some(&e)),
        }
    }

    /// Transcribes a failed meeting again, or rewrites its notes if the
    /// transcript is already there.
    pub fn retry(self: &Arc<Self>, id: i64) {
        let Ok(Some(meeting)) = self.store.get(id) else {
            return;
        };
        let Some(entry_id) = meeting.history_entry_id else {
            if meeting.source == MeetingSource::Bot {
                self.summarize(id);
            }
            return;
        };
        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            if manager.transcript(&meeting).await.is_some() {
                manager.summarize(id);
                return;
            }
            let _ = manager
                .store
                .set_status(id, MeetingStatus::Transcribing, None);
            manager
                .app
                .state::<Arc<TranscriptionJobManager>>()
                .retry(entry_id);
            manager.changed(Some(id));
        });
    }

    pub async fn detail(&self, id: i64) -> Result<Option<MeetingDetail>> {
        let Some(meeting) = self.store.get(id)? else {
            return Ok(None);
        };
        Ok(Some(MeetingDetail {
            tasks: self.store.tasks(Some(id))?,
            transcript: self.transcript(&meeting).await,
            meeting,
        }))
    }

    /// Deletes the meeting, its tasks and its recording.
    pub async fn delete(&self, id: i64) -> Result<()> {
        if self
            .active
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|a| a.id == id)
        {
            return Err(anyhow!("Stop the meeting before deleting it"));
        }
        if let Some(meeting) = self.store.get(id)? {
            if Self::is_live_bot(&meeting) {
                if let Err(e) = self.stop_bot(id).await {
                    warn!("Couldn't stop the bot of meeting {id}: {e}");
                }
            }
        }
        if let Ok(path) = self.recording_path(id) {
            let _ = std::fs::remove_file(path);
        }
        if let Some(entry_id) = self.store.delete(id)? {
            self.app
                .state::<Arc<TranscriptionJobManager>>()
                .cancel(entry_id);
            let history = self.app.state::<Arc<HistoryManager>>();
            if let Err(e) = history.delete_entry(entry_id).await {
                warn!("Failed to delete the recording of meeting {id}: {e}");
            }
        }
        self.changed(None);
        Ok(())
    }

    /// The client for remote bots: the user's heed-bot-server in server
    /// mode, Vexa otherwise.
    fn vexa(&self) -> Result<Vexa> {
        let settings = get_settings(&self.app);
        let name = local_bot::bot_name(&settings);
        match settings.meeting_bot_mode {
            MeetingBotMode::Server => {
                if settings.meeting_bot_server_url.trim().is_empty() {
                    return Err(anyhow!("Add your bot server's URL first"));
                }
                Vexa::new(
                    &settings.meeting_bot_server_url,
                    &settings.meeting_bot_server_key,
                    &name,
                )
            }
            MeetingBotMode::Local | MeetingBotMode::Vexa => {
                Vexa::new(&settings.vexa_url, &settings.vexa_api_key, &name)
            }
        }
    }

    fn is_live_bot(meeting: &Meeting) -> bool {
        meeting.source == MeetingSource::Bot
            && matches!(
                meeting.status,
                MeetingStatus::Joining | MeetingStatus::Recording
            )
    }

    fn active_bots(&self) -> Vec<Meeting> {
        self.store
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter(Self::is_live_bot)
            .collect()
    }

    /// Live bots whose transcript a server holds, for the poller.
    fn remote_bots(&self) -> Vec<Meeting> {
        self.active_bots()
            .into_iter()
            .filter(|m| !self.is_local_bot(m.id))
            .collect()
    }

    pub fn bot_config(&self) -> MeetingBotConfig {
        let settings = get_settings(&self.app);
        MeetingBotConfig {
            mode: settings.meeting_bot_mode,
            name: settings.meeting_bot_name.clone(),
            default_name: local_bot::default_bot_name(),
            disclosure: settings.meeting_bot_disclosure,
            browser: local_bot::browser_name(),
            server_url: settings.meeting_bot_server_url.clone(),
            server_has_key: !settings.meeting_bot_server_key.trim().is_empty(),
            vexa_url: settings.vexa_url.clone(),
            vexa_has_key: !settings.vexa_api_key.trim().is_empty(),
            ready: bot_ready(&settings),
        }
    }

    pub fn set_bot_config(&self, update: MeetingBotConfigUpdate) {
        let mut settings = get_settings(&self.app);
        settings.meeting_bot_mode = update.mode;
        settings.meeting_bot_name = update.name.trim().chars().take(60).collect();
        settings.meeting_bot_disclosure = update.disclosure;
        settings.meeting_bot_server_url =
            update.server_url.trim().trim_end_matches('/').to_string();
        if let Some(key) = update.server_key {
            settings.meeting_bot_server_key = key.trim().to_string().into();
        }
        let vexa_url = update.vexa_url.trim().trim_end_matches('/');
        settings.vexa_url = if vexa_url.is_empty() {
            VEXA_DEFAULT_URL.to_string()
        } else {
            vexa_url.to_string()
        };
        if let Some(key) = update.vexa_key {
            settings.vexa_api_key = key.trim().to_string().into();
        }
        write_settings(&self.app, settings);
    }

    /// Checks a heed-bot-server answers at `url` and takes the key (the
    /// saved one when `key` is `None`). Returns how many bots it runs.
    pub async fn test_bot_server(&self, url: &str, key: Option<String>) -> Result<usize> {
        let settings = get_settings(&self.app);
        let key = key.unwrap_or_else(|| settings.meeting_bot_server_key.to_string());
        if url.trim().is_empty() {
            return Err(anyhow!("Add your bot server's URL first"));
        }
        Vexa::new(url, &key, "")?.check().await
    }

    /// Sends a bot to the call at `link`, from this computer or a server as
    /// the bot settings say.
    pub async fn send_bot(self: &Arc<Self>, link: &str, title: Option<String>) -> Result<Meeting> {
        if get_settings(&self.app).meeting_bot_mode == MeetingBotMode::Local {
            return self.send_local_bot(link, title).await;
        }
        let target = self.vexa()?.send_bot(link).await?;
        let title = title.map(|t| t.trim().to_string()).unwrap_or_default();
        let started_at = chrono::Utc::now().timestamp();
        let id = self
            .store
            .create_bot(&title, started_at, &target.platform, &target.native_id)?;
        info!("Sent a server bot to meeting {id} ({})", target.platform);

        self.changed(Some(id));
        self.start_polling();
        self.store
            .get(id)?
            .ok_or_else(|| anyhow!("Meeting not found"))
    }

    /// Takes the bot out of the call. Its notes follow once Vexa has the
    /// final transcript.
    pub async fn stop_bot(&self, id: i64) -> Result<()> {
        if self.stop_local_bot(id) {
            return Ok(());
        }
        let (platform, native_id) = self
            .store
            .bot_target(id)?
            .ok_or_else(|| anyhow!("This meeting has no bot"))?;
        self.vexa()?
            .stop_bot(&BotMeeting {
                platform,
                native_id,
            })
            .await?;
        self.stopping.lock().unwrap().insert(id, 0);
        Ok(())
    }

    /// Polls Vexa until no bot meeting is live. One poller at most.
    fn start_polling(self: &Arc<Self>) {
        if self.polling.swap(true, Ordering::AcqRel) {
            return;
        }
        let manager = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("meeting-bots".into())
            .spawn(move || loop {
                let bots = manager.remote_bots();
                if bots.is_empty() {
                    manager.polling.store(false, Ordering::Release);
                    // A bot sent between the check and the store would be
                    // missed; take the poller back if one appeared.
                    if manager.remote_bots().is_empty()
                        || manager.polling.swap(true, Ordering::AcqRel)
                    {
                        return;
                    }
                    continue;
                }
                for meeting in bots {
                    tauri::async_runtime::block_on(manager.poll_bot(meeting));
                }
                std::thread::sleep(POLL_INTERVAL);
            });
        if let Err(e) = spawned {
            error!("Failed to start the meeting bot poller: {e}");
            self.polling.store(false, Ordering::Release);
        }
    }

    async fn poll_bot(self: &Arc<Self>, meeting: Meeting) {
        let id = meeting.id;
        let Ok(Some((platform, native_id))) = self.store.bot_target(id) else {
            return;
        };
        let target = BotMeeting {
            platform,
            native_id,
        };
        let fetched = match self.vexa() {
            Ok(vexa) => vexa.transcript(&target).await,
            Err(e) => Err(e),
        };
        let transcript = match fetched {
            Ok(transcript) => {
                self.poll_errors.lock().unwrap().remove(&id);
                transcript
            }
            Err(e) => {
                warn!("Couldn't read the transcript of meeting {id}: {e}");
                let give_up = {
                    let mut errors = self.poll_errors.lock().unwrap();
                    let count = errors.entry(id).or_insert(0);
                    *count += 1;
                    let give_up = *count >= MAX_POLL_ERRORS;
                    if give_up {
                        errors.remove(&id);
                    }
                    give_up
                };
                if give_up {
                    let _ = self.store.clear_unqueued_chunks(id);
                    // Don't leave a bot recording a call nobody follows.
                    if let Ok(vexa) = self.vexa() {
                        let _ = vexa.stop_bot(&target).await;
                    }
                    let has_transcript = self
                        .store
                        .transcript(id)
                        .ok()
                        .flatten()
                        .is_some_and(|t| !t.trim().is_empty());
                    if has_transcript {
                        let _ = self.store.set_status(id, MeetingStatus::Summarizing, None);
                        self.summarize(id);
                    } else {
                        let _ =
                            self.store
                                .set_status(id, MeetingStatus::Failed, Some(&e.to_string()));
                    }
                    self.changed(Some(id));
                }
                return;
            }
        };

        match self.store.sync_bot_chunks(id, &transcript.completed) {
            Ok(added) => {
                for chunk in added {
                    live::emit(&self.app, chunk);
                }
            }
            Err(e) => warn!("Couldn't keep the live transcript of meeting {id}: {e}"),
        }

        let mut changed = false;
        let saved = self.store.transcript(id).ok().flatten().unwrap_or_default();
        if transcript.text != saved {
            let _ = self.store.set_transcript(id, &transcript.text);
            changed = true;
        }
        let in_call =
            transcript.state == Some(BotState::InCall) || !transcript.text.trim().is_empty();
        if meeting.status == MeetingStatus::Joining && in_call {
            let _ = self.store.set_status(id, MeetingStatus::Recording, None);
            changed = true;
        }

        let elapsed = chrono::Utc::now().timestamp() - meeting.started_at;
        let stopped = {
            let mut stopping = self.stopping.lock().unwrap();
            let polls = stopping.get_mut(&id).map(|polls| {
                *polls += 1;
                *polls
            });
            polls.is_some_and(|polls| polls > POLLS_AFTER_STOP)
        };
        let finished = matches!(transcript.state, Some(BotState::Done | BotState::Failed))
            || stopped
            || elapsed > MAX_BOT_SECS;

        if finished {
            self.stopping.lock().unwrap().remove(&id);
            // The saved transcript takes over from the live one.
            let _ = self.store.clear_unqueued_chunks(id);
            let _ = self.store.set_duration(id, elapsed.max(0));
            if transcript.text.trim().is_empty() {
                let code = if transcript.state == Some(BotState::Failed) {
                    BOT_FAILED
                } else {
                    NO_SPEECH
                };
                let _ = self.store.set_status(id, MeetingStatus::Failed, Some(code));
            } else {
                // Off the live list before the next poll sees it.
                let _ = self.store.set_status(id, MeetingStatus::Summarizing, None);
                self.summarize(id);
            }
            info!("Bot meeting {id} finished");
            changed = true;
        }

        if changed {
            self.changed(Some(id));
        }
    }

    pub fn list(&self) -> Result<Vec<Meeting>> {
        self.store.list()
    }

    /// Tasks of one meeting, or of every meeting.
    pub fn tasks(&self, meeting_id: Option<i64>) -> Result<Vec<MeetingTask>> {
        self.store.tasks(meeting_id)
    }

    pub fn add_task(&self, meeting_id: i64, text: &str) -> Result<MeetingTask> {
        let task = self.store.add_task(meeting_id, text.trim())?;
        self.changed(Some(meeting_id));
        Ok(task)
    }

    pub fn set_task_done(&self, task_id: i64, done: bool) -> Result<()> {
        self.store.set_task_done(task_id, done)?;
        self.changed(None);
        Ok(())
    }

    /// Adds `words` to Custom Words and drops them from the suggestions.
    pub fn learn_words(&self, id: i64, words: Vec<String>) -> Result<()> {
        let mut settings = get_settings(&self.app);
        for word in &words {
            if !settings
                .custom_words
                .iter()
                .any(|w| w.eq_ignore_ascii_case(word))
            {
                settings.custom_words.push(word.clone());
            }
        }
        let custom_words = settings.custom_words.clone();
        write_settings(&self.app, settings);
        // The UI holds its own copy of the list and writes it back whole.
        let _ = self.app.emit(
            "settings-changed",
            serde_json::json!({ "setting": "custom_words", "value": custom_words }),
        );
        self.dismiss_words(id, &words)
    }

    pub fn dismiss_words(&self, id: i64, words: &[String]) -> Result<()> {
        self.store.remove_vocabulary(id, words)?;
        self.changed(Some(id));
        Ok(())
    }
}

type Meetings<'a> = State<'a, Arc<MeetingManager>>;

fn to_string(e: anyhow::Error) -> String {
    e.to_string()
}

#[tauri::command]
#[specta::specta]
pub async fn start_meeting(
    meetings: Meetings<'_>,
    title: Option<String>,
) -> Result<Meeting, String> {
    // Opening a microphone can take seconds (Bluetooth); keep it off the UI.
    let meetings = Arc::clone(&meetings);
    tauri::async_runtime::spawn_blocking(move || meetings.start(title))
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_meeting(meetings: Meetings<'_>) -> Result<Meeting, String> {
    let meetings = Arc::clone(&meetings);
    tauri::async_runtime::spawn_blocking(move || meetings.stop())
        .await
        .map_err(|e| e.to_string())?
        .map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn get_meeting_transcript_chunks(
    meetings: Meetings<'_>,
    meeting_id: i64,
) -> Result<Vec<MeetingTranscriptChunk>, String> {
    meetings.transcript_chunks(meeting_id).map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn change_meeting_detection_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.meeting_detection_enabled = enabled;
    write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_meeting_auto_stop_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.meeting_auto_stop = enabled;
    write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_meeting_bot_config(meetings: Meetings<'_>) -> MeetingBotConfig {
    meetings.bot_config()
}

#[tauri::command]
#[specta::specta]
pub fn set_meeting_bot_config(
    meetings: Meetings<'_>,
    update: MeetingBotConfigUpdate,
) -> Result<(), String> {
    meetings.set_bot_config(update);
    Ok(())
}

/// Calls `GET /bots/status` on a heed-bot-server. Returns its running bots.
#[tauri::command]
#[specta::specta]
pub async fn test_meeting_bot_server(
    meetings: Meetings<'_>,
    url: String,
    key: Option<String>,
) -> Result<u32, String> {
    meetings
        .test_bot_server(&url, key)
        .await
        .map(|n| n as u32)
        .map_err(to_string)
}

/// A bot on this computer's status, while it runs.
#[tauri::command]
#[specta::specta]
pub fn get_meeting_bot_status(meetings: Meetings<'_>, meeting_id: i64) -> Option<MeetingBotStatus> {
    meetings.local_bots.status(meeting_id)
}

#[tauri::command]
#[specta::specta]
pub async fn send_meeting_bot(
    meetings: Meetings<'_>,
    link: String,
    title: Option<String>,
) -> Result<Meeting, String> {
    let meetings = Arc::clone(&meetings);
    meetings.send_bot(&link, title).await.map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_meeting_bot(meetings: Meetings<'_>, id: i64) -> Result<(), String> {
    meetings.stop_bot(id).await.map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn get_active_meeting(meetings: Meetings<'_>) -> Option<Meeting> {
    meetings.active_meeting()
}

#[tauri::command]
#[specta::specta]
pub fn list_meetings(meetings: Meetings<'_>) -> Result<Vec<Meeting>, String> {
    meetings.list().map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub async fn get_meeting(meetings: Meetings<'_>, id: i64) -> Result<Option<MeetingDetail>, String> {
    meetings.detail(id).await.map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn rename_meeting(meetings: Meetings<'_>, id: i64, title: String) -> Result<(), String> {
    meetings.store.rename(id, title.trim()).map_err(to_string)?;
    meetings.changed(Some(id));
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_meeting(meetings: Meetings<'_>, id: i64) -> Result<(), String> {
    meetings.delete(id).await.map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn retry_meeting(meetings: Meetings<'_>, id: i64) {
    meetings.retry(id);
}

#[tauri::command]
#[specta::specta]
pub fn list_meeting_tasks(meetings: Meetings<'_>) -> Result<Vec<MeetingTask>, String> {
    meetings.tasks(None).map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn add_meeting_task(
    meetings: Meetings<'_>,
    meeting_id: i64,
    text: String,
) -> Result<MeetingTask, String> {
    meetings.add_task(meeting_id, &text).map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn set_meeting_task_done(
    meetings: Meetings<'_>,
    task_id: i64,
    done: bool,
) -> Result<(), String> {
    meetings.set_task_done(task_id, done).map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn delete_meeting_task(meetings: Meetings<'_>, task_id: i64) -> Result<(), String> {
    meetings.store.delete_task(task_id).map_err(to_string)?;
    meetings.changed(None);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn learn_meeting_words(
    meetings: Meetings<'_>,
    meeting_id: i64,
    words: Vec<String>,
) -> Result<(), String> {
    meetings.learn_words(meeting_id, words).map_err(to_string)
}

#[tauri::command]
#[specta::specta]
pub fn dismiss_meeting_words(
    meetings: Meetings<'_>,
    meeting_id: i64,
    words: Vec<String>,
) -> Result<(), String> {
    meetings
        .dismiss_words(meeting_id, &words)
        .map_err(to_string)
}
