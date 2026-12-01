//! Transcription through an OpenAI-compatible `/audio/transcriptions`
//! endpoint. Each chunk goes up as a small in-memory WAV; nothing is kept.

use anyhow::{anyhow, Result};
use serde::Deserialize;
use std::time::Duration;

use crate::config;

/// A stretch of a chunk's transcript, in seconds from the chunk's start.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

pub struct Transcriber {
    config: config::Transcribe,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    text: String,
    #[serde(default)]
    segments: Vec<ReplySegment>,
}

#[derive(Deserialize)]
struct ReplySegment {
    start: f64,
    end: f64,
    text: String,
}

impl Transcriber {
    pub fn new(config: config::Transcribe) -> Result<Self> {
        Ok(Self {
            config,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()?,
        })
    }

    /// Transcribes 16 kHz mono audio, `seconds` long. Tries twice.
    pub async fn transcribe(&self, samples: &[i16], seconds: f64) -> Result<Vec<Piece>> {
        let wav = wav_bytes(samples);
        let mut last_error = anyhow!("no attempt");
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            match self.request(wav.clone()).await {
                Ok(reply) => return Ok(pieces(reply, seconds)),
                Err(e) => last_error = e,
            }
        }
        Err(last_error)
    }

    async fn request(&self, wav: Vec<u8>) -> Result<Reply> {
        let file = reqwest::multipart::Part::bytes(wav)
            .file_name("chunk.wav")
            .mime_str("audio/wav")?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", file)
            .text("model", self.config.model.clone())
            .text("response_format", "verbose_json")
            .text("temperature", "0");
        if let Some(language) = &self.config.language {
            form = form.text("language", language.clone());
        }
        let url = format!(
            "{}/audio/transcriptions",
            self.config.url.trim_end_matches('/')
        );
        let mut request = self.client.post(url).multipart(form);
        if !self.config.api_key.is_empty() {
            request = request.bearer_auth(&self.config.api_key);
        }
        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!(
                "transcription failed ({status}): {}",
                body.chars().take(300).collect::<String>()
            ));
        }
        Ok(response.json().await?)
    }
}

/// The reply's timed segments, or its whole text as one piece when the
/// endpoint doesn't time them.
fn pieces(reply: Reply, seconds: f64) -> Vec<Piece> {
    let timed: Vec<Piece> = reply
        .segments
        .into_iter()
        .map(|s| Piece {
            start: s.start.clamp(0.0, seconds),
            end: s.end.clamp(s.start.clamp(0.0, seconds), seconds),
            text: s.text.trim().to_string(),
        })
        .filter(|p| !p.text.is_empty())
        .collect();
    if !timed.is_empty() {
        return timed;
    }
    let text = reply.text.trim();
    if text.is_empty() {
        Vec::new()
    } else {
        vec![Piece {
            start: 0.0,
            end: seconds,
            text: text.to_string(),
        }]
    }
}

/// 16 kHz mono PCM16 as a WAV file.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: heed_bot::SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = std::io::Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec).expect("in-memory WAV");
        for sample in samples {
            writer.write_sample(*sample).expect("in-memory WAV");
        }
        writer.finalize().expect("in-memory WAV");
    }
    cursor.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_timed_and_untimed_replies() {
        let timed: Reply = serde_json::from_str(
            r#"{"text": "Hi. Bye.", "segments": [
                {"start": 0.2, "end": 1.0, "text": " Hi."},
                {"start": 1.5, "end": 20.0, "text": " Bye."},
                {"start": 2.0, "end": 3.0, "text": "  "}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            pieces(timed, 15.0),
            vec![
                Piece {
                    start: 0.2,
                    end: 1.0,
                    text: "Hi.".into()
                },
                Piece {
                    start: 1.5,
                    end: 15.0,
                    text: "Bye.".into()
                },
            ]
        );
        let plain: Reply = serde_json::from_str(r#"{"text": " Hello there. "}"#).unwrap();
        assert_eq!(
            pieces(plain, 15.0),
            vec![Piece {
                start: 0.0,
                end: 15.0,
                text: "Hello there.".into()
            }]
        );
        let empty: Reply = serde_json::from_str(r#"{"text": ""}"#).unwrap();
        assert!(pieces(empty, 15.0).is_empty());
    }

    #[test]
    fn writes_a_playable_wav() {
        let wav = wav_bytes(&[0, 1, -1, 1000]);
        let reader = hound::WavReader::new(std::io::Cursor::new(wav)).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.len(), 4);
    }
}
