use crate::managers::cloud_stt;
use crate::managers::model::{
    dictation_languages, Chip, MachineProfile, ModelInfo, ModelManager, ModelRecommendation,
    NotEnoughDiskSpace, RetiredModel, LANGUAGE_DETECTOR_ID,
};
use crate::managers::transcription::{ModelStateEvent, TranscriptionManager};
use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crate::settings::{
    get_settings, write_settings, ModelUnloadTimeout, TranscribeAcceleratorSetting,
};
use log::{error, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
#[specta::specta]
pub async fn get_available_models(
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<Vec<ModelInfo>, String> {
    Ok(model_manager.get_available_models())
}

#[tauri::command]
#[specta::specta]
pub async fn get_model_info(
    model_manager: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> Result<Option<ModelInfo>, String> {
    Ok(model_manager.get_model_info(&model_id))
}

/// The model to suggest for the user's dictation languages on this
/// machine, with a short reason code the UI can show, or `None` when
/// nothing in the catalog fits.
#[tauri::command]
#[specta::specta]
pub async fn get_recommended_model(
    app_handle: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<Option<ModelRecommendation>, String> {
    let settings = get_settings(&app_handle);
    let chip = Chip::host();
    let gpu = if settings.transcribe_accelerator == TranscribeAcceleratorSetting::Cpu {
        false
    } else {
        match chip {
            // Metal is always there on Apple Silicon; skip probing devices.
            Chip::AppleSilicon => true,
            // Intel Macs dictate on the CPU either way.
            Chip::IntelMac => false,
            Chip::Other => {
                let app = app_handle.clone();
                tokio::task::spawn_blocking(move || {
                    let tm = app.state::<Arc<TranscriptionManager>>();
                    !crate::managers::transcription::get_available_accelerators(&tm)
                        .gpu_devices
                        .is_empty()
                })
                .await
                .map_err(|e| format!("accelerator probe panicked: {e}"))?
            }
        }
    };
    let mm = model_manager.inner().clone();
    let free_disk_bytes = tokio::task::spawn_blocking(move || mm.download_free_bytes())
        .await
        .map_err(|e| format!("disk probe panicked: {e}"))?;
    let profile = MachineProfile {
        chip,
        gpu,
        total_ram_bytes: crate::utils::total_memory_bytes(),
        free_disk_bytes,
    };
    let languages = dictation_languages(&settings.selected_language, &settings.spoken_languages);
    Ok(model_manager.recommend(&languages, &profile))
}

/// Re-scan local sources (custom models dir + shared HF cache) for models added
/// since launch
#[tauri::command]
#[specta::specta]
pub async fn rescan_local_models(
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<(), String> {
    let mm = model_manager.inner().clone();
    tokio::task::spawn_blocking(move || mm.rescan_local_models())
        .await
        .map_err(|e| format!("rescan task panicked: {e}"))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn download_model(
    app_handle: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> Result<(), String> {
    let result = model_manager.download_model(&model_id).await;

    if let Err(ref error) = result {
        // Log as well as emit: failed downloads have historically been
        // undiagnosable because logs showed nothing (#1579).
        error!("Model download failed for {}: {}", model_id, error);
        if let Some(space) = error.downcast_ref::<NotEnoughDiskSpace>() {
            notices::raise(
                &app_handle,
                Notice::new(NoticeCode::NotEnoughDiskSpace, NoticeSource::Model)
                    .with_detail(space.to_string()),
            );
        }
        let _ = app_handle.emit(
            "model-download-failed",
            serde_json::json!({ "model_id": &model_id, "error": error.to_string() }),
        );
    }

    result.map_err(|e| e.to_string())
}

/// Whether the language detector is on disk.
#[tauri::command]
#[specta::specta]
pub fn is_language_detector_downloaded(model_manager: State<'_, Arc<ModelManager>>) -> bool {
    model_manager.language_detector_path().is_some()
}

/// Download the language detector on its own. Progress, completion,
/// cancellation and failure use the model download events under
/// `LANGUAGE_DETECTOR_ID`.
#[tauri::command]
#[specta::specta]
pub async fn download_language_detector(
    app_handle: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<(), String> {
    let result = model_manager
        .download_language_detector()
        .await
        .map_err(|e| e.to_string());
    if let Err(ref error) = result {
        error!("Language detector download failed: {}", error);
        let _ = app_handle.emit(
            "model-download-failed",
            serde_json::json!({ "model_id": LANGUAGE_DETECTOR_ID, "error": error }),
        );
    }
    result
}

#[tauri::command]
#[specta::specta]
pub fn get_retired_models(model_manager: State<'_, Arc<ModelManager>>) -> Vec<RetiredModel> {
    model_manager.get_retired_models()
}

#[tauri::command]
#[specta::specta]
pub async fn delete_retired_model(
    model_manager: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> Result<(), String> {
    model_manager.delete_retired_model(&model_id).map_err(|e| {
        error!("Retired model delete failed for {}: {}", model_id, e);
        e.to_string()
    })
}

#[tauri::command]
#[specta::specta]
pub async fn delete_model(
    app_handle: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
    transcription_manager: State<'_, Arc<TranscriptionManager>>,
    model_id: String,
) -> Result<(), String> {
    let settings = get_settings(&app_handle);
    let is_selected = settings.selected_model == model_id;
    let is_loaded = transcription_manager.get_current_model().as_deref() == Some(&model_id);
    let is_pending = pending_switch_target().as_deref() == Some(&model_id);

    if (is_selected || is_loaded) && transcription_manager.dictation_holds_model() {
        return Err("The model can't be deleted while a dictation is using it".to_string());
    }
    if is_pending {
        // A switch queued behind a dictation would load a deleted file.
        cancel_pending_switch(&app_handle);
    }

    // The active model is unloaded before its file goes, so the worker
    // never reads a file that's being deleted.
    if is_selected || is_loaded {
        transcription_manager.ensure_model_unlocked()?;
        // Waits for the worker to exit before the file is deleted, so keep
        // it off the async workers.
        let tm = Arc::clone(&transcription_manager);
        tauri::async_runtime::spawn_blocking(move || tm.unload_model())
            .await
            .map_err(|e| format!("Failed to unload model: {}", e))?
            .map_err(|e| format!("Failed to unload model: {}", e))?;
    }
    if get_settings(&app_handle).selected_model == model_id {
        let mut settings = get_settings(&app_handle);
        settings.selected_model = String::new();
        write_settings(&app_handle, settings);
    }

    model_manager.delete_model(&model_id).map_err(|e| {
        // The UI only shows a generic failure message, so the cause has to be logged.
        error!("Model delete failed for {}: {}", model_id, e);
        e.to_string()
    })
}

/// A local model switch requested while a dictation held the model. The
/// selection is saved at once (the UI shows it); the load waits until the
/// dictation ends, so its stream is never cut off by the model changing
/// under it.
struct PendingSwitch {
    model_id: String,
    /// The selection before the first queued switch, restored if the load
    /// fails and nothing else can be loaded.
    previous: String,
}

static PENDING_SWITCH: Mutex<Option<PendingSwitch>> = Mutex::new(None);
static SWITCH_WAITER_RUNNING: AtomicBool = AtomicBool::new(false);
const SWITCH_POLL: Duration = Duration::from_millis(150);

fn pending_switch() -> std::sync::MutexGuard<'static, Option<PendingSwitch>> {
    PENDING_SWITCH.lock().unwrap_or_else(|e| e.into_inner())
}

fn pending_switch_target() -> Option<String> {
    pending_switch().as_ref().map(|p| p.model_id.clone())
}

/// Drops a queued switch and restores the selection it replaced.
fn cancel_pending_switch(app: &AppHandle) {
    let Some(pending) = pending_switch().take() else {
        return;
    };
    let mut settings = get_settings(app);
    if settings.selected_model == pending.model_id {
        settings.selected_model = pending.previous;
        write_settings(app, settings);
    }
}

/// Saves `model_id` as the selection and loads it once no dictation holds
/// the model. A newer request replaces an older one.
fn queue_switch(app: &AppHandle, model_id: &str, model_name: &str, previous: String) {
    {
        let mut pending = pending_switch();
        let previous = pending.take().map_or(previous, |p| p.previous);
        *pending = Some(PendingSwitch {
            model_id: model_id.to_string(),
            previous,
        });
    }
    let mut settings = get_settings(app);
    settings.selected_model = model_id.to_string();
    settings.last_local_model = model_id.to_string();
    write_settings(app, settings);
    let _ = app.emit(
        "model-state-changed",
        ModelStateEvent {
            event_type: "selection_changed".to_string(),
            model_id: Some(model_id.to_string()),
            model_name: Some(model_name.to_string()),
            error: None,
        },
    );
    info!(
        "Model switch to {} queued until the current dictation ends",
        model_id
    );
    spawn_switch_waiter(app);
}

/// Applies the queued switch once the model is free. At most one waiter
/// runs; it exits when nothing is queued.
fn spawn_switch_waiter(app: &AppHandle) {
    if SWITCH_WAITER_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let tm = app.state::<Arc<TranscriptionManager>>();
        loop {
            std::thread::sleep(SWITCH_POLL);
            if tm.dictation_holds_model() || tm.is_loading() || tm.job_active() {
                continue;
            }
            let Some(pending) = pending_switch().take() else {
                break;
            };
            // The user moved on (another model, or an online one) meanwhile.
            if get_settings(&app).selected_model != pending.model_id {
                continue;
            }
            if let Err(e) = apply_switch(&app, &pending.model_id, pending.previous) {
                warn!("Queued switch to {} failed: {}", pending.model_id, e);
            }
            crate::tray::update_tray_menu(&app);
        }
        SWITCH_WAITER_RUNNING.store(false, Ordering::Release);
        // A switch queued between the last check and the flag clearing.
        if pending_switch().is_some() {
            spawn_switch_waiter(&app);
        }
    });
}

/// Shared logic for switching the active model, used by both the Tauri command
/// and the tray menu handler.
///
/// Validates the model, updates the persisted setting, and loads the model
/// unless the unload timeout is set to "Immediately" (in which case the model
/// will be loaded on-demand during the next transcription). While a dictation
/// holds the model the load is queued until it ends instead, so the
/// dictation finishes on the model it started with.
pub fn switch_active_model(app: &AppHandle, model_id: &str) -> Result<(), String> {
    if cloud_stt::is_cloud_id(model_id) {
        // The online model replaces any queued local switch.
        pending_switch().take();
        return switch_to_cloud_model(app, model_id);
    }
    let model_manager = app.state::<Arc<ModelManager>>();
    let transcription_manager = app.state::<Arc<TranscriptionManager>>();
    transcription_manager.ensure_model_unlocked()?;

    let model_info = model_manager
        .get_model_info(model_id)
        .ok_or_else(|| format!("Model not found: {}", model_id))?;
    if !model_info.is_downloaded {
        return Err(format!("Model not downloaded: {}", model_id));
    }

    let previous = get_settings(app).selected_model;
    apply_switch(app, model_id, previous)
}

/// Selects and loads `model_id` now, or queues it if a dictation holds the
/// model. On a failed load, falls back (preferring `previous`) or restores
/// `previous` as the selection.
fn apply_switch(app: &AppHandle, model_id: &str, previous: String) -> Result<(), String> {
    let model_manager = app.state::<Arc<ModelManager>>();
    let transcription_manager = app.state::<Arc<TranscriptionManager>>();
    transcription_manager.ensure_model_unlocked()?;

    // Atomically claim the loading slot — prevents concurrent model loads
    // from tray double-clicks or overlapping commands. The guard resets the
    // flag on drop (including early returns, errors, and panics).
    let loading_guard = transcription_manager
        .try_start_loading()
        .ok_or_else(|| "Model load already in progress".to_string())?;

    let model_info = model_manager
        .get_model_info(model_id)
        .ok_or_else(|| format!("Model not found: {}", model_id))?;
    if !model_info.is_downloaded {
        return Err(format!("Model not downloaded: {}", model_id));
    }

    // Checked with the loading slot held: a dictation starting from here on
    // waits for this load before it decodes, so only one already under way
    // can be cut off — and that one queues the switch instead.
    if transcription_manager.dictation_holds_model() {
        drop(loading_guard);
        queue_switch(app, model_id, &model_info.name, previous);
        return Ok(());
    }

    // An explicit choice: its failure may fall back again.
    transcription_manager.reset_fallback_guard();

    let mut settings = get_settings(app);
    let unload_timeout = settings.model_unload_timeout;

    // Persist the new selection early so the frontend sees the correct model
    // when it reacts to events emitted by load_model.
    settings.selected_model = model_id.to_string();
    settings.last_local_model = model_id.to_string();
    write_settings(app, settings);

    let already_loaded = transcription_manager.is_model_loaded()
        && transcription_manager.get_current_model().as_deref() == Some(model_id);

    // Skip eager loading if unload is set to "Immediately" — the model
    // will be loaded on-demand during the next transcription.
    if unload_timeout == ModelUnloadTimeout::Immediately || already_loaded {
        // Notify frontend — load_model won't be called so no events
        // would otherwise be emitted.
        let _ = app.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: if already_loaded {
                    "loading_completed"
                } else {
                    "selection_changed"
                }
                .to_string(),
                model_id: Some(model_id.to_string()),
                model_name: Some(model_info.name.clone()),
                error: None,
            },
        );
        log::info!(
            "Model selection changed to {} (not loading: {}).",
            model_id,
            if already_loaded {
                "already loaded"
            } else {
                "unload set to Immediately"
            }
        );
        return Ok(());
    }

    // Load the model. On failure, fall back (the previous model first) or
    // restore the previous selection.
    if let Err(e) = transcription_manager.load_model(model_id) {
        let prefer = Some(previous.as_str())
            .filter(|id| !id.is_empty() && !cloud_stt::is_cloud_id(id) && *id != model_id);
        let recovered = transcription_manager.recover_from_load_failure(
            model_id,
            &e,
            NoticeSource::Model,
            prefer,
            true,
        );
        if !recovered {
            let mut settings = get_settings(app);
            settings.selected_model = previous;
            write_settings(app, settings);
        }
        return Err(e.to_string());
    }

    Ok(())
}

/// Selects an online model. Nothing loads: the local model is unloaded to
/// free its memory, and audio goes to the provider from the next dictation.
/// Refused until the user has confirmed sending audio to the provider.
fn switch_to_cloud_model(app: &AppHandle, model_id: &str) -> Result<(), String> {
    let model = cloud_stt::CloudModelId::parse(model_id)
        .ok_or_else(|| format!("Model not found: {}", model_id))?;
    let transcription_manager = app.state::<Arc<TranscriptionManager>>();
    transcription_manager.ensure_model_unlocked()?;

    let mut settings = get_settings(app);
    if !cloud_stt::has_consented(&settings, model.provider) {
        return Err(cloud_stt::CloudSttError::ConsentRequired.to_string());
    }
    if !cloud_stt::is_connected(app, &settings, model.provider) {
        return Err(format!(
            "{} isn't connected; add its API key on the Models page",
            model.provider.display_name()
        ));
    }
    if !settings.selected_model.is_empty() && !cloud_stt::is_cloud_id(&settings.selected_model) {
        settings.last_local_model = settings.selected_model.clone();
    }
    settings.selected_model = model.id();
    write_settings(app, settings);

    if transcription_manager.is_model_loaded() {
        transcription_manager.request_unload();
    }
    let _ = app.emit(
        "model-state-changed",
        ModelStateEvent {
            event_type: "loading_completed".to_string(),
            model_id: Some(model.id()),
            model_name: Some(model.display_name()),
            error: None,
        },
    );
    for source in [NoticeSource::Dictation, NoticeSource::Model] {
        for code in [NoticeCode::ModelLoadFailed, NoticeCode::NoModelSelected] {
            notices::clear_matching(app, source, Some(code));
        }
    }
    log::info!(
        "Selected online model {} ({})",
        model.id(),
        model.provider.display_name()
    );
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn set_active_model(
    app_handle: AppHandle,
    _model_manager: State<'_, Arc<ModelManager>>,
    _transcription_manager: State<'_, Arc<TranscriptionManager>>,
    model_id: String,
) -> Result<(), String> {
    switch_active_model(&app_handle, &model_id)
}

#[tauri::command]
#[specta::specta]
pub async fn get_current_model(app_handle: AppHandle) -> Result<String, String> {
    let settings = get_settings(&app_handle);
    Ok(settings.selected_model)
}

#[tauri::command]
#[specta::specta]
pub async fn get_transcription_model_status(
    app_handle: AppHandle,
    transcription_manager: State<'_, Arc<TranscriptionManager>>,
) -> Result<Option<String>, String> {
    // An online model is always ready; there is nothing to load.
    let selected = get_settings(&app_handle).selected_model;
    if cloud_stt::is_cloud_id(&selected) {
        return Ok(Some(selected));
    }
    Ok(transcription_manager.get_current_model())
}

#[tauri::command]
#[specta::specta]
pub async fn is_model_loading(
    transcription_manager: State<'_, Arc<TranscriptionManager>>,
) -> Result<bool, String> {
    // Check if transcription manager has a loaded model
    let current_model = transcription_manager.get_current_model();
    Ok(current_model.is_none())
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_download(
    model_manager: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> Result<(), String> {
    model_manager
        .cancel_download(&model_id)
        .map_err(|e| e.to_string())
}
