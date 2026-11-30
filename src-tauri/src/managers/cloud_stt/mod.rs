//! Online speech-to-text with the user's own API key. Local models stay the
//! default: nothing in here runs, and no audio leaves the machine, unless the
//! user selected an online model and confirmed where its audio goes.
//!
//! An online model's id is `cloud:<provider>:<model>`, e.g.
//! `cloud:openai:gpt-4o-transcribe`, and is stored in `selected_model` like a
//! local model's.

pub mod keys;
mod request;

use log::{debug, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::AppHandle;

use crate::notices::NoticeCode;
use crate::settings::AppSettings;
pub use keys::KeyStorage;
pub use request::CloudTranscript;
use request::{HttpRequest, Method, RequestContext};

pub const ID_PREFIX: &str = "cloud:";

const RATE: usize = 16_000;
/// Longest clip sent in one request. Longer dictations are cut at pauses
/// first, which keeps each request well inside provider duration limits and
/// timeouts.
pub const MAX_REQUEST_SECONDS: usize = 600;
/// OpenAI's documented upload limit; Groq's free tier and most compatible
/// servers use the same.
const OPENAI_MAX_BYTES: usize = 25 * 1000 * 1000;
const DEEPGRAM_MAX_BYTES: usize = 2 * 1000 * 1000 * 1000;
const ELEVENLABS_MAX_BYTES: usize = 1000 * 1000 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum CloudProvider {
    OpenAi,
    Groq,
    Deepgram,
    ElevenLabs,
    /// Any server that speaks OpenAI's `/audio/transcriptions`.
    Custom,
}

/// A model in a provider's built-in list.
struct CatalogModel {
    id: &'static str,
    name: &'static str,
}

const OPENAI_MODELS: &[CatalogModel] = &[
    CatalogModel {
        id: "gpt-4o-transcribe",
        name: "GPT-4o Transcribe",
    },
    CatalogModel {
        id: "gpt-4o-mini-transcribe",
        name: "GPT-4o mini Transcribe",
    },
    CatalogModel {
        id: "whisper-1",
        name: "Whisper",
    },
];
const GROQ_MODELS: &[CatalogModel] = &[
    CatalogModel {
        id: "whisper-large-v3-turbo",
        name: "Whisper Large v3 Turbo",
    },
    CatalogModel {
        id: "whisper-large-v3",
        name: "Whisper Large v3",
    },
];
const DEEPGRAM_MODELS: &[CatalogModel] = &[CatalogModel {
    id: "nova-3",
    name: "Nova-3",
}];
const ELEVENLABS_MODELS: &[CatalogModel] = &[CatalogModel {
    id: "scribe_v1",
    name: "Scribe v1",
}];

impl CloudProvider {
    pub const ALL: [Self; 5] = [
        Self::OpenAi,
        Self::Groq,
        Self::Deepgram,
        Self::ElevenLabs,
        Self::Custom,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Groq => "groq",
            Self::Deepgram => "deepgram",
            Self::ElevenLabs => "elevenlabs",
            Self::Custom => "custom",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.slug() == slug)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Groq => "Groq",
            Self::Deepgram => "Deepgram",
            Self::ElevenLabs => "ElevenLabs",
            Self::Custom => "Custom endpoint",
        }
    }

    /// The API root; a custom endpoint's comes from settings.
    pub fn default_base_url(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("https://api.openai.com/v1"),
            Self::Groq => Some("https://api.groq.com/openai/v1"),
            Self::Deepgram => Some("https://api.deepgram.com/v1"),
            Self::ElevenLabs => Some("https://api.elevenlabs.io/v1"),
            Self::Custom => None,
        }
    }

    /// A custom endpoint may be a local server that takes no key.
    pub fn key_required(self) -> bool {
        self != Self::Custom
    }

    /// Whether custom words reach the model (a prompt or keyterms).
    pub fn supports_vocabulary(self) -> bool {
        self != Self::ElevenLabs
    }

    fn max_upload_bytes(self) -> usize {
        match self {
            Self::OpenAi | Self::Groq | Self::Custom => OPENAI_MAX_BYTES,
            Self::Deepgram => DEEPGRAM_MAX_BYTES,
            Self::ElevenLabs => ELEVENLABS_MAX_BYTES,
        }
    }

    /// Most samples one request may carry: the upload limit, and never more
    /// than [`MAX_REQUEST_SECONDS`].
    pub fn max_request_samples(self) -> usize {
        let by_size = (self.max_upload_bytes() - 44) / 2;
        by_size.min(MAX_REQUEST_SECONDS * RATE)
    }

    fn catalog(self) -> &'static [CatalogModel] {
        match self {
            Self::OpenAi => OPENAI_MODELS,
            Self::Groq => GROQ_MODELS,
            Self::Deepgram => DEEPGRAM_MODELS,
            Self::ElevenLabs => ELEVENLABS_MODELS,
            Self::Custom => &[],
        }
    }
}

/// An online model, parsed from its `cloud:<provider>:<model>` id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudModelId {
    pub provider: CloudProvider,
    pub model: String,
}

impl CloudModelId {
    /// `None` for a local model's id, an unknown provider, or a model the
    /// provider's list doesn't have. A custom endpoint takes any model name.
    pub fn parse(id: &str) -> Option<Self> {
        let rest = id.strip_prefix(ID_PREFIX)?;
        let (provider, model) = rest.split_once(':')?;
        let provider = CloudProvider::from_slug(provider)?;
        let model = model.trim();
        if model.is_empty() {
            return None;
        }
        if provider != CloudProvider::Custom && !provider.catalog().iter().any(|m| m.id == model) {
            return None;
        }
        Some(Self {
            provider,
            model: model.to_string(),
        })
    }

    pub fn id(&self) -> String {
        format!("{ID_PREFIX}{}:{}", self.provider.slug(), self.model)
    }

    pub fn display_name(&self) -> String {
        self.provider
            .catalog()
            .iter()
            .find(|m| m.id == self.model)
            .map_or_else(|| self.model.clone(), |m| m.name.to_string())
    }
}

/// Whether `id` names an online model (valid or not).
pub fn is_cloud_id(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CloudSttError {
    /// No API key is saved for the provider.
    MissingKey,
    /// The provider rejected the key (401).
    InvalidKey,
    /// The key works but may not use this (403).
    Forbidden {
        detail: String,
    },
    /// The audio was over the provider's upload limit (413).
    TooLarge,
    /// Too many requests, or the account's quota is used up (429).
    RateLimited,
    Timeout,
    /// The provider couldn't be reached.
    Network {
        detail: String,
    },
    Server {
        status: u16,
        detail: String,
    },
    /// Any other refusal, such as a bad model name.
    Rejected {
        status: u16,
        detail: String,
    },
    /// The provider answered with something that isn't a transcript.
    BadResponse {
        detail: String,
    },
    /// A custom endpoint without a usable URL or model.
    NotConfigured {
        detail: String,
    },
    /// The audio couldn't be encoded.
    Audio {
        detail: String,
    },
    /// The OS credential store failed.
    KeyStore {
        detail: String,
    },
    /// The user cancelled.
    Cancelled,
    /// The user hasn't confirmed sending audio to this provider.
    ConsentRequired,
}

impl CloudSttError {
    /// Worth trying the same request again after a pause.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::Timeout | Self::Network { .. } | Self::Server { .. }
        )
    }
}

impl fmt::Display for CloudSttError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingKey => f.write_str("no API key is saved"),
            Self::InvalidKey => f.write_str("the API key was rejected"),
            Self::Forbidden { detail } => {
                write!(f, "the API key isn't allowed to do this: {detail}")
            }
            Self::TooLarge => f.write_str("the audio is larger than the provider accepts"),
            Self::RateLimited => f.write_str("too many requests, or the account is out of credit"),
            Self::Timeout => f.write_str("the request timed out"),
            Self::Network { detail } => write!(f, "couldn't reach the provider: {detail}"),
            Self::Server { status, detail } => {
                write!(f, "the provider had an error ({status}): {detail}")
            }
            Self::Rejected { status, detail } => {
                write!(f, "the provider refused the request ({status}): {detail}")
            }
            Self::BadResponse { detail } => write!(f, "unexpected response: {detail}"),
            Self::NotConfigured { detail } => write!(f, "the endpoint isn't set up: {detail}"),
            Self::Audio { detail } => write!(f, "couldn't encode the audio: {detail}"),
            Self::KeyStore { detail } => write!(f, "couldn't read the saved key: {detail}"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::ConsentRequired => f.write_str("confirm sending audio to this provider first"),
        }
    }
}

impl std::error::Error for CloudSttError {}

/// A failed online transcription, with the provider it was sent to.
#[derive(Debug)]
pub struct CloudFailure {
    pub provider: CloudProvider,
    pub error: CloudSttError,
}

impl fmt::Display for CloudFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.provider.display_name(), self.error)
    }
}

impl std::error::Error for CloudFailure {}

impl CloudFailure {
    /// The failure as an `anyhow::Error`, which [`notice_code`] can read back.
    pub fn wrap(provider: CloudProvider, error: CloudSttError) -> anyhow::Error {
        anyhow::Error::new(Self { provider, error })
    }
}

/// The notice for a failed transcription, when it failed online for a
/// reason the user can act on. Anything else keeps the caller's own code.
pub fn notice_code(error: &anyhow::Error) -> Option<NoticeCode> {
    let failure = error.downcast_ref::<CloudFailure>()?;
    match failure.error {
        CloudSttError::MissingKey | CloudSttError::ConsentRequired => {
            Some(NoticeCode::CloudKeyMissing)
        }
        CloudSttError::InvalidKey | CloudSttError::Forbidden { .. } => {
            Some(NoticeCode::CloudKeyInvalid)
        }
        CloudSttError::RateLimited => Some(NoticeCode::CloudRateLimited),
        CloudSttError::Network { .. } | CloudSttError::Timeout => {
            Some(NoticeCode::CloudUnreachable)
        }
        _ => None,
    }
}

/// A custom endpoint's API root: no trailing slash, and without the
/// transcription path if it was pasted whole.
pub fn normalize_base_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    url.strip_suffix("/audio/transcriptions")
        .unwrap_or(url)
        .to_string()
}

fn base_url(provider: CloudProvider, settings: &AppSettings) -> Result<String, CloudSttError> {
    if let Some(url) = provider.default_base_url() {
        return Ok(url.to_string());
    }
    let url = normalize_base_url(&settings.cloud_stt_custom_base_url);
    if url.is_empty() {
        return Err(CloudSttError::NotConfigured {
            detail: "no base URL".to_string(),
        });
    }
    match reqwest::Url::parse(&url) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => Ok(url),
        _ => Err(CloudSttError::NotConfigured {
            detail: "the base URL must start with http:// or https://".to_string(),
        }),
    }
}

/// Everything one online transcription is sent with.
pub struct CloudTarget {
    pub provider: CloudProvider,
    pub model: String,
    base_url: String,
    api_key: Option<String>,
}

impl fmt::Debug for CloudTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudTarget")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("has_key", &self.api_key.is_some())
            .finish()
    }
}

impl CloudTarget {
    /// Reads the key and endpoint for `model`, and checks the user agreed to
    /// send audio to its provider.
    pub fn resolve(
        app: &AppHandle,
        settings: &AppSettings,
        model: &CloudModelId,
    ) -> Result<Self, CloudSttError> {
        if !has_consented(settings, model.provider) {
            return Err(CloudSttError::ConsentRequired);
        }
        Self::for_provider(app, settings, model.provider, model.model.clone())
    }

    fn for_provider(
        app: &AppHandle,
        settings: &AppSettings,
        provider: CloudProvider,
        model: String,
    ) -> Result<Self, CloudSttError> {
        let base_url = base_url(provider, settings)?;
        let api_key = keys::get(app, provider)?;
        if api_key.is_none() && provider.key_required() {
            return Err(CloudSttError::MissingKey);
        }
        Ok(Self {
            provider,
            model,
            base_url,
            api_key,
        })
    }

    pub fn max_request_samples(&self) -> usize {
        self.provider.max_request_samples()
    }

    /// Transcribes one clip of 16 kHz mono audio. Blocks the calling thread
    /// (never an async worker: the request runs on a thread of its own), and
    /// returns early with [`CloudSttError::Cancelled`] once [`cancel_in_flight`]
    /// is called after `token` was taken.
    pub fn transcribe_blocking(
        &self,
        audio: &[f32],
        language: Option<&str>,
        vocabulary: &[String],
        token: CancelToken,
    ) -> Result<CloudTranscript, CloudSttError> {
        if token.is_cancelled() {
            return Err(CloudSttError::Cancelled);
        }
        if audio.len() > self.max_request_samples() {
            return Err(CloudSttError::TooLarge);
        }
        let wav = request::encode_wav(audio)?;
        let vocabulary: &[String] = if self.provider.supports_vocabulary() {
            vocabulary
        } else {
            &[]
        };
        let built = request::transcription_request(
            &RequestContext {
                provider: self.provider,
                model: &self.model,
                base_url: &self.base_url,
                api_key: self.api_key.as_deref(),
                language,
                vocabulary,
            },
            wav,
        )?;
        let timeout = request_timeout(audio.len());
        let provider = self.provider;
        debug!(
            "Sending {:.1}s of audio to {} ({})",
            audio.len() as f64 / RATE as f64,
            provider.display_name(),
            self.model
        );
        run_blocking(async move {
            let (status, body) = cancellable(send(built, timeout), token).await?;
            if !(200..300).contains(&status) {
                return Err(request::status_error(status, &body));
            }
            request::parse_transcript(provider, &body)
        })
    }

    /// A cheap request that only succeeds with a working key: the provider's
    /// model list, or a second of silence for a custom endpoint.
    pub async fn validate(&self) -> Result<(), CloudSttError> {
        let built = match request::validation_request(
            self.provider,
            &self.base_url,
            self.api_key.as_deref().unwrap_or_default(),
        ) {
            Some(built) => built,
            None => {
                let wav = request::encode_wav(&vec![0.0; RATE])?;
                request::transcription_request(
                    &RequestContext {
                        provider: self.provider,
                        model: &self.model,
                        base_url: &self.base_url,
                        api_key: self.api_key.as_deref(),
                        language: None,
                        vocabulary: &[],
                    },
                    wav,
                )?
            }
        };
        let (status, body) = send(built, Duration::from_secs(20)).await?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(request::status_error(status, &body))
        }
    }
}

/// Checks a dictation can start on the selected online model: it exists, its
/// provider is consented to and has its key. Reads the key once, so the
/// recording doesn't wait on the credential store later.
pub fn ready_for_dictation(app: &AppHandle, selected: &str) -> anyhow::Result<()> {
    let model = CloudModelId::parse(selected).ok_or_else(|| {
        anyhow::anyhow!("The selected online model '{selected}' isn't available; pick another")
    })?;
    let settings = crate::settings::get_settings(app);
    CloudTarget::resolve(app, &settings, &model)
        .map(drop)
        .map_err(|e| CloudFailure::wrap(model.provider, e))
}

/// Resolves the provider for a key test. A custom endpoint is tested with its
/// configured model.
pub fn test_target(
    app: &AppHandle,
    settings: &AppSettings,
    provider: CloudProvider,
) -> Result<CloudTarget, CloudSttError> {
    let model = match provider {
        CloudProvider::Custom => {
            let model = settings.cloud_stt_custom_model.trim().to_string();
            if model.is_empty() {
                return Err(CloudSttError::NotConfigured {
                    detail: "no model name".to_string(),
                });
            }
            model
        }
        _ => provider.catalog()[0].id.to_string(),
    };
    CloudTarget::for_provider(app, settings, provider, model)
}

/// Generous for a slow upload, and longer for longer audio.
fn request_timeout(samples: usize) -> Duration {
    let audio_secs = (samples / RATE) as u64;
    Duration::from_secs((30 + audio_secs / 2).min(360))
}

/// One client per route: direct for a server on this machine (a system proxy
/// would otherwise capture it), the system proxy for everything else.
fn client_for(url: &str) -> Result<&'static reqwest::Client, CloudSttError> {
    static PROXIED: OnceLock<reqwest::Client> = OnceLock::new();
    static DIRECT: OnceLock<reqwest::Client> = OnceLock::new();
    let direct = crate::llm_client::is_loopback(url);
    let cell = if direct { &DIRECT } else { &PROXIED };
    if let Some(client) = cell.get() {
        return Ok(client);
    }
    let mut builder = reqwest::Client::builder()
        .pool_idle_timeout(Duration::from_secs(30))
        .tcp_keepalive(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("Heed/", env!("CARGO_PKG_VERSION")));
    if direct {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|e| CloudSttError::Network {
        detail: e.to_string(),
    })?;
    Ok(cell.get_or_init(|| client))
}

fn transport_error(e: reqwest::Error) -> CloudSttError {
    if e.is_timeout() {
        CloudSttError::Timeout
    } else {
        // The URL can carry custom words (Deepgram keyterms); leave it out.
        CloudSttError::Network {
            detail: e.without_url().to_string(),
        }
    }
}

/// Sends the request; any HTTP status is a response, not an error.
async fn send(built: HttpRequest, timeout: Duration) -> Result<(u16, String), CloudSttError> {
    let client = client_for(&built.url)?;
    let mut builder = match built.method {
        Method::Get => client.get(&built.url),
        Method::Post => client.post(&built.url),
    }
    .timeout(timeout);
    for (name, value) in &built.headers {
        builder = builder.header(*name, value);
    }
    if let Some(body) = built.body {
        let (content_type, bytes) = body.into_parts();
        builder = builder
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(bytes);
    }
    let response = builder.send().await.map_err(transport_error)?;
    let status = response.status().as_u16();
    let body = response.text().await.map_err(transport_error)?;
    Ok((status, body))
}

/// Bumped by every user cancel; requests started before it give up.
static CANCEL_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Abandons every online request in flight.
pub fn cancel_in_flight() {
    CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// Marks when a transcription began; a cancel after that stops it.
#[derive(Clone, Copy, Debug)]
pub struct CancelToken(u64);

impl CancelToken {
    pub fn current() -> Self {
        Self(CANCEL_EPOCH.load(Ordering::Acquire))
    }

    pub fn is_cancelled(self) -> bool {
        CANCEL_EPOCH.load(Ordering::Acquire) != self.0
    }
}

async fn cancellable<T>(
    work: impl Future<Output = Result<T, CloudSttError>>,
    token: CancelToken,
) -> Result<T, CloudSttError> {
    let cancelled = async {
        while !token.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::select! {
        result = work => result,
        () = cancelled => Err(CloudSttError::Cancelled),
    }
}

/// Runs `work` to completion from synchronous code. A thread of its own
/// keeps this safe even when the caller is itself on an async worker.
fn run_blocking<T: Send + 'static>(
    work: impl Future<Output = Result<T, CloudSttError>> + Send + 'static,
) -> Result<T, CloudSttError> {
    std::thread::Builder::new()
        .name("cloud-stt".into())
        .spawn(move || tauri::async_runtime::block_on(work))
        .map_err(|e| CloudSttError::Network {
            detail: e.to_string(),
        })?
        .join()
        .unwrap_or_else(|_| {
            warn!("An online transcription request panicked");
            Err(CloudSttError::BadResponse {
                detail: "the request failed unexpectedly".to_string(),
            })
        })
}

pub fn has_consented(settings: &AppSettings, provider: CloudProvider) -> bool {
    settings
        .cloud_stt_consented
        .iter()
        .any(|p| p == provider.slug())
}

/// A provider is usable once it has a key (or, for a custom endpoint, a URL
/// and model name).
pub fn is_connected(app: &AppHandle, settings: &AppSettings, provider: CloudProvider) -> bool {
    match provider {
        CloudProvider::Custom => {
            base_url(provider, settings).is_ok()
                && !settings.cloud_stt_custom_model.trim().is_empty()
        }
        _ => keys::has(app, provider),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CloudModelInfo {
    /// `cloud:<provider>:<model>`, as stored in `selected_model`.
    pub id: String,
    pub provider: CloudProvider,
    pub model: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CloudProviderInfo {
    pub provider: CloudProvider,
    /// Has what it needs to transcribe.
    pub connected: bool,
    pub has_key: bool,
    pub key_required: bool,
    /// The user agreed to send audio to it.
    pub consented: bool,
    /// Custom words reach the model.
    pub supports_vocabulary: bool,
    pub models: Vec<CloudModelInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CloudSttOverview {
    pub providers: Vec<CloudProviderInfo>,
    pub key_storage: KeyStorage,
}

pub fn overview(app: &AppHandle, settings: &AppSettings) -> CloudSttOverview {
    let providers = CloudProvider::ALL
        .into_iter()
        .map(|provider| {
            let models = match provider {
                CloudProvider::Custom => {
                    let model = settings.cloud_stt_custom_model.trim();
                    (!model.is_empty())
                        .then(|| CloudModelId {
                            provider,
                            model: model.to_string(),
                        })
                        .into_iter()
                        .collect::<Vec<_>>()
                }
                _ => provider
                    .catalog()
                    .iter()
                    .map(|m| CloudModelId {
                        provider,
                        model: m.id.to_string(),
                    })
                    .collect(),
            };
            CloudProviderInfo {
                provider,
                connected: is_connected(app, settings, provider),
                has_key: keys::has(app, provider),
                key_required: provider.key_required(),
                consented: has_consented(settings, provider),
                supports_vocabulary: provider.supports_vocabulary(),
                models: models
                    .into_iter()
                    .map(|m| CloudModelInfo {
                        id: m.id(),
                        provider,
                        name: m.display_name(),
                        model: m.model,
                    })
                    .collect(),
            }
        })
        .collect();
    CloudSttOverview {
        providers,
        key_storage: keys::storage(),
    }
}

/// The language to request: the one the user picked, or their only spoken
/// language under Auto. As a bare ISO 639-1 code (`zh-Hans` becomes `zh`).
pub fn request_language(settings: &AppSettings) -> Option<String> {
    let chosen = match settings.selected_language.as_str() {
        "" | "auto" => match settings.spoken_languages.as_slice() {
            [only] => only.as_str(),
            _ => return None,
        },
        language => language,
    };
    let base = chosen.split(['-', '_']).next()?.trim().to_ascii_lowercase();
    (base.len() == 2).then_some(base)
}

/// Splits audio too long for one request into pieces that fit. Used only as
/// a backstop: callers cut at pauses first.
pub fn split_to_fit(audio: &[f32], max_samples: usize) -> Vec<&[f32]> {
    if audio.is_empty() {
        return Vec::new();
    }
    audio.chunks(max_samples.max(RATE)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    #[test]
    fn ids_round_trip() {
        let id = CloudModelId::parse("cloud:openai:gpt-4o-transcribe").unwrap();
        assert_eq!(id.provider, CloudProvider::OpenAi);
        assert_eq!(id.model, "gpt-4o-transcribe");
        assert_eq!(id.id(), "cloud:openai:gpt-4o-transcribe");
        assert_eq!(id.display_name(), "GPT-4o Transcribe");

        for provider in CloudProvider::ALL {
            for model in provider.catalog() {
                let id = format!("cloud:{}:{}", provider.slug(), model.id);
                assert_eq!(CloudModelId::parse(&id).map(|m| m.id()), Some(id));
            }
        }
    }

    #[test]
    fn ids_that_are_not_online_models_do_not_parse() {
        for id in [
            "",
            "whisper-large-v3-turbo",
            "cloud:",
            "cloud:openai",
            "cloud:openai:",
            "cloud:nope:whisper-1",
            "cloud:openai:not-a-model",
            "cloud:deepgram:whisper-1",
            "Cloud:openai:whisper-1",
        ] {
            assert_eq!(CloudModelId::parse(id), None, "{id}");
        }
        assert!(!is_cloud_id("whisper-large-v3-turbo"));
        assert!(is_cloud_id("cloud:anything"));
    }

    #[test]
    fn a_custom_endpoint_takes_any_model_name() {
        let id = CloudModelId::parse("cloud:custom:org/whisper:large").unwrap();
        assert_eq!(id.provider, CloudProvider::Custom);
        assert_eq!(id.model, "org/whisper:large");
        assert_eq!(id.display_name(), "org/whisper:large");
    }

    #[test]
    fn requests_stay_inside_provider_limits() {
        for provider in CloudProvider::ALL {
            let samples = provider.max_request_samples();
            assert!(request::wav_bytes(samples) <= provider.max_upload_bytes());
            assert!(samples <= MAX_REQUEST_SECONDS * RATE);
        }
        // 25 MB holds more than ten minutes of 16 kHz 16-bit audio, so the
        // duration cap is what binds for OpenAI.
        assert_eq!(
            CloudProvider::OpenAi.max_request_samples(),
            MAX_REQUEST_SECONDS * RATE
        );
    }

    #[test]
    fn long_audio_is_split_into_pieces_that_fit() {
        let audio = vec![0.0f32; 25 * RATE + 7];
        let pieces = split_to_fit(&audio, 10 * RATE);
        assert_eq!(pieces.len(), 3);
        assert!(pieces.iter().all(|p| p.len() <= 10 * RATE));
        assert_eq!(pieces.iter().map(|p| p.len()).sum::<usize>(), audio.len());
        assert!(split_to_fit(&[], 10).is_empty());
    }

    #[test]
    fn local_is_the_default_and_nothing_is_consented() {
        let settings = get_default_settings();
        assert!(!is_cloud_id(&settings.selected_model));
        assert!(settings.cloud_stt_consented.is_empty());
        assert!(settings.meetings_use_local_model);
        for provider in CloudProvider::ALL {
            assert!(!has_consented(&settings, provider));
        }
    }

    #[test]
    fn custom_base_urls_are_normalized() {
        assert_eq!(
            normalize_base_url(" http://localhost:8000/v1/ "),
            "http://localhost:8000/v1"
        );
        assert_eq!(
            normalize_base_url("https://x.test/v1/audio/transcriptions"),
            "https://x.test/v1"
        );
        let mut settings = get_default_settings();
        assert!(base_url(CloudProvider::Custom, &settings).is_err());
        settings.cloud_stt_custom_base_url = "ftp://x".into();
        assert!(base_url(CloudProvider::Custom, &settings).is_err());
        settings.cloud_stt_custom_base_url = "http://127.0.0.1:9000/v1/".into();
        assert_eq!(
            base_url(CloudProvider::Custom, &settings).unwrap(),
            "http://127.0.0.1:9000/v1"
        );
    }

    #[test]
    fn the_request_language_is_a_bare_iso_code() {
        let mut settings = get_default_settings();
        settings.selected_language = "auto".into();
        settings.spoken_languages = vec!["en".into(), "de".into()];
        assert_eq!(request_language(&settings), None);
        settings.spoken_languages = vec!["pt-BR".into()];
        assert_eq!(request_language(&settings).as_deref(), Some("pt"));
        settings.selected_language = "zh-Hans".into();
        assert_eq!(request_language(&settings).as_deref(), Some("zh"));
    }

    #[test]
    fn errors_map_to_notices() {
        let code = |error| notice_code(&CloudFailure::wrap(CloudProvider::Groq, error));
        assert_eq!(
            code(CloudSttError::InvalidKey),
            Some(NoticeCode::CloudKeyInvalid)
        );
        assert_eq!(
            code(CloudSttError::MissingKey),
            Some(NoticeCode::CloudKeyMissing)
        );
        assert_eq!(
            code(CloudSttError::RateLimited),
            Some(NoticeCode::CloudRateLimited)
        );
        assert_eq!(
            code(CloudSttError::Network {
                detail: "dns".into()
            }),
            Some(NoticeCode::CloudUnreachable)
        );
        assert_eq!(
            code(CloudSttError::Timeout),
            Some(NoticeCode::CloudUnreachable)
        );
        assert_eq!(code(CloudSttError::TooLarge), None);
        assert_eq!(notice_code(&anyhow::anyhow!("local failure")), None);

        let shown = CloudFailure::wrap(CloudProvider::Groq, CloudSttError::InvalidKey).to_string();
        assert_eq!(shown, "Groq: the API key was rejected");
    }

    #[test]
    fn transient_errors_are_retried_and_auth_errors_are_not() {
        assert!(CloudSttError::RateLimited.is_transient());
        assert!(CloudSttError::Timeout.is_transient());
        assert!(!CloudSttError::InvalidKey.is_transient());
        assert!(!CloudSttError::TooLarge.is_transient());
        assert!(!CloudSttError::Cancelled.is_transient());
    }

    /// One HTTP exchange against a socket on this machine: the real client,
    /// status mapping and parsing, with a canned response.
    fn serve_once(status: u16, body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let mut seen = Vec::new();
            // Read the headers and as much body as Content-Length says.
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&seen);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if seen.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        format!("http://{addr}/v1")
    }

    fn local_target(base_url: String) -> CloudTarget {
        CloudTarget {
            provider: CloudProvider::Custom,
            model: "whisper-1".into(),
            base_url,
            api_key: Some("sk-local".into()),
        }
    }

    #[test]
    fn a_transcription_round_trips_through_http() {
        let target = local_target(serve_once(200, r#"{"text":"hello world"}"#));
        let transcript = target
            .transcribe_blocking(
                &vec![0.1; RATE],
                Some("en"),
                &["Heed".into()],
                CancelToken::current(),
            )
            .unwrap();
        assert_eq!(transcript.text, "hello world");
    }

    #[test]
    fn http_failures_map_to_clear_errors() {
        let target = local_target(serve_once(401, r#"{"error":{"message":"bad key"}}"#));
        assert_eq!(
            target.transcribe_blocking(&vec![0.0; RATE], None, &[], CancelToken::current()),
            Err(CloudSttError::InvalidKey)
        );
        let target = local_target(serve_once(429, "{}"));
        assert_eq!(
            target.transcribe_blocking(&vec![0.0; RATE], None, &[], CancelToken::current()),
            Err(CloudSttError::RateLimited)
        );
        // Nothing listens on a closed port.
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let target = local_target(format!("http://{closed}/v1"));
        assert!(matches!(
            target.transcribe_blocking(&vec![0.0; RATE], None, &[], CancelToken::current()),
            Err(CloudSttError::Network { .. })
        ));
    }

    #[test]
    fn audio_over_the_limit_is_refused_before_upload() {
        let target = local_target("http://127.0.0.1:9/v1".into());
        let too_long = vec![0.0; target.max_request_samples() + 1];
        assert_eq!(
            target.transcribe_blocking(&too_long, None, &[], CancelToken::current()),
            Err(CloudSttError::TooLarge)
        );
    }
}
