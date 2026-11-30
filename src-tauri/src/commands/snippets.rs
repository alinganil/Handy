//! Commands for snippets and writing styles.

use crate::settings::{get_settings, write_settings};
use crate::snippets::{trigger_key, Snippet};
use crate::writing_style::WritingStyles;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

/// Longest trigger, in characters. Triggers are short spoken phrases.
const MAX_TRIGGER: usize = 80;
/// Longest expansion, in characters.
const MAX_EXPANSION: usize = 10_000;

fn new_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| format!("Couldn't make a snippet id: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// A trimmed trigger and expansion, or why they can't be saved.
fn validate(trigger: &str, expansion: &str) -> Result<(String, String), String> {
    let trigger = trigger.trim();
    if trigger_key(trigger).is_empty() {
        return Err("A snippet needs a trigger phrase".into());
    }
    if trigger.chars().count() > MAX_TRIGGER {
        return Err(format!("Triggers can be up to {MAX_TRIGGER} characters"));
    }
    // Leading and trailing blank lines are noise; inner spacing is the user's.
    let expansion = expansion.trim_matches(|c| c == '\n' || c == '\r');
    if expansion.trim().is_empty() {
        return Err("A snippet needs text to insert".into());
    }
    if expansion.chars().count() > MAX_EXPANSION {
        return Err(format!("Snippets can be up to {MAX_EXPANSION} characters"));
    }
    Ok((trigger.to_string(), expansion.to_string()))
}

fn taken(snippets: &[Snippet], trigger: &str, except: Option<&str>) -> bool {
    let key = trigger_key(trigger);
    snippets
        .iter()
        .any(|s| Some(s.id.as_str()) != except && trigger_key(&s.trigger) == key)
}

#[tauri::command]
#[specta::specta]
pub fn add_snippet(
    app: AppHandle,
    trigger: String,
    expansion: String,
) -> Result<Vec<Snippet>, String> {
    let (trigger, expansion) = validate(&trigger, &expansion)?;
    let mut settings = get_settings(&app);
    if taken(&settings.snippets, &trigger, None) {
        return Err("Another snippet already uses that trigger".into());
    }
    settings.snippets.push(Snippet {
        id: new_id()?,
        trigger,
        expansion,
    });
    let snippets = settings.snippets.clone();
    write_settings(&app, settings);
    Ok(snippets)
}

#[tauri::command]
#[specta::specta]
pub fn update_snippet(app: AppHandle, snippet: Snippet) -> Result<Vec<Snippet>, String> {
    let (trigger, expansion) = validate(&snippet.trigger, &snippet.expansion)?;
    let mut settings = get_settings(&app);
    if taken(&settings.snippets, &trigger, Some(&snippet.id)) {
        return Err("Another snippet already uses that trigger".into());
    }
    let existing = settings
        .snippets
        .iter_mut()
        .find(|s| s.id == snippet.id)
        .ok_or("That snippet no longer exists")?;
    existing.trigger = trigger;
    existing.expansion = expansion;
    let snippets = settings.snippets.clone();
    write_settings(&app, settings);
    Ok(snippets)
}

#[tauri::command]
#[specta::specta]
pub fn delete_snippet(app: AppHandle, id: String) -> Result<Vec<Snippet>, String> {
    let mut settings = get_settings(&app);
    settings.snippets.retain(|s| s.id != id);
    let snippets = settings.snippets.clone();
    write_settings(&app, settings);
    Ok(snippets)
}

/// One entry of an import file. Ids are reassigned.
#[derive(Deserialize)]
struct ImportedSnippet {
    trigger: String,
    expansion: String,
}

/// An import file: a bare list, or `{ "snippets": [...] }` as export writes.
#[derive(Deserialize)]
#[serde(untagged)]
enum ImportFile {
    List(Vec<ImportedSnippet>),
    Wrapped { snippets: Vec<ImportedSnippet> },
}

#[derive(Serialize, Type)]
pub struct SnippetImport {
    pub added: u32,
    /// Entries left out as invalid or already present.
    pub skipped: u32,
    pub snippets: Vec<Snippet>,
}

/// Merges snippets from an exported JSON file. Existing triggers win.
#[tauri::command]
#[specta::specta]
pub fn import_snippets(app: AppHandle, json: String) -> Result<SnippetImport, String> {
    let entries = match serde_json::from_str::<ImportFile>(&json)
        .map_err(|e| format!("That file isn't a snippets export: {e}"))?
    {
        ImportFile::List(list) | ImportFile::Wrapped { snippets: list } => list,
    };
    let mut settings = get_settings(&app);
    let (mut added, mut skipped) = (0u32, 0u32);
    for entry in entries {
        match validate(&entry.trigger, &entry.expansion) {
            Ok((trigger, expansion)) if !taken(&settings.snippets, &trigger, None) => {
                settings.snippets.push(Snippet {
                    id: new_id()?,
                    trigger,
                    expansion,
                });
                added += 1;
            }
            _ => skipped += 1,
        }
    }
    let snippets = settings.snippets.clone();
    if added > 0 {
        write_settings(&app, settings);
    }
    Ok(SnippetImport {
        added,
        skipped,
        snippets,
    })
}

/// Writes every snippet to `path` as JSON that `import_snippets` reads back.
#[tauri::command]
#[specta::specta]
pub fn export_snippets(app: AppHandle, path: String) -> Result<u32, String> {
    #[derive(Serialize)]
    struct Exported<'a> {
        trigger: &'a str,
        expansion: &'a str,
    }
    let settings = get_settings(&app);
    let snippets: Vec<Exported> = settings
        .snippets
        .iter()
        .map(|s| Exported {
            trigger: &s.trigger,
            expansion: &s.expansion,
        })
        .collect();
    let json = serde_json::to_string_pretty(&serde_json::json!({ "snippets": snippets }))
        .map_err(|e| format!("Couldn't write snippets: {e}"))?;
    std::fs::write(&path, json + "\n").map_err(|e| format!("Couldn't save {path}: {e}"))?;
    Ok(snippets.len() as u32)
}

#[tauri::command]
#[specta::specta]
pub fn change_writing_styles(app: AppHandle, styles: WritingStyles) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.writing_styles = styles;
    write_settings(&app, settings);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_trims_and_rejects_blanks() {
        assert_eq!(
            validate("  my email ", "\nme@example.com\n").unwrap(),
            ("my email".into(), "me@example.com".into())
        );
        assert!(validate("?!", "x").is_err());
        assert!(validate("hi", " \n ").is_err());
        // Inner lines survive.
        assert_eq!(validate("sig", "Thanks,\nSam").unwrap().1, "Thanks,\nSam");
    }

    #[test]
    fn triggers_clash_by_words_not_spelling() {
        let existing = vec![Snippet {
            id: "a".into(),
            trigger: "My LinkedIn".into(),
            expansion: "x".into(),
        }];
        assert!(taken(&existing, "my linkedin!", None));
        assert!(!taken(&existing, "my linkedin!", Some("a")));
        assert!(!taken(&existing, "my site", None));
    }

    #[test]
    fn import_reads_both_shapes() {
        let list: ImportFile =
            serde_json::from_str(r#"[{"trigger":"a","expansion":"b"}]"#).unwrap();
        assert!(matches!(list, ImportFile::List(l) if l.len() == 1));
        let wrapped: ImportFile =
            serde_json::from_str(r#"{"snippets":[{"trigger":"a","expansion":"b","id":"x"}]}"#)
                .unwrap();
        assert!(matches!(wrapped, ImportFile::Wrapped { snippets } if snippets.len() == 1));
    }
}
