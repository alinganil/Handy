//! Which app a dictation is going into, so cleanup can write the way that app
//! needs: formal for email, light for chat, exact for code. Only the app's
//! name and identifier are read; nothing on screen is.

/// The kind of writing an app is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    Email,
    Chat,
    Code,
    Document,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppContext {
    /// The app's bundle identifier on macOS or executable name on Windows,
    /// e.g. "com.tinyspeck.slackmacgap".
    pub id: String,
    /// The app's display name, e.g. "Slack".
    pub name: String,
    pub kind: AppKind,
}

/// Lowercased fragments of bundle ids (macOS) or executable names (Windows),
/// checked in order.
const KINDS: &[(AppKind, &[&str])] = &[
    (
        AppKind::Code,
        &[
            "com.microsoft.vscode",
            "code.exe",
            "cursor",
            "com.apple.dt.xcode",
            "jetbrains",
            "idea",
            "pycharm",
            "webstorm",
            "rustrover",
            "dev.zed",
            "zed.exe",
            "sublime",
            "com.apple.terminal",
            "iterm",
            "dev.warp",
            "warp.exe",
            "ghostty",
            "windowsterminal",
            "wezterm",
            "alacritty",
            "kitty",
            "nvim",
        ],
    ),
    (
        AppKind::Email,
        &[
            "com.apple.mail",
            "outlook",
            "superhuman",
            "spark",
            "airmail",
            "thunderbird",
            "mimestream",
            "hey.com",
        ],
    ),
    (
        AppKind::Chat,
        &[
            "slack",
            "com.apple.mobilesms",
            "messages",
            "discord",
            "teams",
            "whatsapp",
            "telegram",
            "signal",
            "messenger",
            "zoom",
            "beeper",
        ],
    ),
    (
        AppKind::Document,
        &[
            "notion",
            "obsidian",
            "com.apple.notes",
            "com.microsoft.word",
            "winword",
            "com.apple.iwork.pages",
            "craft",
            "bear",
            "linear",
            "ulysses",
            "ia.writer",
        ],
    ),
];

/// Our own windows: dictating into Heed has no outside app to fit.
const OWN_IDS: &[&str] = &["io.github.alinganil.heed", "heed", "handy"];

pub fn classify(identifier: &str) -> AppKind {
    let id = identifier.to_lowercase();
    KINDS
        .iter()
        .find(|(_, fragments)| fragments.iter().any(|f| id.contains(f)))
        .map_or(AppKind::Other, |(kind, _)| *kind)
}

impl AppContext {
    fn from_parts(name: String, identifier: &str) -> Option<Self> {
        let id = identifier.to_lowercase();
        if name.trim().is_empty() || OWN_IDS.iter().any(|own| id == *own || id.ends_with(own)) {
            return None;
        }
        Some(Self {
            id: identifier.trim().to_string(),
            name: name.trim().to_string(),
            kind: classify(&format!("{identifier} {name}")),
        })
    }

    /// How the text should read in this app.
    pub fn style(&self) -> &'static str {
        match self.kind {
            // Tone for email and chat comes from the user's writing style.
            AppKind::Email => {
                "Write it as email: paragraphs, with greetings and sign-offs on their \
                 own lines when spoken."
            }
            AppKind::Chat => {
                "Write it as a chat message: short sentences, no greeting or sign-off \
                 unless spoken."
            }
            AppKind::Code => {
                "This is a code editor or terminal. Keep identifiers, file names, \
                 flags and commands exactly as spoken. Apply spoken casing: \
                 \"camel case user id\" is userId, \"pascal case\" is UserId, \
                 \"snake case\" is user_id, \"kebab case\" is user-id, \
                 \"all caps\" is USER_ID. Spoken symbols become symbols: \
                 \"dot\" in a file name, \"dash dash force\" is --force, \
                 \"slash\" in a path. Use backticks only if asked. Don't add prose."
            }
            AppKind::Document => {
                "Write it for a document: clear sentences, and use Markdown headings \
                 or lists only when the speaker is clearly dictating them."
            }
            AppKind::Other => "Keep the speaker's tone.",
        }
    }
}

/// Which writing style an app gets. Code editors get none: their text has to
/// stay exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleCategory {
    Personal,
    Work,
    Email,
    Other,
}

/// Chat apps people mostly use for work. Other chat apps count as personal.
const WORK_CHAT: &[&str] = &[
    "slack",
    "teams",
    "discord",
    "linear",
    "zoom",
    "webex",
    "mattermost",
    "google chat",
    "lark",
];

impl AppContext {
    pub fn style_category(&self) -> Option<StyleCategory> {
        // Bundle ids can say nothing ("com.hnc.Discord" does; some don't), so
        // the name counts too.
        let app = format!("{} {}", self.id, self.name).to_lowercase();
        let work_chat = WORK_CHAT.iter().any(|fragment| app.contains(fragment));
        match self.kind {
            AppKind::Code => None,
            AppKind::Email => Some(StyleCategory::Email),
            _ if work_chat => Some(StyleCategory::Work),
            AppKind::Chat => Some(StyleCategory::Personal),
            AppKind::Document | AppKind::Other => Some(StyleCategory::Other),
        }
    }
}

/// The app in front right now, if it can be told.
pub fn frontmost() -> Option<AppContext> {
    platform::frontmost()
}

#[cfg(target_os = "macos")]
mod platform {
    use super::AppContext;
    use objc2_app_kit::NSWorkspace;

    pub fn frontmost() -> Option<AppContext> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let name = app
            .localizedName()
            .map(|n| n.to_string())
            .unwrap_or_default();
        let id = app
            .bundleIdentifier()
            .map(|id| id.to_string())
            .unwrap_or_default();
        AppContext::from_parts(name, &id)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::AppContext;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    pub fn frontmost() -> Option<AppContext> {
        // SAFETY: the window and process handles are checked before use, and
        // the process handle is closed before returning.
        let path = unsafe {
            let window = GetForegroundWindow();
            if window.is_invalid() {
                return None;
            }
            let mut process_id = 0u32;
            if GetWindowThreadProcessId(window, Some(&mut process_id)) == 0 {
                return None;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
            let mut buffer = [0u16; 1024];
            let mut len = buffer.len() as u32;
            let queried = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            queried.ok()?;
            String::from_utf16_lossy(&buffer[..len as usize])
        };
        let exe = path.rsplit(['\\', '/']).next()?.to_string();
        let name = exe
            .trim_end_matches(".exe")
            .trim_end_matches(".EXE")
            .to_string();
        AppContext::from_parts(name, &exe)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::AppContext;

    /// Wayland gives apps no way to ask; X11 would need a window-manager
    /// round trip per dictation. Cleanup works without it.
    pub fn frontmost() -> Option<AppContext> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_common_apps() {
        assert_eq!(classify("com.tinyspeck.slackmacgap"), AppKind::Chat);
        assert_eq!(classify("com.microsoft.VSCode"), AppKind::Code);
        assert_eq!(classify("Code.exe"), AppKind::Code);
        assert_eq!(classify("com.apple.mail"), AppKind::Email);
        assert_eq!(classify("OUTLOOK.EXE"), AppKind::Email);
        assert_eq!(classify("notion.id"), AppKind::Document);
        assert_eq!(classify("com.apple.Safari"), AppKind::Other);
        // Some bundle ids say nothing; the name does.
        assert_eq!(
            AppContext::from_parts("Cursor".into(), "com.todesktop.230313mzl4w4u92")
                .map(|c| c.kind),
            Some(AppKind::Code)
        );
    }

    fn category(name: &str, kind: AppKind) -> Option<StyleCategory> {
        AppContext {
            id: String::new(),
            name: name.into(),
            kind,
        }
        .style_category()
    }

    #[test]
    fn splits_chat_into_work_and_personal() {
        use StyleCategory::{Personal, Work};
        let cases = [
            ("Slack", AppKind::Chat, Work),
            ("Microsoft Teams", AppKind::Chat, Work),
            ("ms-teams", AppKind::Chat, Work),
            ("Discord", AppKind::Chat, Work),
            ("Linear", AppKind::Document, Work),
            ("Messages", AppKind::Chat, Personal),
            ("WhatsApp", AppKind::Chat, Personal),
            ("Telegram", AppKind::Chat, Personal),
            ("Signal", AppKind::Chat, Personal),
        ];
        for (name, kind, expected) in cases {
            assert_eq!(category(name, kind), Some(expected), "{name}");
        }
    }

    #[test]
    fn email_and_everything_else_but_code() {
        assert_eq!(category("Mail", AppKind::Email), Some(StyleCategory::Email));
        for (name, kind) in [("Notion", AppKind::Document), ("Safari", AppKind::Other)] {
            assert_eq!(category(name, kind), Some(StyleCategory::Other), "{name}");
        }
        assert_eq!(category("Cursor", AppKind::Code), None);
        // Built from a real bundle id, end to end.
        let teams = AppContext::from_parts("Microsoft Teams".into(), "com.microsoft.teams2");
        assert_eq!(
            teams.and_then(|c| c.style_category()),
            Some(StyleCategory::Work)
        );
    }

    #[test]
    fn ignores_heed_itself() {
        assert_eq!(
            AppContext::from_parts("Heed".into(), "io.github.alinganil.heed"),
            None
        );
        assert!(AppContext::from_parts("Slack".into(), "com.tinyspeck.slackmacgap").is_some());
    }
}
