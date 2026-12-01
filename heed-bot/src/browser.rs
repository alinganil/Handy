//! Finding a Chromium-based browser on this machine. The bot never
//! downloads one: on a Mac it uses an installed Chrome, Chromium, Edge or
//! Brave, and on the server the Docker image's Chromium.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Overrides the browser the bot starts, as a path to its executable.
pub const BROWSER_ENV: &str = "HEED_BOT_BROWSER";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InstalledBrowser {
    /// What people call it: "Google Chrome", "Brave Browser".
    pub name: String,
    pub executable: PathBuf,
}

/// Browsers known to work, in order of preference, as (name, executable
/// inside the app bundle) on macOS.
#[cfg(target_os = "macos")]
const MAC_APPS: &[(&str, &str)] = &[
    (
        "Google Chrome",
        "Google Chrome.app/Contents/MacOS/Google Chrome",
    ),
    ("Chromium", "Chromium.app/Contents/MacOS/Chromium"),
    (
        "Microsoft Edge",
        "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ),
    (
        "Brave Browser",
        "Brave Browser.app/Contents/MacOS/Brave Browser",
    ),
    (
        "Google Chrome Beta",
        "Google Chrome Beta.app/Contents/MacOS/Google Chrome Beta",
    ),
    (
        "Google Chrome Canary",
        "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    ),
    ("Vivaldi", "Vivaldi.app/Contents/MacOS/Vivaldi"),
];

#[cfg(target_os = "linux")]
const LINUX_BINARIES: &[(&str, &str)] = &[
    ("Chromium", "chromium"),
    ("Chromium", "chromium-browser"),
    ("Google Chrome", "google-chrome-stable"),
    ("Google Chrome", "google-chrome"),
    ("Microsoft Edge", "microsoft-edge"),
    ("Brave Browser", "brave-browser"),
];

#[cfg(target_os = "windows")]
const WINDOWS_PATHS: &[(&str, &str)] = &[
    ("Google Chrome", r"Google\Chrome\Application\chrome.exe"),
    ("Microsoft Edge", r"Microsoft\Edge\Application\msedge.exe"),
    (
        "Brave Browser",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
    ),
    ("Chromium", r"Chromium\Application\chrome.exe"),
];

/// The browser the bot would use, or `None` when none is installed.
pub fn find() -> Option<InstalledBrowser> {
    if let Some(path) = std::env::var_os(BROWSER_ENV).map(PathBuf::from) {
        if path.is_file() {
            return Some(InstalledBrowser {
                name: path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Chromium".into()),
                executable: path,
            });
        }
        log::warn!(
            "{BROWSER_ENV} points at {} which isn't a file",
            path.display()
        );
    }
    find_installed()
}

#[cfg(target_os = "macos")]
fn find_installed() -> Option<InstalledBrowser> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(Path::new(&home).join("Applications"));
    }
    MAC_APPS.iter().find_map(|(name, inner)| {
        roots
            .iter()
            .map(|root| root.join(inner))
            .find(|path| path.is_file())
            .map(|executable| InstalledBrowser {
                name: name.to_string(),
                executable,
            })
    })
}

#[cfg(target_os = "linux")]
fn find_installed() -> Option<InstalledBrowser> {
    let path = std::env::var_os("PATH")?;
    LINUX_BINARIES.iter().find_map(|(name, binary)| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(binary))
            .find(|candidate| is_executable(candidate))
            .map(|executable| InstalledBrowser {
                name: name.to_string(),
                executable,
            })
    })
}

#[cfg(target_os = "linux")]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(target_os = "windows")]
fn find_installed() -> Option<InstalledBrowser> {
    let roots: Vec<PathBuf> = ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(|var| std::env::var_os(var).map(PathBuf::from))
        .collect();
    WINDOWS_PATHS.iter().find_map(|(name, inner)| {
        roots
            .iter()
            .map(|root| root.join(inner))
            .find(|path| path.is_file())
            .map(|executable| InstalledBrowser {
                name: name.to_string(),
                executable,
            })
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn find_installed() -> Option<InstalledBrowser> {
    None
}

/// A second of silence, as a 16 kHz mono WAV, for Chrome's fake microphone.
/// The page's own getUserMedia answers with silence anyway; this is the
/// backstop so nothing from a real device can ever reach the call.
pub(crate) fn silent_wav() -> Vec<u8> {
    let samples = 16_000u32;
    let data = samples * 2;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.resize(44 + data as usize, 0);
    wav
}

/// One black 320x240 frame as Y4M, for Chrome's fake camera; the backstop
/// behind the page's branded tile.
pub(crate) fn black_y4m() -> Vec<u8> {
    let (w, h) = (320usize, 240usize);
    let mut y4m = format!("YUV4MPEG2 W{w} H{h} F1:1 Ip A1:1 C420jpeg\nFRAME\n").into_bytes();
    y4m.extend(std::iter::repeat_n(16u8, w * h));
    y4m.extend(std::iter::repeat_n(128u8, w * h / 2));
    y4m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_devices_are_well_formed() {
        let wav = silent_wav();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav.len(), 44 + 32_000);
        assert!(wav[44..].iter().all(|b| *b == 0));

        let y4m = black_y4m();
        let header_end = y4m.iter().position(|b| *b == b'\n').unwrap() + 1 + "FRAME\n".len();
        assert_eq!(y4m.len() - header_end, 320 * 240 * 3 / 2);
    }

    #[test]
    fn the_override_wins_when_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("my-chromium");
        std::fs::write(&fake, b"").unwrap();
        // Process-wide, so only this test sets it.
        std::env::set_var(BROWSER_ENV, &fake);
        let found = find().unwrap();
        std::env::remove_var(BROWSER_ENV);
        assert_eq!(found.executable, fake);
        assert_eq!(found.name, "my-chromium");
    }
}
