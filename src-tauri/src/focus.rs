//! Whether the focused UI element can take pasted text.
//!
//! On macOS Cmd+V into nothing succeeds silently, so a dictation with no text
//! field to land in would be lost. [`current`] asks Accessibility what has
//! focus and sorts it with [`classify`]. It only says [`Editability::NotEditable`]
//! when it is sure; anything it can't read is [`Editability::Unknown`], which
//! pastes as before.

/// What the focused element can do with a paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editability {
    /// A text field or another element that takes typed text.
    Editable,
    /// Nothing that takes text has focus, such as the desktop.
    NotEditable,
    /// Can't tell. Callers paste as usual.
    Unknown,
}

/// What Accessibility reported about the focused element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusFacts {
    /// Something has keyboard focus.
    pub has_element: bool,
    pub role: Option<String>,
    pub subrole: Option<String>,
    /// The element's `AXValue` can be set.
    pub value_settable: bool,
    /// The element is `AXEditable` or sits in an editable web area.
    pub editable: bool,
    /// Bundle id of the frontmost app.
    pub bundle_id: Option<String>,
    /// The frontmost app is Heed itself.
    pub is_self: bool,
}

const TEXT_ROLES: &[&str] = &["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];

/// Roles that never take typed text on their own.
const NON_TEXT_ROLES: &[&str] = &[
    "AXWindow",
    "AXButton",
    "AXList",
    "AXTable",
    "AXOutline",
    "AXScrollArea",
    "AXImage",
    "AXGroup",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
];

/// Lowercased bundle id fragments of apps whose text surfaces Accessibility
/// can't see: Chromium and Electron apps, browsers, terminals and editors that
/// draw their own text, and apps where a table or canvas takes a paste.
/// Their non-text focus is `Unknown`, never `NotEditable`.
const OPAQUE_APPS: &[&str] = &[
    // Browsers and Chromium/Electron shells.
    "com.google.chrome",
    "org.chromium",
    "com.microsoft.edgemac",
    "com.brave",
    "company.thebrowser",
    "com.vivaldi",
    "com.operasoftware",
    "org.mozilla",
    "app.zen-browser",
    "com.github.electron",
    "com.electron",
    "com.todesktop",
    "com.tinyspeck.slackmacgap",
    "com.hnc.discord",
    "notion.id",
    "com.figma",
    "md.obsidian",
    "com.linear",
    "com.microsoft.teams",
    "net.whatsapp",
    // Terminals.
    "com.apple.terminal",
    "com.googlecode.iterm2",
    "org.alacritty",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
    "com.mitchellh.ghostty",
    "dev.warp",
    "co.zeit.hyper",
    // Editors and IDEs.
    "com.microsoft.vscode",
    "dev.zed",
    "com.sublimetext",
    "org.gnu.emacs",
    "org.vim",
    "com.jetbrains",
    "com.google.android.studio",
    // Spreadsheets and canvases, where a selected cell or the canvas takes text.
    "com.microsoft.",
    "com.apple.iwork",
    "com.apple.freeform",
];

/// Sorts the focused element. A pure function of what Accessibility said, so
/// it is tested without a desktop.
pub fn classify(facts: &FocusFacts) -> Editability {
    if facts.is_self {
        return Editability::Unknown;
    }
    let bundle = facts.bundle_id.as_deref().map(str::to_ascii_lowercase);
    let opaque = bundle
        .as_deref()
        .is_some_and(|id| OPAQUE_APPS.iter().any(|app| id.contains(app)));

    if !facts.has_element {
        return if opaque {
            Editability::Unknown
        } else {
            Editability::NotEditable
        };
    }

    let role = facts.role.as_deref().unwrap_or_default();
    if TEXT_ROLES.contains(&role) || facts.value_settable || facts.editable {
        return Editability::Editable;
    }
    if role == "AXWebArea" || opaque {
        return Editability::Unknown;
    }
    // Includes the desktop: Finder's scroll area or list of icons.
    if NON_TEXT_ROLES.contains(&role) {
        return Editability::NotEditable;
    }
    Editability::Unknown
}

/// The focused element's editability right now. Always `Unknown` off macOS.
pub fn current() -> Editability {
    match platform::focus_facts() {
        Some(facts) => {
            let editability = classify(&facts);
            log::debug!(
                "Focus: role {:?}, subrole {:?}, settable {}, editable {}, app {:?} -> {:?}",
                facts.role,
                facts.subrole,
                facts.value_settable,
                facts.editable,
                facts.bundle_id,
                editability
            );
            editability
        }
        None => Editability::Unknown,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::FocusFacts;
    use objc2_app_kit::NSWorkspace;
    use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CFType};
    use std::ffi::c_void;
    use std::ptr::NonNull;

    type AXUIElementRef = *const c_void;
    type AXError = i32;

    const AX_SUCCESS: AXError = 0;
    const AX_NO_VALUE: AXError = -25212;
    /// How long one Accessibility request may take, so a hung app can't stall
    /// the paste.
    const MESSAGING_TIMEOUT_SECS: f32 = 0.2;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXUIElementCreateSystemWide() -> AXUIElementRef;
        fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout: f32) -> AXError;
        fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: *const c_void,
            value: *mut *const c_void,
        ) -> AXError;
        fn AXUIElementIsAttributeSettable(
            element: AXUIElementRef,
            attribute: *const c_void,
            settable: *mut u8,
        ) -> AXError;
    }

    /// An owned `AXUIElementRef` or any other CF object.
    fn owned(ptr: *const c_void) -> Option<CFRetained<CFType>> {
        // SAFETY: callers pass a +1 reference from a Create or Copy function.
        NonNull::new(ptr as *mut CFType).map(|ptr| unsafe { CFRetained::from_raw(ptr) })
    }

    fn as_ref(object: &CFType) -> *const c_void {
        object as *const CFType as *const c_void
    }

    /// Copies an attribute, or the AX error that stopped it.
    fn copy_attribute(element: &CFType, name: &str) -> Result<CFRetained<CFType>, AXError> {
        let attribute = CFString::from_str(name);
        let mut value: *const c_void = std::ptr::null();
        // SAFETY: `element` is a live AXUIElement, `attribute` a live CFString,
        // and `value` receives a +1 reference on success.
        let error = unsafe {
            AXUIElementCopyAttributeValue(as_ref(element), as_ref(&attribute), &mut value)
        };
        if error != AX_SUCCESS {
            return Err(error);
        }
        owned(value).ok_or(AX_NO_VALUE)
    }

    fn string_attribute(element: &CFType, name: &str) -> Option<String> {
        copy_attribute(element, name)
            .ok()?
            .downcast_ref::<CFString>()
            .map(|s| s.to_string())
    }

    fn bool_attribute(element: &CFType, name: &str) -> bool {
        copy_attribute(element, name)
            .ok()
            .and_then(|value| value.downcast_ref::<CFBoolean>().map(|b| b.as_bool()))
            .unwrap_or(false)
    }

    fn is_settable(element: &CFType, name: &str) -> bool {
        let attribute = CFString::from_str(name);
        let mut settable = 0u8;
        // SAFETY: both references are live for the call.
        let error = unsafe {
            AXUIElementIsAttributeSettable(as_ref(element), as_ref(&attribute), &mut settable)
        };
        error == AX_SUCCESS && settable != 0
    }

    /// `None` when Accessibility can't answer: no trust, a timeout, an error.
    pub fn focus_facts() -> Option<FocusFacts> {
        // SAFETY: takes no arguments and only reads the process's trust.
        if unsafe { AXIsProcessTrusted() } == 0 {
            return None;
        }

        let frontmost = NSWorkspace::sharedWorkspace().frontmostApplication();
        let bundle_id = frontmost
            .as_ref()
            .and_then(|app| app.bundleIdentifier())
            .map(|id| id.to_string());
        let is_self = frontmost
            .as_ref()
            .is_some_and(|app| app.processIdentifier() as u32 == std::process::id());

        // SAFETY: returns a +1 reference, which `owned` takes over.
        let system = owned(unsafe { AXUIElementCreateSystemWide() })?;
        // On the system-wide element this sets the timeout for every element.
        // SAFETY: `system` is a live AXUIElement.
        unsafe { AXUIElementSetMessagingTimeout(as_ref(&system), MESSAGING_TIMEOUT_SECS) };

        let focused = match copy_attribute(&system, "AXFocusedUIElement") {
            Ok(element) => element,
            Err(AX_NO_VALUE) => {
                return Some(FocusFacts {
                    has_element: false,
                    bundle_id,
                    is_self,
                    ..FocusFacts::default()
                })
            }
            Err(error) => {
                log::debug!("Couldn't read the focused element: AX error {error}");
                return None;
            }
        };

        Some(FocusFacts {
            has_element: true,
            role: string_attribute(&focused, "AXRole"),
            subrole: string_attribute(&focused, "AXSubrole"),
            value_settable: is_settable(&focused, "AXValue"),
            editable: bool_attribute(&focused, "AXEditable")
                || copy_attribute(&focused, "AXEditableAncestor").is_ok(),
            bundle_id,
            is_self,
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::FocusFacts;

    /// Only macOS loses a paste into nothing silently; elsewhere paste as before.
    pub fn focus_facts() -> Option<FocusFacts> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focused(role: &str, bundle: &str) -> FocusFacts {
        FocusFacts {
            has_element: true,
            role: Some(role.into()),
            bundle_id: Some(bundle.into()),
            ..FocusFacts::default()
        }
    }

    #[test]
    fn text_roles_are_editable() {
        for role in TEXT_ROLES {
            assert_eq!(
                classify(&focused(role, "com.apple.TextEdit")),
                Editability::Editable,
                "{role}"
            );
        }
    }

    #[test]
    fn a_settable_value_or_editable_flag_is_editable() {
        let mut facts = focused("AXGroup", "com.apple.Safari");
        facts.value_settable = true;
        assert_eq!(classify(&facts), Editability::Editable);

        let mut facts = focused("AXGroup", "com.apple.Safari");
        facts.editable = true;
        assert_eq!(classify(&facts), Editability::Editable);
    }

    #[test]
    fn no_focus_is_not_editable() {
        let facts = FocusFacts {
            bundle_id: Some("com.apple.finder".into()),
            ..FocusFacts::default()
        };
        assert_eq!(classify(&facts), Editability::NotEditable);
        assert_eq!(classify(&FocusFacts::default()), Editability::NotEditable);
    }

    #[test]
    fn the_finder_desktop_is_not_editable() {
        assert_eq!(
            classify(&focused("AXScrollArea", "com.apple.finder")),
            Editability::NotEditable
        );
        assert_eq!(
            classify(&focused("AXList", "com.apple.finder")),
            Editability::NotEditable
        );
    }

    #[test]
    fn non_text_roles_are_not_editable() {
        for role in ["AXWindow", "AXButton", "AXImage", "AXGroup", "AXTable"] {
            assert_eq!(
                classify(&focused(role, "com.apple.systempreferences")),
                Editability::NotEditable,
                "{role}"
            );
        }
    }

    #[test]
    fn web_areas_and_opaque_apps_are_unknown() {
        assert_eq!(
            classify(&focused("AXWebArea", "com.apple.Safari")),
            Editability::Unknown
        );
        for bundle in [
            "com.google.Chrome",
            "com.microsoft.VSCode",
            "com.tinyspeck.slackmacgap",
            "net.kovidgoyal.kitty",
            "com.microsoft.Excel",
            "com.apple.iWork.Numbers",
        ] {
            assert_eq!(
                classify(&focused("AXGroup", bundle)),
                Editability::Unknown,
                "{bundle}"
            );
        }
        // An Electron app that reports no focus at all still pastes.
        let facts = FocusFacts {
            bundle_id: Some("com.hnc.Discord".into()),
            ..FocusFacts::default()
        };
        assert_eq!(classify(&facts), Editability::Unknown);
    }

    #[test]
    fn heed_itself_and_unfamiliar_roles_are_unknown() {
        let mut facts = focused("AXWindow", "io.github.alinganil.heed");
        facts.is_self = true;
        assert_eq!(classify(&facts), Editability::Unknown);

        assert_eq!(
            classify(&focused("AXUnknown", "com.example.app")),
            Editability::Unknown
        );
        let mut facts = focused("", "com.example.app");
        facts.role = None;
        assert_eq!(classify(&facts), Editability::Unknown);
    }
}
