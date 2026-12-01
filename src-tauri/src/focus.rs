//! Whether the focused UI element can take pasted text.
//!
//! On macOS Cmd+V into nothing succeeds silently, so a dictation with no text
//! field to land in would be lost. [`current`] asks Accessibility what has
//! focus and sorts it with [`classify`]. It only says [`Editability::NotEditable`]
//! when it is sure; anything it can't read is [`Editability::Unknown`], which
//! pastes as before.
//!
//! [`TextField`] reads the text of the focused field, for learning from the
//! user's corrections after a paste.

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

/// The focused text field, read again while Heed watches what the user
/// changes after a paste. It is tied to the thread that found it.
pub struct TextField {
    inner: platform::Field,
}

/// The focused field's text right after it was found.
pub struct FieldSnapshot {
    pub value: String,
    /// Byte offset of the end of the selection, the caret, when the field
    /// reports one.
    pub caret: Option<usize>,
}

/// One later read of a watched field.
#[derive(Debug, PartialEq, Eq)]
pub enum FieldRead {
    Value(String),
    /// Focus is now somewhere else.
    Moved,
    /// The field can't be read, or shouldn't be: secure input is on, or the
    /// text grew past the limit.
    Unreadable,
}

impl TextField {
    /// The focused element, if it's a text field Heed may read: Accessibility
    /// is trusted, secure input is off, it isn't a password field or Heed's
    /// own window, and its text is a string of at most `max_bytes`. Always
    /// `None` off macOS.
    pub fn focused(max_bytes: usize) -> Option<(Self, FieldSnapshot)> {
        if crate::secure_input::is_enabled_now() {
            return None;
        }
        let (inner, value, caret) = platform::focused_field(max_bytes)?;
        Some((Self { inner }, FieldSnapshot { value, caret }))
    }

    /// Reads the field again, unless focus has left it.
    pub fn read(&self, max_bytes: usize) -> FieldRead {
        if crate::secure_input::is_enabled_now() {
            return FieldRead::Unreadable;
        }
        match self.inner.is_focused() {
            Some(true) => {}
            Some(false) => return FieldRead::Moved,
            None => return FieldRead::Unreadable,
        }
        self.read_anyway(max_bytes)
            .map_or(FieldRead::Unreadable, FieldRead::Value)
    }

    /// Reads the field whether or not it still has focus, for a last look
    /// once the watch ends.
    pub fn read_anyway(&self, max_bytes: usize) -> Option<String> {
        if crate::secure_input::is_enabled_now() {
            return None;
        }
        self.inner.value(max_bytes)
    }
}

/// The byte offset of `units` UTF-16 code units into `text`, the unit
/// Accessibility counts text ranges in. `None` past the end.
fn utf16_to_byte_offset(text: &str, units: usize) -> Option<usize> {
    let mut seen = 0;
    for (index, c) in text.char_indices() {
        if seen >= units {
            return Some(index);
        }
        seen += c.len_utf16();
    }
    (seen >= units).then_some(text.len())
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
        fn AXValueGetValue(value: *const c_void, value_type: u32, out: *mut c_void) -> u8;
    }

    /// `kAXValueCFRangeType`.
    const AX_VALUE_CF_RANGE: u32 = 4;

    /// `CFRange`, as `AXValueGetValue` fills it.
    #[repr(C)]
    #[derive(Default)]
    struct Range {
        location: isize,
        length: isize,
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

    /// Never read: password fields report one of these as role or subrole.
    const SECURE_ROLE: &str = "AXSecureTextField";

    /// A focused element and the system-wide element that found it.
    pub struct Field {
        system: CFRetained<CFType>,
        element: CFRetained<CFType>,
    }

    impl Field {
        /// Whether the element still has keyboard focus. `None` when
        /// Accessibility doesn't answer.
        pub fn is_focused(&self) -> Option<bool> {
            match copy_attribute(&self.system, "AXFocusedUIElement") {
                Ok(focused) => Some(*focused == *self.element),
                Err(AX_NO_VALUE) => Some(false),
                Err(_) => None,
            }
        }

        pub fn value(&self, max_bytes: usize) -> Option<String> {
            text_value(&self.element, max_bytes)
        }
    }

    fn number_attribute(element: &CFType, name: &str) -> Option<i64> {
        copy_attribute(element, name)
            .ok()?
            .downcast_ref::<objc2_core_foundation::CFNumber>()?
            .as_i64()
    }

    /// The element's `AXValue` when it's a string of at most `max_bytes`.
    /// The length is asked for first where the field reports it, so a huge
    /// document isn't copied just to be thrown away.
    fn text_value(element: &CFType, max_bytes: usize) -> Option<String> {
        if let Some(chars) = number_attribute(element, "AXNumberOfCharacters") {
            if usize::try_from(chars).map_or(true, |chars| chars > max_bytes) {
                return None;
            }
        }
        let value = string_attribute(element, "AXValue")?;
        (value.len() <= max_bytes).then_some(value)
    }

    /// End of the selection, in UTF-16 code units.
    fn selection_end(element: &CFType) -> Option<usize> {
        let value = copy_attribute(element, "AXSelectedTextRange").ok()?;
        let mut range = Range::default();
        // SAFETY: `value` is a live AXValue; `range` matches the CFRange
        // layout the call writes for `kAXValueCFRangeType`, and the call
        // checks the value's type before writing.
        let ok = unsafe {
            AXValueGetValue(
                as_ref(&value),
                AX_VALUE_CF_RANGE,
                &mut range as *mut Range as *mut c_void,
            )
        };
        if ok == 0 {
            return None;
        }
        usize::try_from(range.location.checked_add(range.length)?).ok()
    }

    /// The focused element with its text and caret, if it's a readable,
    /// non-secure text field outside Heed.
    pub fn focused_field(max_bytes: usize) -> Option<(Field, String, Option<usize>)> {
        // SAFETY: takes no arguments and only reads the process's trust.
        if unsafe { AXIsProcessTrusted() } == 0 {
            return None;
        }
        let frontmost = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        if frontmost.processIdentifier() as u32 == std::process::id() {
            return None;
        }
        // SAFETY: returns a +1 reference, which `owned` takes over.
        let system = owned(unsafe { AXUIElementCreateSystemWide() })?;
        // SAFETY: `system` is a live AXUIElement.
        unsafe { AXUIElementSetMessagingTimeout(as_ref(&system), MESSAGING_TIMEOUT_SECS) };
        let element = copy_attribute(&system, "AXFocusedUIElement").ok()?;

        let secure = [
            string_attribute(&element, "AXRole"),
            string_attribute(&element, "AXSubrole"),
        ]
        .iter()
        .flatten()
        .any(|role| role == SECURE_ROLE);
        if secure {
            return None;
        }
        let value = text_value(&element, max_bytes)?;
        let caret =
            selection_end(&element).and_then(|end| super::utf16_to_byte_offset(&value, end));
        Some((Field { system, element }, value, caret))
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::FocusFacts;

    /// Only macOS loses a paste into nothing silently; elsewhere paste as before.
    pub fn focus_facts() -> Option<FocusFacts> {
        None
    }

    /// Fields are only read on macOS.
    pub enum Field {}

    impl Field {
        pub fn is_focused(&self) -> Option<bool> {
            match *self {}
        }

        pub fn value(&self, _max_bytes: usize) -> Option<String> {
            match *self {}
        }
    }

    pub fn focused_field(_max_bytes: usize) -> Option<(Field, String, Option<usize>)> {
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
    fn utf16_offsets_become_byte_offsets() {
        assert_eq!(utf16_to_byte_offset("abc", 0), Some(0));
        assert_eq!(utf16_to_byte_offset("abc", 3), Some(3));
        assert_eq!(utf16_to_byte_offset("abc", 4), None);
        // "á" is one UTF-16 unit and two bytes; the emoji two units, four bytes.
        assert_eq!(utf16_to_byte_offset("Siobhán!", 7), Some(8));
        assert_eq!(utf16_to_byte_offset("a\u{1F600}b", 3), Some(5));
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
