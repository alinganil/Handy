//! Drives one bot: starts the browser, joins the call through the
//! platform's guest flow, captures its audio, and leaves.
//!
//! The join is a loop rather than a script. Every second the bot looks at
//! the page, does whatever the page asks for next (dismiss a banner, type
//! the name, press join), and feeds what it sees to the [`Lifecycle`]. That
//! copes with platforms showing their screens in a different order, or a
//! screen twice, without a step-by-step script to break.

use anyhow::{anyhow, Context, Result};
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, InsertTextParams,
};
use chromiumoxide::cdp::browser_protocol::page::{CaptureScreenshotFormat, SetBypassCspParams};
use chromiumoxide::cdp::js_protocol::runtime::{
    AddBindingParams, EvaluateParams, EventBindingCalled,
};
use chromiumoxide::layout::Point;
use chromiumoxide::page::ScreenshotParams;
use chromiumoxide::Page;
use futures::StreamExt;
use log::{debug, info, warn};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::browser;
use crate::lifecycle::{BotStatus, EndReason, Lifecycle, Signal, Timeouts};
use crate::pcm::{self, Assembler, AudioFrame};
use crate::platforms::{self, Sel, Toggle, Ui};
use crate::target::MeetingTarget;

const AUDIO_BINDING: &str = "__heedAudio";
const EVENT_BINDING: &str = "__heedEvent";
const AGENT: &str = include_str!("agent.js");
/// Five minutes of 100 ms frames. A consumer further behind loses audio.
const AUDIO_BUFFER: usize = 3000;
/// How often the bot looks at the page.
const STEP: Duration = Duration::from_secs(1);
/// How long before pressing join again if the page didn't move on.
const REJOIN_AFTER: Duration = Duration::from_secs(15);
/// A directory to save a screenshot and the page's text to at every status
/// change, to see what a platform's page showed when a join goes wrong.
pub const DEBUG_DIR_ENV: &str = "HEED_BOT_DEBUG_DIR";
/// Failed page evaluations in a row before the page counts as gone.
const MAX_EVAL_FAILURES: u32 = 30;

/// The words on the bot's video tile.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TileLabels {
    pub taking: String,
    pub paused: String,
}

impl Default for TileLabels {
    fn default() -> Self {
        Self {
            taking: "Taking notes".into(),
            paused: "Notes paused".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BotOptions {
    /// The name the call shows for the bot.
    pub name: String,
    /// The browser to start; found on this machine when `None`.
    pub browser: Option<PathBuf>,
    /// Run without a window. Off only to watch the bot work.
    pub headless: bool,
    /// Chrome's sandbox needs privileges a container usually lacks.
    pub no_sandbox: bool,
    pub timeouts: Timeouts,
    /// Posted once in the meeting chat after the bot is let in.
    pub disclosure: Option<String>,
    /// A chat message matching this regex (case-insensitive, whole message)
    /// makes the bot leave.
    pub stop_phrase: String,
    pub tile: TileLabels,
}

impl Default for BotOptions {
    fn default() -> Self {
        Self {
            name: "Heed Notetaker".into(),
            browser: None,
            headless: true,
            no_sandbox: false,
            timeouts: Timeouts::default(),
            disclosure: None,
            stop_phrase: r#"^\s*["'“‘]?stop notes["'”’]?[.!]*\s*$"#.into(),
            tile: TileLabels::default(),
        }
    }
}

/// The chat message that tells the call who the bot is and how to stop it.
/// A name like "Priya's Notetaker" names Priya as the person it works for.
pub fn disclosure_message(bot_name: &str) -> String {
    match owner_of(bot_name) {
        Some(owner) => format!(
            "Hi, I'm {owner}'s notetaker from Heed. I'm transcribing this meeting for {owner}. \
             Type 'stop notes' in chat or remove me to stop."
        ),
        None => format!(
            "Hi, I'm {}, a notetaker from Heed. I'm transcribing this meeting. \
             Type 'stop notes' in chat or remove me to stop.",
            bot_name.trim()
        ),
    }
}

/// "Priya" from "Priya's Notetaker".
fn owner_of(bot_name: &str) -> Option<&str> {
    let name = bot_name.trim();
    [
        "'s Notetaker",
        "’s Notetaker",
        "'s notetaker",
        "’s notetaker",
    ]
    .iter()
    .find_map(|suffix| name.strip_suffix(suffix))
    .map(str::trim)
    .filter(|owner| !owner.is_empty())
}

/// A change of who is speaking, on the audio's timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerChange {
    /// Milliseconds from the start of the captured audio.
    pub at_ms: u64,
    /// `None` when nobody is shown speaking.
    pub name: Option<String>,
}

/// A bot on its way into, or in, a call.
pub struct BotHandle {
    /// The call's audio, 16 kHz mono, from the moment the bot was let in.
    pub audio: mpsc::Receiver<AudioFrame>,
    pub speakers: mpsc::UnboundedReceiver<SpeakerChange>,
    status: watch::Receiver<BotStatus>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl BotHandle {
    pub fn status(&self) -> BotStatus {
        self.status.borrow().clone()
    }

    /// Every status change, ending with a finished one.
    pub fn status_changes(&self) -> watch::Receiver<BotStatus> {
        self.status.clone()
    }

    /// Something that can tell the bot to leave from elsewhere.
    pub fn leaver(&self) -> Leaver {
        Leaver(self.stop.clone())
    }

    /// Asks the bot to leave the call. It finishes on its own after.
    pub fn leave(&self) {
        let _ = self.stop.send(true);
    }

    /// Waits for the bot to leave and the browser to close.
    pub async fn finished(self) -> BotStatus {
        let _ = self.task.await;
        let status = self.status.borrow().clone();
        status
    }
}

/// Tells a bot to leave, without holding its handle.
#[derive(Clone)]
pub struct Leaver(watch::Sender<bool>);

impl Leaver {
    pub fn leave(&self) {
        let _ = self.0.send(true);
    }
}

pub struct Bot;

/// A started browser, its CDP event loop and its throwaway profile.
struct Launched {
    browser: Browser,
    handler: JoinHandle<()>,
    profile: tempfile::TempDir,
    signals: mpsc::UnboundedSender<Signal>,
    signal_rx: mpsc::UnboundedReceiver<Signal>,
}

async fn launch(options: &BotOptions) -> Result<Launched> {
    let executable = match &options.browser {
        Some(path) => path.clone(),
        None => {
            browser::find()
                .ok_or_else(|| anyhow!("No Chrome, Chromium, Edge or Brave is installed"))?
                .executable
        }
    };
    let profile = tempfile::Builder::new().prefix("heed-bot-").tempdir()?;
    let fake_mic = profile.path().join("silence.wav");
    let fake_camera = profile.path().join("black.y4m");
    std::fs::write(&fake_mic, browser::silent_wav())?;
    std::fs::write(&fake_camera, browser::black_y4m())?;

    let fake_mic = fake_mic.display().to_string();
    let fake_camera = fake_camera.display().to_string();
    // Without leading dashes: chromiumoxide adds them.
    let flags: [(&str, Option<&str>); 16] = [
        ("no-first-run", None),
        ("no-default-browser-check", None),
        ("disable-sync", None),
        ("disable-dev-shm-usage", None),
        ("disable-background-timer-throttling", None),
        ("disable-backgrounding-occluded-windows", None),
        ("disable-renderer-backgrounding", None),
        (
            "disable-features",
            Some("Translate,MediaRouter,DialMediaRouteProvider"),
        ),
        // The call's audio plays, and is captured, without a click.
        ("autoplay-policy", Some("no-user-gesture-required")),
        // Camera and microphone prompts are accepted, and answered with
        // silence and a black frame should the page's tile ever be bypassed.
        ("use-fake-ui-for-media-stream", None),
        ("use-fake-device-for-media-stream", None),
        ("use-file-for-fake-audio-capture", Some(&fake_mic)),
        ("use-file-for-fake-video-capture", Some(&fake_camera)),
        // The selector tables are English.
        ("lang", Some("en-US")),
        ("password-store", Some("basic")),
        // No macOS Keychain prompt for the throwaway profile.
        ("use-mock-keychain", None),
    ];
    let mut config = BrowserConfig::builder()
        .chrome_executable(&executable)
        .user_data_dir(profile.path().join("profile"))
        .disable_default_args()
        .hide()
        .window_size(1280, 800)
        .viewport(None)
        .launch_timeout(Duration::from_secs(30));
    for (key, value) in flags {
        config = match value {
            Some(value) => config.arg((key, value)),
            None => config.arg(key),
        };
    }
    config = if options.headless {
        config.new_headless_mode()
    } else {
        config.with_head()
    };
    if options.no_sandbox {
        config = config.no_sandbox();
    }
    let config = config.build().map_err(|e| anyhow!(e))?;

    let (browser, mut handler) = Browser::launch(config)
        .await
        .with_context(|| format!("Couldn't start {}", executable.display()))?;
    let (signals, signal_rx) = mpsc::unbounded_channel();
    let handler_signals = signals.clone();
    let handler = tokio::spawn(async move {
        while let Some(event) = handler.next().await {
            if let Err(e) = event {
                debug!("CDP: {e}");
            }
        }
        let _ = handler_signals.send(Signal::Crashed("The browser closed".into()));
    });
    Ok(Launched {
        browser,
        handler,
        profile,
        signals,
        signal_rx,
    })
}

impl Launched {
    async fn close(mut self) {
        let _ = self.browser.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.browser.wait()).await;
        self.handler.abort();
    }
}

/// What [`Bot::self_test`] heard.
#[derive(Clone, Debug, Serialize)]
pub struct SelfTest {
    pub browser: String,
    /// Audio frames that came back through the CDP binding.
    pub frames: usize,
    pub seconds: f64,
    /// Loudness of what came back, 0 to 1.
    pub rms: f64,
    /// The pitch of what came back, from zero crossings.
    pub frequency_hz: f64,
    /// The tracks a call gets when it asks for the camera and microphone:
    /// the branded tile and silence.
    pub media: Vec<String>,
}

impl Bot {
    /// Starts a browser and sends the bot into the call. Fails at once when
    /// there's no browser or it won't start; everything after that is
    /// reported through the handle's status.
    pub async fn join(target: MeetingTarget, options: BotOptions) -> Result<BotHandle> {
        let launched = launch(&options).await?;
        let (audio_tx, audio_rx) = mpsc::channel(AUDIO_BUFFER);
        let (speaker_tx, speaker_rx) = mpsc::unbounded_channel();
        let (status_tx, status_rx) = watch::channel(BotStatus::Joining);
        let (stop_tx, stop_rx) = watch::channel(false);

        let page = match prepare_page(&launched.browser, &options, &target).await {
            Ok(page) => page,
            Err(e) => {
                launched.close().await;
                return Err(e);
            }
        };
        let listener = page.event_listener::<EventBindingCalled>().await?;
        tokio::spawn(forward_bindings(
            listener,
            audio_tx,
            speaker_tx,
            launched.signals.clone(),
        ));

        let Launched {
            browser,
            handler,
            profile,
            signal_rx,
            ..
        } = launched;
        let session = Session {
            browser,
            page,
            ui: platforms::ui(target.platform),
            target,
            options,
            eval_failures: 0,
            snapshots: 0,
            _profile: profile,
        };
        let task = tokio::spawn(session.run(status_tx, stop_rx, signal_rx, handler));
        Ok(BotHandle {
            audio: audio_rx,
            speakers: speaker_rx,
            status: status_rx,
            stop: stop_tx,
            task,
        })
    }

    /// Proves the capture path without a meeting: opens `url` with the
    /// agent, plays a 440 Hz tone into it as if from the call, and measures
    /// what arrives through the CDP binding.
    pub async fn self_test(url: &str, options: BotOptions) -> Result<SelfTest> {
        let browser_name = options
            .browser
            .clone()
            .or_else(|| browser::find().map(|b| b.executable))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let launched = launch(&options).await?;
        let result = async {
            let target = MeetingTarget {
                platform: crate::target::Platform::GoogleMeet,
                native_id: "self-test".into(),
                join_url: url.into(),
                passcode: None,
            };
            let page = prepare_page(&launched.browser, &options, &target).await?;
            let listener = page.event_listener::<EventBindingCalled>().await?;
            let (audio_tx, mut audio_rx) = mpsc::channel(AUDIO_BUFFER);
            let (speaker_tx, _speakers) = mpsc::unbounded_channel();
            tokio::spawn(forward_bindings(
                listener,
                audio_tx,
                speaker_tx,
                launched.signals.clone(),
            ));
            page.goto(url).await?;
            page.evaluate("window.__heedBot.testTone(440)").await?;

            let mut samples: Vec<i16> = Vec::new();
            let mut frames = 0;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while let Ok(Some(frame)) = tokio::time::timeout_at(deadline, audio_rx.recv()).await {
                frames += 1;
                samples.extend(frame.samples);
            }
            // What a call would get from the camera and microphone.
            let media: Vec<String> = page
                .evaluate(
                    "navigator.mediaDevices.getUserMedia({audio: true, video: true}).then(s => \
                     s.getTracks().map(t => `${t.kind} ${t.getSettings().width || ''}`.trim()))",
                )
                .await?
                .into_value()
                .unwrap_or_default();
            // The first half second holds the tone starting up.
            let steady = samples.get(8000..).unwrap_or_default();
            let rms = (steady
                .iter()
                .map(|s| (*s as f64 / 32768.0).powi(2))
                .sum::<f64>()
                / steady.len().max(1) as f64)
                .sqrt();
            let crossings = steady
                .windows(2)
                .filter(|w| (w[0] < 0) != (w[1] < 0))
                .count();
            let seconds = steady.len() as f64 / pcm::SAMPLE_RATE as f64;
            Ok(SelfTest {
                browser: browser_name,
                frames,
                seconds: samples.len() as f64 / pcm::SAMPLE_RATE as f64,
                rms,
                frequency_hz: if seconds > 0.0 {
                    crossings as f64 / 2.0 / seconds
                } else {
                    0.0
                },
                media,
            })
        }
        .await;
        launched.close().await;
        result
    }
}

async fn prepare_page(
    browser: &Browser,
    options: &BotOptions,
    target: &MeetingTarget,
) -> Result<Page> {
    let page = browser.new_page("about:blank").await?;
    // Meeting pages forbid injected workers and eval; the agent needs both.
    page.execute(SetBypassCspParams::new(true)).await?;
    page.execute(AddBindingParams::new(AUDIO_BINDING)).await?;
    page.execute(AddBindingParams::new(EVENT_BINDING)).await?;
    if options.headless {
        // Some platforms turn away a browser that says it's headless.
        let agent = browser.user_agent().await?;
        page.set_user_agent(agent.replace("HeadlessChrome", "Chrome"))
            .await?;
    }
    let config = json!({
        "name": options.name,
        "audioBinding": AUDIO_BINDING,
        "eventBinding": EVENT_BINDING,
        "stopPhrase": options.stop_phrase,
        "tile": options.tile,
        "speakers": platforms::ui(target.platform).speakers,
    });
    page.evaluate_on_new_document(AGENT.replace("__HEED_CONFIG__", &config.to_string()))
        .await?;
    Ok(page)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum PageEvent {
    Speaker { name: Option<String> },
    ChatStop { text: String },
    Capture { mode: String, rate: f64 },
    Log { message: String },
}

/// Turns binding calls into audio frames, speaker changes and signals.
async fn forward_bindings(
    mut calls: chromiumoxide::listeners::EventStream<EventBindingCalled>,
    audio: mpsc::Sender<AudioFrame>,
    speakers: mpsc::UnboundedSender<SpeakerChange>,
    signals: mpsc::UnboundedSender<Signal>,
) {
    let mut timeline = Assembler::default();
    let mut dropped = 0u64;
    while let Some(call) = calls.next().await {
        match call.name.as_str() {
            AUDIO_BINDING => match pcm::decode(&call.payload) {
                Ok(raw) => {
                    for frame in timeline.push(raw) {
                        if audio.try_send(frame).is_err() {
                            dropped += 1;
                            if dropped == 1 || dropped.is_multiple_of(100) {
                                warn!("The bot's audio reader is behind; {dropped} frames dropped");
                            }
                        }
                    }
                }
                Err(e) => warn!("Bad audio frame from the page: {e}"),
            },
            EVENT_BINDING => match serde_json::from_str::<PageEvent>(&call.payload) {
                Ok(PageEvent::Speaker { name }) => {
                    let _ = speakers.send(SpeakerChange {
                        at_ms: timeline.position_ms(),
                        name,
                    });
                }
                Ok(PageEvent::ChatStop { text }) => {
                    info!("Asked to stop from the chat: {text:?}");
                    let _ = signals.send(Signal::ChatStop);
                }
                Ok(PageEvent::Capture { mode, rate }) => {
                    info!("Capturing call audio with {mode} at {rate} Hz")
                }
                Ok(PageEvent::Log { message }) => debug!("page: {message}"),
                Err(e) => debug!("Unknown page event {}: {e}", call.payload),
            },
            _ => {}
        }
    }
    if timeline.filled > 0 {
        info!(
            "Filled {} ms of lost audio with silence",
            timeline.filled * 1000 / pcm::SAMPLE_RATE as u64
        );
    }
}

/// How far the join form has got.
#[derive(Default)]
struct Form {
    navigated: bool,
    join_pressed: Option<Instant>,
}

/// What's been done since the bot got in.
#[derive(Default)]
struct Call {
    since: Option<Instant>,
    disclosed: bool,
    disclosure_tries: u32,
    last_count: Option<Instant>,
}

struct Session {
    browser: Browser,
    page: Page,
    ui: &'static Ui,
    target: MeetingTarget,
    options: BotOptions,
    eval_failures: u32,
    /// Snapshots saved to `DEBUG_DIR_ENV`, for their file names.
    snapshots: u32,
    /// The browser profile and fake devices; deleted when the bot ends.
    _profile: tempfile::TempDir,
}

impl Session {
    async fn run(
        mut self,
        status: watch::Sender<BotStatus>,
        mut stop: watch::Receiver<bool>,
        mut signals: mpsc::UnboundedReceiver<Signal>,
        handler: JoinHandle<()>,
    ) {
        let mut lifecycle = Lifecycle::new(self.options.timeouts, Instant::now());
        let mut form = Form::default();
        let mut call = Call::default();
        let mut tick = tokio::time::interval(STEP);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            let mut pending = Vec::new();
            tokio::select! {
                _ = tick.tick() => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        pending.push(Signal::Stop);
                    }
                }
                Some(signal) = signals.recv() => pending.push(signal),
            }

            if pending.is_empty() {
                match lifecycle.status() {
                    BotStatus::Joining => self.fill_form(&mut form).await,
                    BotStatus::Active => {
                        self.in_call(&mut call).await;
                        if let Some(count) = self.participants(&mut call).await {
                            pending.push(Signal::Participants(count));
                        }
                    }
                    _ => {}
                }
                if form.navigated {
                    if let Some(seen) = self.observe().await {
                        pending.push(seen);
                    }
                }
                if self.eval_failures >= MAX_EVAL_FAILURES {
                    pending.push(Signal::Crashed(
                        "The meeting page stopped responding".into(),
                    ));
                }
                pending.push(Signal::Tick);
            }

            for signal in pending {
                let Some(next) = lifecycle.on(signal, Instant::now()) else {
                    continue;
                };
                info!(
                    "Bot in {} {}: {next:?}",
                    self.target.platform, self.target.native_id
                );
                if next == BotStatus::Active {
                    self.went_in().await;
                }
                self.snapshot(next.name()).await;
                let _ = status.send(next);
            }
            if lifecycle.status().is_finished() {
                break;
            }
        }

        // Leave cleanly unless the call already sent the bot away.
        let left_already = matches!(
            lifecycle.status(),
            BotStatus::Ended(EndReason::Removed | EndReason::MeetingEnded)
        );
        if !left_already && form.navigated {
            self.leave().await;
        }
        let _ = self.browser.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.browser.wait()).await;
        handler.abort();
    }

    /// Saves what the page shows, when `DEBUG_DIR_ENV` is set. The
    /// screenshot and text can hold meeting content; this is for debugging
    /// only and off by default.
    async fn snapshot(&mut self, label: &str) {
        let Some(dir) = std::env::var_os(DEBUG_DIR_ENV).map(PathBuf::from) else {
            return;
        };
        self.snapshots += 1;
        let stem = format!(
            "{}-{}-{:02}-{label}",
            self.target.platform, self.target.native_id, self.snapshots
        );
        let _ = std::fs::create_dir_all(&dir);
        let shot = ScreenshotParams::builder()
            .format(CaptureScreenshotFormat::Png)
            .build();
        if let Ok(png) = self.page.screenshot(shot).await {
            let _ = std::fs::write(dir.join(format!("{stem}.png")), png);
        }
        let text: Option<String> = self
            .eval("document.body ? document.body.innerText : ''".into())
            .await;
        let _ = std::fs::write(dir.join(format!("{stem}.txt")), text.unwrap_or_default());
    }

    async fn eval<T: DeserializeOwned>(&mut self, expression: String) -> Option<T> {
        let params = EvaluateParams::builder()
            .expression(expression)
            .return_by_value(true)
            .await_promise(true)
            .build()
            .ok()?;
        match self.page.evaluate_expression(params).await {
            Ok(result) => {
                self.eval_failures = 0;
                result.into_value().ok()
            }
            Err(e) => {
                self.eval_failures += 1;
                debug!("Evaluation failed: {e}");
                None
            }
        }
    }

    /// Calls a helper on `window.__heedBot` with JSON arguments.
    async fn agent<T: DeserializeOwned>(&mut self, method: &str, args: &[Value]) -> Option<T> {
        let args: Vec<String> = args.iter().map(Value::to_string).collect();
        self.eval(format!(
            "window.__heedBot ? window.__heedBot.{method}({}) : null",
            args.join(", ")
        ))
        .await
        .flatten()
    }

    async fn exists(&mut self, spec: &[Sel]) -> bool {
        !spec.is_empty()
            && self
                .agent::<bool>("exists", &[json!(spec)])
                .await
                .unwrap_or(false)
    }

    /// Clicks the first match with a real mouse click, which every web
    /// client accepts; falls back to a scripted click.
    async fn click(&mut self, spec: &[Sel]) -> bool {
        if spec.is_empty() {
            return false;
        }
        #[derive(Deserialize)]
        struct Centre {
            x: f64,
            y: f64,
        }
        let Some(centre) = self
            .agent::<Centre>("locate", &[json!(spec), json!(true)])
            .await
        else {
            return false;
        };
        if self
            .page
            .click(Point::new(centre.x, centre.y))
            .await
            .is_ok()
        {
            return true;
        }
        self.agent::<bool>("click", &[json!(spec)])
            .await
            .unwrap_or(false)
    }

    /// Replaces the text of the first matching field with `text`, typed
    /// through the browser's input pipeline so the page's own handlers see it.
    async fn type_into(&mut self, spec: &[Sel], text: &str) -> bool {
        if !self
            .agent::<bool>("focus", &[json!(spec)])
            .await
            .unwrap_or(false)
        {
            return false;
        }
        self.page.execute(InsertTextParams::new(text)).await.is_ok()
    }

    async fn value(&mut self, spec: &[Sel]) -> Option<String> {
        self.agent("value", &[json!(spec)]).await
    }

    async fn press_enter(&mut self) {
        for kind in [DispatchKeyEventType::KeyDown, DispatchKeyEventType::KeyUp] {
            let mut key = DispatchKeyEventParams::builder()
                .r#type(kind.clone())
                .key("Enter")
                .code("Enter")
                .windows_virtual_key_code(13)
                .native_virtual_key_code(13);
            if kind == DispatchKeyEventType::KeyDown {
                key = key.text("\r");
            }
            if let Ok(key) = key.build() {
                let _ = self.page.execute(key).await;
            }
        }
    }

    /// Whether a mic or camera switch is on, when the page says.
    async fn toggle_on(&mut self, toggle: &Toggle) -> Option<bool> {
        let state: String = self
            .agent(
                "toggle",
                &[
                    json!(toggle.find),
                    json!(toggle.on_when),
                    json!(toggle.off_when),
                ],
            )
            .await?;
        Some(state == "on")
    }

    /// Sets a switch, if the page shows it and it isn't set already.
    async fn set_toggle(&mut self, toggle: &Toggle, on: bool) {
        if self.toggle_on(toggle).await == Some(!on) {
            self.click(toggle.find).await;
        }
    }

    /// One step through the join form: whatever the page shows now.
    async fn fill_form(&mut self, form: &mut Form) {
        if !form.navigated {
            form.navigated = true;
            info!("Bot opening {}", self.target.join_url);
            let url = self.target.join_url.clone();
            // A slow load still goes on in the background; the loop watches.
            let _ = tokio::time::timeout(Duration::from_secs(30), self.page.goto(url)).await;
            self.snapshot("opened").await;
            return;
        }
        let ui = self.ui;
        self.click(ui.dismiss).await;
        if self.click(ui.use_browser).await {
            return;
        }

        if self.exists(ui.name).await {
            let name = self.options.name.clone();
            if self.value(ui.name).await.as_deref() != Some(name.as_str()) {
                self.type_into(ui.name, &name).await;
            }
        }
        if let Some(passcode) = self.target.passcode.clone() {
            if self.exists(ui.passcode).await
                && self.value(ui.passcode).await.is_some_and(|v| v.is_empty())
            {
                self.type_into(ui.passcode, &passcode).await;
            }
        }
        // The microphone stays off; the camera shows the bot's tile.
        self.set_toggle(&ui.mic, false).await;
        self.set_toggle(&ui.camera, true).await;

        let due = form
            .join_pressed
            .is_none_or(|pressed| pressed.elapsed() >= REJOIN_AFTER);
        if due && self.click(ui.join).await {
            info!("Bot asked to join");
            form.join_pressed = Some(Instant::now());
            self.snapshot("join_pressed").await;
        }
    }

    /// Reads the page's state as a signal, most decisive first.
    async fn observe(&mut self) -> Option<Signal> {
        let s = &self.ui.states;
        let table = json!({
            "removed": s.removed,
            "denied": s.denied,
            "guests_blocked": s.guests_blocked,
            "not_found": s.not_found,
            "ended": s.ended,
            "in_call": s.in_call,
            "lobby": s.lobby,
        });
        let seen: Vec<String> = self.agent("probe", &[table]).await?;
        let has = |name: &str| seen.iter().any(|s| s == name);
        if has("removed") {
            Some(Signal::Removed)
        } else if has("denied") {
            Some(Signal::Denied)
        } else if has("guests_blocked") {
            Some(Signal::GuestsBlocked)
        } else if has("not_found") {
            Some(Signal::NotFound)
        } else if has("ended") {
            Some(Signal::MeetingEnded)
        } else if has("in_call") {
            Some(Signal::InCall)
        } else if has("lobby") {
            Some(Signal::InLobby)
        } else {
            None
        }
    }

    async fn went_in(&mut self) {
        let _: Option<bool> = self.agent("startCapture", &[]).await;
        let _: Option<Value> = self.agent("setTaking", &[json!(true)]).await;
        let _: Option<Value> = self.agent("startWatching", &[]).await;
    }

    /// Work that waits until the bot is in: connecting the call's audio,
    /// keeping the microphone off, and the chat disclosure.
    async fn in_call(&mut self, call: &mut Call) {
        let since = *call.since.get_or_insert_with(Instant::now);
        let ui = self.ui;
        if since.elapsed() < Duration::from_secs(60) {
            // Zoom asks how to connect audio; without it, nothing is heard.
            if self.click(ui.join_audio).await {
                info!("Bot joined the call's audio");
            }
            self.set_toggle(&ui.mic, false).await;
        }

        let Some(message) = self.options.disclosure.clone() else {
            return;
        };
        if call.disclosed || call.disclosure_tries >= 8 {
            return;
        }
        call.disclosure_tries += 1;
        if !self.exists(ui.chat_input).await {
            self.click(ui.chat_open).await;
            return;
        }
        if self.type_into(ui.chat_input, &message).await {
            self.press_enter().await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            // Some clients send with their button, not Enter.
            if self
                .value(ui.chat_input)
                .await
                .is_some_and(|v| !v.trim().is_empty())
            {
                self.click(ui.chat_send).await;
            }
            call.disclosed = true;
            info!("Bot posted its disclosure in the chat");
        }
    }

    /// How many are in the call, at most every five seconds. Only a count
    /// the page states (or "you're the only one here") can say the bot is
    /// alone; tiles can only say it isn't, since a hidden tile would
    /// otherwise make the bot leave a call that has people in it.
    async fn participants(&mut self, call: &mut Call) -> Option<usize> {
        if call
            .last_count
            .is_some_and(|last| last.elapsed() < Duration::from_secs(5))
        {
            return None;
        }
        call.last_count = Some(Instant::now());
        let ui = self.ui;
        if self.exists(ui.states.alone).await {
            return Some(1);
        }
        if !ui.participant_count.is_empty() {
            let stated: Option<usize> = self.agent("number", &[json!(ui.participant_count)]).await;
            if let Some(count) = stated.filter(|n| *n > 0) {
                return Some(count);
            }
        }
        let tiles: usize = self
            .agent("count", &[json!(ui.participant_tiles)])
            .await
            .unwrap_or(0);
        (tiles > 1).then_some(tiles)
    }

    async fn leave(&mut self) {
        let ui = self.ui;
        let _: Option<Value> = self.agent("setTaking", &[json!(false)]).await;
        if self.click(ui.leave).await {
            tokio::time::sleep(Duration::from_millis(800)).await;
            self.click(ui.leave_confirm).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disclosure_names_the_owner() {
        let message = disclosure_message("Priya's Notetaker");
        assert_eq!(
            message,
            "Hi, I'm Priya's notetaker from Heed. I'm transcribing this meeting for Priya. \
             Type 'stop notes' in chat or remove me to stop."
        );
        assert!(disclosure_message("Heed Notetaker").starts_with("Hi, I'm Heed Notetaker, a"));
        assert_eq!(owner_of("Jean-Luc’s Notetaker"), Some("Jean-Luc"));
        assert_eq!(owner_of("'s Notetaker"), None);
    }

    #[test]
    fn the_stop_phrase_is_a_whole_message() {
        let stop =
            regex::Regex::new(&format!("(?i){}", BotOptions::default().stop_phrase)).unwrap();
        for text in [
            "stop notes",
            "Stop Notes.",
            " 'STOP NOTES'! ",
            "“stop notes”",
        ] {
            assert!(stop.is_match(text), "{text}");
        }
        // The disclosure itself mentions the phrase and must not trigger it.
        for text in [
            "please don't stop notes yet",
            &disclosure_message("Priya's Notetaker"),
        ] {
            assert!(!stop.is_match(text), "{text}");
        }
    }

    #[test]
    fn the_agent_takes_its_config() {
        assert_eq!(AGENT.matches("__HEED_CONFIG__").count(), 1);
    }
}
