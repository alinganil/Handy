//! Reads the text selected in the focused app by copying it, then puts the
//! user's clipboard back.

use std::time::Duration;

/// The OS operations selection capture needs, so the sequence can be tested
/// without a real clipboard or keyboard.
pub trait ClipboardHost {
    /// Whatever the clipboard held, in a form `restore` can put back.
    type Saved;

    fn save(&mut self) -> Self::Saved;
    fn restore(&mut self, saved: Self::Saved);
    fn read_text(&mut self) -> Option<String>;
    fn write_text(&mut self, text: &str) -> Result<(), String>;
    /// Sends Cmd+C (macOS) or Ctrl+C to the focused app.
    fn send_copy(&mut self) -> Result<(), String>;
    fn wait(&mut self, duration: Duration);
}

/// How often, and how many times, to look for the copied text. Apps answer a
/// copy within a few frames; Electron apps can take a little longer.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const POLL_ATTEMPTS: usize = 16;

/// A clipboard value no app will copy, so its absence after Copy proves the
/// app put the selection there.
fn marker() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("\u{2063}heed-selection-probe-{nanos}\u{2063}")
}

/// The selected text, or `None` when nothing is selected. The clipboard is
/// restored on every path, including errors.
pub fn capture<H: ClipboardHost>(host: &mut H) -> Result<Option<String>, String> {
    let saved = host.save();
    let result = copy_selection(host);
    host.restore(saved);
    result
}

fn copy_selection<H: ClipboardHost>(host: &mut H) -> Result<Option<String>, String> {
    let marker = marker();
    host.write_text(&marker)?;
    host.send_copy()?;
    for _ in 0..POLL_ATTEMPTS {
        host.wait(POLL_INTERVAL);
        match host.read_text() {
            Some(text) if text == marker => continue,
            // Something other than text (an image, a file) was copied.
            None => continue,
            Some(text) if text.trim().is_empty() => return Ok(None),
            Some(text) => return Ok(Some(text)),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clipboard whose Copy pastes `selection` after `copy_delay` waits.
    struct FakeHost {
        clipboard: Option<String>,
        selection: Option<String>,
        copy_delay: usize,
        copy_fails: bool,
        write_fails: bool,
        copied: bool,
        waits: usize,
        restored: Option<Option<String>>,
    }

    impl FakeHost {
        fn new(clipboard: Option<&str>, selection: Option<&str>) -> Self {
            Self {
                clipboard: clipboard.map(str::to_string),
                selection: selection.map(str::to_string),
                copy_delay: 0,
                copy_fails: false,
                write_fails: false,
                copied: false,
                waits: 0,
                restored: None,
            }
        }
    }

    impl ClipboardHost for FakeHost {
        type Saved = Option<String>;

        fn save(&mut self) -> Self::Saved {
            self.clipboard.clone()
        }
        fn restore(&mut self, saved: Self::Saved) {
            self.clipboard = saved.clone();
            self.restored = Some(saved);
        }
        fn read_text(&mut self) -> Option<String> {
            if self.copied && self.waits > self.copy_delay {
                if let Some(selection) = self.selection.clone() {
                    self.clipboard = Some(selection);
                }
            }
            self.clipboard.clone()
        }
        fn write_text(&mut self, text: &str) -> Result<(), String> {
            if self.write_fails {
                return Err("clipboard busy".into());
            }
            self.clipboard = Some(text.to_string());
            Ok(())
        }
        fn send_copy(&mut self) -> Result<(), String> {
            if self.copy_fails {
                return Err("no accessibility permission".into());
            }
            self.copied = true;
            Ok(())
        }
        fn wait(&mut self, _duration: Duration) {
            self.waits += 1;
        }
    }

    #[test]
    fn returns_the_selection_and_restores_the_clipboard() {
        let mut host = FakeHost::new(Some("user's clipboard"), Some("selected words"));
        assert_eq!(capture(&mut host), Ok(Some("selected words".into())));
        assert_eq!(host.clipboard.as_deref(), Some("user's clipboard"));
        assert_eq!(host.restored, Some(Some("user's clipboard".into())));
    }

    #[test]
    fn waits_for_a_slow_app() {
        let mut host = FakeHost::new(None, Some("late"));
        host.copy_delay = 5;
        assert_eq!(capture(&mut host), Ok(Some("late".into())));
        assert_eq!(host.clipboard, None);
    }

    #[test]
    fn nothing_selected_is_none() {
        let mut host = FakeHost::new(Some("keep me"), None);
        assert_eq!(capture(&mut host), Ok(None));
        assert_eq!(host.waits, POLL_ATTEMPTS);
        assert_eq!(host.clipboard.as_deref(), Some("keep me"));
    }

    #[test]
    fn whitespace_selection_is_none() {
        let mut host = FakeHost::new(None, Some(" \n "));
        assert_eq!(capture(&mut host), Ok(None));
    }

    #[test]
    fn a_failed_copy_still_restores_the_clipboard() {
        let mut host = FakeHost::new(Some("keep me"), Some("x"));
        host.copy_fails = true;
        assert!(capture(&mut host).is_err());
        assert_eq!(host.clipboard.as_deref(), Some("keep me"));
        assert!(host.restored.is_some());
    }

    #[test]
    fn a_failed_write_still_restores_the_clipboard() {
        let mut host = FakeHost::new(Some("keep me"), Some("x"));
        host.write_fails = true;
        assert!(capture(&mut host).is_err());
        assert!(!host.copied);
        assert_eq!(host.restored, Some(Some("keep me".into())));
    }

    #[test]
    fn markers_differ_between_captures() {
        let a = marker();
        std::thread::sleep(Duration::from_millis(1));
        assert_ne!(a, marker());
    }
}
