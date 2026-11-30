//! Vexa meeting bots: a bot joins a Teams, Meet or Zoom call, Vexa
//! transcribes it with speaker names, and Heed polls for the transcript.
//! Hosted at api.cloud.vexa.ai, or self-hosted (Apache-2.0).

use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub const DEFAULT_URL: &str = "https://api.cloud.vexa.ai";
const BOT_NAME: &str = "Heed";
const TIMEOUT: Duration = Duration::from_secs(20);

/// Where a bot is: its platform and the meeting id Vexa knows it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotMeeting {
    pub platform: String,
    pub native_id: String,
}

/// What the bot is doing, from Vexa's meeting status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotState {
    /// Requested, joining, or waiting in the lobby.
    Joining,
    /// In the call and transcribing.
    InCall,
    /// Left the call; the transcript is final.
    Done,
    Failed,
}

impl BotState {
    fn from_status(status: &str) -> Self {
        match status {
            // "stopping" still has segments to deliver.
            "active" | "stopping" => Self::InCall,
            "completed" => Self::Done,
            "failed" => Self::Failed,
            _ => Self::Joining,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Segment {
    #[serde(default)]
    speaker: Option<String>,
    #[serde(default)]
    text: Option<String>,
    /// Live drafts can carry `null` here; they sort first.
    #[serde(default)]
    start: Option<f64>,
}

pub struct Transcript {
    /// One paragraph per change of speaker, as "Name: text".
    pub text: String,
    pub state: Option<BotState>,
}

/// Reads the platform and meeting id out of a meeting link, where the link
/// alone says. Teams links are left to Vexa, which parses them itself.
pub fn parse_link(url: &str) -> Option<BotMeeting> {
    let url = url.trim();
    let after = |host: &str| url.split_once(host).map(|(_, rest)| rest);

    if let Some(rest) = after("meet.google.com/") {
        let code: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let parts: Vec<_> = code.split('-').collect();
        if parts.len() == 3 && parts.iter().all(|p| !p.is_empty()) {
            return Some(BotMeeting {
                platform: "google_meet".into(),
                native_id: code.to_lowercase(),
            });
        }
    }
    if url.contains("zoom.us/") {
        let rest = after("/j/").or_else(|| after("/wc/join/"))?;
        let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if id.len() >= 9 {
            return Some(BotMeeting {
                platform: "zoom".into(),
                native_id: id,
            });
        }
    }
    None
}

pub fn is_teams_link(url: &str) -> bool {
    url.contains("teams.microsoft.com") || url.contains("teams.live.com")
}

pub struct Vexa {
    base: String,
    key: String,
    client: reqwest::Client,
}

impl Vexa {
    pub fn new(base: &str, key: &str) -> Result<Self> {
        if key.trim().is_empty() {
            return Err(anyhow!("Add a Vexa API key first"));
        }
        let base = if base.trim().is_empty() {
            DEFAULT_URL
        } else {
            base.trim()
        };
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            key: key.trim().to_string(),
            client: reqwest::Client::builder().timeout(TIMEOUT).build()?,
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{}", self.base, path))
            .header("X-API-Key", &self.key)
    }

    /// Asks Vexa to send a bot to the meeting at `url`.
    pub async fn send_bot(&self, url: &str) -> Result<BotMeeting> {
        let parsed = parse_link(url);
        let mut body = json!({
            "meeting_url": url.trim(),
            "bot_name": BOT_NAME,
        });
        if let Some(meeting) = &parsed {
            body["platform"] = json!(meeting.platform);
            body["native_meeting_id"] = json!(meeting.native_id);
        } else if is_teams_link(url) {
            body["platform"] = json!("teams");
        }

        let response = self
            .request(reqwest::Method::POST, "/bots")
            .json(&body)
            .send()
            .await?;
        let status = response.status();
        let reply: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(anyhow!(error_message(status.as_u16(), &reply)));
        }

        // Vexa echoes the meeting it created; trust that over our parse.
        let field = |name: &str| reply.get(name).and_then(Value::as_str).map(str::to_string);
        match (field("platform"), field("native_meeting_id"), parsed) {
            (Some(platform), Some(native_id), _) => Ok(BotMeeting {
                platform,
                native_id,
            }),
            (_, _, Some(parsed)) => Ok(parsed),
            _ => Err(anyhow!(
                "Vexa accepted the bot but didn't say which meeting it joined"
            )),
        }
    }

    pub async fn transcript(&self, meeting: &BotMeeting) -> Result<Transcript> {
        let path = format!("/transcripts/{}/{}", meeting.platform, meeting.native_id);
        let response = self.request(reqwest::Method::GET, &path).send().await?;
        let status = response.status();
        let reply: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(anyhow!(error_message(status.as_u16(), &reply)));
        }
        Ok(parse_transcript(&reply))
    }

    /// Takes the bot out of the call. Vexa finishes the transcript after.
    pub async fn stop_bot(&self, meeting: &BotMeeting) -> Result<()> {
        let path = format!("/bots/{}/{}", meeting.platform, meeting.native_id);
        let response = self.request(reqwest::Method::DELETE, &path).send().await?;
        let status = response.status();
        // 404: the bot already left.
        if status.is_success() || status.as_u16() == 404 {
            return Ok(());
        }
        let reply: Value = response.json().await.unwrap_or(Value::Null);
        Err(anyhow!(error_message(status.as_u16(), &reply)))
    }
}

fn error_message(status: u16, reply: &Value) -> String {
    let detail = reply
        .get("detail")
        .map(|d| match d {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    let reason = match status {
        401 => "Vexa didn't accept the API key",
        403 => "The Vexa key can't send bots, or the bot limit is reached",
        409 => "A bot is already in this meeting",
        422 => "Vexa couldn't read that meeting link",
        429 => "Too many bots are running at once",
        503 => "Vexa has no transcription service running",
        _ => "Vexa returned an error",
    };
    if detail.is_empty() {
        format!("{reason} ({status})")
    } else {
        format!("{reason}: {detail}")
    }
}

fn parse_transcript(reply: &Value) -> Transcript {
    let state = reply
        .get("status")
        .and_then(Value::as_str)
        .map(BotState::from_status);
    let mut segments: Vec<Segment> = reply
        .get("segments")
        .and_then(|s| serde_json::from_value(s.clone()).ok())
        .unwrap_or_default();
    segments.sort_by(|a, b| a.start.unwrap_or(0.0).total_cmp(&b.start.unwrap_or(0.0)));

    let mut paragraphs: Vec<(String, String)> = Vec::new();
    for segment in segments {
        let text = segment.text.as_deref().unwrap_or_default().trim();
        if text.is_empty() {
            continue;
        }
        let speaker = segment
            .speaker
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        match paragraphs.last_mut() {
            Some((last, body)) if *last == speaker => {
                body.push(' ');
                body.push_str(text);
            }
            _ => paragraphs.push((speaker, text.to_string())),
        }
    }

    let text = paragraphs
        .into_iter()
        .map(|(speaker, body)| {
            if speaker.is_empty() {
                body
            } else {
                format!("{speaker}: {body}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    Transcript { text, state }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_meet_and_zoom_links() {
        assert_eq!(
            parse_link("https://meet.google.com/abc-defg-hij?authuser=0"),
            Some(BotMeeting {
                platform: "google_meet".into(),
                native_id: "abc-defg-hij".into()
            })
        );
        assert_eq!(
            parse_link("https://us06web.zoom.us/j/81234567890?pwd=x").map(|m| m.native_id),
            Some("81234567890".into())
        );
        assert_eq!(
            parse_link("https://teams.microsoft.com/l/meetup-join/19%3a"),
            None
        );
        assert!(is_teams_link(
            "https://teams.microsoft.com/l/meetup-join/19%3a"
        ));
    }

    #[test]
    fn joins_segments_into_speaker_paragraphs() {
        let reply = json!({
            "status": "active",
            "segments": [
                {"speaker": "Priya", "text": "It's in QA.", "start": 4.0},
                {"speaker": "Alex", "text": "Where are we?", "start": 1.0},
                {"speaker": "Priya", "text": "Ships Friday.", "start": 6.0},
                {"speaker": null, "text": " ", "start": 7.0}
            ]
        });
        let transcript = parse_transcript(&reply);
        assert_eq!(transcript.state, Some(BotState::InCall));
        assert_eq!(
            transcript.text,
            "Alex: Where are we?\n\nPriya: It's in QA. Ships Friday."
        );
    }

    #[test]
    fn explains_common_errors() {
        assert!(error_message(401, &Value::Null).contains("API key"));
        assert!(error_message(409, &json!({"detail": "active"})).ends_with("active"));
    }
}
