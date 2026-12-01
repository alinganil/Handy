//! Settings from the environment. See `.env.example`.

use anyhow::{anyhow, Result};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub api_key: String,
    pub bind: String,
    pub data_dir: PathBuf,
    /// Bots in calls at once.
    pub max_bots: usize,
    /// Keep each call's audio as a WAV beside the database.
    pub keep_audio: bool,
    pub chunk: Duration,
    pub bot_name: String,
    /// Post the "I'm transcribing" message in the chat on admission.
    pub disclosure: bool,
    pub browser: Option<PathBuf>,
    pub no_sandbox: bool,
    pub transcribe: Transcribe,
    /// How long shutdown waits for bots to leave and transcripts to finish.
    pub shutdown_grace: Duration,
}

/// An OpenAI-compatible `/audio/transcriptions` endpoint: OpenAI, Groq, or
/// a local server such as speaches.
#[derive(Clone, Debug)]
pub struct Transcribe {
    /// The API base, such as `https://api.groq.com/openai/v1`.
    pub url: String,
    pub api_key: String,
    pub model: String,
    pub language: Option<String>,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn flag(name: &str, default: bool) -> bool {
    var(name).map_or(default, |v| {
        matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
    })
}

fn number<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match var(name) {
        Some(v) => v
            .parse()
            .map_err(|_| anyhow!("{name} must be a number, not {v:?}")),
        None => Ok(default),
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let api_key = var("HEED_BOT_API_KEY")
            .ok_or_else(|| anyhow!("Set HEED_BOT_API_KEY: clients send it as X-API-Key"))?;
        if api_key.len() < 24 {
            return Err(anyhow!(
                "HEED_BOT_API_KEY is too short; use 24 characters or more"
            ));
        }
        let transcribe = Transcribe {
            url: var("TRANSCRIBE_URL").unwrap_or_else(|| "https://api.openai.com/v1".into()),
            api_key: var("TRANSCRIBE_API_KEY").unwrap_or_default(),
            model: var("TRANSCRIBE_MODEL").unwrap_or_else(|| "whisper-1".into()),
            language: var("TRANSCRIBE_LANGUAGE"),
        };
        Ok(Self {
            api_key,
            bind: var("HEED_BOT_BIND").unwrap_or_else(|| "0.0.0.0:8056".into()),
            data_dir: var("HEED_BOT_DATA").map_or_else(|| PathBuf::from("data"), PathBuf::from),
            max_bots: number("HEED_BOT_MAX_CONCURRENT", 4usize)?.max(1),
            keep_audio: flag("KEEP_AUDIO", false),
            chunk: Duration::from_secs(number("CHUNK_SECONDS", 15u64)?.clamp(5, 120)),
            bot_name: var("HEED_BOT_NAME").unwrap_or_else(|| "Heed Notetaker".into()),
            disclosure: flag("HEED_BOT_DISCLOSURE", true),
            browser: var("HEED_BOT_BROWSER").map(PathBuf::from),
            no_sandbox: flag("HEED_BOT_NO_SANDBOX", false),
            transcribe,
            shutdown_grace: Duration::from_secs(number("HEED_BOT_SHUTDOWN_SECONDS", 90u64)?),
        })
    }
}
