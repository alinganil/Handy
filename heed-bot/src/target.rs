//! Meeting links: which platform a link is for, the meeting id the bot is
//! known by, and the page the bot opens to join as a guest.

use serde::{Deserialize, Serialize};
use std::fmt;
use url::Url;

/// A video call platform the bot can join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    GoogleMeet,
    Zoom,
    Teams,
}

impl Platform {
    /// The name Vexa's API (and Heed's database) uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GoogleMeet => "google_meet",
            Self::Zoom => "zoom",
            Self::Teams => "teams",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "google_meet" | "meet" | "gmeet" => Some(Self::GoogleMeet),
            "zoom" => Some(Self::Zoom),
            "teams" | "ms_teams" => Some(Self::Teams),
            _ => None,
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a link can't be joined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    NotAUrl,
    /// Not a Meet, Zoom or Teams link.
    UnknownPlatform,
    /// The platform is known but the link has no meeting in it, such as a
    /// Zoom personal link (`/my/name`), which only the Zoom app resolves.
    NoMeetingId(Platform),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAUrl => f.write_str("That isn't a meeting link"),
            Self::UnknownPlatform => f.write_str("Only Google Meet, Zoom and Teams links work"),
            Self::NoMeetingId(platform) => {
                write!(f, "The {platform} link doesn't say which meeting to join")
            }
        }
    }
}

impl std::error::Error for LinkError {}

/// A meeting the bot can join.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingTarget {
    pub platform: Platform,
    /// The meeting's id on its platform: a Meet code (`abc-defg-hij`), a
    /// Zoom meeting number, or a Teams meeting id or thread id.
    pub native_id: String,
    /// The page the bot opens to join from a browser.
    pub join_url: String,
    /// The Zoom passcode or Teams passcode, when the link carries one.
    pub passcode: Option<String>,
}

impl MeetingTarget {
    /// Reads a Meet, Zoom or Teams link, as pasted from an invite.
    pub fn from_link(link: &str) -> Result<Self, LinkError> {
        let link = link.trim();
        let url = parse_url(link).ok_or(LinkError::NotAUrl)?;
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();

        if host == "meet.google.com" {
            return meet(&url).ok_or(LinkError::NoMeetingId(Platform::GoogleMeet));
        }
        if url.scheme() == "zoommtg" || host == "zoom.us" || host.ends_with(".zoom.us") {
            return zoom(&url).ok_or(LinkError::NoMeetingId(Platform::Zoom));
        }
        if host == "teams.microsoft.com"
            || host == "teams.live.com"
            || host.ends_with(".teams.microsoft.com")
        {
            return teams(&url).ok_or(LinkError::NoMeetingId(Platform::Teams));
        }
        Err(LinkError::UnknownPlatform)
    }

    /// Builds a target from a platform and meeting id, as Vexa's API allows
    /// when no link is given. Teams needs the link, so it returns `None`.
    pub fn from_parts(platform: Platform, native_id: &str, passcode: Option<&str>) -> Option<Self> {
        let native_id = native_id.trim();
        let passcode = passcode.map(str::trim).filter(|p| !p.is_empty());
        match platform {
            Platform::GoogleMeet if is_meet_code(native_id) => Some(Self {
                platform,
                native_id: native_id.to_ascii_lowercase(),
                join_url: format!("https://meet.google.com/{}", native_id.to_ascii_lowercase()),
                passcode: None,
            }),
            Platform::Zoom if is_zoom_number(native_id) => Some(Self {
                platform,
                native_id: native_id.to_string(),
                join_url: zoom_join_url(native_id, passcode),
                passcode: passcode.map(str::to_string),
            }),
            _ => None,
        }
    }
}

fn parse_url(link: &str) -> Option<Url> {
    if let Ok(url) = Url::parse(link) {
        if url.has_host() {
            return Some(url);
        }
    }
    // "meet.google.com/abc-defg-hij" without a scheme.
    Url::parse(&format!("https://{link}"))
        .ok()
        .filter(|u| u.host_str().is_some_and(|h| h.contains('.')))
}

fn is_meet_code(code: &str) -> bool {
    let parts: Vec<&str> = code.split('-').collect();
    parts.len() == 3
        && [3, 4, 3]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|c| c.is_ascii_alphabetic()))
}

fn is_zoom_number(id: &str) -> bool {
    (9..=11).contains(&id.len()) && id.chars().all(|c| c.is_ascii_digit())
}

fn meet(url: &Url) -> Option<MeetingTarget> {
    let code = url.path_segments()?.find(|s| is_meet_code(s))?;
    MeetingTarget::from_parts(Platform::GoogleMeet, code, None)
}

fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
}

fn zoom_join_url(id: &str, passcode: Option<&str>) -> String {
    // The web client's own join page; it reads the passcode from `pwd`.
    let mut url = format!("https://app.zoom.us/wc/join/{id}");
    if let Some(passcode) = passcode {
        url.push_str("?pwd=");
        url.push_str(
            &url::form_urlencoded::byte_serialize(passcode.as_bytes()).collect::<String>(),
        );
    }
    url
}

fn zoom(url: &Url) -> Option<MeetingTarget> {
    let segments: Vec<&str> = url
        .path_segments()
        .map(Iterator::collect)
        .unwrap_or_default();
    // /j/<id>, /w/<id>, /s/<id>, /wc/join/<id>, /wc/<id>/join, and the
    // app's zoommtg://zoom.us/join?confno=<id>.
    let id = segments
        .windows(2)
        .find(|w| matches!(w[0], "j" | "w" | "s" | "join") && is_zoom_number(w[1]))
        .map(|w| w[1].to_string())
        .or_else(|| {
            segments
                .windows(2)
                .find(|w| w[0] == "wc" && is_zoom_number(w[1]))
                .map(|w| w[1].to_string())
        })
        .or_else(|| query(url, "confno").filter(|id| is_zoom_number(id)))?;
    let passcode = query(url, "pwd");
    MeetingTarget::from_parts(Platform::Zoom, &id, passcode.as_deref())
}

fn teams(url: &Url) -> Option<MeetingTarget> {
    let segments: Vec<String> = url.path_segments()?.map(percent_encoding_decode).collect();
    let passcode = query(url, "p");
    // teams.microsoft.com/meet/<number>?p=<passcode> and teams.live.com/meet/<id>
    let native_id = match segments.iter().position(|s| s == "meet") {
        Some(i) => segments.get(i + 1).filter(|s| !s.is_empty()).cloned(),
        None => {
            // /l/meetup-join/19:meeting_<id>@thread.v2/0?context=...
            let i = segments.iter().position(|s| s == "meetup-join")?;
            segments
                .get(i + 1)
                .filter(|s| s.starts_with("19:"))
                .map(|thread| {
                    thread
                        .trim_start_matches("19:")
                        .trim_start_matches("meeting_")
                        .split('@')
                        .next()
                        .unwrap_or_default()
                        .to_string()
                })
                .filter(|id| !id.is_empty())
        }
    }?;
    let mut join_url = url.clone();
    join_url.set_scheme("https").ok()?;
    Some(MeetingTarget {
        platform: Platform::Teams,
        native_id,
        join_url: join_url.to_string(),
        passcode,
    })
}

fn percent_encoding_decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={s}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_else(|| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_meet_links() {
        let target =
            MeetingTarget::from_link("https://meet.google.com/abc-defg-hij?authuser=1").unwrap();
        assert_eq!(target.platform, Platform::GoogleMeet);
        assert_eq!(target.native_id, "abc-defg-hij");
        assert_eq!(target.join_url, "https://meet.google.com/abc-defg-hij");

        let bare = MeetingTarget::from_link("meet.google.com/ABC-DEFG-HIJ").unwrap();
        assert_eq!(bare.native_id, "abc-defg-hij");
        assert_eq!(
            MeetingTarget::from_link("https://meet.google.com/landing"),
            Err(LinkError::NoMeetingId(Platform::GoogleMeet))
        );
    }

    #[test]
    fn reads_zoom_links_with_their_passcode() {
        let target =
            MeetingTarget::from_link("https://us06web.zoom.us/j/81234567890?pwd=aB3.x1&from=addon")
                .unwrap();
        assert_eq!(target.platform, Platform::Zoom);
        assert_eq!(target.native_id, "81234567890");
        assert_eq!(target.passcode.as_deref(), Some("aB3.x1"));
        assert_eq!(
            target.join_url,
            "https://app.zoom.us/wc/join/81234567890?pwd=aB3.x1"
        );

        for link in [
            "https://zoom.us/wc/join/812345678",
            "https://app.zoom.us/wc/812345678/join",
            "zoommtg://zoom.us/join?confno=812345678",
        ] {
            assert_eq!(
                MeetingTarget::from_link(link).unwrap().native_id,
                "812345678",
                "{link}"
            );
        }
        assert_eq!(
            MeetingTarget::from_link("https://zoom.us/my/someone"),
            Err(LinkError::NoMeetingId(Platform::Zoom))
        );
    }

    #[test]
    fn reads_teams_links() {
        let target = MeetingTarget::from_link(
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_NzQ5YjM2@thread.v2/0?context=%7b%7d",
        )
        .unwrap();
        assert_eq!(target.platform, Platform::Teams);
        assert_eq!(target.native_id, "NzQ5YjM2");
        assert!(target
            .join_url
            .starts_with("https://teams.microsoft.com/l/meetup-join/"));

        let short =
            MeetingTarget::from_link("https://teams.microsoft.com/meet/3456789012345?p=Xy7Pq")
                .unwrap();
        assert_eq!(short.native_id, "3456789012345");
        assert_eq!(short.passcode.as_deref(), Some("Xy7Pq"));

        let live =
            MeetingTarget::from_link("https://teams.live.com/meet/9876543210?p=abc").unwrap();
        assert_eq!(live.native_id, "9876543210");
    }

    #[test]
    fn rejects_other_links() {
        assert_eq!(MeetingTarget::from_link("hello"), Err(LinkError::NotAUrl));
        assert_eq!(
            MeetingTarget::from_link("https://example.com/j/812345678"),
            Err(LinkError::UnknownPlatform)
        );
        assert!(MeetingTarget::from_parts(Platform::Teams, "123", None).is_none());
        assert!(MeetingTarget::from_parts(Platform::Zoom, "12ab", None).is_none());
    }

    #[test]
    fn names_platforms_as_vexa_does() {
        for platform in [Platform::GoogleMeet, Platform::Zoom, Platform::Teams] {
            assert_eq!(Platform::parse(platform.as_str()), Some(platform));
        }
    }
}
