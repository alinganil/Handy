//! The small floating panel that offers to take notes when a call starts,
//! and to stop them when it ends. On macOS it is a non-activating panel, as
//! the recording overlay is: it floats over the call without taking focus
//! from it. Where the panel can't be made, a system notification says the
//! same thing.

use log::{error, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

#[cfg(target_os = "macos")]
use tauri_nspanel::{tauri_panel, CollectionBehavior, PanelBuilder, PanelLevel, StyleMask};

const LABEL: &str = "meeting_prompt";
/// Logical size of the panel; the pill inside is drawn to fit it.
const WIDTH: f64 = 380.0;
const HEIGHT: f64 = 64.0;
/// Gap between the panel and the top-right corner of the work area.
const MARGIN: f64 = 12.0;
/// The panel hides itself after this long without an answer.
const AUTO_HIDE: Duration = Duration::from_secs(20);

#[cfg(target_os = "macos")]
tauri_panel! {
    panel!(MeetingPromptPanel {
        config: {
            can_become_key_window: false,
            is_floating_panel: true
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MeetingPromptKind {
    /// A call started: take notes?
    Started,
    /// The call of the meeting being recorded ended: stop the notes?
    Ended,
}

/// What the panel asks. Sent to it as the `meeting-prompt` event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingPrompt {
    pub kind: MeetingPromptKind,
    /// The call app's product name ("Zoom", "Google Meet").
    pub app: String,
    /// A Vexa key is set and the call's link is known.
    pub can_send_bot: bool,
}

/// What's on the panel now; the panel reads it when it loads.
static CURRENT: Mutex<Option<MeetingPrompt>> = Mutex::new(None);
/// Bumped by every show and hide, so a stale auto-hide does nothing.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn current() -> Option<MeetingPrompt> {
    CURRENT.lock().ok().and_then(|current| current.clone())
}

/// Shows `prompt` near the top-right of the screen for 20 s.
pub fn show(app: &AppHandle, prompt: MeetingPrompt) {
    if let Ok(mut current) = CURRENT.lock() {
        *current = Some(prompt.clone());
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;

    let handle = app.clone();
    let shown = prompt.clone();
    let scheduled = app.run_on_main_thread(move || {
        if !show_on_main(&handle) {
            notify(&handle, &shown);
            return;
        }
        if let Err(e) = shown.emit(&handle) {
            error!("Failed to send the meeting prompt: {e}");
        }
    });
    if scheduled.is_err() {
        notify(app, &prompt);
    }

    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(AUTO_HIDE);
        if GENERATION.load(Ordering::SeqCst) == generation {
            hide(&handle);
        }
    });
}

/// Hides the panel, if it is up.
pub fn hide(app: &AppHandle) {
    if let Ok(mut current) = CURRENT.lock() {
        *current = None;
    }
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(LABEL) {
            let _ = window.hide();
        }
    });
}

/// Makes the panel if it isn't there yet, places it and shows it. `false`
/// when there is no panel to show.
fn show_on_main(app: &AppHandle) -> bool {
    let Some((x, y)) = position(app) else {
        return false;
    };
    if app.get_webview_window(LABEL).is_none() && !create(app, x, y) {
        return false;
    }
    let Some(window) = app.get_webview_window(LABEL) else {
        return false;
    };
    let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
    // A non-activating panel: showing it leaves the call in front.
    window.show().is_ok()
}

/// The panel's top-left corner: the top-right of the main screen's work
/// area, below the menu bar.
fn position(app: &AppHandle) -> Option<(f64, f64)> {
    let monitor = app.primary_monitor().ok().flatten()?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let right = (area.position.x as f64 + area.size.width as f64) / scale;
    let top = area.position.y as f64 / scale;
    Some((right - WIDTH - MARGIN, top + MARGIN))
}

#[cfg(target_os = "macos")]
fn create(app: &AppHandle, x: f64, y: f64) -> bool {
    let built = PanelBuilder::<_, MeetingPromptPanel>::new(app, LABEL)
        .url(tauri::WebviewUrl::App(
            "src/meeting-prompt/index.html".into(),
        ))
        .title("Heed")
        .position(tauri::Position::Logical(tauri::LogicalPosition { x, y }))
        .level(PanelLevel::Status)
        .size(tauri::Size::Logical(tauri::LogicalSize {
            width: WIDTH,
            height: HEIGHT,
        }))
        .has_shadow(false)
        .transparent(true)
        .no_activate(true)
        .corner_radius(0.0)
        .style_mask(StyleMask::empty().borderless().nonactivating_panel())
        .with_window(|w| w.decorations(false).transparent(true).focusable(false))
        .collection_behavior(
            CollectionBehavior::new()
                .can_join_all_spaces()
                .full_screen_auxiliary(),
        )
        .build();
    match built {
        Ok(panel) => {
            panel.hide();
            true
        }
        Err(e) => {
            error!("Failed to create the meeting prompt panel: {e}");
            false
        }
    }
}

/// Detection only runs on macOS, so elsewhere there is never a panel.
#[cfg(not(target_os = "macos"))]
fn create(_app: &AppHandle, _x: f64, _y: f64) -> bool {
    false
}

/// The prompt as a system notification, when the panel can't show it. It
/// can only inform: taking notes is then a click in Heed.
fn notify(app: &AppHandle, prompt: &MeetingPrompt) {
    let settings = crate::settings::get_settings(app);
    let strings = crate::tray_i18n::get_tray_translations(Some(settings.app_language));
    let template = match prompt.kind {
        MeetingPromptKind::Started => strings.meeting_detected,
        MeetingPromptKind::Ended => strings.meeting_ended,
    };
    let message = template.replace("{{app}}", &prompt.app);
    #[cfg(target_os = "macos")]
    {
        // AppleScript string literal: quotes and backslashes escaped.
        let quoted = message.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{quoted}\" with title \"Heed\"");
        if let Err(e) = std::process::Command::new("osascript")
            .args(["-e", &script])
            .spawn()
        {
            warn!("Couldn't post the meeting notification: {e}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    warn!("No meeting prompt panel on this platform: {message}");
}
