//! Transform shortcuts: the command-mode and show-change bindings, which live
//! in `settings.bindings`, and one binding per transform, built from its
//! `shortcut` and registered here.

use super::Transform;
use crate::settings::{AppSettings, ShortcutBinding};
use log::{debug, warn};
use std::collections::BTreeSet;
use tauri::AppHandle;

/// Records a spoken instruction and applies it to the selection.
pub const COMMAND_BINDING: &str = "transform";
/// Opens the last transform's changes.
pub const SHOW_CHANGE_BINDING: &str = "show_last_transform";
/// Prefix of the binding id that runs a transform: `transform:<id>`.
const PRESET_PREFIX: &str = "transform:";

const MODIFIERS: [&str; 11] = [
    "ctrl", "control", "shift", "alt", "option", "meta", "command", "cmd", "super", "win",
    "windows",
];

pub fn preset_binding_id(transform_id: &str) -> String {
    format!("{PRESET_PREFIX}{transform_id}")
}

/// The transform a binding id runs, if it is a transform's binding.
pub fn preset_id(binding_id: &str) -> Option<&str> {
    binding_id.strip_prefix(PRESET_PREFIX)
}

/// Whether a binding belongs to transforms, and so is off with the feature.
pub fn is_transform_binding(binding_id: &str) -> bool {
    binding_id == COMMAND_BINDING
        || binding_id == SHOW_CHANGE_BINDING
        || preset_id(binding_id).is_some()
}

/// Default bindings for command mode and the change view.
pub fn default_bindings() -> [(&'static str, &'static str, &'static str, &'static str); 2] {
    #[cfg(target_os = "macos")]
    let (command, show) = ("option+shift+e", "option+shift+z");
    #[cfg(not(target_os = "macos"))]
    let (command, show) = ("alt+shift+e", "alt+shift+z");
    [
        (
            COMMAND_BINDING,
            "Edit With Voice",
            "Rewrites the selected text as you say, or writes what you ask for.",
            command,
        ),
        (
            SHOW_CHANGE_BINDING,
            "Show Last Change",
            "Opens what the last transform changed.",
            show,
        ),
    ]
}

/// Default shortcuts for the built-in transforms.
pub fn default_preset_shortcuts() -> (&'static str, &'static str) {
    #[cfg(target_os = "macos")]
    return ("option+1", "option+2");
    #[cfg(not(target_os = "macos"))]
    return ("alt+shift+1", "alt+shift+2");
}

/// Cleans up a recorded shortcut: lowercase, no blanks or repeats, modifiers
/// first. A shortcut needs exactly one key besides its modifiers.
pub fn normalize(raw: &str) -> Result<String, String> {
    let mut modifiers: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for part in raw.split('+') {
        let part = part.trim().to_lowercase();
        if part.is_empty() {
            return Err(format!("'{raw}' has an empty key"));
        }
        let bucket = if is_modifier(&part) {
            &mut modifiers
        } else {
            &mut keys
        };
        if !bucket.contains(&part) {
            bucket.push(part);
        }
    }
    match keys.len() {
        0 => Err("A shortcut needs a key besides modifiers".into()),
        1 => {
            modifiers.sort_by_key(|m| modifier_rank(m));
            modifiers.extend(keys);
            Ok(modifiers.join("+"))
        }
        _ => Err("A shortcut can have only one key besides modifiers".into()),
    }
}

fn is_modifier(part: &str) -> bool {
    MODIFIERS.contains(&strip_side(part))
}

fn strip_side(part: &str) -> &str {
    part.strip_suffix("_left")
        .or_else(|| part.strip_suffix("_right"))
        .unwrap_or(part)
}

/// Canonical name for a key, so `option` and `alt` compare equal.
fn canonical(part: &str) -> &str {
    match strip_side(part) {
        "control" => "ctrl",
        "option" => "alt",
        "meta" | "command" | "cmd" | "super" | "win" | "windows" => "super",
        other => other,
    }
}

fn modifier_rank(part: &str) -> u8 {
    match canonical(part) {
        "ctrl" => 0,
        "alt" => 1,
        "shift" => 2,
        _ => 3,
    }
}

/// The keys of a shortcut as a set, for comparing two shortcuts.
fn key_set(shortcut: &str) -> BTreeSet<String> {
    shortcut
        .split('+')
        .map(|p| canonical(p.trim().to_lowercase().as_str()).to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The id of a binding or transform that already uses `shortcut`, ignoring
/// `except` (the transform being changed).
pub fn find_conflict(settings: &AppSettings, shortcut: &str, except: &str) -> Option<String> {
    let wanted = key_set(shortcut);
    let in_bindings = settings
        .bindings
        .values()
        .find(|b| key_set(&b.current_binding) == wanted)
        .map(|b| b.id.clone());
    in_bindings.or_else(|| {
        settings
            .transforms
            .iter()
            .filter(|t| t.id != except)
            .find(|t| t.shortcut.as_deref().is_some_and(|s| key_set(s) == wanted))
            .map(|t| preset_binding_id(&t.id))
    })
}

/// The binding that runs `transform`, if it has a shortcut.
pub fn binding_for(transform: &Transform) -> Option<ShortcutBinding> {
    let shortcut = transform.shortcut.as_deref()?.to_string();
    Some(ShortcutBinding {
        id: preset_binding_id(&transform.id),
        name: transform.name.clone(),
        description: String::new(),
        default_binding: shortcut.clone(),
        current_binding: shortcut,
    })
}

/// Bindings of every transform with a shortcut, when transforms are on.
pub fn active_preset_bindings(settings: &AppSettings) -> Vec<ShortcutBinding> {
    if !settings.transforms_enabled {
        return Vec::new();
    }
    settings.transforms.iter().filter_map(binding_for).collect()
}

/// Registers every transform's shortcut. Idempotent: an already registered
/// shortcut fails cleanly and is skipped.
pub fn register_presets(app: &AppHandle) {
    for binding in active_preset_bindings(&crate::settings::get_settings(app)) {
        if let Err(e) = crate::shortcut::register_shortcut(app, binding.clone()) {
            debug!("Transform shortcut '{}' not registered: {e}", binding.id);
        }
    }
}

/// Unregisters every transform's shortcut.
pub fn unregister_presets(app: &AppHandle) {
    unregister_presets_of(app, &crate::settings::get_settings(app));
}

/// Unregisters the transform shortcuts as `settings` has them, before those
/// settings are replaced.
pub fn unregister_presets_of(app: &AppHandle, settings: &AppSettings) {
    for binding in active_preset_bindings(settings) {
        if let Err(e) = crate::shortcut::unregister_shortcut(app, binding.clone()) {
            debug!("Transform shortcut '{}' not unregistered: {e}", binding.id);
        }
    }
}

/// Registers or unregisters the command-mode and show-change bindings to
/// match `enabled`.
pub fn sync_mode_bindings(app: &AppHandle, settings: &AppSettings, enabled: bool) {
    for id in [COMMAND_BINDING, SHOW_CHANGE_BINDING] {
        let Some(binding) = settings.bindings.get(id).cloned() else {
            continue;
        };
        let result = if enabled {
            crate::shortcut::register_shortcut(app, binding)
        } else {
            crate::shortcut::unregister_shortcut(app, binding)
        };
        if let Err(e) = result {
            warn!("Could not update the '{id}' shortcut: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_case_spacing_and_order() {
        assert_eq!(normalize(" Shift + Option + 1 ").unwrap(), "option+shift+1");
        assert_eq!(normalize("ctrl+alt+shift+e").unwrap(), "ctrl+alt+shift+e");
        assert_eq!(
            normalize("command+shift+shift+k").unwrap(),
            "shift+command+k"
        );
        assert_eq!(normalize("f13").unwrap(), "f13");
    }

    #[test]
    fn rejects_incomplete_shortcuts() {
        assert!(normalize("option+shift").is_err());
        assert!(normalize("option++1").is_err());
        assert!(normalize("").is_err());
        assert!(normalize("option+a+b").is_err());
    }

    #[test]
    fn side_specific_modifiers_count_as_modifiers() {
        assert_eq!(normalize("1+option_left").unwrap(), "option_left+1");
    }

    #[test]
    fn preset_ids_round_trip() {
        let id = preset_binding_id("polish");
        assert_eq!(id, "transform:polish");
        assert_eq!(preset_id(&id), Some("polish"));
        assert_eq!(preset_id("transcribe"), None);
        assert!(is_transform_binding(&id));
        assert!(is_transform_binding(COMMAND_BINDING));
        assert!(is_transform_binding(SHOW_CHANGE_BINDING));
        assert!(!is_transform_binding("transcribe_with_post_process"));
    }

    #[test]
    fn conflicts_match_across_modifier_spellings() {
        let mut settings = crate::settings::get_default_settings();
        settings.transforms = super::super::default_transforms();
        let transcribe = settings.bindings["transcribe"].current_binding.clone();
        let respelled = transcribe
            .replace("option", "alt")
            .replace("ctrl", "control");
        assert_eq!(
            find_conflict(&settings, &respelled, "").as_deref(),
            Some("transcribe")
        );

        let (polish, _) = default_preset_shortcuts();
        assert_eq!(
            find_conflict(&settings, polish, "prompt_engineer").as_deref(),
            Some("transform:polish")
        );
        // A transform never conflicts with itself.
        assert_eq!(find_conflict(&settings, polish, "polish"), None);
        assert_eq!(find_conflict(&settings, "ctrl+alt+shift+f9", ""), None);
    }

    #[test]
    fn default_shortcuts_parse_on_both_backends() {
        let (polish, prompt) = default_preset_shortcuts();
        let mut all: Vec<&str> = default_bindings().iter().map(|b| b.3).collect();
        all.extend([polish, prompt]);
        for shortcut in all {
            assert_eq!(normalize(shortcut).as_deref(), Ok(shortcut));
            crate::shortcut::tauri_impl::validate_shortcut(shortcut)
                .unwrap_or_else(|e| panic!("{shortcut}: {e}"));
            crate::shortcut::handy_keys::validate_shortcut(shortcut)
                .unwrap_or_else(|e| panic!("{shortcut}: {e}"));
        }
    }

    #[test]
    fn default_shortcuts_do_not_clash_with_each_other_or_dictation() {
        let mut settings = crate::settings::get_default_settings();
        settings.transforms = super::super::default_transforms();
        for transform in &settings.transforms {
            let shortcut = transform.shortcut.as_deref().unwrap();
            assert_eq!(find_conflict(&settings, shortcut, &transform.id), None);
        }
        let ids: Vec<&str> = default_bindings().iter().map(|b| b.0).collect();
        for (id, binding) in &settings.bindings {
            let clash = settings
                .bindings
                .values()
                .filter(|other| other.id != *id)
                .any(|other| key_set(&other.current_binding) == key_set(&binding.current_binding));
            assert!(!clash, "{id} clashes with another default binding");
        }
        assert!(ids.iter().all(|id| settings.bindings.contains_key(*id)));
    }
}
