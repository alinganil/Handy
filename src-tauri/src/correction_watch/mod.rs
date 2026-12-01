//! Learns the names and terms the user fixes right after a dictation lands.
//!
//! After a successful paste, a short-lived thread finds the pasted text in
//! the focused field over Accessibility and reads the field again every half
//! second, for up to 45 seconds. It stops early when focus leaves the field,
//! a new dictation starts, or the pasted text is gone (a chat box cleared on
//! send). The last read is then diffed against what was pasted, and the
//! fixes that look like mis-hearings go into the Dictionary with an alias
//! from what was heard, so the next transcript is right.
//!
//! Field text stays in this thread's memory and is dropped when the watch
//! ends; logs carry only counts and timings. macOS only: elsewhere
//! [`TextField::focused`] finds nothing and no watch starts.

mod diff;

use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Emitter};
use tauri_specta::Event;

use crate::accuracy::vocabulary::is_common_word;
use crate::focus::{FieldRead, TextField};
use crate::settings::{get_settings, write_settings, AppSettings, WordAlias};
use diff::Correction;

/// Fields with more text than this aren't read at all.
const MAX_FIELD_BYTES: usize = 50 * 1024;
/// Between reads of the field.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// The longest a watch lasts.
const WATCH_FOR: Duration = Duration::from_secs(45);
/// Between looks for the paste, which the app applies in its own time.
const FIND_INTERVAL: Duration = Duration::from_millis(200);
const FIND_ATTEMPTS: u32 = 5;

/// Bumped per watch, so a newer paste ends the watch of an older one.
static WATCH_GENERATION: AtomicU64 = AtomicU64::new(0);

/// What was learned from one dictation, for the toast and its Undo.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct LearnedCorrection {
    pub heard: String,
    pub written: String,
    /// `written` was new to the Dictionary.
    pub added_word: bool,
    /// An alias from `heard` to `written` was stored.
    pub added_alias: bool,
    /// What the alias for `heard` wrote before, if this one replaced it.
    pub replaced: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct CorrectionsLearned {
    pub learned: Vec<LearnedCorrection>,
}

/// Starts watching the focused field for fixes to `pasted`, the dictation
/// of recording `session` that was just pasted. Returns at once, leaving
/// even the settings read to the watch thread so the paste isn't held up;
/// when learning is off that thread ends before touching the field.
pub fn after_paste(app: &AppHandle, pasted: &str, session: u64) {
    if !cfg!(target_os = "macos") || pasted.trim().is_empty() {
        return;
    }
    let generation = WATCH_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    let pasted = pasted.trim().to_string();
    let spawned = thread::Builder::new()
        .name("correction-watch".into())
        .spawn(move || {
            if get_settings(&app).learn_from_corrections {
                watch(&app, &pasted, session, generation);
            }
        });
    if let Err(e) = spawned {
        warn!("Couldn't start the correction watch: {e}");
    }
}

/// Why a watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    TimedOut,
    /// A new dictation started, or a newer paste is being watched.
    Superseded,
    FocusMoved,
    /// Nothing near the pasted text is left in the field.
    Gone,
    Unreadable,
}

fn watch(app: &AppHandle, pasted: &str, session: u64, generation: u64) {
    let started = Instant::now();
    let superseded = || {
        WATCH_GENERATION.load(Ordering::SeqCst) != generation
            || crate::actions::current_session() != session
    };

    let mut found = None;
    for _ in 0..FIND_ATTEMPTS {
        thread::sleep(FIND_INTERVAL);
        if superseded() {
            return;
        }
        let Some((field, snapshot)) = TextField::focused(MAX_FIELD_BYTES) else {
            continue;
        };
        if let Some((anchor, located)) = diff::anchor(&snapshot.value, pasted, snapshot.caret) {
            let text = located.text(&snapshot.value).to_string();
            found = Some((field, anchor, located, text));
            break;
        }
    }
    let Some((field, anchor, mut seen, mut previous)) = found else {
        debug!(
            "Correction watch: no readable field shows the paste after {} ms",
            started.elapsed().as_millis()
        );
        return;
    };

    // The span as of the last read that matched the one before it. When the
    // field empties, this is what the user settled on, not a word half typed.
    let mut settled = previous.clone();
    let mut reads = 0u32;
    let end = loop {
        thread::sleep(POLL_INTERVAL);
        if superseded() {
            break End::Superseded;
        }
        if started.elapsed() >= WATCH_FOR {
            break End::TimedOut;
        }
        reads += 1;
        match field.read(MAX_FIELD_BYTES) {
            FieldRead::Value(value) => match diff::locate(&value, &anchor, &seen) {
                Some(located) => {
                    let text = located.text(&value);
                    if text == previous {
                        settled.clone_from(&previous);
                    } else {
                        previous = text.to_string();
                    }
                    seen = located;
                }
                None => break End::Gone,
            },
            FieldRead::Moved => break End::FocusMoved,
            FieldRead::Unreadable => break End::Unreadable,
        }
    };

    let last = match end {
        End::Gone | End::Unreadable => None,
        End::TimedOut | End::Superseded | End::FocusMoved => {
            field.read_anyway(MAX_FIELD_BYTES).and_then(|value| {
                diff::locate(&value, &anchor, &seen).map(|l| l.text(&value).to_string())
            })
        }
    };
    let edited = last.unwrap_or(settled);
    drop(field);

    let corrections = diff::learnable_corrections(pasted, &edited);
    info!(
        "Correction watch ended ({end:?}) after {} ms and {reads} reads: {} to learn",
        started.elapsed().as_millis(),
        corrections.len()
    );
    if !corrections.is_empty() {
        learn(app, corrections);
    }
}

/// Words alone can't carry an alias when every heard word is ordinary
/// English: "head" to "Heed" would rewrite every "head".
fn alias_is_safe(heard: &str) -> bool {
    !heard.split_whitespace().all(|word| {
        let key: String = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        is_common_word(&key)
    })
}

/// Adds the corrections to `settings`: each written form to the Dictionary
/// if it isn't there in any case, and an alias from what was heard. Returns
/// what changed; corrections already known change nothing.
fn apply_learning(
    settings: &mut AppSettings,
    corrections: &[Correction],
) -> Vec<LearnedCorrection> {
    let mut learned = Vec::new();
    for correction in corrections {
        let added_word = !settings
            .custom_words
            .iter()
            .any(|word| word.trim().to_lowercase() == correction.written.to_lowercase());
        if added_word {
            settings.custom_words.push(correction.written.clone());
        }

        let mut added_alias = false;
        let mut replaced = None;
        if alias_is_safe(&correction.heard) {
            let heard = correction.heard.to_lowercase();
            match settings
                .word_aliases
                .iter_mut()
                .find(|alias| alias.heard.to_lowercase() == heard)
            {
                Some(alias) if alias.written == correction.written => {}
                Some(alias) => {
                    replaced = Some(std::mem::replace(
                        &mut alias.written,
                        correction.written.clone(),
                    ));
                    added_alias = true;
                }
                None => {
                    settings.word_aliases.push(WordAlias {
                        heard: correction.heard.clone(),
                        written: correction.written.clone(),
                    });
                    added_alias = true;
                }
            }
        }

        if added_word || added_alias {
            learned.push(LearnedCorrection {
                heard: correction.heard.clone(),
                written: correction.written.clone(),
                added_word,
                added_alias,
                replaced,
            });
        }
    }
    learned
}

/// Takes back what [`apply_learning`] added.
fn undo_learning(settings: &mut AppSettings, learned: &[LearnedCorrection]) {
    for item in learned {
        if item.added_word {
            settings.custom_words.retain(|word| word != &item.written);
        }
        if item.added_alias {
            let heard = item.heard.to_lowercase();
            match &item.replaced {
                Some(before) => {
                    for alias in settings.word_aliases.iter_mut() {
                        if alias.heard.to_lowercase() == heard && alias.written == item.written {
                            alias.written.clone_from(before);
                        }
                    }
                }
                None => settings.word_aliases.retain(|alias| {
                    alias.heard.to_lowercase() != heard || alias.written != item.written
                }),
            }
        }
    }
}

/// The UI holds its own copy of the Dictionary and writes it back whole, so
/// it's told to reload after the backend changes it.
fn announce_dictionary_change(app: &AppHandle) {
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({ "setting": "custom_words" }),
    );
}

fn learn(app: &AppHandle, corrections: Vec<Correction>) {
    let mut settings = get_settings(app);
    // Turned off while the watch ran.
    if !settings.learn_from_corrections {
        return;
    }
    let learned = apply_learning(&mut settings, &corrections);
    if learned.is_empty() {
        return;
    }
    write_settings(app, settings);
    announce_dictionary_change(app);
    info!("Learned {} corrections from a dictation", learned.len());
    if let Err(e) = (CorrectionsLearned { learned }).emit(app) {
        warn!("Couldn't announce learned corrections: {e}");
    }
}

/// Undoes corrections just learned, from the toast's Undo.
#[tauri::command]
#[specta::specta]
pub fn forget_learned_corrections(app: AppHandle, learned: Vec<LearnedCorrection>) {
    let mut settings = get_settings(&app);
    undo_learning(&mut settings, &learned);
    write_settings(&app, settings);
    announce_dictionary_change(&app);
}

#[tauri::command]
#[specta::specta]
pub fn update_word_aliases(app: AppHandle, aliases: Vec<WordAlias>) {
    let mut settings = get_settings(&app);
    settings.word_aliases = aliases;
    write_settings(&app, settings);
}

#[tauri::command]
#[specta::specta]
pub fn change_learn_from_corrections_setting(app: AppHandle, enabled: bool) {
    let mut settings = get_settings(&app);
    settings.learn_from_corrections = enabled;
    write_settings(&app, settings);
    if !enabled {
        // Ends any watch now rather than at its next read.
        WATCH_GENERATION.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    fn correction(heard: &str, written: &str) -> Correction {
        Correction {
            heard: heard.into(),
            written: written.into(),
        }
    }

    #[test]
    fn learning_adds_the_word_and_an_alias_and_undo_takes_both_back() {
        let mut settings = get_default_settings();
        settings.custom_words = vec!["Priya".into()];
        let learned = apply_learning(&mut settings, &[correction("Shivan", "Siobhán")]);
        assert_eq!(settings.custom_words, vec!["Priya", "Siobhán"]);
        assert_eq!(
            settings.word_aliases,
            vec![WordAlias {
                heard: "Shivan".into(),
                written: "Siobhán".into()
            }]
        );

        // Learning it again changes nothing.
        assert!(apply_learning(&mut settings, &[correction("shivan", "Siobhán")]).is_empty());

        undo_learning(&mut settings, &learned);
        assert_eq!(settings.custom_words, vec!["Priya"]);
        assert!(settings.word_aliases.is_empty());
    }

    #[test]
    fn a_known_word_gets_only_an_alias_and_a_common_heard_word_none() {
        let mut settings = get_default_settings();
        settings.custom_words = vec!["kubernetes".into()];
        let learned = apply_learning(
            &mut settings,
            &[
                correction("cube earnest", "Kubernetes"),
                correction("head", "Heed"),
            ],
        );
        assert_eq!(settings.custom_words, vec!["kubernetes", "Heed"]);
        assert_eq!(settings.word_aliases.len(), 1);
        assert!(!learned[0].added_word && learned[0].added_alias);
        assert!(learned[1].added_word && !learned[1].added_alias);
    }

    #[test]
    fn undo_restores_an_alias_it_replaced() {
        let mut settings = get_default_settings();
        settings.word_aliases = vec![WordAlias {
            heard: "nieve".into(),
            written: "Neve".into(),
        }];
        let learned = apply_learning(&mut settings, &[correction("Nieve", "Niamh")]);
        assert_eq!(settings.word_aliases[0].written, "Niamh");
        undo_learning(&mut settings, &learned);
        assert_eq!(settings.word_aliases[0].written, "Neve");
    }
}
