//! Transforms: rewrite the text selected in any app, either by saying what to
//! change (command mode) or with a saved prompt on its own shortcut. A
//! transform can also run on every dictation.

mod command;
pub mod diff;
mod llm;
pub mod prompt;
pub mod selection;
pub mod shortcuts;

pub use command::CommandAction;

use crate::managers::audio::AudioRecordingManager;
use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crate::settings::{self, AppSettings};
use crate::tray::{set_tray_state, TrayIconState};
use crate::utils;
use diff::DiffSegment;
use log::{debug, warn};
use selection::ClipboardHost;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

/// A saved prompt that rewrites the selection.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct Transform {
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// The key combination that runs it, e.g. "option+1".
    #[serde(default)]
    pub shortcut: Option<String>,
}

pub const POLISH_ID: &str = "polish";
pub const PROMPT_ENGINEER_ID: &str = "prompt_engineer";

const MAX_NAME_CHARS: usize = 60;
const MAX_PROMPT_CHARS: usize = 4000;

/// Lets the user's modifier keys come up before the copy keystroke, which
/// they would otherwise change (Option+Cmd+C instead of Cmd+C).
const MODIFIER_SETTLE: Duration = Duration::from_millis(150);

pub fn default_transforms() -> Vec<Transform> {
    let (polish, prompt_engineer) = shortcuts::default_preset_shortcuts();
    vec![
        Transform {
            id: POLISH_ID.into(),
            name: "Polish".into(),
            prompt: "Make this clearer and more concise. Keep the meaning, the voice and the \
                     language it is written in. Fix grammar and punctuation, cut filler and \
                     repetition, and leave names, numbers and formatting as they are."
                .into(),
            shortcut: Some(polish.into()),
        },
        Transform {
            id: PROMPT_ENGINEER_ID.into(),
            name: "Prompt engineer".into(),
            prompt: "Turn these rough notes into a clear prompt for an AI model. State the goal, \
                     the context it needs, any constraints, and the form the answer should \
                     take. Keep every requirement from the notes and add none of your own. \
                     Write it in the language of the notes."
                .into(),
            shortcut: Some(prompt_engineer.into()),
        },
    ]
}

/// What a transform run is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    /// An instruction the user spoke in command mode.
    Spoken(String),
    /// A saved transform.
    Saved(Transform),
}

/// Why a transform run produced nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    NoProvider,
    NothingToEdit,
    Failed,
    Paste(NoticeCode),
}

impl Failure {
    fn code(self) -> NoticeCode {
        match self {
            Self::NoProvider => NoticeCode::TransformNoProvider,
            Self::NothingToEdit => NoticeCode::TransformNothingToEdit,
            Self::Failed => NoticeCode::TransformFailed,
            Self::Paste(code) => code,
        }
    }
}

/// The prompt for a request, given what is selected.
pub(crate) fn plan(request: &Request, selection: Option<&str>) -> Result<prompt::Prompt, Failure> {
    let selection = selection.filter(|s| !s.trim().is_empty());
    match (request, selection) {
        (Request::Spoken(instruction), _) if instruction.trim().is_empty() => {
            Err(Failure::NothingToEdit)
        }
        (Request::Spoken(instruction), Some(text)) => Ok(prompt::edit(instruction, text)),
        (Request::Spoken(instruction), None) => Ok(prompt::answer(instruction)),
        (Request::Saved(transform), Some(text)) => Ok(prompt::edit(&transform.prompt, text)),
        (Request::Saved(_), None) => Err(Failure::NothingToEdit),
    }
}

// ---------------------------------------------------------------------------
// The last change, kept in memory for "Show last change"
// ---------------------------------------------------------------------------

struct LastChange {
    name: Option<String>,
    instruction: Option<String>,
    before: String,
    after: String,
}

static LAST_CHANGE: Mutex<Option<LastChange>> = Mutex::new(None);

fn remember(name: Option<String>, instruction: Option<String>, before: &str, after: &str) {
    *LAST_CHANGE.lock().unwrap_or_else(PoisonError::into_inner) = Some(LastChange {
        name,
        instruction,
        before: before.to_string(),
        after: after.to_string(),
    });
}

/// What the last transform changed, for the diff view.
#[derive(Serialize, Debug, Clone, Type)]
pub struct TransformChange {
    /// The saved transform's name; `None` for a spoken edit.
    pub name: Option<String>,
    /// What the user said, for a spoken edit.
    pub instruction: Option<String>,
    pub before: String,
    pub after: String,
    pub segments: Vec<DiffSegment>,
}

// ---------------------------------------------------------------------------
// Running a transform
// ---------------------------------------------------------------------------

/// Only one transform runs at a time: two would fight over the clipboard.
static RUNNING: AtomicBool = AtomicBool::new(false);

struct RunGuard;

impl RunGuard {
    fn is_held() -> bool {
        RUNNING.load(Ordering::Acquire)
    }

    fn acquire() -> Option<Self> {
        RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release);
    }
}

/// The app's clipboard and keyboard, for selection capture.
struct AppClipboard(AppHandle);

struct SavedClipboard {
    text: Option<String>,
    image: Option<tauri::image::Image<'static>>,
}

impl ClipboardHost for AppClipboard {
    type Saved = SavedClipboard;

    fn save(&mut self) -> SavedClipboard {
        let clipboard = self.0.clipboard();
        let text = clipboard.read_text().ok().filter(|t| !t.is_empty());
        // Reading an image decodes the whole bitmap, so only when there's no text.
        let image = if text.is_none() {
            clipboard.read_image().ok().map(|image| image.to_owned())
        } else {
            None
        };
        SavedClipboard { text, image }
    }

    fn restore(&mut self, saved: SavedClipboard) {
        let clipboard = self.0.clipboard();
        let result = if let Some(text) = saved.text {
            crate::clipboard::write_text_to_clipboard(&self.0, &text)
        } else if let Some(image) = saved.image {
            clipboard.write_image(&image).map_err(|e| e.to_string())
        } else {
            clipboard.clear().map_err(|e| e.to_string())
        };
        if let Err(e) = result {
            warn!("Could not restore the clipboard after reading the selection: {e}");
        }
    }

    fn read_text(&mut self) -> Option<String> {
        self.0.clipboard().read_text().ok()
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        crate::clipboard::write_text_to_clipboard(&self.0, text)
    }

    fn send_copy(&mut self) -> Result<(), String> {
        crate::clipboard::send_copy_keystroke(&self.0)
    }

    fn wait(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

async fn read_selection(app: &AppHandle) -> Result<Option<String>, Failure> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::clipboard::with_paste_lock(|| selection::capture(&mut AppClipboard(app)))
    })
    .await
    .map_err(|e| {
        warn!("Selection capture task failed: {e}");
        Failure::Failed
    })?
    .map_err(|e| {
        warn!("Could not read the selection: {e}");
        Failure::Failed
    })
}

async fn paste(app: &AppHandle, text: String) -> Result<(), Failure> {
    let app = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || utils::paste(text, app))
        .await
        .map_err(|e| {
            warn!("Paste task failed: {e}");
            Failure::Paste(NoticeCode::PasteFailed)
        })?;
    match outcome {
        Ok(utils::PasteOutcome::Pasted) => Ok(()),
        Ok(utils::PasteOutcome::Blocked) => Err(Failure::Paste(NoticeCode::PasteBlockedElevated)),
        Err(e) => {
            warn!("Could not paste the transform: {e}");
            Err(Failure::Paste(NoticeCode::PasteFailed))
        }
    }
}

/// Reads the selection, asks the model, and pastes the reply over the
/// selection. `Ok(false)` when cancelled.
pub(crate) async fn run(
    app: &AppHandle,
    request: Request,
    is_cancelled: impl Fn() -> bool,
) -> Result<bool, Failure> {
    let settings = settings::get_settings(app);
    let llm = llm::resolve(&settings).ok_or(Failure::NoProvider)?;

    let selection = read_selection(app).await?;
    let prompt = plan(&request, selection.as_deref())?;
    if is_cancelled() {
        return Ok(false);
    }

    let reply = llm::complete(&llm, &prompt).await.map_err(|e| {
        warn!("Transform request failed: {e}");
        Failure::Failed
    })?;
    let text = prompt::clean_reply(&reply, selection.as_deref()).ok_or_else(|| {
        warn!("Transform returned no text");
        Failure::Failed
    })?;
    if is_cancelled() {
        return Ok(false);
    }

    paste(app, text.clone()).await?;
    if let Some(before) = &selection {
        let (name, instruction) = match request {
            Request::Spoken(instruction) => (None, Some(instruction)),
            Request::Saved(transform) => (Some(transform.name), None),
        };
        remember(name, instruction, before, &text);
    }
    Ok(true)
}

/// Shows how a run ended: the overlay goes away, or a notice takes its place.
pub(crate) fn finish(app: &AppHandle, result: Result<bool, Failure>) {
    match result {
        Ok(pasted) => {
            if pasted {
                notices::clear(app, NoticeSource::Dictation);
            }
            utils::hide_recording_overlay(app);
        }
        Err(failure) => {
            debug!("Transform ended without a result: {failure:?}");
            notices::raise(app, Notice::new(failure.code(), NoticeSource::Dictation));
        }
    }
    set_tray_state(app, TrayIconState::Idle);
}

/// A saved transform's shortcut. Runs on release, once the keys are up.
pub fn on_preset_shortcut(app: &AppHandle, transform_id: &str, is_pressed: bool) {
    if is_pressed {
        return;
    }
    let settings = settings::get_settings(app);
    if !settings.transforms_enabled {
        return;
    }
    let Some(transform) = settings
        .transforms
        .iter()
        .find(|t| t.id == transform_id)
        .cloned()
    else {
        warn!("No transform '{transform_id}' for this shortcut");
        return;
    };
    if app.state::<Arc<AudioRecordingManager>>().is_recording() {
        debug!("Ignoring a transform shortcut while recording");
        return;
    }
    let Some(running) = RunGuard::acquire() else {
        debug!("Ignoring a transform shortcut while another transform runs");
        return;
    };

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _running = running;
        tokio::time::sleep(MODIFIER_SETTLE).await;
        set_tray_state(&app, TrayIconState::Transcribing);
        utils::show_rewriting_overlay(&app);
        let result = run(&app, Request::Saved(transform), || false).await;
        finish(&app, result);
    });
}

/// Brings up the main window on the last change.
pub fn show_last_change(app: &AppHandle) {
    crate::show_main_window(app);
    if let Err(e) = app.emit("transform-change-requested", ()) {
        warn!("Could not open the last change: {e}");
    }
}

/// Runs the auto-apply transform on a finished dictation. `None` leaves the
/// dictation as it was: auto-apply is off, the model failed, or its reply
/// strayed too far from what was said.
pub(crate) async fn auto_apply(settings: &AppSettings, text: &str) -> Option<String> {
    if !settings.transforms_enabled || !settings.transform_auto_apply || text.trim().is_empty() {
        return None;
    }
    let id = settings.transform_auto_apply_id.as_deref()?;
    let transform = settings.transforms.iter().find(|t| t.id == id)?;
    let Some(llm) = llm::resolve(settings) else {
        warn!("Auto-apply transform skipped: no AI provider is set up");
        return None;
    };
    let reply = match llm::complete(&llm, &prompt::edit(&transform.prompt, text)).await {
        Ok(reply) => reply,
        Err(e) => {
            warn!("Auto-apply transform failed: {e}");
            return None;
        }
    };
    let rewritten = prompt::clean_reply(&reply, Some(text))?;
    if !prompt::plausible_rewrite(text, &rewritten) {
        warn!("Auto-apply transform changed the length too much; keeping the dictation");
        return None;
    }
    remember(Some(transform.name.clone()), None, text, &rewritten);
    Some(rewritten)
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
#[specta::specta]
pub fn set_transforms_enabled(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if settings.transforms_enabled == enabled {
        return Ok(());
    }
    if !enabled {
        shortcuts::unregister_presets_of(&app, &settings);
    }
    settings.transforms_enabled = enabled;
    shortcuts::sync_mode_bindings(&app, &settings, enabled);
    settings::write_settings(&app, settings);
    if enabled {
        shortcuts::register_presets(&app);
    }
    crate::secure_input::reconcile_fallback(&app);
    Ok(())
}

/// Creates a transform (`id` = `None`) or renames and rewords one.
#[tauri::command]
#[specta::specta]
pub fn save_transform(
    app: AppHandle,
    id: Option<String>,
    name: String,
    prompt: String,
) -> Result<Transform, String> {
    let name = name.trim().to_string();
    let prompt = prompt.trim().to_string();
    if name.is_empty() || prompt.is_empty() {
        return Err("A transform needs a name and a prompt".into());
    }
    if name.chars().count() > MAX_NAME_CHARS || prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err("The name or prompt is too long".into());
    }

    let mut settings = settings::get_settings(&app);
    let saved = match id {
        Some(id) => {
            let transform = settings
                .transforms
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(|| format!("No transform '{id}'"))?;
            transform.name = name;
            transform.prompt = prompt;
            transform.clone()
        }
        None => {
            let transform = Transform {
                id: format!("custom_{}", chrono::Utc::now().timestamp_millis()),
                name,
                prompt,
                shortcut: None,
            };
            settings.transforms.push(transform.clone());
            transform
        }
    };
    settings::write_settings(&app, settings);
    Ok(saved)
}

#[tauri::command]
#[specta::specta]
pub fn delete_transform(app: AppHandle, id: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let index = settings
        .transforms
        .iter()
        .position(|t| t.id == id)
        .ok_or_else(|| format!("No transform '{id}'"))?;
    let removed = settings.transforms.remove(index);
    if settings.transforms_enabled {
        if let Some(binding) = shortcuts::binding_for(&removed) {
            let _ = crate::shortcut::unregister_shortcut(&app, binding);
        }
    }
    if settings.transform_auto_apply_id.as_deref() == Some(id.as_str()) {
        settings.transform_auto_apply_id = None;
        settings.transform_auto_apply = false;
    }
    settings::write_settings(&app, settings);
    Ok(())
}

/// Sets or clears a transform's shortcut. Returns the shortcut as saved.
#[tauri::command]
#[specta::specta]
pub fn set_transform_shortcut(
    app: AppHandle,
    id: String,
    shortcut: Option<String>,
) -> Result<Option<String>, String> {
    let mut settings = settings::get_settings(&app);
    let shortcut = shortcut.map(|raw| shortcuts::normalize(&raw)).transpose()?;
    if let Some(shortcut) = &shortcut {
        crate::shortcut::validate_shortcut_for_implementation(
            shortcut,
            settings.keyboard_implementation,
        )?;
        if let Some(owner) = shortcuts::find_conflict(&settings, shortcut, &id) {
            return Err(format!("'{shortcut}' is already used by '{owner}'"));
        }
    }

    let transform = settings
        .transforms
        .iter_mut()
        .find(|t| t.id == id)
        .ok_or_else(|| format!("No transform '{id}'"))?;
    let previous = transform.clone();
    transform.shortcut = shortcut.clone();
    let updated = transform.clone();

    if settings.transforms_enabled {
        if let Some(old) = shortcuts::binding_for(&previous) {
            let _ = crate::shortcut::unregister_shortcut(&app, old);
        }
        if let Some(new) = shortcuts::binding_for(&updated) {
            if let Err(e) = crate::shortcut::register_shortcut(&app, new) {
                if let Some(old) = shortcuts::binding_for(&previous) {
                    let _ = crate::shortcut::register_shortcut(&app, old);
                }
                return Err(e);
            }
        }
    }
    settings::write_settings(&app, settings);
    Ok(shortcut)
}

/// Puts back the built-in transforms and removes the user's own.
#[tauri::command]
#[specta::specta]
pub fn reset_transforms(app: AppHandle) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    shortcuts::unregister_presets_of(&app, &settings);
    settings.transforms = default_transforms();
    settings.transform_auto_apply = false;
    settings.transform_auto_apply_id = None;
    settings::write_settings(&app, settings);
    shortcuts::register_presets(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn set_transform_auto_apply(
    app: AppHandle,
    enabled: bool,
    transform_id: Option<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if let Some(id) = &transform_id {
        if !settings.transforms.iter().any(|t| &t.id == id) {
            return Err(format!("No transform '{id}'"));
        }
    }
    settings.transform_auto_apply = enabled && transform_id.is_some();
    settings.transform_auto_apply_id = transform_id;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_last_transform() -> Option<TransformChange> {
    let last = LAST_CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    last.as_ref().map(|change| TransformChange {
        name: change.name.clone(),
        instruction: change.instruction.clone(),
        before: change.before.clone(),
        after: change.after.clone(),
        segments: diff::word_diff(&change.before, &change.after),
    })
}

/// Puts the text from before the last transform on the clipboard. Heed's
/// window has focus here, so pasting would land in Heed, not the edited app.
#[tauri::command]
#[specta::specta]
pub fn copy_last_transform_original(app: AppHandle) -> Result<(), String> {
    let before = LAST_CHANGE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|change| change.before.clone())
        .ok_or("There is no change to restore")?;
    crate::clipboard::write_text_to_clipboard(&app, &before)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Request {
        Request::Saved(default_transforms().remove(0))
    }

    #[test]
    fn spoken_instruction_with_a_selection_edits_it() {
        let prompt = plan(&Request::Spoken("make it formal".into()), Some("hey")).unwrap();
        assert_eq!(prompt, prompt::edit("make it formal", "hey"));
    }

    #[test]
    fn spoken_instruction_without_a_selection_is_answered() {
        let request = Request::Spoken("write a reply saying I'm running late".into());
        assert_eq!(
            plan(&request, None).unwrap(),
            prompt::answer("write a reply saying I'm running late")
        );
        assert_eq!(
            plan(&request, Some("  \n")).unwrap(),
            prompt::answer("write a reply saying I'm running late")
        );
    }

    #[test]
    fn nothing_said_is_nothing_to_edit() {
        let silent = Request::Spoken(" ".into());
        assert_eq!(plan(&silent, None), Err(Failure::NothingToEdit));
        assert_eq!(plan(&silent, Some("text")), Err(Failure::NothingToEdit));
    }

    #[test]
    fn saved_transform_uses_its_prompt_and_needs_a_selection() {
        let request = saved();
        let Request::Saved(transform) = &request else {
            unreachable!()
        };
        assert_eq!(
            plan(&request, Some("draft")).unwrap(),
            prompt::edit(&transform.prompt, "draft")
        );
        assert_eq!(plan(&request, None), Err(Failure::NothingToEdit));
    }

    #[test]
    fn failures_map_to_their_notices() {
        assert_eq!(Failure::NoProvider.code(), NoticeCode::TransformNoProvider);
        assert_eq!(
            Failure::NothingToEdit.code(),
            NoticeCode::TransformNothingToEdit
        );
        assert_eq!(
            Failure::Paste(NoticeCode::PasteFailed).code(),
            NoticeCode::PasteFailed
        );
    }

    #[test]
    fn defaults_have_distinct_ids_and_shortcuts() {
        let defaults = default_transforms();
        assert_eq!(defaults.len(), 2);
        assert_ne!(defaults[0].id, defaults[1].id);
        assert_ne!(defaults[0].shortcut, defaults[1].shortcut);
        assert!(defaults.iter().all(|t| !t.prompt.is_empty()));
    }

    #[test]
    fn auto_apply_is_off_unless_chosen() {
        let mut settings = settings::get_default_settings();
        let run = |s: &AppSettings| tauri::async_runtime::block_on(auto_apply(s, "some words"));
        assert_eq!(run(&settings), None);
        settings.transforms_enabled = true;
        settings.transform_auto_apply = true;
        assert_eq!(run(&settings), None, "no transform picked");
        settings.transform_auto_apply_id = Some("missing".into());
        assert_eq!(run(&settings), None, "unknown transform");
    }

    #[test]
    fn last_change_is_served_with_its_diff() {
        remember(Some("Polish".into()), None, "a quick fox", "a slow fox");
        let change = get_last_transform().unwrap();
        assert_eq!(change.name.as_deref(), Some("Polish"));
        assert_eq!(change.before, "a quick fox");
        assert!(change
            .segments
            .iter()
            .any(|s| s.kind == diff::DiffKind::Added && s.text == "slow"));
    }

    #[test]
    fn one_run_at_a_time() {
        let first = RunGuard::acquire().expect("free");
        assert!(RunGuard::acquire().is_none());
        drop(first);
        assert!(RunGuard::acquire().is_some());
    }
}
