//! Commands for online transcription models. API keys only ever travel from
//! the frontend to the credential store; no command returns one.

use log::{info, warn};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

use crate::managers::cloud_stt::{
    self, keys, CloudModelId, CloudProvider, CloudSttError, CloudSttOverview,
};
use crate::managers::model::ModelManager;
use crate::managers::transcription::{ModelStateEvent, TranscriptionManager};
use crate::settings::{get_settings, write_settings};

/// Runs credential-store work off the async workers: the OS store may block
/// (or prompt) while it answers.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CloudSttError> + Send + 'static,
) -> Result<T, CloudSttError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| CloudSttError::KeyStore {
            detail: e.to_string(),
        })?
}

/// Every provider, whether it's connected, and its models.
#[tauri::command]
#[specta::specta]
pub async fn get_cloud_stt_overview(app: AppHandle) -> Result<CloudSttOverview, String> {
    blocking(move || Ok(cloud_stt::overview(&app, &get_settings(&app))))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn has_cloud_stt_key(app: AppHandle, provider: CloudProvider) -> bool {
    blocking(move || Ok(keys::has(&app, provider)))
        .await
        .unwrap_or(false)
}

/// Saves the provider's API key in the OS credential store.
#[tauri::command]
#[specta::specta]
pub async fn set_cloud_stt_key(
    app: AppHandle,
    provider: CloudProvider,
    key: String,
) -> Result<(), CloudSttError> {
    let clearing = key.trim().is_empty();
    let app_for_store = app.clone();
    blocking(move || keys::set(&app_for_store, provider, &key)).await?;
    info!("Saved the {} API key", provider.display_name());
    if clearing {
        leave_provider(&app, provider);
    }
    Ok(())
}

/// Forgets the provider's API key. If dictation was using it, the last local
/// model takes over.
#[tauri::command]
#[specta::specta]
pub async fn clear_cloud_stt_key(
    app: AppHandle,
    provider: CloudProvider,
) -> Result<(), CloudSttError> {
    let app_for_store = app.clone();
    blocking(move || keys::clear(&app_for_store, provider)).await?;
    info!("Removed the {} API key", provider.display_name());
    leave_provider(&app, provider);
    Ok(())
}

/// Makes a small authenticated request with the saved key.
#[tauri::command]
#[specta::specta]
pub async fn test_cloud_stt_provider(
    app: AppHandle,
    provider: CloudProvider,
) -> Result<(), CloudSttError> {
    let target = blocking(move || {
        let settings = get_settings(&app);
        cloud_stt::test_target(&app, &settings, provider)
    })
    .await?;
    target.validate().await.inspect_err(|e| {
        warn!("{} key test failed: {e}", provider.display_name());
    })
}

/// The custom endpoint's API root and model name. A selected custom model
/// follows a rename.
#[tauri::command]
#[specta::specta]
pub fn set_cloud_stt_custom_endpoint(
    app: AppHandle,
    base_url: String,
    model: String,
) -> Result<(), String> {
    let base_url = cloud_stt::normalize_base_url(&base_url);
    if !base_url.is_empty() {
        match reqwest::Url::parse(&base_url) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => {}
            _ => return Err("The base URL must start with http:// or https://".to_string()),
        }
    }
    let model = model.trim().to_string();
    let mut settings = get_settings(&app);
    let selected_custom = CloudModelId::parse(&settings.selected_model)
        .is_some_and(|m| m.provider == CloudProvider::Custom);
    settings.cloud_stt_custom_base_url = base_url;
    settings.cloud_stt_custom_model = model.clone();
    if selected_custom {
        if model.is_empty() {
            settings.selected_model = settings.last_local_model.clone();
        } else {
            settings.selected_model = CloudModelId {
                provider: CloudProvider::Custom,
                model,
            }
            .id();
        }
    }
    let selected = settings.selected_model.clone();
    write_settings(&app, settings);
    if selected_custom {
        announce_selection(&app, &selected);
    }
    Ok(())
}

/// Records that the user agreed to send audio to `provider`. Asked once, the
/// first time one of its models is chosen.
#[tauri::command]
#[specta::specta]
pub fn consent_cloud_stt_provider(app: AppHandle, provider: CloudProvider) {
    let mut settings = get_settings(&app);
    let slug = provider.slug().to_string();
    if !settings.cloud_stt_consented.contains(&slug) {
        settings.cloud_stt_consented.push(slug);
        write_settings(&app, settings);
        info!(
            "The user agreed to send audio to {}",
            provider.display_name()
        );
    }
}

/// Keep meetings on this device while dictation uses an online model.
#[tauri::command]
#[specta::specta]
pub fn change_meetings_use_local_model_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.meetings_use_local_model = enabled;
    write_settings(&app, settings);
    Ok(())
}

/// When the selected model belongs to a provider that just lost its key,
/// dictation moves back to the last local model.
fn leave_provider(app: &AppHandle, provider: CloudProvider) {
    let mut settings = get_settings(app);
    let selected = CloudModelId::parse(&settings.selected_model);
    if selected.is_none_or(|m| m.provider != provider) || !provider.key_required() {
        return;
    }
    let fallback = settings.last_local_model.clone();
    let usable = !fallback.is_empty()
        && app
            .state::<Arc<ModelManager>>()
            .get_model_info(&fallback)
            .is_some_and(|m| m.is_downloaded);
    settings.selected_model = if usable { fallback } else { String::new() };
    let selected = settings.selected_model.clone();
    write_settings(app, settings);
    info!(
        "{} disconnected; dictation uses '{}' now",
        provider.display_name(),
        selected
    );
    announce_selection(app, &selected);
}

/// Tells the frontend the selection changed without a model load. The next
/// dictation loads a local model on demand.
fn announce_selection(app: &AppHandle, model_id: &str) {
    let tm = app.state::<Arc<TranscriptionManager>>();
    if !cloud_stt::is_cloud_id(model_id) && !model_id.is_empty() {
        tm.initiate_model_load(false);
    }
    let _ = app.emit(
        "model-state-changed",
        ModelStateEvent {
            event_type: "selection_changed".to_string(),
            model_id: (!model_id.is_empty()).then(|| model_id.to_string()),
            model_name: CloudModelId::parse(model_id).map(|m| m.display_name()),
            error: None,
        },
    );
}
