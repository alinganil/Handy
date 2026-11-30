//! System tray icon and menu.
//!
//! The tray is driven by a single *desired state* snapshot ([`TrayDesired`])
//! that callers update through [`set_tray_state`], [`refresh_tray_icon`] and
//! [`update_tray_menu`]. Every such call just records intent and schedules a
//! single applier on the main thread, which diffs the desired snapshot against
//! what is currently displayed and touches the native tray only for the parts
//! that actually changed. Requests that arrive while an apply is pending are
//! coalesced into it, so bursts of state changes never queue up native work.
//!
//! Why: native tray updates are the lever we control for the macOS tray
//! disappearance bug (tauri-apps/tauri#12060, Handy #1948). Before this, every
//! recording cycle rebuilt the full menu 3-6 times from several threads, and
//! concurrent rebuilds could interleave and leave a stale menu behind.
//!
//! Exception: [`set_tray_visibility`] and [`recreate_tray_icon`] call the tray
//! directly. Visibility is a separate attribute that never participates in the
//! icon/menu diff, both are rare and user-initiated, and Tauri marshals them
//! onto the main thread so they serialize with the applier anyway. Re-showing
//! a hidden tray relies on tray-icon recreating it from the last applied
//! icon/menu/tooltip, so those must only ever be set through the applier.

use crate::managers::history::{HistoryEntry, HistoryManager};
use crate::managers::model::{ModelInfo, ModelManager};
use crate::managers::transcription::TranscriptionManager;
use crate::notices::{self, NoticeCode};
use crate::settings;
use crate::tray_i18n::get_tray_translations;
use log::{debug, error, info, trace, warn};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::Thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIcon;
use tauri::{AppHandle, Manager, Theme};
use tauri_plugin_clipboard_manager::ClipboardExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconState {
    Idle,
    Recording,
    Transcribing,
}

impl TrayIconState {
    /// Recording and Transcribing share the same menu ("Cancel" instead of the
    /// model submenu), so only the idle/busy distinction matters for the menu.
    fn is_busy(self) -> bool {
        self != TrayIconState::Idle
    }
}

/// Everything the tray *menu* (and tooltip) depends on. When two snapshots
/// compare equal the menu is not rebuilt.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MenuInputs {
    busy: bool,
    /// A background transcription holds the model, so it can't be switched
    /// or unloaded.
    models_locked: bool,
    /// macOS Secure Input is blocking keyboard shortcuts.
    secure_input: bool,
    /// The notice to show as a menu line.
    notice: Option<NoticeCode>,
    model_loaded: bool,
    selected_model: String,
    /// `(id, name)` of downloaded models, sorted by name.
    downloaded_models: Vec<(String, String)>,
    locale: String,
    update_checks_enabled: bool,
    /// The language submenu, when the selected model has languages to pick.
    language: Option<LanguageMenu>,
}

/// What the language submenu shows: `(code, name)` entries, with codes as
/// language identities, the spelling `selected_language` is saved in.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LanguageMenu {
    /// The checked entry: `auto` or a code.
    active: String,
    /// Auto works for this model and these languages. When it doesn't, or
    /// needs the detector download, it's shown greyed out, as in settings.
    auto_enabled: bool,
    /// The person's spoken languages the model hears, in their order, plus
    /// the active language when it isn't one of them.
    main: Vec<(String, String)>,
    /// The model's other languages, by name, in an "Other Languages" submenu.
    others: Vec<(String, String)>,
}

/// Complete description of what the tray should look like.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayDesired {
    icon_path: &'static str,
    menu: MenuInputs,
    /// Text beside the icon: the meeting timer on macOS.
    title: Option<String>,
}

struct TrayInner {
    /// Intent set by [`set_tray_state`].
    icon_state: TrayIconState,
    /// A meeting is recording. It lights the icon but leaves the dictation
    /// menu alone, since dictation still works during a meeting.
    meeting: bool,
    /// When the meeting started, in Unix seconds. Set when the meeting flag
    /// flips, then corrected once from `MeetingManager` by the animation thread.
    meeting_started_at: Option<i64>,
    /// `meeting_started_at` came from `MeetingManager`.
    meeting_start_resolved: bool,
    /// What the mark is doing on top of the state's icon.
    pose: Pose,
    /// When `pose` gives way to the next one (or, at rest, the next blink).
    pose_until: Instant,
    /// Blinks left before the animation thread goes quiet.
    blinks_left: u8,
    /// The animation thread is running.
    animating: bool,
    /// The animation thread, to wake it early when the state changes.
    animator: Option<Thread>,
    /// Latest computed snapshot, waiting to be (or just) applied.
    desired: Option<TrayDesired>,
    /// Icon the native tray currently shows. Only updated when `set_icon`
    /// succeeds, so a failed update is retried on the next sync.
    applied_icon: Option<&'static str>,
    /// Inputs the native menu was last successfully built from. The tooltip
    /// is derived from the same inputs and set best-effort alongside the menu;
    /// it is not tracked separately.
    applied_menu: Option<MenuInputs>,
    /// Title the native tray currently shows. The tray starts without one.
    applied_title: Option<Option<String>>,
    /// An apply is scheduled on the main thread.
    pending: bool,
    /// Decoded icons by resource path so the main thread never touches disk.
    icons: HashMap<&'static str, Image<'static>>,
    /// Handed out to each sync request in trigger order, so a slow request
    /// can't overwrite the snapshot of one that was triggered after it.
    next_seq: u64,
    /// Sequence number of the request that produced `desired`.
    desired_seq: u64,
}

impl TrayInner {
    /// The state the icon shows: a meeting looks like a recording.
    fn shown_state(&self) -> TrayIconState {
        if self.icon_state == TrayIconState::Idle && self.meeting {
            TrayIconState::Recording
        } else {
            self.icon_state
        }
    }

    /// Steps the animation if the current pose has run its time. Returns
    /// whether the pose changed.
    fn advance(&mut self, now: Instant) -> bool {
        if now < self.pose_until {
            return false;
        }
        let recording = self.shown_state() == TrayIconState::Recording;
        let next = match self.pose {
            // At rest the deadline is the next blink.
            Pose::Rest if !recording => {
                if self.blinks_left == 0 {
                    return false;
                }
                self.blinks_left -= 1;
                if self.shown_state() == TrayIconState::Idle {
                    Pose::Blink(0)
                } else {
                    Pose::Rest
                }
            }
            pose => pose.next(recording),
        };
        if matches!(self.pose, Pose::Sleep(_)) && next == Pose::Rest {
            self.blinks_left = BLINKS_AFTER_RECORDING;
        }
        let changed = next != self.pose;
        self.set_pose(next, now);
        changed
    }

    fn set_pose(&mut self, pose: Pose, now: Instant) {
        self.pose = pose;
        self.pose_until = now + pose.hold();
    }

    /// When the animation thread should next wake, or `None` when there's
    /// nothing left to animate and it can exit.
    fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let pose = match self.pose {
            Pose::Rest if self.blinks_left == 0 => None,
            _ => Some(self.pose_until),
        };
        let timer = self
            .meeting_started_at
            .filter(|_| SHOWS_MEETING_TIMER)
            .map(|started_at| now + until_next_second(started_at));
        match (pose, timer) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// What the mark is doing beyond its state's resting icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pose {
    /// The state's own icon.
    Rest,
    /// Uncurling into a recording; a step of the wake frames.
    Wake(usize),
    /// The breathing loop; an index into `RECORDING_FRAMES`.
    Breathe(usize),
    /// Curling back after a recording; a step of the sleep frames.
    Sleep(usize),
    /// A dot blink at idle; a step of the blink frames.
    Blink(usize),
}

impl Pose {
    /// How long the pose holds. At rest it's the gap before the next blink.
    fn hold(self) -> Duration {
        match self {
            Pose::Rest => blink_gap(),
            Pose::Wake(_) => WAKE_STEP,
            Pose::Breathe(_) => FRAME_INTERVAL,
            Pose::Sleep(_) => SLEEP_STEP,
            Pose::Blink(_) => BLINK_STEP,
        }
    }

    /// The pose that follows this one.
    fn next(self, recording: bool) -> Pose {
        match (self, recording) {
            (Pose::Wake(step), true) if step + 1 < WAKE_FRAMES => Pose::Wake(step + 1),
            (Pose::Wake(_), true) => Pose::Breathe(0),
            (Pose::Breathe(step), true) => Pose::Breathe((step + 1) % RECORDING_FRAMES.len()),
            (_, true) => Pose::Wake(0),
            (Pose::Sleep(step), false) if step + 1 < SLEEP_FRAMES => Pose::Sleep(step + 1),
            (Pose::Blink(step), false) if step + 1 < BLINK_FRAMES => Pose::Blink(step + 1),
            (Pose::Wake(_) | Pose::Breathe(_), false) => Pose::Sleep(0),
            (_, false) => Pose::Rest,
        }
    }
}

/// Dot sizes the recording icon steps through, so it breathes.
const RECORDING_FRAMES: [usize; 4] = [0, 1, 2, 1];
const FRAME_INTERVAL: Duration = Duration::from_millis(350);
/// Wake, sleep and blink frames, from `scripts/render-tray-frames.ts`.
const WAKE_FRAMES: usize = 4;
const SLEEP_FRAMES: usize = 4;
const BLINK_FRAMES: usize = 2;
const WAKE_STEP: Duration = Duration::from_millis(70);
const SLEEP_STEP: Duration = Duration::from_millis(80);
const BLINK_STEP: Duration = Duration::from_millis(70);
/// Blinks after a recording ends, 20-40 s apart, before the thread exits.
const BLINKS_AFTER_RECORDING: u8 = 2;
const BLINK_GAP_MIN_MS: u64 = 20_000;
const BLINK_GAP_SPREAD_MS: u64 = 20_000;
/// `TrayIcon::set_title` puts text beside the icon only in the macOS menu bar.
const SHOWS_MEETING_TIMER: bool = cfg!(target_os = "macos");

/// A pseudo-random gap between blinks, so they don't feel mechanical.
fn blink_gap() -> Duration {
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| u64::from(now.subsec_nanos()) % BLINK_GAP_SPREAD_MS)
        .unwrap_or(0);
    Duration::from_millis(BLINK_GAP_MIN_MS + jitter)
}

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| now.as_millis() as i64)
        .unwrap_or(0)
}

/// Time until the meeting timer next ticks over, plus a little slack so the
/// thread wakes just after the boundary rather than just before it.
fn until_next_second(started_at: i64) -> Duration {
    let elapsed_ms = (unix_millis() - started_at * 1000).max(0);
    Duration::from_millis((1000 - elapsed_ms % 1000) as u64 + 5)
}

/// `m:ss`, or `h:mm:ss` from an hour on.
fn format_elapsed(secs: i64) -> String {
    let secs = secs.max(0);
    let (hours, minutes, seconds) = (secs / 3600, secs / 60 % 60, secs % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Tauri managed state owning the tray's desired/applied snapshots.
pub struct TrayState(Mutex<TrayInner>);

impl TrayState {
    pub fn new() -> Self {
        Self(Mutex::new(TrayInner {
            icon_state: TrayIconState::Idle,
            meeting: false,
            meeting_started_at: None,
            meeting_start_resolved: false,
            pose: Pose::Rest,
            pose_until: Instant::now(),
            blinks_left: 0,
            animating: false,
            animator: None,
            desired: None,
            applied_icon: None,
            applied_menu: None,
            applied_title: Some(None),
            pending: false,
            icons: HashMap::new(),
            next_seq: 0,
            desired_seq: 0,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, TrayInner> {
        self.0.lock().unwrap_or_else(|poisoned| {
            warn!("Tray state mutex was poisoned, recovering");
            poisoned.into_inner()
        })
    }
}

impl Default for TrayState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppTheme {
    Dark,
    Light,
    Colored, // Pink/colored theme for Linux
}

/// Gets the current app theme, with Linux defaulting to Colored theme
pub fn get_current_theme(app: &AppHandle) -> AppTheme {
    if cfg!(target_os = "linux") {
        // On Linux, always use the colored theme
        AppTheme::Colored
    } else {
        // On Windows the tray icon sits on the taskbar, which follows the
        // *system* theme (SystemUsesLightTheme), not the app theme. With the
        // "Custom" personalization mode the two can differ (e.g. dark taskbar
        // + light apps), and the window theme would pick an icon that is
        // invisible against the taskbar.
        #[cfg(target_os = "windows")]
        if let Some(theme) = windows_taskbar_theme() {
            return theme;
        }

        // On other platforms, map system theme to our app theme
        if let Some(main_window) = app.get_webview_window("main") {
            match main_window.theme().unwrap_or(Theme::Dark) {
                Theme::Light => AppTheme::Light,
                Theme::Dark => AppTheme::Dark,
                _ => AppTheme::Dark, // Default fallback
            }
        } else {
            AppTheme::Dark
        }
    }
}

/// Reads the Windows taskbar theme from the registry.
///
/// Returns None if the value is missing (older Windows 10 builds default to a
/// dark taskbar there, but falling back to the window theme is safer than
/// guessing).
#[cfg(target_os = "windows")]
fn windows_taskbar_theme() -> Option<AppTheme> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let personalize = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .ok()?;
    let system_uses_light: u32 = personalize.get_value("SystemUsesLightTheme").ok()?;
    Some(if system_uses_light == 1 {
        AppTheme::Light
    } else {
        AppTheme::Dark
    })
}

/// Gets the appropriate icon path for the given theme and state.
///
/// `badge` marks the idle icon while something needs attention (a notice, or
/// macOS Secure Input). Busy states keep their normal icons. The menu line says
/// what's wrong, so the badge doesn't vary by level.
pub fn get_icon_path(theme: AppTheme, state: TrayIconState, badge: bool) -> &'static str {
    if badge && state == TrayIconState::Idle {
        return match theme {
            AppTheme::Dark => "resources/tray_idle_warning.png",
            AppTheme::Light => "resources/tray_idle_warning_dark.png",
            AppTheme::Colored => "resources/heed_warning.png",
        };
    }
    match (theme, state) {
        // Dark theme uses light icons
        (AppTheme::Dark, TrayIconState::Idle) => "resources/tray_idle.png",
        (AppTheme::Dark, TrayIconState::Recording) => "resources/tray_recording.png",
        (AppTheme::Dark, TrayIconState::Transcribing) => "resources/tray_transcribing.png",
        // Light theme uses dark icons
        (AppTheme::Light, TrayIconState::Idle) => "resources/tray_idle_dark.png",
        (AppTheme::Light, TrayIconState::Recording) => "resources/tray_recording_dark.png",
        (AppTheme::Light, TrayIconState::Transcribing) => "resources/tray_transcribing_dark.png",
        // Colored theme uses the ink tile icons (for Linux)
        (AppTheme::Colored, TrayIconState::Idle) => "resources/heed.png",
        (AppTheme::Colored, TrayIconState::Recording) => "resources/recording.png",
        (AppTheme::Colored, TrayIconState::Transcribing) => "resources/transcribing.png",
    }
}

/// Sets the recording state shown by the tray (icon + Cancel/model menu).
pub fn set_tray_state(app: &AppHandle, state: TrayIconState) {
    sync_tray_with(app, |inner| inner.icon_state = state);
}

/// Shows a meeting recording in the tray icon, with a timer beside it.
pub fn set_meeting_recording(app: &AppHandle, recording: bool) {
    let flipped_at = unix_millis() / 1000;
    sync_tray_with(app, |inner| {
        if recording && !inner.meeting {
            inner.meeting_started_at = Some(flipped_at);
            inner.meeting_start_resolved = false;
        } else if !recording {
            inner.meeting_started_at = None;
        }
        inner.meeting = recording;
    });
}

/// The icon for `pose` laid over the state's own icon.
fn posed_icon_path(theme: AppTheme, shown: TrayIconState, pose: Pose, badge: bool) -> &'static str {
    let recording = shown == TrayIconState::Recording;
    match pose {
        Pose::Wake(step) if recording => motion_icon_path(&theme, Motion::Wake, step),
        Pose::Breathe(frame) if recording => recording_icon_path(&theme, frame),
        Pose::Sleep(step) if !recording => motion_icon_path(&theme, Motion::Sleep, step),
        Pose::Blink(step) if shown == TrayIconState::Idle && !badge => {
            motion_icon_path(&theme, Motion::Blink, step)
        }
        _ if recording => recording_icon_path(&theme, 0),
        _ => get_icon_path(theme, shown, badge),
    }
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    Wake,
    Sleep,
    Blink,
}

/// A wake, sleep or blink frame. Wake and sleep paths contain "recording", so
/// they keep their color; blink frames are template images like the idle icon.
fn motion_icon_path(theme: &AppTheme, motion: Motion, step: usize) -> &'static str {
    const WAKE: [[&str; WAKE_FRAMES]; 3] = [
        [
            "resources/tray_recording_wake_1.png",
            "resources/tray_recording_wake_2.png",
            "resources/tray_recording_wake_3.png",
            "resources/tray_recording_wake_4.png",
        ],
        [
            "resources/tray_recording_wake_1_dark.png",
            "resources/tray_recording_wake_2_dark.png",
            "resources/tray_recording_wake_3_dark.png",
            "resources/tray_recording_wake_4_dark.png",
        ],
        [
            "resources/recording_wake_1.png",
            "resources/recording_wake_2.png",
            "resources/recording_wake_3.png",
            "resources/recording_wake_4.png",
        ],
    ];
    const SLEEP: [[&str; SLEEP_FRAMES]; 3] = [
        [
            "resources/tray_recording_sleep_1.png",
            "resources/tray_recording_sleep_2.png",
            "resources/tray_recording_sleep_3.png",
            "resources/tray_recording_sleep_4.png",
        ],
        [
            "resources/tray_recording_sleep_1_dark.png",
            "resources/tray_recording_sleep_2_dark.png",
            "resources/tray_recording_sleep_3_dark.png",
            "resources/tray_recording_sleep_4_dark.png",
        ],
        [
            "resources/recording_sleep_1.png",
            "resources/recording_sleep_2.png",
            "resources/recording_sleep_3.png",
            "resources/recording_sleep_4.png",
        ],
    ];
    const BLINK: [[&str; BLINK_FRAMES]; 3] = [
        [
            "resources/tray_idle_blink_1.png",
            "resources/tray_idle_blink_2.png",
        ],
        [
            "resources/tray_idle_blink_1_dark.png",
            "resources/tray_idle_blink_2_dark.png",
        ],
        ["resources/heed_blink_1.png", "resources/heed_blink_2.png"],
    ];
    let row = match theme {
        AppTheme::Dark => 0,
        AppTheme::Light => 1,
        AppTheme::Colored => 2,
    };
    let frames: &[&'static str] = match motion {
        Motion::Wake => &WAKE[row],
        Motion::Sleep => &SLEEP[row],
        Motion::Blink => &BLINK[row],
    };
    frames[step.min(frames.len() - 1)]
}

/// The recording icon for `frame` of the breathing animation.
fn recording_icon_path(theme: &AppTheme, frame: usize) -> &'static str {
    match (theme, RECORDING_FRAMES[frame % RECORDING_FRAMES.len()]) {
        (AppTheme::Dark, 0) => "resources/tray_recording.png",
        (AppTheme::Dark, 1) => "resources/tray_recording_1.png",
        (AppTheme::Dark, _) => "resources/tray_recording_2.png",
        (AppTheme::Light, 0) => "resources/tray_recording_dark.png",
        (AppTheme::Light, 1) => "resources/tray_recording_1_dark.png",
        (AppTheme::Light, _) => "resources/tray_recording_2_dark.png",
        (AppTheme::Colored, 0) => "resources/recording.png",
        (AppTheme::Colored, 1) => "resources/recording_1.png",
        (AppTheme::Colored, _) => "resources/recording_2.png",
    }
}

/// Runs the tray animation: wake, breathing, sleep, the meeting timer and a
/// couple of blinks afterwards. One thread at most, started on demand; it
/// exits once nothing is left to animate, so an idle app has no thread.
fn ensure_animation(app: &AppHandle) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    {
        let mut inner = state.lock();
        if inner.animating {
            // It may be parked until a far-off blink; let it re-plan.
            if let Some(thread) = &inner.animator {
                thread.unpark();
            }
            return;
        }
        inner.animating = true;
    }
    let ticker = app.clone();
    match std::thread::Builder::new()
        .name("tray-animation".into())
        .spawn(move || run_animation(&ticker))
    {
        Ok(handle) => {
            let mut inner = state.lock();
            if inner.animating {
                inner.animator = Some(handle.thread().clone());
            }
        }
        Err(err) => {
            error!("Failed to start the tray animation: {err}");
            state.lock().animating = false;
        }
    }
}

fn run_animation(app: &AppHandle) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let mut timer_secs: Option<i64> = None;
    loop {
        let (deadline, resolve_start) = {
            let mut inner = state.lock();
            let Some(deadline) = inner.next_deadline(Instant::now()) else {
                inner.animating = false;
                inner.animator = None;
                return;
            };
            let resolve = SHOWS_MEETING_TIMER && inner.meeting && !inner.meeting_start_resolved;
            (deadline, resolve)
        };
        if resolve_start {
            resolve_meeting_start(app);
        }

        // Woken early by `ensure_animation` when the state changes.
        std::thread::park_timeout(deadline.saturating_duration_since(Instant::now()));

        let (changed, started_at) = {
            let mut inner = state.lock();
            (inner.advance(Instant::now()), inner.meeting_started_at)
        };
        let secs = started_at.map(|started_at| unix_millis() / 1000 - started_at);
        let ticked = secs != timer_secs;
        timer_secs = secs;
        if changed || (ticked && SHOWS_MEETING_TIMER) {
            sync_tray(app);
        }
    }
}

/// Takes the meeting's own start time, so the timer matches the meeting view.
/// Called from the animation thread: `MeetingManager` holds its lock while it
/// flips the tray's meeting flag, so this must not run inside that call.
fn resolve_meeting_start(app: &AppHandle) {
    let started_at = app
        .try_state::<Arc<crate::meetings::MeetingManager>>()
        .and_then(|meetings| meetings.active_meeting())
        .map(|meeting| meeting.started_at);
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let mut inner = state.lock();
    if inner.meeting {
        inner.meeting_start_resolved = true;
        if started_at.is_some() {
            inner.meeting_started_at = started_at;
        }
    }
}

/// Whether a dictation is recording, transcribing or delivering. Every start,
/// finish and cancel sets the tray state, so it's the record of that.
pub fn dictation_in_progress(app: &AppHandle) -> bool {
    app.try_state::<TrayState>()
        .is_some_and(|state| state.lock().icon_state.is_busy())
}

/// Re-syncs the tray after something other than the recording state changed
/// (theme, Secure Input warning, notices). The recording state itself is
/// preserved.
pub fn refresh_tray_icon(app: &AppHandle) {
    sync_tray(app);
}

/// Re-syncs the tray after something the menu depends on changed (model
/// list/selection/loaded state, language, settings).
pub fn update_tray_menu(app: &AppHandle) {
    sync_tray(app);
}

/// Rebuild the menu even if nothing it shows changed: clicking a check item
/// toggles it natively, so re-picking the active one would leave it unchecked.
pub fn rebuild_tray_menu(app: &AppHandle) {
    sync_tray_with(app, |inner| inner.applied_menu = None);
}

/// Records the current desired tray state and schedules one apply on the main
/// thread (or lets an already-pending apply pick it up). Never blocks on the
/// main thread.
///
/// The snapshot (settings, model list, loaded state) is computed on the
/// *calling* thread on purpose: the main-thread applier must not take manager
/// locks that a worker may hold across slow work (see #1716).
pub fn sync_tray(app: &AppHandle) {
    sync_tray_with(app, |_| {});
}

fn sync_tray_with(app: &AppHandle, update: impl FnOnce(&mut TrayInner)) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };

    // Record intent and claim a sequence number in one critical section, so
    // sequence order == the order in which state changes were requested.
    let (seq, icon_state, shown, pose, meeting_started_at, animate) = {
        let mut inner = state.lock();
        let was_recording = inner.shown_state() == TrayIconState::Recording;
        update(&mut inner);
        let recording = inner.shown_state() == TrayIconState::Recording;
        if recording != was_recording {
            let pose = if recording {
                Pose::Wake(0)
            } else {
                Pose::Sleep(0)
            };
            inner.blinks_left = 0;
            inner.set_pose(pose, Instant::now());
        }
        inner.next_seq += 1;
        (
            inner.next_seq,
            inner.icon_state,
            inner.shown_state(),
            inner.pose,
            inner.meeting_started_at,
            recording != was_recording || (inner.pose != Pose::Rest && !inner.animating),
        )
    };

    // Tray not built yet (early secure-input monitor callbacks). The intent
    // is kept and picked up by the first sync after the tray exists.
    if app.try_state::<TrayIcon>().is_none() {
        return;
    }

    let desired = compute_desired(app, icon_state, shown, pose, meeting_started_at);
    if animate {
        ensure_animation(app);
    }

    // Decode the icon off the main thread, once per path, outside the lock.
    let needs_icon = !state.lock().icons.contains_key(desired.icon_path);
    let loaded_icon = if needs_icon {
        match load_tray_icon(
            app.path()
                .resolve(desired.icon_path, tauri::path::BaseDirectory::Resource),
        ) {
            Ok(image) => Some(image),
            Err(err) => {
                error!("Failed to load tray icon '{}': {err}", desired.icon_path);
                None
            }
        }
    } else {
        None
    };

    let schedule = {
        let mut inner = state.lock();
        if let Some(image) = loaded_icon {
            inner.icons.insert(desired.icon_path, image);
        }
        if seq < inner.desired_seq {
            // A request triggered after this one already stored its snapshot
            // (and scheduled an apply). Ours is stale; drop it.
            trace!(
                "tray sync: request {seq} superseded by {}",
                inner.desired_seq
            );
            return;
        }
        inner.desired = Some(desired);
        inner.desired_seq = seq;
        // If an apply is already pending it will read the snapshot we just
        // stored; otherwise schedule one.
        !std::mem::replace(&mut inner.pending, true)
    };

    if schedule {
        post_apply(app);
    } else {
        trace!("tray sync: apply already pending");
    }
}

fn compute_desired(
    app: &AppHandle,
    icon_state: TrayIconState,
    shown: TrayIconState,
    pose: Pose,
    meeting_started_at: Option<i64>,
) -> TrayDesired {
    let settings = settings::get_settings(app);
    let theme = get_current_theme(app);
    let secure_input = crate::secure_input::tray_warning_active(app);
    let notice = notices::tray_headline(app);
    let badge = secure_input || notice.is_some();
    let tm = app.state::<Arc<TranscriptionManager>>();
    let model_loaded = tm.is_model_loaded();
    let models_locked = tm.job_active();

    let mut downloaded_models: Vec<(String, String)> = app
        .state::<Arc<ModelManager>>()
        .get_available_models()
        .into_iter()
        .filter(|m| m.is_downloaded)
        .map(|m| (m.id, m.name))
        .collect();
    downloaded_models.sort_by(|a, b| a.1.cmp(&b.1));
    // The busy menu has no language submenu, so skip the detector lookup (a
    // disk probe) on the dictation path. Going idle rebuilds it fresh.
    let model_manager = app.state::<Arc<ModelManager>>();
    let language = if icon_state.is_busy() {
        None
    } else {
        model_manager
            .get_model_info(&settings.selected_model)
            .and_then(|model| {
                language_menu(
                    &settings,
                    &model,
                    model_manager.language_detector_path().is_some(),
                )
            })
    };

    let title = meeting_started_at
        .filter(|_| SHOWS_MEETING_TIMER && settings.tray_show_meeting_timer)
        .map(|started_at| format_elapsed(unix_millis() / 1000 - started_at));

    TrayDesired {
        icon_path: posed_icon_path(theme, shown, pose, badge),
        title,
        menu: MenuInputs {
            busy: icon_state.is_busy(),
            models_locked,
            secure_input,
            notice: notice.map(|notice| notice.code),
            model_loaded,
            selected_model: settings.selected_model,
            downloaded_models,
            locale: settings.app_language,
            update_checks_enabled: settings.update_checks_enabled,
            language,
        },
    }
}

/// The language submenu for `model`, mirroring the settings window's picker:
/// what's checked is what transcription will use. `None` when there's
/// nothing to choose between.
fn language_menu(
    settings: &settings::AppSettings,
    model: &ModelInfo,
    detector_ready: bool,
) -> Option<LanguageMenu> {
    use crate::catalog::language_identity;
    use crate::language_detection::LanguageStatus;

    if !model.supports_language_selection {
        return None;
    }

    let (active, auto_enabled) =
        match crate::language_detection::status_for(settings, Some(model), detector_ready) {
            LanguageStatus::Auto => ("auto".to_string(), true),
            LanguageStatus::Selected { language } => (language_identity(&language), true),
            LanguageStatus::DetectorMissing { fallback: language }
            | LanguageStatus::AutoUnavailable { language, .. } => {
                (language_identity(&language), false)
            }
        };

    let mut codes: Vec<String> = Vec::new();
    for code in model
        .supported_languages
        .iter()
        .map(|c| language_identity(c))
    {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }

    let mut main: Vec<String> = Vec::new();
    let spoken = settings
        .spoken_languages
        .iter()
        .map(|c| language_identity(c));
    for code in spoken.chain((active != "auto").then(|| active.clone())) {
        if codes.contains(&code) && !main.contains(&code) {
            main.push(code);
        }
    }

    let named = |code: &String| (code.clone(), crate::languages::language_name(code));
    let mut others: Vec<(String, String)> = codes
        .iter()
        .filter(|code| !main.contains(code))
        .map(named)
        .collect();
    others.sort_by(|a, b| a.1.cmp(&b.1));

    if usize::from(auto_enabled) + main.len() + others.len() < 2 {
        return None;
    }
    Some(LanguageMenu {
        active,
        auto_enabled,
        main: main.iter().map(named).collect(),
        others,
    })
}

fn language_submenu(
    app: &AppHandle,
    strings: &crate::tray_i18n::TrayStrings,
    menu: &LanguageMenu,
) -> tauri::Result<Submenu<tauri::Wry>> {
    let active_label = if menu.active == "auto" {
        strings.auto_language.clone()
    } else {
        crate::languages::language_name(&menu.active)
    };
    let submenu = Submenu::with_id(
        app,
        "language_submenu",
        format!("{} ({})", strings.language, active_label),
        true,
    )?;
    let item = |code: &str, label: &str, enabled: bool| {
        CheckMenuItem::with_id(
            app,
            format!("language_select:{code}"),
            label,
            enabled,
            menu.active == code,
            None::<&str>,
        )
    };

    submenu.append(&item("auto", &strings.auto_language, menu.auto_enabled)?)?;
    if !menu.main.is_empty() {
        submenu.append(&PredefinedMenuItem::separator(app)?)?;
        for (code, name) in &menu.main {
            submenu.append(&item(code, name, true)?)?;
        }
    }
    if !menu.others.is_empty() {
        submenu.append(&PredefinedMenuItem::separator(app)?)?;
        let others = Submenu::with_id(app, "language_others", &strings.other_languages, true)?;
        for (code, name) in &menu.others {
            others.append(&item(code, name, true)?)?;
        }
        submenu.append(&others)?;
    }
    Ok(submenu)
}

fn post_apply(app: &AppHandle) {
    let handle = app.clone();
    if let Err(err) = app.run_on_main_thread(move || apply_on_main(&handle)) {
        // Event loop is gone (shutdown). Clear `pending` so a later call, if
        // any, doesn't wait forever for an apply that will never run.
        error!("Failed to dispatch tray update to the main thread: {err}");
        if let Some(state) = app.try_state::<TrayState>() {
            state.lock().pending = false;
        }
    }
}

/// The single writer to the native tray. Runs on the main thread.
fn apply_on_main(app: &AppHandle) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let Some(tray) = app.try_state::<TrayIcon>() else {
        return;
    };

    let started = Instant::now();
    let (desired, icon, icon_changed, menu_changed, title_changed) = {
        let mut inner = state.lock();
        inner.pending = false;
        let Some(desired) = inner.desired.clone() else {
            return;
        };
        let icon_changed = inner.applied_icon != Some(desired.icon_path);
        let menu_changed = inner.applied_menu.as_ref() != Some(&desired.menu);
        let title_changed = inner.applied_title.as_ref() != Some(&desired.title);
        if !icon_changed && !menu_changed && !title_changed {
            trace!("tray apply: nothing changed");
            return;
        }
        let icon = inner.icons.get(desired.icon_path).cloned();
        (desired, icon, icon_changed, menu_changed, title_changed)
    };

    // Each part is recorded as applied only if its native call succeeded, so a
    // transient failure is retried on the next sync instead of being
    // remembered as displayed.
    let mut icon_ok = false;
    if icon_changed {
        match icon {
            // Recording keeps its color (the dot); everything else follows
            // the menu bar as a template image.
            Some(image) => match tray
                .set_icon_with_as_template(Some(image), !desired.icon_path.contains("recording"))
            {
                Ok(()) => icon_ok = true,
                Err(err) => error!("Failed to update tray icon '{}': {err}", desired.icon_path),
            },
            None => error!("Tray icon '{}' is not loaded", desired.icon_path),
        }
    }

    let mut menu_ok = false;
    if menu_changed {
        match build_menu(app, &desired.menu) {
            Ok((menu, tooltip)) => match tray.set_menu(Some(menu)) {
                Ok(()) => {
                    menu_ok = true;
                    // Best-effort: logged, not retried. The tooltip is cosmetic
                    // and can only fail on Windows, where a failing
                    // Shell_NotifyIcon call means the icon is failing too.
                    // Gating `menu_ok` on it would re-run the full menu
                    // rebuild on every sync for the cheapest mutation.
                    if let Err(err) = tray.set_tooltip(Some(tooltip)) {
                        error!("Failed to set tray tooltip: {err}");
                    }
                }
                Err(err) => error!("Failed to set tray menu: {err}"),
            },
            Err(err) => error!("Failed to build tray menu: {err}"),
        }
    }

    let mut title_ok = false;
    if title_changed {
        match tray.set_title(desired.title.as_deref()) {
            Ok(()) => title_ok = true,
            Err(err) => error!("Failed to set tray title: {err}"),
        }
    }

    {
        let mut inner = state.lock();
        if icon_ok {
            inner.applied_icon = Some(desired.icon_path);
        }
        if title_ok {
            inner.applied_title = Some(desired.title.clone());
        }
        if menu_ok {
            inner.applied_menu = Some(desired.menu.clone());
        }
    }

    debug!(
        "tray apply: icon={} menu={} busy={} took={:?}",
        if icon_changed {
            desired.icon_path
        } else {
            "unchanged"
        },
        if menu_changed { "rebuilt" } else { "unchanged" },
        desired.menu.busy,
        started.elapsed()
    );
}

fn load_tray_icon(resolved_icon_path: tauri::Result<PathBuf>) -> tauri::Result<Image<'static>> {
    let resolved_icon_path = resolved_icon_path?;
    Image::from_path(&resolved_icon_path).map(Image::to_owned)
}

pub fn tray_tooltip() -> String {
    version_label()
}

fn version_label() -> String {
    if cfg!(debug_assertions) {
        format!("Heed v{} (Dev)", env!("CARGO_PKG_VERSION"))
    } else {
        format!("Heed v{}", env!("CARGO_PKG_VERSION"))
    }
}

/// Builds the tray menu and tooltip for the given inputs. Pure with respect
/// to app state: everything it depends on is in `inputs`, plus the
/// process-constant `HANDY_DISABLE_UPDATER` env flag behind
/// `update_checks_forced_disabled()`, which cannot change during a run.
fn build_menu(app: &AppHandle, inputs: &MenuInputs) -> tauri::Result<(Menu<tauri::Wry>, String)> {
    let strings = get_tray_translations(Some(inputs.locale.clone()));

    // Secure Input warning entry (macOS): clicking opens the settings window
    // where the full warning banner explains the situation. Locales that
    // haven't translated the key yet get the English string rather than a
    // blank menu item (build.rs emits "" for missing keys).
    let secure_input_warning = if inputs.secure_input {
        let label = if strings.secure_input_warning.is_empty() {
            get_tray_translations(Some("en".to_string())).secure_input_warning
        } else {
            strings.secure_input_warning.clone()
        };
        Some(MenuItem::with_id(
            app,
            "secure_input_warning",
            &label,
            true,
            None::<&str>,
        )?)
    } else {
        None
    };

    // Clicking opens the window, where the footer has the details.
    let notice_line = inputs
        .notice
        .map(|code| {
            let label = code.tray_title(&strings);
            MenuItem::with_id(app, "notice", label, true, None::<&str>)
        })
        .transpose()?;

    // Platform-specific accelerators
    #[cfg(target_os = "macos")]
    let (settings_accelerator, quit_accelerator) = (Some("Cmd+,"), Some("Cmd+Q"));
    #[cfg(not(target_os = "macos"))]
    let (settings_accelerator, quit_accelerator) = (Some("Ctrl+,"), Some("Ctrl+Q"));

    // Create common menu items
    let version_label = version_label();
    let version_i = MenuItem::with_id(app, "version", &version_label, false, None::<&str>)?;
    let settings_i = MenuItem::with_id(
        app,
        "settings",
        &strings.settings,
        true,
        settings_accelerator,
    )?;
    let check_updates_i = MenuItem::with_id(
        app,
        "check_updates",
        &strings.check_updates,
        inputs.update_checks_enabled,
        None::<&str>,
    )?;
    let copy_last_transcript_i = MenuItem::with_id(
        app,
        "copy_last_transcript",
        &strings.copy_last_transcript,
        true,
        None::<&str>,
    )?;
    let paste_last_transcript_i = MenuItem::with_id(
        app,
        "paste_last_transcript",
        &strings.paste_last_transcript,
        true,
        None::<&str>,
    )?;
    let quit_i = MenuItem::with_id(app, "quit", &strings.quit, true, quit_accelerator)?;
    let separator = || PredefinedMenuItem::separator(app);

    let menu = if inputs.busy {
        let cancel_i = MenuItem::with_id(app, "cancel", &strings.cancel, true, None::<&str>)?;
        Menu::with_items(
            app,
            &[
                &version_i,
                &separator()?,
                &cancel_i,
                &separator()?,
                &copy_last_transcript_i,
                &paste_last_transcript_i,
                &separator()?,
                &settings_i,
                &check_updates_i,
                &separator()?,
                &quit_i,
            ],
        )?
    } else {
        // Build model submenu — label is the active model name
        let submenu_label = inputs
            .downloaded_models
            .iter()
            .find(|(id, _)| *id == inputs.selected_model)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| strings.model.clone());

        let model_submenu =
            Submenu::with_id(app, "model_submenu", &submenu_label, !inputs.models_locked)?;
        for (id, name) in &inputs.downloaded_models {
            let is_active = *id == inputs.selected_model;
            let item_id = format!("model_select:{}", id);
            let item = CheckMenuItem::with_id(app, &item_id, name, true, is_active, None::<&str>)?;
            model_submenu.append(&item)?;
        }

        let unload_model_i = MenuItem::with_id(
            app,
            "unload_model",
            &strings.unload_model,
            inputs.model_loaded && !inputs.models_locked,
            None::<&str>,
        )?;

        let menu = Menu::with_items(
            app,
            &[
                &version_i,
                &separator()?,
                &copy_last_transcript_i,
                &paste_last_transcript_i,
                &separator()?,
                &model_submenu,
                &unload_model_i,
                &separator()?,
                &settings_i,
                &check_updates_i,
                &separator()?,
                &quit_i,
            ],
        )?;
        // Right below the model submenu: version, separator, copy, paste,
        // separator, model.
        if let Some(language) = &inputs.language {
            menu.insert(&language_submenu(app, &strings, language)?, 6)?;
        }
        menu
    };

    // When update checks are forced off (e.g. HANDY_DISABLE_UPDATER, set by
    // the Nix package), the item is dropped from the menu rather than shown
    // disabled — it can never do anything in that case, and a disabled item
    // still shifts every entry below it by one position. A manually-disabled
    // toggle in Debug Settings keeps the old greyed-out behavior via the
    // enabled flag.
    if settings::update_checks_forced_disabled() {
        menu.remove(&check_updates_i)?;
    }

    // Both layouts start with [version, separator, ...]; slot the warnings in
    // right below the version line so they're the first actionable thing seen.
    let mut tooltip = version_label;
    let mut position = 2;
    if let Some(warning_item) = secure_input_warning {
        menu.insert(&warning_item, position)?;
        position += 1;
        tooltip = format!("{} — {}", tooltip, warning_item.text().unwrap_or_default());
    }
    if let Some(notice_item) = notice_line {
        menu.insert(&notice_item, position)?;
        position += 1;
    }
    if position > 2 {
        menu.insert(&separator()?, position)?;
    }

    Ok((menu, tooltip))
}

fn last_transcript_text(entry: &HistoryEntry) -> &str {
    entry
        .post_processed_text
        .as_deref()
        .unwrap_or(&entry.transcription_text)
}

pub fn set_tray_visibility(app: &AppHandle, visible: bool) {
    let tray = app.state::<TrayIcon>();
    if let Err(e) = tray.set_visible(visible) {
        error!("Failed to set tray visibility: {}", e);
    } else {
        info!("Tray visibility set to: {}", visible);
    }
}

/// Recovery for the macOS tray-disappearance bug (#1948, tauri-apps/tauri#12060):
/// the `NSStatusItem` can silently vanish with no error surfaced to the app.
/// Hiding and re-showing the tray recreates it with its current icon, menu and
/// tooltip. Called when the user "relaunches" Handy while it is already running
/// (`RunEvent::Reopen` for Spotlight/Finder/Dock, the single-instance callback
/// for a second process) — the natural "where did my icon go?" moment — so a
/// relaunch brings the icon back without a full quit.
#[cfg(target_os = "macos")]
pub fn recreate_tray_icon(app: &AppHandle) {
    let no_tray = app
        .try_state::<crate::cli::CliArgs>()
        .map(|args| args.no_tray)
        .unwrap_or(false);
    if no_tray || !settings::get_settings(app).show_tray_icon {
        return;
    }
    let Some(tray) = app.try_state::<TrayIcon>() else {
        return;
    };
    info!("Recreating tray icon on relaunch");
    if let Err(e) = tray.set_visible(false).and_then(|_| tray.set_visible(true)) {
        error!("Failed to recreate tray icon: {}", e);
    }
}

/// The latest dictation's text, post-processed if it was, unless it is empty.
pub fn last_transcript(app: &AppHandle) -> Option<String> {
    let history_manager = app.state::<Arc<HistoryManager>>();
    let entry = match history_manager.get_latest_completed_entry() {
        Ok(Some(entry)) => entry,
        Ok(None) => {
            warn!("No completed transcription history entries available.");
            return None;
        }
        Err(err) => {
            error!(
                "Failed to fetch last completed transcription entry: {}",
                err
            );
            return None;
        }
    };

    let text = last_transcript_text(&entry);
    if text.trim().is_empty() {
        warn!("Last completed transcription is empty.");
        return None;
    }
    Some(text.to_string())
}

pub fn copy_last_transcript(app: &AppHandle) {
    let Some(text) = last_transcript(app) else {
        return;
    };

    if let Err(err) = app.clipboard().write_text(text) {
        error!("Failed to copy last transcript to clipboard: {}", err);
        return;
    }

    info!("Copied last transcript to clipboard via tray.");
}

#[cfg(test)]
mod tests {
    use super::{
        format_elapsed, get_icon_path, language_menu, last_transcript_text, load_tray_icon,
        motion_icon_path, posed_icon_path, recording_icon_path, AppTheme, MenuInputs, Motion, Pose,
        TrayDesired, TrayIconState, TrayState, BLINKS_AFTER_RECORDING, BLINK_FRAMES,
        RECORDING_FRAMES, SLEEP_FRAMES, WAKE_FRAMES,
    };
    use crate::managers::history::HistoryEntry;
    use crate::managers::model::{ModelInfo, ModelSource};
    use crate::settings::{get_default_settings, AppSettings};
    use std::time::{Duration, Instant};

    fn codes(list: &str) -> Vec<String> {
        list.split_whitespace().map(String::from).collect()
    }

    fn model(languages: &str, detects: bool) -> ModelInfo {
        let supported_languages = codes(languages);
        ModelInfo {
            id: "test".to_string(),
            name: "Test".to_string(),
            description: String::new(),
            filename: String::new(),
            source: ModelSource::Url {
                url: String::new(),
                sha256: None,
            },
            size_mb: 0,
            is_downloaded: true,
            is_downloading: false,
            partial_size: 0,
            accuracy_score: 0.0,
            speed_score: 0.0,
            supports_translation: false,
            is_recommended: false,
            supports_language_selection: supported_languages.len() > 1,
            supported_languages,
            is_custom: false,
            supports_streaming: false,
            supports_language_detection: detects,
        }
    }

    fn settings(intent: &str, spoken: &str) -> AppSettings {
        let mut settings = get_default_settings();
        settings.selected_language = intent.to_string();
        settings.spoken_languages = codes(spoken);
        settings
    }

    fn entries(list: &[(String, String)]) -> Vec<&str> {
        list.iter().map(|(code, _)| code.as_str()).collect()
    }

    #[test]
    fn language_menu_leads_with_spoken_languages() {
        let menu = language_menu(
            &settings("auto", "fr en"),
            &model("en de fr ja", true),
            true,
        )
        .expect("menu");
        assert_eq!(menu.active, "auto");
        assert!(menu.auto_enabled);
        assert_eq!(entries(&menu.main), ["fr", "en"]);
        // Others by English name: German, Japanese.
        assert_eq!(entries(&menu.others), ["de", "ja"]);
    }

    #[test]
    fn language_menu_shows_the_active_language_outside_spoken_ones() {
        let menu =
            language_menu(&settings("ja", "en"), &model("en de ja", true), true).expect("menu");
        assert_eq!(menu.active, "ja");
        assert_eq!(entries(&menu.main), ["en", "ja"]);
        assert_eq!(entries(&menu.others), ["de"]);
    }

    #[test]
    fn language_menu_collapses_spellings() {
        let menu = language_menu(&settings("auto", "no"), &model("en-US nb no", true), true)
            .expect("menu");
        assert_eq!(entries(&menu.main), ["nb"]);
        assert_eq!(entries(&menu.others), ["en"]);
    }

    #[test]
    fn language_menu_checks_the_fallback_without_the_detector() {
        let menu = language_menu(&settings("auto", "en fr"), &model("en fr de", false), false)
            .expect("menu");
        assert_eq!(menu.active, "en");
        assert!(!menu.auto_enabled);
    }

    #[test]
    fn language_menu_hidden_without_a_choice() {
        assert_eq!(
            language_menu(&settings("auto", "en"), &model("en", false), true),
            None
        );
    }

    fn build_entry(transcription: &str, post_processed: Option<&str>) -> HistoryEntry {
        HistoryEntry {
            id: 1,
            file_name: "handy-1.wav".to_string(),
            timestamp: 0,
            saved: false,
            title: "Recording".to_string(),
            transcription_text: transcription.to_string(),
            post_processed_text: post_processed.map(|text| text.to_string()),
            post_process_prompt: None,
            post_process_requested: false,
            source_name: None,
            language: None,
            language_source: None,
            app_id: None,
            app_name: None,
        }
    }

    fn inputs(busy: bool) -> MenuInputs {
        MenuInputs {
            busy,
            models_locked: false,
            secure_input: false,
            notice: None,
            model_loaded: true,
            selected_model: "small".to_string(),
            downloaded_models: vec![("small".to_string(), "Small".to_string())],
            locale: "en".to_string(),
            update_checks_enabled: true,
            language: None,
        }
    }

    #[test]
    fn uses_post_processed_text_when_available() {
        let entry = build_entry("raw", Some("processed"));
        assert_eq!(last_transcript_text(&entry), "processed");
    }

    #[test]
    fn falls_back_to_raw_transcription() {
        let entry = build_entry("raw", None);
        assert_eq!(last_transcript_text(&entry), "raw");
    }

    #[test]
    fn tray_icon_resolution_failure_is_returned_instead_of_panicking() {
        assert!(load_tray_icon(Err(tauri::Error::UnknownPath)).is_err());
    }

    #[test]
    fn tray_icon_returns_err_when_file_does_not_exist() {
        let dir = tempfile::tempdir().expect("failed to create tempdir");
        let missing = dir.path().join("does_not_exist.png");
        assert!(load_tray_icon(Ok(missing)).is_err());
    }

    #[test]
    fn recording_and_transcribing_share_a_menu() {
        // The icon differs but the menu inputs are identical, so a
        // Recording -> Transcribing transition must not rebuild the menu.
        let recording = TrayDesired {
            icon_path: "resources/tray_recording.png",
            menu: inputs(TrayIconState::Recording.is_busy()),
            title: None,
        };
        let transcribing = TrayDesired {
            icon_path: "resources/tray_transcribing.png",
            menu: inputs(TrayIconState::Transcribing.is_busy()),
            title: None,
        };
        assert_ne!(recording.icon_path, transcribing.icon_path);
        assert_eq!(recording.menu, transcribing.menu);
    }

    #[test]
    fn the_badge_shows_at_idle_only_and_exists() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for theme in [AppTheme::Dark, AppTheme::Light, AppTheme::Colored] {
            let badged = get_icon_path(theme.clone(), TrayIconState::Idle, true);
            assert_ne!(
                badged,
                get_icon_path(theme.clone(), TrayIconState::Idle, false)
            );
            assert!(root.join(badged).is_file(), "{badged} is missing");
            assert_eq!(
                get_icon_path(theme.clone(), TrayIconState::Recording, true),
                get_icon_path(theme, TrayIconState::Recording, false)
            );
        }
    }

    #[test]
    fn every_recording_frame_exists() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for theme in [AppTheme::Dark, AppTheme::Light, AppTheme::Colored] {
            for frame in 0..RECORDING_FRAMES.len() {
                let path = recording_icon_path(&theme, frame);
                assert!(root.join(path).is_file(), "{path} is missing");
            }
        }
    }

    #[test]
    fn every_motion_frame_exists_and_only_blinks_are_templates() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for theme in [AppTheme::Dark, AppTheme::Light, AppTheme::Colored] {
            for (motion, count) in [
                (Motion::Wake, WAKE_FRAMES),
                (Motion::Sleep, SLEEP_FRAMES),
                (Motion::Blink, BLINK_FRAMES),
            ] {
                let mut seen = Vec::new();
                for step in 0..count {
                    let path = motion_icon_path(&theme, motion, step);
                    assert!(root.join(path).is_file(), "{path} is missing");
                    // The applier keeps colour for paths containing "recording".
                    assert_eq!(
                        path.contains("recording"),
                        !matches!(motion, Motion::Blink),
                        "{path}"
                    );
                    assert!(!seen.contains(&path), "{path} repeats");
                    seen.push(path);
                }
            }
        }
    }

    #[test]
    fn poses_map_to_their_state() {
        let theme = || AppTheme::Dark;
        let rec = TrayIconState::Recording;
        let idle = TrayIconState::Idle;
        assert_eq!(
            posed_icon_path(theme(), rec, Pose::Wake(0), false),
            "resources/tray_recording_wake_1.png"
        );
        assert_eq!(
            posed_icon_path(theme(), rec, Pose::Breathe(2), false),
            recording_icon_path(&theme(), 2)
        );
        assert_eq!(
            posed_icon_path(theme(), idle, Pose::Sleep(3), true),
            "resources/tray_recording_sleep_4.png"
        );
        // A blink never hides the warning badge.
        assert_eq!(
            posed_icon_path(theme(), idle, Pose::Blink(0), true),
            get_icon_path(theme(), idle, true)
        );
        // A stale pose falls back to the state's own icon.
        assert_eq!(
            posed_icon_path(theme(), idle, Pose::Breathe(1), false),
            get_icon_path(theme(), idle, false)
        );
        assert_eq!(
            posed_icon_path(theme(), rec, Pose::Sleep(0), false),
            recording_icon_path(&theme(), 0)
        );
    }

    #[test]
    fn wake_hands_over_to_breathing_and_sleep_to_blinks() {
        let state = TrayState::new();
        let mut inner = state.lock();
        let mut now = Instant::now();
        inner.icon_state = TrayIconState::Recording;
        inner.set_pose(Pose::Wake(0), now);

        let mut poses = Vec::new();
        for _ in 0..WAKE_FRAMES + 1 {
            now = inner.pose_until;
            assert!(inner.advance(now));
            poses.push(inner.pose);
        }
        assert_eq!(
            poses,
            [
                Pose::Wake(1),
                Pose::Wake(2),
                Pose::Wake(3),
                Pose::Breathe(0),
                Pose::Breathe(1)
            ]
        );
        // Not due yet: nothing moves.
        assert!(!inner.advance(now));

        inner.icon_state = TrayIconState::Idle;
        inner.set_pose(Pose::Sleep(0), now);
        for _ in 0..SLEEP_FRAMES {
            now = inner.pose_until;
            inner.advance(now);
        }
        assert_eq!(inner.pose, Pose::Rest);
        assert_eq!(inner.blinks_left, BLINKS_AFTER_RECORDING);
        let gap = inner.pose_until - now;
        assert!(gap >= Duration::from_secs(20) && gap < Duration::from_secs(40));

        // Each blink runs its frames, then rests until the next one.
        for _ in 0..BLINKS_AFTER_RECORDING {
            now = inner.pose_until;
            assert!(inner.advance(now));
            assert_eq!(inner.pose, Pose::Blink(0));
            for _ in 0..BLINK_FRAMES {
                now = inner.pose_until;
                inner.advance(now);
            }
            assert_eq!(inner.pose, Pose::Rest);
        }
        // Then the thread has nothing left to do.
        assert_eq!(inner.next_deadline(now), None);
    }

    #[test]
    fn recording_mid_sleep_wakes_again() {
        assert_eq!(Pose::Sleep(1).next(true), Pose::Wake(0));
        assert_eq!(Pose::Breathe(3).next(false), Pose::Sleep(0));
        assert_eq!(Pose::Blink(0).next(true), Pose::Wake(0));
    }

    #[test]
    fn meeting_timer_format() {
        assert_eq!(format_elapsed(0), "0:00");
        assert_eq!(format_elapsed(9), "0:09");
        assert_eq!(format_elapsed(605), "10:05");
        assert_eq!(format_elapsed(3599), "59:59");
        assert_eq!(format_elapsed(3600), "1:00:00");
        assert_eq!(format_elapsed(36_061), "10:01:01");
        assert_eq!(format_elapsed(-3), "0:00");
    }

    #[test]
    fn idle_and_busy_menus_differ() {
        assert_ne!(inputs(false), inputs(true));
    }
}
