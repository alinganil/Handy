//! What the bot looks for on each platform's web client, in one table per
//! platform. Every element has several candidates, tried in order: stable
//! attributes first (`data-tid`, ids, `aria-label`), then visible text. The
//! texts are English: the browser runs with `--lang=en-US`.
//!
//! These change when the platforms ship new UI. When a join breaks, this is
//! the file to update; the flow in `bot.rs` stays the same.

use serde::Serialize;

use crate::target::Platform;

/// One way to find an element: a CSS selector, and optionally a
/// case-insensitive regex its label (aria-label, title, placeholder or
/// text) must match. With `css: "body"`, the regex is tested against the
/// whole page's text.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sel {
    pub css: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<&'static str>,
}

const fn css(css: &'static str) -> Sel {
    Sel { css, text: None }
}

const fn labeled(css: &'static str, text: &'static str) -> Sel {
    Sel {
        css,
        text: Some(text),
    }
}

const fn page_says(text: &'static str) -> Sel {
    Sel {
        css: "body",
        text: Some(text),
    }
}

/// A microphone or camera switch. Its label usually says what a click
/// does, so `on_when` matches the label of a switch that is on.
#[derive(Clone, Copy, Debug)]
pub struct Toggle {
    pub find: &'static [Sel],
    pub on_when: &'static str,
    pub off_when: &'static str,
}

/// How to tell who is speaking.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Speakers {
    /// One element per participant.
    pub tiles: &'static [&'static str],
    /// Matches the tile, or something in it, while that person speaks.
    pub speaking: &'static [&'static str],
    /// Where in the tile the name is; `:scope` is the tile itself.
    pub names: &'static [&'static str],
}

/// Pages and messages that say where the bot is.
#[derive(Clone, Copy, Debug)]
pub struct States {
    pub in_call: &'static [Sel],
    pub lobby: &'static [Sel],
    pub denied: &'static [Sel],
    pub removed: &'static [Sel],
    pub ended: &'static [Sel],
    pub guests_blocked: &'static [Sel],
    /// The link leads to no meeting.
    pub not_found: &'static [Sel],
    /// The page says nobody else is here.
    pub alone: &'static [Sel],
}

#[derive(Clone, Copy, Debug)]
pub struct Ui {
    /// Banners and dialogs to click away before the join form.
    pub dismiss: &'static [Sel],
    /// "Continue on this browser" and similar, on a launcher page.
    pub use_browser: &'static [Sel],
    pub name: &'static [Sel],
    pub passcode: &'static [Sel],
    pub mic: Toggle,
    pub camera: Toggle,
    pub join: &'static [Sel],
    /// In the call: connect the call's audio, where the platform asks.
    pub join_audio: &'static [Sel],
    pub states: States,
    /// A label with the number of people in it, such as "People (4)".
    pub participant_count: &'static [Sel],
    /// Elements, one per participant, when no count is shown.
    pub participant_tiles: &'static [&'static str],
    pub speakers: Speakers,
    pub chat_open: &'static [Sel],
    pub chat_input: &'static [Sel],
    pub chat_send: &'static [Sel],
    pub leave: &'static [Sel],
    /// A "Leave meeting?" confirmation after `leave`.
    pub leave_confirm: &'static [Sel],
}

pub fn ui(platform: Platform) -> &'static Ui {
    match platform {
        Platform::GoogleMeet => &MEET,
        Platform::Zoom => &ZOOM,
        Platform::Teams => &TEAMS,
    }
}

static MEET: Ui = Ui {
    dismiss: &[
        labeled("button", r"^\s*(got it|dismiss|accept all)\s*$"),
        labeled("[role=button]", r"^\s*(got it|dismiss)\s*$"),
    ],
    use_browser: &[],
    name: &[
        css("input[aria-label='Your name']"),
        css("input[placeholder='Your name']"),
        labeled("input[type=text]", r"name"),
    ],
    passcode: &[],
    mic: Toggle {
        find: &[
            labeled("[role=button][data-is-muted]", "microphone"),
            labeled("button", r"turn (on|off) microphone"),
            labeled("[role=button]", r"turn (on|off) microphone"),
        ],
        on_when: r"turn off microphone",
        off_when: r"turn on microphone",
    },
    camera: Toggle {
        find: &[
            labeled("[role=button][data-is-muted]", "camera"),
            labeled("button", r"turn (on|off) camera"),
            labeled("[role=button]", r"turn (on|off) camera"),
        ],
        on_when: r"turn off camera",
        off_when: r"turn on camera",
    },
    join: &[
        labeled(
            "button",
            r"^\s*(ask to join|join now|join anyway|switch here)\s*$",
        ),
        labeled(
            "[role=button]",
            r"^\s*(ask to join|join now|join anyway)\s*$",
        ),
    ],
    join_audio: &[],
    states: States {
        in_call: &[
            labeled("button", r"^leave call$"),
            css("button[jsname='CQylAd']"),
        ],
        lobby: &[page_says(
            r"asking to be let in|someone will let you in soon|you'll join the call when someone lets you in|waiting for the host",
        )],
        denied: &[page_says(
            r"denied your request|no one responded to your request|you can't join this call",
        )],
        removed: &[page_says(
            r"you've been removed from the (meeting|call)|removed you from",
        )],
        ended: &[
            page_says(
                r"the (meeting|call) has ended|call ended because everyone left|you left the meeting",
            ),
            labeled("button", r"^return to home screen$"),
        ],
        guests_blocked: &[page_says(
            r"you can't join this video call|only people (in|with)|sign in to join|isn't available for guests",
        )],
        not_found: &[page_says(
            r"check your meeting code|meeting code (has expired|is invalid)|this meeting (link )?(doesn't|does not) exist",
        )],
        alone: &[page_says(r"you're the only one here|no one else is here")],
    },
    participant_count: &[
        labeled("button", r"^(show everyone|people)"),
        css("[data-avatar-count]"),
    ],
    participant_tiles: &["[data-participant-id]", "[data-requested-participant-id]"],
    speakers: Speakers {
        tiles: &["[data-participant-id]"],
        speaking: &[
            ".Oaajhc",
            ".HX2H7",
            ".wEsLMd",
            ".OgVli",
            "[data-audio-level]:not([data-audio-level='0'])",
        ],
        names: &["[data-self-name]", ".zWGUib", ".cS7aqe", "span.notranslate"],
    },
    chat_open: &[
        labeled("button", r"chat with everyone"),
        labeled("button", r"^(open )?chat"),
    ],
    chat_input: &[
        labeled("textarea", r"send a message"),
        css("textarea[jsname]"),
        css("textarea"),
    ],
    chat_send: &[labeled("button", r"^send( a)? message")],
    leave: &[
        labeled("button", r"^leave call$"),
        css("button[jsname='CQylAd']"),
    ],
    leave_confirm: &[labeled("button", r"^\s*just leave( the call)?\s*$")],
};

static ZOOM: Ui = Ui {
    dismiss: &[
        css("#onetrust-accept-btn-handler"),
        labeled(
            "button",
            r"^\s*(accept( all)? cookies|got it|i agree|agree)\s*$",
        ),
    ],
    use_browser: &[
        labeled("a", r"join from (your|this) browser"),
        labeled("button", r"join from (your|this) browser"),
    ],
    name: &[css("#input-for-name"), labeled("input", r"your name|name")],
    passcode: &[
        css("#input-for-pwd"),
        labeled("input", r"passcode|password"),
    ],
    mic: Toggle {
        find: &[
            css("#preview-audio-control-button"),
            labeled("button", r"^(mute|unmute)( my microphone)?$"),
        ],
        on_when: r"^mute",
        off_when: r"^unmute",
    },
    camera: Toggle {
        find: &[
            css("#preview-video-control-button"),
            labeled("button", r"^(start|stop) (my )?video"),
        ],
        on_when: r"^stop",
        off_when: r"^start",
    },
    join: &[
        css("button.preview-join-button"),
        labeled("button", r"^\s*join\s*$"),
    ],
    join_audio: &[
        css("button.join-audio-by-voip__join-btn"),
        labeled("button", r"join audio by computer"),
        labeled("button", r"^join audio$"),
    ],
    states: States {
        in_call: &[
            css("button.footer__leave-btn"),
            labeled("button", r"^leave$"),
        ],
        lobby: &[page_says(
            r"host will let you in soon|waiting for the host to start|we've let them know you're here|waiting room",
        )],
        denied: &[page_says(
            r"removed you from the waiting room|denied your request",
        )],
        removed: &[page_says(
            r"you have been removed|host has removed you|removed from this meeting",
        )],
        ended: &[page_says(
            r"this meeting has been ended|the meeting has ended|meeting has ended by host",
        )],
        guests_blocked: &[page_says(
            r"authorized attendees only|sign in to join|passcode (is )?wrong",
        )],
        not_found: &[page_says(
            r"invalid meeting id|meeting id is not valid|this meeting link is invalid|meeting does not exist",
        )],
        alone: &[],
    },
    participant_count: &[
        css(".footer-button__number-counter"),
        labeled("button", r"participants"),
    ],
    participant_tiles: &[
        ".video-avatar__avatar",
        ".gallery-video-container__video-frame",
    ],
    speakers: Speakers {
        tiles: &[
            ".speaker-active-container__video-frame",
            ".gallery-video-container__video-frame",
        ],
        speaking: &[
            ".speaker-active-container__video-frame",
            ".video-avatar__avatar--active",
            "[class*='active-speaker']",
        ],
        names: &[
            ".video-avatar__avatar-footer",
            ".video-avatar__avatar-name",
            ":scope",
        ],
    },
    chat_open: &[
        labeled("button", r"open the chat pane"),
        labeled("button", r"^chat"),
    ],
    chat_input: &[
        css(".chat-rtf-box__editor-outer [contenteditable=true]"),
        css("textarea.chat-box__chat-textarea"),
        css("[contenteditable=true]"),
    ],
    chat_send: &[labeled("button", r"^send")],
    leave: &[
        css("button.footer__leave-btn"),
        labeled("button", r"^leave$"),
    ],
    leave_confirm: &[labeled("button", r"^\s*leave meeting\s*$")],
};

static TEAMS: Ui = Ui {
    dismiss: &[labeled("button", r"^\s*(accept|dismiss|got it|close)\s*$")],
    use_browser: &[
        css("button[data-tid='joinOnWeb']"),
        labeled(
            "button",
            r"continue on this browser|join (on the web|from (this|your) browser)",
        ),
        labeled(
            "a",
            r"continue on this browser|join (on the web|from (this|your) browser)",
        ),
    ],
    name: &[
        css("input[data-tid='prejoin-display-name-input']"),
        labeled("input", r"type your name|your name|name"),
    ],
    passcode: &[
        css("input[data-tid*='passcode' i]"),
        labeled("input", r"passcode"),
    ],
    mic: Toggle {
        find: &[
            css("[data-tid='toggle-mute']"),
            labeled("[role=switch]", r"microphone|mic"),
            labeled("input[type=checkbox]", r"microphone|mic"),
        ],
        on_when: r"^(mute|turn off)",
        off_when: r"^(unmute|turn on)",
    },
    camera: Toggle {
        find: &[
            css("[data-tid='toggle-video']"),
            labeled("[role=switch]", r"camera|video"),
            labeled("input[type=checkbox]", r"camera|video"),
        ],
        on_when: r"^turn (camera|video) off",
        off_when: r"^turn (camera|video) on",
    },
    join: &[
        css("button[data-tid='prejoin-join-button']"),
        labeled("button", r"^\s*join now\s*$"),
    ],
    join_audio: &[],
    states: States {
        in_call: &[
            css("button[data-tid='hangup-main-btn']"),
            css("#hangup-button"),
            labeled("button", r"^(leave|hang up)$"),
        ],
        lobby: &[page_says(
            r"someone in the meeting should let you in soon|let people in the meeting know you're waiting|waiting for someone to let you in",
        )],
        denied: &[page_says(
            r"denied access to the meeting|declined your request|you can't join this meeting",
        )],
        removed: &[page_says(
            r"you've been removed from this meeting|someone removed you|removed you from the meeting",
        )],
        ended: &[
            page_says(r"the meeting has ended|this meeting has ended|the call has ended"),
            // Teams' page after a call drops, or a join that went nowhere.
            labeled("button", r"^\s*rejoin\s*$"),
        ],
        guests_blocked: &[page_says(
            r"anonymous users can't join|need to sign in to join|isn't available for anonymous",
        )],
        not_found: &[page_says(
            r"meeting id or passcode (is )?incorrect|we couldn't find (this|the) meeting|this meeting (link )?(has expired|is invalid)",
        )],
        alone: &[],
    },
    participant_count: &[
        css("button[data-tid='roster-button'] [data-tid*='count']"),
        labeled("button", r"^people"),
    ],
    participant_tiles: &[
        "[data-cid='calling-participant-stream']",
        "[data-stream-type]",
    ],
    speakers: Speakers {
        tiles: &[
            "[data-cid='calling-participant-stream']",
            "[data-stream-type]",
        ],
        speaking: &[
            "[data-tid='voice-level-stream-outline'][class*='speaking' i]",
            "[class*='isSpeaking' i]",
            "[data-is-speaking='true']",
        ],
        names: &["[data-tid*='display-name']", ":scope"],
    },
    chat_open: &[
        css("button[data-tid='chat-button']"),
        css("#chat-button"),
        labeled("button", r"^chat"),
    ],
    chat_input: &[
        css("[data-tid='ckeditor'] [contenteditable=true]"),
        labeled("[contenteditable=true]", r"message"),
        css("[role=textbox][contenteditable=true]"),
    ],
    chat_send: &[
        css("button[data-tid='newMessageCommands-send']"),
        labeled("button", r"^send"),
    ],
    leave: &[
        css("button[data-tid='hangup-main-btn']"),
        css("#hangup-button"),
        labeled("button", r"^(leave|hang up)$"),
    ],
    leave_confirm: &[labeled("button", r"^\s*leave\s*$")],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_can_join_and_leave() {
        for platform in [Platform::GoogleMeet, Platform::Zoom, Platform::Teams] {
            let ui = ui(platform);
            assert!(!ui.name.is_empty(), "{platform} name");
            assert!(!ui.join.is_empty(), "{platform} join");
            assert!(!ui.leave.is_empty(), "{platform} leave");
            assert!(!ui.states.in_call.is_empty(), "{platform} in call");
            assert!(!ui.states.lobby.is_empty(), "{platform} lobby");
            assert!(!ui.chat_input.is_empty(), "{platform} chat");
        }
    }

    #[test]
    fn every_pattern_is_a_valid_regex() {
        // The page compiles these with `new RegExp(text, "i")`. The syntax
        // used here means the same in Rust's regex crate.
        let valid = |text: &str| regex::Regex::new(&format!("(?i){text}")).is_ok();
        for platform in [Platform::GoogleMeet, Platform::Zoom, Platform::Teams] {
            let ui = ui(platform);
            let s = &ui.states;
            for sels in [
                ui.dismiss,
                ui.use_browser,
                ui.name,
                ui.passcode,
                ui.join,
                ui.join_audio,
                ui.chat_open,
                ui.chat_input,
                ui.chat_send,
                ui.leave,
                ui.leave_confirm,
                ui.participant_count,
                ui.mic.find,
                ui.camera.find,
                s.in_call,
                s.lobby,
                s.denied,
                s.removed,
                s.ended,
                s.guests_blocked,
                s.not_found,
                s.alone,
            ] {
                for text in sels.iter().filter_map(|sel| sel.text) {
                    assert!(valid(text), "{platform}: {text}");
                }
            }
            for toggle in [ui.mic, ui.camera] {
                assert!(valid(toggle.on_when) && valid(toggle.off_when));
            }
        }
    }
}
