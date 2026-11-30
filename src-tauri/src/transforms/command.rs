//! Command mode: hold the transform shortcut, say what to change, and the
//! selection is rewritten. With nothing selected, what was said is answered
//! and the answer pasted.

use super::{finish, llm, run, Failure, Request, RunGuard};
use crate::actions::{ShortcutAction, ACTION_MAP};
use crate::audio_feedback::{play_feedback_sound, SoundType};
use crate::managers::audio::AudioRecordingManager;
use crate::managers::transcription::TranscriptionManager;
use crate::notices::{self, Notice, NoticeSource};
use crate::settings::get_settings;
use crate::shortcut;
use crate::tray::{set_tray_state, TrayIconState};
use crate::utils;
use crate::TranscriptionCoordinator;
use log::{debug, warn};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

pub struct CommandAction;

/// Hands the pipeline back to the coordinator when the run ends, however it
/// ends, like the dictation pipeline does.
struct ProcessingDone(AppHandle);

impl Drop for ProcessingDone {
    fn drop(&mut self) {
        self.0
            .state::<Arc<TranscriptionManager>>()
            .maybe_unload_immediately("transform");
        if let Some(coordinator) = self.0.try_state::<TranscriptionCoordinator>() {
            coordinator.notify_processing_finished();
        }
        crate::memory::trim_freed_memory();
    }
}

impl ShortcutAction for CommandAction {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        let settings = get_settings(app);
        if !settings.transforms_enabled {
            return;
        }
        if llm::resolve(&settings).is_none() {
            notices::raise(
                app,
                Notice::new(Failure::NoProvider.code(), NoticeSource::Dictation),
            );
            return;
        }
        if RunGuard::is_held() {
            debug!("Not starting an edit while a transform runs");
            return;
        }

        // Recording is the dictation pipeline's; only the overlay differs.
        let Some(transcribe) = ACTION_MAP.get("transcribe") else {
            warn!("The transcribe action is missing");
            return;
        };
        transcribe.start(app, binding_id, shortcut_str);
        if app.state::<Arc<AudioRecordingManager>>().is_recording() {
            utils::show_editing_overlay(app);
        }
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let rm = Arc::clone(&app.state::<Arc<AudioRecordingManager>>());
        let tm = Arc::clone(&app.state::<Arc<TranscriptionManager>>());
        rm.invalidate_recording_readiness();
        shortcut::unregister_cancel_shortcut(app);

        set_tray_state(app, TrayIconState::Transcribing);
        utils::show_transcribing_overlay(app);
        rm.remove_mute();
        play_feedback_sound(app, SoundType::Stop);

        let app = app.clone();
        let binding_id = binding_id.to_string();
        let cancel_generation = rm.cancel_generation();
        tauri::async_runtime::spawn(async move {
            let _done = ProcessingDone(app.clone());
            // Saved transforms wait while this run holds the clipboard.
            let _running = RunGuard::acquire();
            let cancelled = || rm.was_cancelled_since(cancel_generation);
            let abandon = |app: &AppHandle| {
                utils::hide_recording_overlay(app);
                set_tray_state(app, TrayIconState::Idle);
            };

            let samples = rm.stop_recording(&binding_id, cancel_generation);
            if cancelled() {
                tm.cancel_stream();
                abandon(&app);
                return;
            }
            let instruction = match samples {
                Some(samples) if !samples.is_empty() => match tm.transcribe_recording(samples) {
                    Ok(transcription) => transcription.text,
                    Err(e) => {
                        warn!("Could not transcribe the instruction: {e}");
                        if cancelled() {
                            abandon(&app);
                        } else {
                            finish(&app, Err(Failure::Failed));
                        }
                        return;
                    }
                },
                _ => {
                    tm.cancel_stream();
                    String::new()
                }
            };
            if cancelled() {
                abandon(&app);
                return;
            }

            utils::show_rewriting_overlay(&app);
            let result = run(&app, Request::Spoken(instruction), cancelled).await;
            if cancelled() {
                abandon(&app);
            } else {
                finish(&app, result);
            }
        });
    }
}
