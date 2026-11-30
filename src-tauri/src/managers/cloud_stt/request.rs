//! Pure request building and response parsing for each provider. Nothing in
//! here touches the network, so every byte that would be sent is testable.

use std::fmt;
use std::io::Cursor;

use super::{CloudProvider, CloudSttError};

/// Whisper reads about 224 tokens of prompt; keep the list well inside that.
const MAX_PROMPT_CHARS: usize = 800;
/// Deepgram caps keyterms at 500 tokens per request.
const MAX_KEYTERMS: usize = 100;
/// Longest provider error message passed on to the user.
const MAX_DETAIL_CHARS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// One HTTP request, fully built. Its `Debug` output never shows credentials.
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<Body>,
}

impl HttpRequest {
    #[cfg(test)]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if is_credential(name) {
                    (*name, "[REDACTED]")
                } else {
                    (*name, value.as_str())
                }
            })
            .collect();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("body_bytes", &self.body.as_ref().map(Body::len))
            .finish()
    }
}

fn is_credential(header: &str) -> bool {
    header.eq_ignore_ascii_case("authorization") || header.eq_ignore_ascii_case("xi-api-key")
}

pub enum Body {
    Raw {
        content_type: &'static str,
        bytes: Vec<u8>,
    },
    Multipart(Multipart),
}

impl Body {
    pub fn len(&self) -> usize {
        match self {
            Self::Raw { bytes, .. } => bytes.len(),
            Self::Multipart(form) => form.parts.iter().map(|p| p.data.len()).sum(),
        }
    }

    /// The `Content-Type` header and the encoded bytes.
    pub fn into_parts(self) -> (String, Vec<u8>) {
        match self {
            Self::Raw {
                content_type,
                bytes,
            } => (content_type.to_string(), bytes),
            Self::Multipart(form) => (form.content_type(), form.encode()),
        }
    }
}

/// A `multipart/form-data` body, encoded by hand so tests can read it back.
pub struct Multipart {
    boundary: String,
    parts: Vec<Part>,
}

struct Part {
    name: &'static str,
    file_name: Option<&'static str>,
    content_type: Option<&'static str>,
    data: Vec<u8>,
}

impl Multipart {
    fn new() -> Self {
        let mut nonce = [0u8; 12];
        // A fixed boundary would still be valid for WAV and text; random just
        // makes a collision with the payload practically impossible.
        let _ = getrandom::fill(&mut nonce);
        let hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        Self {
            boundary: format!("heed-{hex}"),
            parts: Vec::new(),
        }
    }

    fn text(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.parts.push(Part {
            name,
            file_name: None,
            content_type: None,
            data: value.into().into_bytes(),
        });
        self
    }

    fn file(mut self, name: &'static str, file_name: &'static str, data: Vec<u8>) -> Self {
        self.parts.push(Part {
            name,
            file_name: Some(file_name),
            content_type: Some("audio/wav"),
            data,
        });
        self
    }

    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.parts.iter().map(|p| p.data.len() + 128).sum());
        for part in &self.parts {
            out.extend_from_slice(format!("--{}\r\n", self.boundary).as_bytes());
            let disposition = match part.file_name {
                Some(file) => format!(
                    "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\n",
                    part.name, file
                ),
                None => format!("Content-Disposition: form-data; name=\"{}\"\r\n", part.name),
            };
            out.extend_from_slice(disposition.as_bytes());
            if let Some(content_type) = part.content_type {
                out.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
            }
            out.extend_from_slice(b"\r\n");
            out.extend_from_slice(&part.data);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        out
    }

    /// A text field's value.
    #[cfg(test)]
    pub fn field(&self, name: &str) -> Option<&str> {
        self.parts
            .iter()
            .find(|p| p.name == name && p.file_name.is_none())
            .and_then(|p| std::str::from_utf8(&p.data).ok())
    }

    /// A file field's bytes.
    #[cfg(test)]
    pub fn file_data(&self, name: &str) -> Option<&[u8]> {
        self.parts
            .iter()
            .find(|p| p.name == name && p.file_name.is_some())
            .map(|p| p.data.as_slice())
    }
}

/// Everything a transcription request is built from.
pub struct RequestContext<'a> {
    pub provider: CloudProvider,
    pub model: &'a str,
    /// The API root, without a trailing slash (e.g. `https://api.openai.com/v1`).
    pub base_url: &'a str,
    pub api_key: Option<&'a str>,
    /// ISO 639-1 code; `None` lets the provider detect it.
    pub language: Option<&'a str>,
    /// Custom words, newest first.
    pub vocabulary: &'a [String],
}

/// 16 kHz mono 16-bit PCM WAV, encoded in memory.
pub fn encode_wav(samples: &[f32]) -> Result<Vec<u8>, CloudSttError> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    let encode = |cursor: &mut Cursor<Vec<u8>>| -> hound::Result<()> {
        let mut writer = hound::WavWriter::new(cursor, spec)?;
        for sample in samples {
            let clamped = sample.clamp(-1.0, 1.0);
            writer.write_sample((clamped * i16::MAX as f32) as i16)?;
        }
        writer.finalize()
    };
    encode(&mut cursor).map_err(|e| CloudSttError::Audio {
        detail: e.to_string(),
    })?;
    Ok(cursor.into_inner())
}

/// Bytes of WAV for `samples` samples.
#[cfg(test)]
pub fn wav_bytes(samples: usize) -> usize {
    44 + samples * 2
}

/// Custom words as a Whisper-style prompt: newest first, cut to what the
/// model reads.
pub fn vocabulary_prompt(vocabulary: &[String]) -> Option<String> {
    let mut prompt = String::new();
    for word in vocabulary
        .iter()
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
    {
        let extra = if prompt.is_empty() { 0 } else { 2 } + word.len();
        if prompt.len() + extra > MAX_PROMPT_CHARS {
            break;
        }
        if !prompt.is_empty() {
            prompt.push_str(", ");
        }
        prompt.push_str(word);
    }
    (!prompt.is_empty()).then_some(prompt)
}

fn bearer(api_key: Option<&str>) -> Option<(&'static str, String)> {
    api_key
        .filter(|k| !k.is_empty())
        .map(|k| ("Authorization", format!("Bearer {k}")))
}

/// The request that transcribes `wav`.
pub fn transcription_request(
    ctx: &RequestContext<'_>,
    wav: Vec<u8>,
) -> Result<HttpRequest, CloudSttError> {
    match ctx.provider {
        CloudProvider::OpenAi | CloudProvider::Groq | CloudProvider::Custom => {
            let mut form = Multipart::new()
                .file("file", "audio.wav", wav)
                .text("model", ctx.model)
                .text("response_format", "json");
            if let Some(language) = ctx.language {
                form = form.text("language", language);
            }
            if let Some(prompt) = vocabulary_prompt(ctx.vocabulary) {
                form = form.text("prompt", prompt);
            }
            Ok(HttpRequest {
                method: Method::Post,
                url: format!("{}/audio/transcriptions", ctx.base_url),
                headers: bearer(ctx.api_key).into_iter().collect(),
                body: Some(Body::Multipart(form)),
            })
        }
        CloudProvider::Deepgram => {
            let mut url =
                reqwest::Url::parse(&format!("{}/listen", ctx.base_url)).map_err(|e| {
                    CloudSttError::NotConfigured {
                        detail: e.to_string(),
                    }
                })?;
            {
                let mut query = url.query_pairs_mut();
                query
                    .append_pair("model", ctx.model)
                    .append_pair("smart_format", "true");
                match ctx.language {
                    Some(language) => query.append_pair("language", language),
                    None => query.append_pair("detect_language", "true"),
                };
                for term in ctx
                    .vocabulary
                    .iter()
                    .map(|w| w.trim())
                    .filter(|w| !w.is_empty())
                    .take(MAX_KEYTERMS)
                {
                    query.append_pair("keyterm", term);
                }
            }
            Ok(HttpRequest {
                method: Method::Post,
                url: url.into(),
                headers: ctx
                    .api_key
                    .map(|k| ("Authorization", format!("Token {k}")))
                    .into_iter()
                    .collect(),
                body: Some(Body::Raw {
                    content_type: "audio/wav",
                    bytes: wav,
                }),
            })
        }
        CloudProvider::ElevenLabs => {
            let mut form = Multipart::new()
                .file("file", "audio.wav", wav)
                .text("model_id", ctx.model)
                .text("tag_audio_events", "false");
            if let Some(language) = ctx.language {
                form = form.text("language_code", language);
            }
            Ok(HttpRequest {
                method: Method::Post,
                url: format!("{}/speech-to-text", ctx.base_url),
                headers: ctx
                    .api_key
                    .map(|k| ("xi-api-key", k.to_string()))
                    .into_iter()
                    .collect(),
                body: Some(Body::Multipart(form)),
            })
        }
    }
}

/// A cheap authenticated request that fails only on a bad key. `None` for a
/// provider without one (a custom endpoint is tested with a short clip).
pub fn validation_request(
    provider: CloudProvider,
    base_url: &str,
    api_key: &str,
) -> Option<HttpRequest> {
    let (path, header) = match provider {
        CloudProvider::OpenAi | CloudProvider::Groq => {
            ("models", ("Authorization", format!("Bearer {api_key}")))
        }
        CloudProvider::Deepgram => ("projects", ("Authorization", format!("Token {api_key}"))),
        CloudProvider::ElevenLabs => ("models", ("xi-api-key", api_key.to_string())),
        CloudProvider::Custom => return None,
    };
    Some(HttpRequest {
        method: Method::Get,
        url: format!("{base_url}/{path}"),
        headers: vec![header],
        body: None,
    })
}

/// What a provider returned for one clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTranscript {
    pub text: String,
    /// ISO 639-1, when the provider reported a language.
    pub language: Option<String>,
}

pub fn parse_transcript(
    provider: CloudProvider,
    body: &str,
) -> Result<CloudTranscript, CloudSttError> {
    let json: serde_json::Value =
        serde_json::from_str(body).map_err(|e| CloudSttError::BadResponse {
            detail: e.to_string(),
        })?;
    let missing = || CloudSttError::BadResponse {
        detail: "no transcript in the response".to_string(),
    };
    match provider {
        CloudProvider::OpenAi | CloudProvider::Groq | CloudProvider::Custom => {
            let text = json
                .get("text")
                .and_then(|t| t.as_str())
                .ok_or_else(missing)?;
            Ok(CloudTranscript {
                text: text.trim().to_string(),
                language: json
                    .get("language")
                    .and_then(|l| l.as_str())
                    .and_then(iso_639_1),
            })
        }
        CloudProvider::Deepgram => {
            let channel = json.pointer("/results/channels/0").ok_or_else(missing)?;
            let text = channel
                .pointer("/alternatives/0/transcript")
                .and_then(|t| t.as_str())
                .ok_or_else(missing)?;
            Ok(CloudTranscript {
                text: text.trim().to_string(),
                language: channel
                    .get("detected_language")
                    .and_then(|l| l.as_str())
                    .and_then(iso_639_1),
            })
        }
        CloudProvider::ElevenLabs => {
            let text = json
                .get("text")
                .and_then(|t| t.as_str())
                .ok_or_else(missing)?;
            Ok(CloudTranscript {
                text: text.trim().to_string(),
                language: json
                    .get("language_code")
                    .and_then(|l| l.as_str())
                    .and_then(iso_639_1),
            })
        }
    }
}

/// A language code as ISO 639-1: `en`, `en-US` and `eng` all become `en`.
fn iso_639_1(code: &str) -> Option<String> {
    let base = code.split(['-', '_']).next()?.trim().to_ascii_lowercase();
    match base.len() {
        2 => Some(base),
        3 => isolang::Language::from_639_3(&base)
            .and_then(|l| l.to_639_1())
            .map(str::to_string),
        _ => None,
    }
}

/// Maps a failed response to an error. Bodies of auth failures are dropped:
/// some providers echo part of the key back.
pub fn status_error(status: u16, body: &str) -> CloudSttError {
    match status {
        401 => CloudSttError::InvalidKey,
        403 => CloudSttError::Forbidden {
            detail: error_detail(body),
        },
        413 => CloudSttError::TooLarge,
        429 => CloudSttError::RateLimited,
        408 | 504 => CloudSttError::Timeout,
        500..=599 => CloudSttError::Server {
            status,
            detail: error_detail(body),
        },
        _ => CloudSttError::Rejected {
            status,
            detail: error_detail(body),
        },
    }
}

/// The provider's own message from an error body, cut short.
fn error_detail(body: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|json| {
            [
                "/error/message",
                "/error",
                "/detail/message",
                "/detail",
                "/err_msg",
                "/message",
            ]
            .iter()
            .find_map(|path| {
                json.pointer(path)
                    .and_then(|v| v.as_str())
                    .map(String::from)
            })
        })
        .unwrap_or_else(|| body.trim().to_string());
    let mut detail: String = message.chars().take(MAX_DETAIL_CHARS).collect();
    if detail.len() < message.len() {
        detail.push('…');
    }
    detail
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| w.to_string()).collect()
    }

    fn ctx<'a>(
        provider: CloudProvider,
        model: &'a str,
        language: Option<&'a str>,
        vocabulary: &'a [String],
    ) -> RequestContext<'a> {
        RequestContext {
            provider,
            model,
            base_url: provider
                .default_base_url()
                .unwrap_or("http://localhost:8000/v1"),
            api_key: Some("sk-test"),
            language,
            vocabulary,
        }
    }

    fn form(request: &HttpRequest) -> &Multipart {
        match &request.body {
            Some(Body::Multipart(form)) => form,
            _ => panic!("expected a multipart body"),
        }
    }

    #[test]
    fn openai_sends_a_multipart_form_with_prompt_and_language() {
        let vocab = words(&["Heed", "Tauri"]);
        let wav = encode_wav(&[0.0; 160]).unwrap();
        let request = transcription_request(
            &ctx(
                CloudProvider::OpenAi,
                "gpt-4o-transcribe",
                Some("en"),
                &vocab,
            ),
            wav.clone(),
        )
        .unwrap();

        assert_eq!(request.method, Method::Post);
        assert_eq!(
            request.url,
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(request.header("authorization"), Some("Bearer sk-test"));
        let form = form(&request);
        assert_eq!(form.field("model"), Some("gpt-4o-transcribe"));
        assert_eq!(form.field("language"), Some("en"));
        assert_eq!(form.field("prompt"), Some("Heed, Tauri"));
        assert_eq!(form.field("response_format"), Some("json"));
        assert_eq!(form.file_data("file"), Some(wav.as_slice()));
    }

    #[test]
    fn groq_uses_its_openai_compatible_root_and_skips_empty_fields() {
        let request = transcription_request(
            &ctx(CloudProvider::Groq, "whisper-large-v3-turbo", None, &[]),
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            request.url,
            "https://api.groq.com/openai/v1/audio/transcriptions"
        );
        let form = form(&request);
        assert_eq!(form.field("language"), None);
        assert_eq!(form.field("prompt"), None);
    }

    #[test]
    fn a_custom_endpoint_without_a_key_sends_no_auth_header() {
        let mut context = ctx(CloudProvider::Custom, "whisper-1", None, &[]);
        context.api_key = None;
        let request = transcription_request(&context, Vec::new()).unwrap();
        assert_eq!(request.url, "http://localhost:8000/v1/audio/transcriptions");
        assert_eq!(request.header("authorization"), None);
    }

    #[test]
    fn deepgram_posts_raw_wav_with_keyterms_in_the_query() {
        let vocab = words(&["Heed", "Sam Altman"]);
        let request = transcription_request(
            &ctx(CloudProvider::Deepgram, "nova-3", None, &vocab),
            vec![1, 2, 3],
        )
        .unwrap();

        assert_eq!(request.header("authorization"), Some("Token sk-test"));
        let url = reqwest::Url::parse(&request.url).unwrap();
        assert_eq!(url.path(), "/v1/listen");
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert!(pairs.contains(&("model".into(), "nova-3".into())));
        assert!(pairs.contains(&("detect_language".into(), "true".into())));
        let keyterms: Vec<&str> = pairs
            .iter()
            .filter(|(k, _)| k == "keyterm")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(keyterms, vec!["Heed", "Sam Altman"]);
        match &request.body {
            Some(Body::Raw {
                content_type,
                bytes,
            }) => {
                assert_eq!(*content_type, "audio/wav");
                assert_eq!(bytes, &vec![1, 2, 3]);
            }
            _ => panic!("expected a raw body"),
        }
    }

    #[test]
    fn deepgram_passes_a_chosen_language_instead_of_detecting() {
        let request = transcription_request(
            &ctx(CloudProvider::Deepgram, "nova-3", Some("de"), &[]),
            Vec::new(),
        )
        .unwrap();
        let url = reqwest::Url::parse(&request.url).unwrap();
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert!(pairs.contains(&("language".into(), "de".into())));
        assert!(!pairs.iter().any(|(k, _)| k == "detect_language"));
    }

    #[test]
    fn elevenlabs_uses_its_own_key_header_and_field_names() {
        let vocab = words(&["Heed"]);
        let request = transcription_request(
            &ctx(CloudProvider::ElevenLabs, "scribe_v1", Some("fr"), &vocab),
            Vec::new(),
        )
        .unwrap();
        assert_eq!(request.url, "https://api.elevenlabs.io/v1/speech-to-text");
        assert_eq!(request.header("xi-api-key"), Some("sk-test"));
        assert_eq!(request.header("authorization"), None);
        let form = form(&request);
        assert_eq!(form.field("model_id"), Some("scribe_v1"));
        assert_eq!(form.field("language_code"), Some("fr"));
        // Scribe v1 has no vocabulary field.
        assert_eq!(form.field("prompt"), None);
    }

    #[test]
    fn debug_output_redacts_credentials() {
        let request = transcription_request(
            &ctx(CloudProvider::OpenAi, "whisper-1", None, &[]),
            Vec::new(),
        )
        .unwrap();
        let shown = format!("{request:?}");
        assert!(!shown.contains("sk-test"), "{shown}");
        assert!(shown.contains("[REDACTED]"));
    }

    #[test]
    fn the_prompt_keeps_the_newest_words_within_budget() {
        let many: Vec<String> = (0..500).map(|i| format!("word{i}")).collect();
        let prompt = vocabulary_prompt(&many).unwrap();
        assert!(prompt.len() <= MAX_PROMPT_CHARS);
        assert!(prompt.starts_with("word0, word1"));
        assert_eq!(vocabulary_prompt(&words(&["", "  "])), None);
    }

    #[test]
    fn multipart_encoding_is_well_formed() {
        let form = Multipart::new()
            .text("model", "m")
            .file("file", "a.wav", vec![7, 8]);
        let body = form.encode();
        let text = String::from_utf8_lossy(&body);
        let boundary = form
            .content_type()
            .split("boundary=")
            .nth(1)
            .unwrap()
            .to_string();
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"model\"\r\n\r\nm\r\n"));
        assert!(text.contains("filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }

    #[test]
    fn wav_encoding_is_16_khz_mono_16_bit() {
        let wav = encode_wav(&[0.5, -2.0, 1.0]).unwrap();
        assert_eq!(wav.len(), wav_bytes(3));
        let reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
        let spec = reader.spec();
        assert_eq!(
            (spec.sample_rate, spec.channels, spec.bits_per_sample),
            (16_000, 1, 16)
        );
        let samples: Vec<i16> = reader.into_samples().map(|s| s.unwrap()).collect();
        assert_eq!(samples[1], -i16::MAX, "out-of-range samples are clamped");
    }

    #[test]
    fn responses_parse_per_provider() {
        let openai = parse_transcript(CloudProvider::OpenAi, r#"{"text":" hello "}"#).unwrap();
        assert_eq!(openai.text, "hello");

        let deepgram = parse_transcript(
            CloudProvider::Deepgram,
            r#"{"results":{"channels":[{"detected_language":"en","alternatives":[{"transcript":"hi there"}]}]}}"#,
        )
        .unwrap();
        assert_eq!(deepgram.text, "hi there");
        assert_eq!(deepgram.language.as_deref(), Some("en"));

        let eleven = parse_transcript(
            CloudProvider::ElevenLabs,
            r#"{"text":"bonjour","language_code":"fra"}"#,
        )
        .unwrap();
        assert_eq!(eleven.language.as_deref(), Some("fr"));

        assert!(matches!(
            parse_transcript(CloudProvider::OpenAi, "{}"),
            Err(CloudSttError::BadResponse { .. })
        ));
        assert!(matches!(
            parse_transcript(CloudProvider::OpenAi, "<html>"),
            Err(CloudSttError::BadResponse { .. })
        ));
    }

    #[test]
    fn statuses_map_to_errors() {
        assert_eq!(
            status_error(
                401,
                r#"{"error":{"message":"Incorrect API key provided: sk-ab***yz"}}"#
            ),
            CloudSttError::InvalidKey
        );
        assert_eq!(status_error(413, ""), CloudSttError::TooLarge);
        assert_eq!(status_error(429, ""), CloudSttError::RateLimited);
        assert_eq!(status_error(504, ""), CloudSttError::Timeout);
        assert_eq!(
            status_error(503, r#"{"error":{"message":"overloaded"}}"#),
            CloudSttError::Server {
                status: 503,
                detail: "overloaded".into()
            }
        );
        assert_eq!(
            status_error(400, r#"{"err_msg":"bad audio"}"#),
            CloudSttError::Rejected {
                status: 400,
                detail: "bad audio".into()
            }
        );
        assert!(matches!(
            status_error(403, "{}"),
            CloudSttError::Forbidden { .. }
        ));
        let long = "x".repeat(1000);
        match status_error(400, &long) {
            CloudSttError::Rejected { detail, .. } => {
                assert!(detail.chars().count() <= MAX_DETAIL_CHARS + 1)
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn validation_hits_a_cheap_authenticated_endpoint() {
        let openai =
            validation_request(CloudProvider::OpenAi, "https://api.openai.com/v1", "k").unwrap();
        assert_eq!(openai.method, Method::Get);
        assert_eq!(openai.url, "https://api.openai.com/v1/models");
        let deepgram =
            validation_request(CloudProvider::Deepgram, "https://api.deepgram.com/v1", "k")
                .unwrap();
        assert_eq!(deepgram.url, "https://api.deepgram.com/v1/projects");
        assert_eq!(deepgram.header("authorization"), Some("Token k"));
        assert!(validation_request(CloudProvider::Custom, "http://x/v1", "k").is_none());
    }
}
