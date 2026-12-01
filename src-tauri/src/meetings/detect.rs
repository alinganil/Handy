//! Notices a call starting and offers to take notes; notices it ending and
//! offers to stop them.
//!
//! Every 2 s a background thread asks Core Audio whether another app holds
//! the microphone. Only when one does does it look for a meeting app: a call
//! app whose process holds the microphone (macOS 14+ names it), or a browser
//! window whose title is a Meet, Zoom, Teams or Webex call. A call counts as
//! started once both hold for about 5 s, and is offered once: after "Not
//! now", or a prompt left to time out, the same call isn't offered again
//! until the microphone has been free for 2 minutes.
//!
//! While Heed records a meeting it watches for the call letting go of the
//! microphone instead, and offers to stop (or stops on its own after a
//! minute, with `meeting_auto_stop`).
//!
//! The decisions are pure ([`Detector`], [`parse_title`], [`find_call`]); only
//! the probes in `macos` touch the system. Elsewhere detection is off.

use log::{info, warn};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};

use super::prompt::{self, MeetingPrompt, MeetingPromptKind};
use super::MeetingManager;
use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crate::settings::get_settings;

/// How often the watcher looks.
const POLL: Duration = Duration::from_secs(2);
/// How long a call must hold before it is offered, and be gone before its
/// end is.
const DEBOUNCE_SECS: f64 = 5.0;
/// A call offered once is offered again only after the microphone has been
/// free this long.
const FORGET_AFTER_SECS: f64 = 120.0;
/// With `meeting_auto_stop`, how long the call must be gone before the
/// notes stop on their own.
const AUTO_STOP_AFTER_SECS: f64 = 60.0;

/// The call apps Heed recognizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeetingApp {
    Zoom,
    Teams,
    FaceTime,
    Slack,
    Discord,
    Webex,
    GoogleMeet,
}

impl MeetingApp {
    /// The product's own name, which isn't translated.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zoom => "Zoom",
            Self::Teams => "Microsoft Teams",
            Self::FaceTime => "FaceTime",
            Self::Slack => "Slack",
            Self::Discord => "Discord",
            Self::Webex => "Webex",
            Self::GoogleMeet => "Google Meet",
        }
    }
}

/// A call in progress, as far as Heed can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub app: MeetingApp,
    /// The meeting code, where the window title shows it (Meet).
    pub code: Option<String>,
}

impl Call {
    /// The link a meeting bot can join, when the code gives one.
    pub fn link(&self) -> Option<String> {
        match (self.app, &self.code) {
            (MeetingApp::GoogleMeet, Some(code)) => Some(format!("https://meet.google.com/{code}")),
            _ => None,
        }
    }

    /// Whether `other` is this call. A code seen only some of the time (a
    /// title that changes) doesn't make it another call.
    fn same(&self, other: &Call) -> bool {
        self.app == other.app
            && (self.code == other.code || self.code.is_none() || other.code.is_none())
    }
}

/// Whether another app holds the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicUse {
    InUse,
    Free,
    /// Heed holds it too and the system can't say who else does.
    Unknown,
}

/// One look at the system.
#[derive(Clone, Debug)]
pub struct Observation {
    pub mic: MicUse,
    /// The call found, if any. Only looked for while the microphone is in
    /// use (or Heed records a meeting).
    pub call: Option<Call>,
    /// The user is dictating; nothing is offered meanwhile.
    pub dictating: bool,
    /// Heed records a meeting on this computer.
    pub recording: bool,
    /// A meeting bot is in a call.
    pub bot_in_call: bool,
}

/// What the watcher should do after a look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    OfferStart(Call),
    OfferStop(Call),
    AutoStop,
    /// Take down the prompt: what it offered no longer applies.
    Withdraw,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Offer {
    Start,
    Stop,
}

/// The decisions behind the prompts, fed one [`Observation`] at a time.
/// Times are seconds on any clock that only goes forward.
#[derive(Default)]
pub struct Detector {
    /// A call seen, and since when, that isn't offered yet.
    pending: Option<(Call, f64)>,
    /// Calls already offered; not again until the microphone rests.
    offered: Vec<Call>,
    mic_free_since: Option<f64>,
    /// The prompt on screen, if it still matters.
    showing: Option<Offer>,
    /// The call of the meeting being recorded, once one was seen.
    meeting_call: Option<Call>,
    /// When that call was last seen to stop.
    call_gone_since: Option<f64>,
    /// The end of the current gap was offered or acted on.
    end_handled: bool,
    was_recording: bool,
}

impl Detector {
    pub fn step(&mut self, now: f64, obs: &Observation, auto_stop: bool) -> Action {
        if obs.mic == MicUse::Free {
            let since = *self.mic_free_since.get_or_insert(now);
            if now - since >= FORGET_AFTER_SECS {
                self.offered.clear();
            }
        } else {
            self.mic_free_since = None;
        }

        if obs.recording {
            self.was_recording = true;
            return self.while_recording(now, obs, auto_stop);
        }
        if self.was_recording {
            // The notes stopped. A call still going was in them: don't
            // offer it again.
            self.was_recording = false;
            for call in self.meeting_call.take().into_iter().chain(obs.call.clone()) {
                self.remember(call);
            }
            self.call_gone_since = None;
            self.end_handled = false;
            if self.showing.take() == Some(Offer::Stop) {
                return Action::Withdraw;
            }
        }

        if obs.bot_in_call {
            self.pending = None;
            return self.withdraw(Offer::Start);
        }
        if obs.dictating {
            // Dictation holds the microphone too; wait until it's done.
            self.pending = None;
            return Action::None;
        }
        let call = match obs.mic {
            MicUse::InUse | MicUse::Unknown => obs.call.clone(),
            MicUse::Free => None,
        };
        let Some(call) = call else {
            self.pending = None;
            return self.withdraw(Offer::Start);
        };
        if self.offered.iter().any(|c| c.same(&call)) {
            self.pending = None;
            return Action::None;
        }
        match &mut self.pending {
            Some((seen, since)) if seen.same(&call) => {
                // Keep the most telling version (with a code).
                if call.code.is_some() {
                    *seen = call.clone();
                }
                if now - *since >= DEBOUNCE_SECS {
                    let (call, _) = self.pending.take().unwrap_or((call, now));
                    self.remember(call.clone());
                    self.showing = Some(Offer::Start);
                    return Action::OfferStart(call);
                }
                Action::None
            }
            _ => {
                self.pending = Some((call, now));
                Action::None
            }
        }
    }

    fn while_recording(&mut self, now: f64, obs: &Observation, auto_stop: bool) -> Action {
        self.pending = None;
        let in_call = match obs.mic {
            MicUse::Free => None,
            MicUse::InUse | MicUse::Unknown => obs.call.clone(),
        };
        if let Some(call) = in_call {
            self.meeting_call = Some(call);
            self.call_gone_since = None;
            self.end_handled = false;
            // A start offer is moot once notes run; a stop offer once the
            // call is back.
            return match self.showing.take() {
                Some(_) => Action::Withdraw,
                None => Action::None,
            };
        }
        if self.showing == Some(Offer::Start) {
            self.showing = None;
            return Action::Withdraw;
        }
        // Notes started without a call (an in-person meeting): nothing ends.
        let Some(call) = self.meeting_call.clone() else {
            return Action::None;
        };
        let since = *self.call_gone_since.get_or_insert(now);
        if self.end_handled {
            return Action::None;
        }
        if auto_stop {
            if now - since >= AUTO_STOP_AFTER_SECS {
                self.end_handled = true;
                return Action::AutoStop;
            }
        } else if now - since >= DEBOUNCE_SECS {
            self.end_handled = true;
            self.showing = Some(Offer::Stop);
            return Action::OfferStop(call);
        }
        Action::None
    }

    fn remember(&mut self, call: Call) {
        if !self.offered.iter().any(|c| c.same(&call)) {
            self.offered.push(call);
        }
    }

    fn withdraw(&mut self, offer: Offer) -> Action {
        if self.showing.as_ref() == Some(&offer) {
            self.showing = None;
            return Action::Withdraw;
        }
        Action::None
    }

    /// The user answered the prompt, or it timed out.
    pub fn answered(&mut self) {
        self.showing = None;
    }
}

static MEET_CODE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b([a-z]{3}-[a-z]{4}-[a-z]{3})\b").expect("valid regex"));
static MEET_TITLE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\b(google )?meet\b").expect("valid regex"));
static ZOOM_TITLE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^Zoom\b|\bZoom (Meeting|Webinar|Workplace)\b").expect("valid regex"));
static WEBEX_TITLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\bwebex\b").expect("valid regex"));

/// The call a browser window's title shows, if it is one: "Meet -
/// abc-defg-hij" (with its code), a Zoom, Teams or Webex web call.
pub fn parse_title(title: &str) -> Option<Call> {
    let title = title.trim();
    if MEET_TITLE.is_match(title) {
        if let Some(code) = MEET_CODE.captures(title).map(|c| c[1].to_string()) {
            return Some(Call {
                app: MeetingApp::GoogleMeet,
                code: Some(code),
            });
        }
        if title.starts_with("Meet") || title.contains("Google Meet") {
            return Some(Call {
                app: MeetingApp::GoogleMeet,
                code: None,
            });
        }
    }
    let app = if ZOOM_TITLE.is_match(title) {
        MeetingApp::Zoom
    } else if title.contains("Microsoft Teams") {
        MeetingApp::Teams
    } else if WEBEX_TITLE.is_match(title) {
        MeetingApp::Webex
    } else {
        return None;
    };
    Some(Call { app, code: None })
}

/// Native call apps, by bundle id prefix (helpers share it).
const NATIVE_APPS: &[(&str, MeetingApp)] = &[
    ("us.zoom.xos", MeetingApp::Zoom),
    ("com.microsoft.teams2", MeetingApp::Teams),
    ("com.microsoft.teams", MeetingApp::Teams),
    ("com.apple.FaceTime", MeetingApp::FaceTime),
    ("com.tinyspeck.slackmacgap", MeetingApp::Slack),
    ("com.hnc.Discord", MeetingApp::Discord),
    ("com.cisco.webexmeetingsapp", MeetingApp::Webex),
    ("Cisco-Systems.Spark", MeetingApp::Webex),
];

/// Browsers whose windows may hold a call, by bundle id, with the prefixes
/// of the processes that capture their microphone.
pub const BROWSERS: &[(&str, &[&str])] = &[
    ("com.google.Chrome", &["com.google.Chrome"]),
    ("company.thebrowser.Browser", &["company.thebrowser"]),
    (
        "com.apple.Safari",
        &["com.apple.Safari", "com.apple.WebKit"],
    ),
    ("com.microsoft.edgemac", &["com.microsoft.edgemac"]),
    ("com.brave.Browser", &["com.brave.Browser"]),
    ("org.mozilla.firefox", &["org.mozilla."]),
];

/// Apps that are open all day; running alone says nothing about a call.
fn always_open(app: MeetingApp) -> bool {
    matches!(
        app,
        MeetingApp::Slack | MeetingApp::Discord | MeetingApp::Teams
    )
}

/// A running app, as the watcher sees it.
#[derive(Clone, Debug)]
pub struct RunningApp {
    pub bundle_id: String,
    pub frontmost: bool,
}

fn holds_mic(mic_users: Option<&[String]>, prefixes: &[&str]) -> bool {
    mic_users.is_none_or(|users| {
        users
            .iter()
            .any(|user| prefixes.iter().any(|p| user.starts_with(p)))
    })
}

/// Whether a browser's windows are worth reading: it may hold the mic.
pub fn browser_may_hold_mic(mic_users: Option<&[String]>, browser: &str) -> bool {
    BROWSERS
        .iter()
        .find(|(id, _)| *id == browser)
        .is_some_and(|(_, prefixes)| holds_mic(mic_users, prefixes))
}

/// The call going on, from who holds the microphone (`None` when the system
/// can't say), the running apps and the titles of browser windows (browser
/// bundle id, title). A call app that holds the microphone wins, then a
/// browser call with a code, then one without. When the holder is unknown,
/// a call app counts if it runs (or, for an app open all day, is in front).
pub fn find_call(
    mic_users: Option<&[String]>,
    apps: &[RunningApp],
    titles: &[(String, String)],
) -> Option<Call> {
    let native = apps.iter().find_map(|running| {
        let (prefix, app) = NATIVE_APPS
            .iter()
            .find(|(prefix, _)| running.bundle_id.starts_with(prefix))?;
        let counts = match mic_users {
            // FaceTime's audio runs in a system daemon, never in its app.
            Some(_) if *app == MeetingApp::FaceTime => running.frontmost,
            Some(users) => users.iter().any(|u| u.starts_with(prefix)),
            None => running.frontmost || !always_open(*app),
        };
        counts.then_some(Call {
            app: *app,
            code: None,
        })
    });
    if mic_users.is_some() && native.is_some() {
        return native;
    }
    let mut browser_calls: Vec<Call> = titles
        .iter()
        .filter(|(browser, _)| browser_may_hold_mic(mic_users, browser))
        .filter_map(|(_, title)| parse_title(title))
        .collect();
    browser_calls.sort_by_key(|call| call.code.is_none());
    browser_calls.into_iter().next().or(native)
}

/// The detector's state, kept for the prompt's answers.
pub struct MeetingWatch {
    detector: Mutex<Detector>,
    /// The call the prompt on screen is about.
    call: Mutex<Option<Call>>,
}

/// What the user chose on the prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MeetingPromptAnswer {
    TakeNotes,
    SendBot,
    NotNow,
    StopNotes,
    KeepGoing,
}

/// Starts watching for calls, on macOS. The setting is read on every look,
/// so turning it off takes effect within a poll.
pub fn start(app: &AppHandle) {
    let watch = Arc::new(MeetingWatch {
        detector: Mutex::new(Detector::default()),
        call: Mutex::new(None),
    });
    app.manage(Arc::clone(&watch));
    if !cfg!(target_os = "macos") {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("meeting-detect".into())
        .spawn(move || {
            let clock = Instant::now();
            loop {
                std::thread::sleep(POLL);
                tick(&app, &watch, clock.elapsed().as_secs_f64());
            }
        });
    if let Err(e) = spawned {
        warn!("Couldn't start watching for meetings: {e}");
    }
}

fn tick(app: &AppHandle, watch: &MeetingWatch, now: f64) {
    let settings = get_settings(app);
    if !settings.meeting_detection_enabled {
        let mut detector = watch.detector.lock().unwrap_or_else(|e| e.into_inner());
        if detector.showing.is_some() {
            prompt::hide(app);
        }
        *detector = Detector::default();
        return;
    }
    let Some(meetings) = app.try_state::<Arc<MeetingManager>>() else {
        return;
    };
    let recording = meetings.is_recording();
    let dictating = crate::tray::dictation_in_progress(app);
    let heed_holds_mic = recording || dictating || settings.always_on_microphone;
    let (mic, call) = probe(heed_holds_mic, recording);
    let obs = Observation {
        mic,
        call,
        dictating,
        recording,
        bot_in_call: meetings.bot_in_call(),
    };

    let action = {
        let mut detector = watch.detector.lock().unwrap_or_else(|e| e.into_inner());
        // A prompt that timed out no longer counts as showing.
        if detector.showing.is_some() && prompt::current().is_none() {
            detector.answered();
        }
        detector.step(now, &obs, settings.meeting_auto_stop)
    };
    match action {
        Action::None => {}
        Action::OfferStart(call) => {
            info!("A call started in {}", call.app.name());
            let can_send_bot = call.link().is_some() && crate::meetings::bot_ready(&settings);
            *watch.call.lock().unwrap_or_else(|e| e.into_inner()) = Some(call.clone());
            prompt::show(
                app,
                MeetingPrompt {
                    kind: MeetingPromptKind::Started,
                    app: call.app.name().to_string(),
                    can_send_bot,
                },
            );
        }
        Action::OfferStop(call) => {
            info!("The call in {} ended", call.app.name());
            *watch.call.lock().unwrap_or_else(|e| e.into_inner()) = Some(call.clone());
            prompt::show(
                app,
                MeetingPrompt {
                    kind: MeetingPromptKind::Ended,
                    app: call.app.name().to_string(),
                    can_send_bot: false,
                },
            );
        }
        Action::AutoStop => {
            info!("The call ended a minute ago; stopping the meeting's notes");
            prompt::hide(app);
            if let Err(e) = meetings.stop() {
                warn!("Couldn't stop the meeting after its call ended: {e}");
            }
        }
        Action::Withdraw => prompt::hide(app),
    }
}

/// Who holds the microphone and, when someone does, the call going on.
#[cfg(target_os = "macos")]
fn probe(heed_holds_mic: bool, recording: bool) -> (MicUse, Option<Call>) {
    let users = macos::mic_users();
    let mic = match &users {
        Some(users) if users.is_empty() => MicUse::Free,
        Some(_) => MicUse::InUse,
        None if !macos::mic_running_somewhere() => MicUse::Free,
        None if heed_holds_mic => MicUse::Unknown,
        None => MicUse::InUse,
    };
    // Nothing to look for: the common case costs two property reads.
    if mic == MicUse::Free && !recording {
        return (mic, None);
    }
    let apps = macos::running_apps();
    let titles = macos::browser_titles(&apps, users.as_deref());
    let running: Vec<RunningApp> = apps.into_iter().map(|(_, app)| app).collect();
    (mic, find_call(users.as_deref(), &running, &titles))
}

#[cfg(not(target_os = "macos"))]
fn probe(_heed_holds_mic: bool, _recording: bool) -> (MicUse, Option<Call>) {
    (MicUse::Free, None)
}

#[tauri::command]
#[specta::specta]
pub fn get_meeting_prompt() -> Option<MeetingPrompt> {
    prompt::current()
}

#[tauri::command]
#[specta::specta]
pub async fn answer_meeting_prompt(
    app: AppHandle,
    watch: State<'_, Arc<MeetingWatch>>,
    meetings: State<'_, Arc<MeetingManager>>,
    answer: MeetingPromptAnswer,
) -> Result<(), String> {
    prompt::hide(&app);
    watch
        .detector
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .answered();
    let call = watch.call.lock().unwrap_or_else(|e| e.into_inner()).take();
    let meetings = Arc::clone(&meetings);
    let done = match answer {
        MeetingPromptAnswer::NotNow | MeetingPromptAnswer::KeepGoing => return Ok(()),
        MeetingPromptAnswer::TakeNotes => {
            // Opening a microphone can take seconds (Bluetooth).
            tauri::async_runtime::spawn_blocking(move || meetings.start(None).map(|_| ()))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!(e.to_string())))
        }
        MeetingPromptAnswer::StopNotes => {
            tauri::async_runtime::spawn_blocking(move || meetings.stop().map(|_| ()))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!(e.to_string())))
        }
        MeetingPromptAnswer::SendBot => match call.and_then(|call| call.link()) {
            Some(link) => meetings.send_bot(&link, None).await.map(|_| ()),
            None => Err(anyhow::anyhow!("The call's link isn't known")),
        },
    };
    // The user is in their call, not in Heed: say so where they'll see it.
    done.map_err(|e| {
        notices::raise(
            &app,
            Notice::new(NoticeCode::MeetingPromptFailed, NoticeSource::Meeting)
                .with_detail(e.to_string()),
        );
        e.to_string()
    })
}

#[cfg(target_os = "macos")]
mod macos {
    //! The system probes. Each is a handful of Core Audio property reads or
    //! Accessibility queries with a short timeout.

    use super::{browser_may_hold_mic, RunningApp, BROWSERS};
    use objc2_app_kit::NSWorkspace;
    use objc2_core_audio::{
        kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioHardwarePropertyDefaultInputDevice,
        kAudioHardwarePropertyProcessObjectList, kAudioObjectPropertyElementMain,
        kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, kAudioProcessPropertyBundleID,
        kAudioProcessPropertyIsRunningInput, kAudioProcessPropertyPID, AudioObjectGetPropertyData,
        AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
        AudioObjectPropertySelector,
    };
    use objc2_core_foundation::{CFRetained, CFString, CFType};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::NonNull;

    const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

    fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        }
    }

    /// A fixed-size property, or `None` if Core Audio refuses it.
    fn property<T: Copy + Default>(
        object: AudioObjectID,
        selector: AudioObjectPropertySelector,
    ) -> Option<T> {
        let addr = address(selector);
        let mut value = T::default();
        let mut size = size_of::<T>() as u32;
        // SAFETY: `value` is a live local of `size` bytes.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&addr),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast(),
            )
        };
        (status == 0 && size as usize == size_of::<T>()).then_some(value)
    }

    /// Whether any process captures from the default input device.
    pub fn mic_running_somewhere() -> bool {
        property::<AudioObjectID>(SYSTEM, kAudioHardwarePropertyDefaultInputDevice)
            .filter(|&device| device != 0)
            .and_then(|device| {
                property::<u32>(device, kAudioDevicePropertyDeviceIsRunningSomewhere)
            })
            .is_some_and(|running| running != 0)
    }

    /// Bundle ids of the processes other than Heed capturing audio input
    /// (empty for a process without one). `None` before macOS 14, where
    /// Core Audio doesn't list processes.
    pub fn mic_users() -> Option<Vec<String>> {
        let addr = address(kAudioHardwarePropertyProcessObjectList);
        let mut size = 0u32;
        // SAFETY: `size` is a live local.
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                SYSTEM,
                NonNull::from(&addr),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
            )
        };
        if status != 0 {
            return None;
        }
        let count = size as usize / size_of::<AudioObjectID>();
        let mut objects: Vec<AudioObjectID> = vec![0; count];
        if count > 0 {
            // SAFETY: `objects` holds `size` bytes.
            let status = unsafe {
                AudioObjectGetPropertyData(
                    SYSTEM,
                    NonNull::from(&addr),
                    0,
                    std::ptr::null(),
                    NonNull::from(&mut size),
                    NonNull::new(objects.as_mut_ptr().cast::<c_void>())?,
                )
            };
            if status != 0 {
                return None;
            }
            objects.truncate(size as usize / size_of::<AudioObjectID>());
        }
        let own = std::process::id() as i32;
        Some(
            objects
                .into_iter()
                .filter(|&object| {
                    property::<u32>(object, kAudioProcessPropertyIsRunningInput)
                        .is_some_and(|running| running != 0)
                })
                .filter(|&object| property::<i32>(object, kAudioProcessPropertyPID) != Some(own))
                .map(|object| bundle_id(object).unwrap_or_default())
                .collect(),
        )
    }

    fn bundle_id(object: AudioObjectID) -> Option<String> {
        let addr = address(kAudioProcessPropertyBundleID);
        let mut value: *const c_void = std::ptr::null();
        let mut size = size_of::<*const c_void>() as u32;
        // SAFETY: `value` receives a +1 CFStringRef on success.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&addr),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast(),
            )
        };
        if status != 0 {
            return None;
        }
        let owned = owned(value)?;
        owned.downcast_ref::<CFString>().map(|s| s.to_string())
    }

    /// Running apps with their process ids.
    pub fn running_apps() -> Vec<(i32, RunningApp)> {
        let workspace = NSWorkspace::sharedWorkspace();
        let frontmost = workspace
            .frontmostApplication()
            .map(|app| app.processIdentifier());
        let apps = workspace.runningApplications();
        (0..apps.count())
            .filter_map(|i| {
                let app = apps.objectAtIndex(i);
                let bundle_id = app.bundleIdentifier()?.to_string();
                let pid = app.processIdentifier();
                Some((
                    pid,
                    RunningApp {
                        bundle_id,
                        frontmost: frontmost == Some(pid),
                    },
                ))
            })
            .collect()
    }

    type AXUIElementRef = *const c_void;
    type AXError = i32;
    /// Long enough for a busy browser, short enough not to stall the watcher.
    const MESSAGING_TIMEOUT_SECS: f32 = 0.25;
    /// Windows read per browser; a call is rarely past the first few.
    const MAX_WINDOWS: isize = 12;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
        fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout: f32) -> AXError;
        fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: *const c_void,
            value: *mut *const c_void,
        ) -> AXError;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    }

    fn owned(ptr: *const c_void) -> Option<CFRetained<CFType>> {
        // SAFETY: callers pass a +1 reference from a Create or Copy function.
        NonNull::new(ptr as *mut CFType).map(|ptr| unsafe { CFRetained::from_raw(ptr) })
    }

    fn as_ptr(object: &CFType) -> *const c_void {
        object as *const CFType as *const c_void
    }

    fn copy_attribute(element: *const c_void, name: &str) -> Option<CFRetained<CFType>> {
        let attribute = CFString::from_str(name);
        let mut value: *const c_void = std::ptr::null();
        // SAFETY: `element` is a live AXUIElement, `attribute` a live
        // CFString, and `value` receives a +1 reference on success.
        let error =
            unsafe { AXUIElementCopyAttributeValue(element, as_ptr(&attribute), &mut value) };
        if error != 0 {
            return None;
        }
        owned(value)
    }

    /// Titles of the windows of every running browser that may be the one
    /// holding the microphone, as (browser bundle id, title). Empty without
    /// Accessibility trust.
    pub fn browser_titles(
        apps: &[(i32, RunningApp)],
        mic_users: Option<&[String]>,
    ) -> Vec<(String, String)> {
        // SAFETY: takes no arguments and only reads the process's trust.
        if unsafe { AXIsProcessTrusted() } == 0 {
            return Vec::new();
        }
        let mut titles = Vec::new();
        for (pid, app) in apps {
            let is_browser = BROWSERS.iter().any(|(id, _)| *id == app.bundle_id);
            if !is_browser || !browser_may_hold_mic(mic_users, &app.bundle_id) {
                continue;
            }
            // SAFETY: returns a +1 reference, which `owned` takes over.
            let Some(element) = owned(unsafe { AXUIElementCreateApplication(*pid) }) else {
                continue;
            };
            // SAFETY: `element` is a live AXUIElement.
            unsafe { AXUIElementSetMessagingTimeout(as_ptr(&element), MESSAGING_TIMEOUT_SECS) };
            let Some(windows) = copy_attribute(as_ptr(&element), "AXWindows") else {
                continue;
            };
            // SAFETY: AXWindows is a CFArray of AXUIElements, alive while
            // `windows` is; the values are borrowed, not owned.
            let count = unsafe { CFArrayGetCount(as_ptr(&windows)) }.min(MAX_WINDOWS);
            for i in 0..count {
                let window = unsafe { CFArrayGetValueAtIndex(as_ptr(&windows), i) };
                if window.is_null() {
                    continue;
                }
                let title = copy_attribute(window, "AXTitle")
                    .and_then(|t| t.downcast_ref::<CFString>().map(|s| s.to_string()));
                if let Some(title) = title.filter(|t| !t.is_empty()) {
                    titles.push((app.bundle_id.clone(), title));
                }
            }
        }
        titles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meet(code: Option<&str>) -> Call {
        Call {
            app: MeetingApp::GoogleMeet,
            code: code.map(str::to_string),
        }
    }

    fn zoom() -> Call {
        Call {
            app: MeetingApp::Zoom,
            code: None,
        }
    }

    fn obs(mic: MicUse, call: Option<Call>) -> Observation {
        Observation {
            mic,
            call,
            dictating: false,
            recording: false,
            bot_in_call: false,
        }
    }

    fn recording(mic: MicUse, call: Option<Call>) -> Observation {
        Observation {
            recording: true,
            ..obs(mic, call)
        }
    }

    /// Steps every 2 s from `from` until `until`; the actions that weren't
    /// `None`, with when.
    fn run(
        detector: &mut Detector,
        from: f64,
        until: f64,
        observation: &Observation,
        auto_stop: bool,
    ) -> Vec<(f64, Action)> {
        let mut out = Vec::new();
        let mut now = from;
        while now <= until {
            let action = detector.step(now, observation, auto_stop);
            if action != Action::None {
                out.push((now, action));
            }
            now += 2.0;
        }
        out
    }

    #[test]
    fn a_call_is_offered_once_it_has_held_for_five_seconds() {
        let mut d = Detector::default();
        let seen = obs(MicUse::InUse, Some(zoom()));
        assert_eq!(run(&mut d, 0.0, 4.0, &seen, false), vec![]);
        assert_eq!(
            run(&mut d, 6.0, 30.0, &seen, false),
            vec![(6.0, Action::OfferStart(zoom()))]
        );
    }

    #[test]
    fn a_blip_shorter_than_the_debounce_is_ignored() {
        let mut d = Detector::default();
        let seen = obs(MicUse::InUse, Some(zoom()));
        assert_eq!(d.step(0.0, &seen, false), Action::None);
        assert_eq!(d.step(2.0, &obs(MicUse::Free, None), false), Action::None);
        assert_eq!(d.step(4.0, &seen, false), Action::None);
        assert_eq!(d.step(6.0, &seen, false), Action::None);
        assert_eq!(d.step(10.0, &seen, false), Action::OfferStart(zoom()));
    }

    #[test]
    fn the_microphone_or_the_app_alone_is_not_a_call() {
        let mut d = Detector::default();
        assert!(run(&mut d, 0.0, 60.0, &obs(MicUse::InUse, None), false).is_empty());
        assert!(run(&mut d, 62.0, 120.0, &obs(MicUse::Free, Some(zoom())), false).is_empty());
    }

    #[test]
    fn dictation_and_bots_are_ignored() {
        let mut d = Detector::default();
        let dictating = Observation {
            dictating: true,
            ..obs(MicUse::Unknown, Some(zoom()))
        };
        assert!(run(&mut d, 0.0, 30.0, &dictating, false).is_empty());
        let bot = Observation {
            bot_in_call: true,
            ..obs(MicUse::InUse, Some(zoom()))
        };
        assert!(run(&mut d, 32.0, 60.0, &bot, false).is_empty());
    }

    #[test]
    fn not_now_holds_until_the_microphone_rests_two_minutes() {
        let mut d = Detector::default();
        let call = obs(MicUse::InUse, Some(meet(Some("abc-defg-hij"))));
        assert_eq!(run(&mut d, 0.0, 6.0, &call, false).len(), 1);
        d.answered();
        // Still going, and back after a short break: not offered again.
        assert!(run(&mut d, 8.0, 60.0, &call, false).is_empty());
        assert!(run(&mut d, 62.0, 100.0, &obs(MicUse::Free, None), false).is_empty());
        assert!(run(&mut d, 102.0, 140.0, &call, false).is_empty());
        // The microphone rests two minutes: a new call there is offered.
        assert!(run(&mut d, 142.0, 270.0, &obs(MicUse::Free, None), false).is_empty());
        assert_eq!(
            run(&mut d, 272.0, 290.0, &call, false),
            vec![(278.0, Action::OfferStart(meet(Some("abc-defg-hij"))))]
        );
    }

    #[test]
    fn a_code_showing_up_later_is_the_same_call() {
        let mut d = Detector::default();
        assert_eq!(
            d.step(0.0, &obs(MicUse::InUse, Some(meet(None))), false),
            Action::None
        );
        let with_code = obs(MicUse::InUse, Some(meet(Some("abc-defg-hij"))));
        assert_eq!(
            run(&mut d, 2.0, 6.0, &with_code, false),
            vec![(6.0, Action::OfferStart(meet(Some("abc-defg-hij"))))]
        );
        d.answered();
        assert!(run(
            &mut d,
            8.0,
            30.0,
            &obs(MicUse::InUse, Some(meet(None))),
            false
        )
        .is_empty());
        // Another app is another call.
        assert_eq!(
            run(&mut d, 32.0, 40.0, &obs(MicUse::InUse, Some(zoom())), false),
            vec![(38.0, Action::OfferStart(zoom()))]
        );
    }

    #[test]
    fn the_prompt_is_withdrawn_when_the_call_goes_or_notes_start() {
        let mut d = Detector::default();
        let call = obs(MicUse::InUse, Some(zoom()));
        run(&mut d, 0.0, 6.0, &call, false);
        assert_eq!(
            d.step(8.0, &obs(MicUse::Free, None), false),
            Action::Withdraw
        );

        let mut d = Detector::default();
        run(&mut d, 0.0, 6.0, &call, false);
        assert_eq!(
            d.step(8.0, &recording(MicUse::Unknown, Some(zoom())), false),
            Action::Withdraw
        );
    }

    #[test]
    fn the_end_of_the_call_is_offered_while_recording() {
        let mut d = Detector::default();
        let in_call = recording(MicUse::InUse, Some(zoom()));
        assert!(run(&mut d, 0.0, 60.0, &in_call, false).is_empty());
        let ended = recording(MicUse::Free, None);
        assert_eq!(
            run(&mut d, 62.0, 120.0, &ended, false),
            vec![(68.0, Action::OfferStop(zoom()))]
        );
        // The notes stop: the prompt goes, and the call isn't offered anew.
        assert_eq!(
            d.step(122.0, &obs(MicUse::InUse, Some(zoom())), false),
            Action::Withdraw
        );
        assert!(run(
            &mut d,
            124.0,
            160.0,
            &obs(MicUse::InUse, Some(zoom())),
            false
        )
        .is_empty());
    }

    #[test]
    fn auto_stop_waits_a_minute_and_a_returning_call_resets_it() {
        let mut d = Detector::default();
        run(
            &mut d,
            0.0,
            10.0,
            &recording(MicUse::InUse, Some(zoom())),
            true,
        );
        let ended = recording(MicUse::Free, None);
        // A short drop (rejoining) doesn't count.
        assert!(run(&mut d, 12.0, 50.0, &ended, true).is_empty());
        run(
            &mut d,
            52.0,
            54.0,
            &recording(MicUse::InUse, Some(zoom())),
            true,
        );
        assert_eq!(
            run(&mut d, 56.0, 200.0, &ended, true),
            vec![(116.0, Action::AutoStop)]
        );
    }

    #[test]
    fn notes_without_a_call_never_end_on_their_own() {
        let mut d = Detector::default();
        let in_person = recording(MicUse::Unknown, None);
        assert!(run(&mut d, 0.0, 300.0, &in_person, true).is_empty());
        assert!(run(
            &mut d,
            302.0,
            400.0,
            &recording(MicUse::Unknown, None),
            false
        )
        .is_empty());
    }

    #[test]
    fn reads_calls_from_browser_titles() {
        assert_eq!(
            parse_title("Meet - abc-defg-hij"),
            Some(meet(Some("abc-defg-hij")))
        );
        assert_eq!(
            parse_title("Meet – xyz-abcd-efg - Camera and microphone recording - Google Chrome"),
            Some(meet(Some("xyz-abcd-efg")))
        );
        assert_eq!(parse_title("Google Meet"), Some(meet(None)));
        assert_eq!(parse_title("Zoom Meeting"), Some(zoom()));
        assert_eq!(parse_title("Zoom"), Some(zoom()));
        assert_eq!(
            parse_title("Meeting with Priya | Microsoft Teams").map(|c| c.app),
            Some(MeetingApp::Teams)
        );
        assert_eq!(
            parse_title("Cisco Webex Meetings").map(|c| c.app),
            Some(MeetingApp::Webex)
        );
        // Not calls.
        assert_eq!(parse_title("How to zoom in on a photo"), None);
        assert_eq!(parse_title("Inbox (3) - Gmail"), None);
        assert_eq!(parse_title("abc-defg-hij notes.txt"), None);
        assert_eq!(parse_title("Meetup: Rust Berlin"), None);
    }

    #[test]
    fn meet_links_come_from_the_code() {
        assert_eq!(
            meet(Some("abc-defg-hij")).link().as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(meet(None).link(), None);
        assert_eq!(zoom().link(), None);
    }

    fn running(bundle_id: &str, frontmost: bool) -> RunningApp {
        RunningApp {
            bundle_id: bundle_id.into(),
            frontmost,
        }
    }

    #[test]
    fn the_app_holding_the_microphone_names_the_call() {
        let apps = [
            running("com.tinyspeck.slackmacgap", false),
            running("us.zoom.xos", false),
            running("com.google.Chrome", true),
        ];
        let titles = [(
            "com.google.Chrome".to_string(),
            "Meet - abc-defg-hij".to_string(),
        )];

        let zoom_holds = ["us.zoom.xos".to_string()];
        assert_eq!(find_call(Some(&zoom_holds), &apps, &titles), Some(zoom()));

        let chrome_holds = ["com.google.Chrome.helper".to_string()];
        assert_eq!(
            find_call(Some(&chrome_holds), &apps, &titles),
            Some(meet(Some("abc-defg-hij")))
        );

        // A voice memo holds it: Slack merely running is no call.
        let memo = ["com.apple.VoiceMemos".to_string()];
        assert_eq!(find_call(Some(&memo), &apps, &titles), None);
    }

    #[test]
    fn without_process_names_running_apps_and_titles_decide() {
        // Slack open all day isn't a call; Zoom running is.
        let slack = [running("com.tinyspeck.slackmacgap", false)];
        assert_eq!(find_call(None, &slack, &[]), None);
        let slack_front = [running("com.tinyspeck.slackmacgap", true)];
        assert_eq!(
            find_call(None, &slack_front, &[]).map(|c| c.app),
            Some(MeetingApp::Slack)
        );
        // A browser call with a code wins over a bare app.
        let apps = [running("us.zoom.xos", false)];
        let titles = [(
            "org.mozilla.firefox".to_string(),
            "Meet - abc-defg-hij".to_string(),
        )];
        assert_eq!(
            find_call(None, &apps, &titles),
            Some(meet(Some("abc-defg-hij")))
        );
    }
}
