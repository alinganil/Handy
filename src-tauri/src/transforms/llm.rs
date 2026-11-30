//! Sends a transform to the post-processing provider the user configured.

use super::prompt::Prompt;
use crate::settings::{
    AppSettings, PostProcessApiFormat, PostProcessProvider, APPLE_INTELLIGENCE_PROVIDER_ID,
};
use std::time::Duration;

/// Deadline for one transform request, retries included.
const TIMEOUT: Duration = Duration::from_secs(60);

/// A provider with a model chosen: enough to send a request.
#[derive(Clone)]
pub struct Llm {
    provider: PostProcessProvider,
    model: String,
    api_key: String,
}

/// The active provider, or `None` when none is set up.
pub fn resolve(settings: &AppSettings) -> Option<Llm> {
    let provider = settings.active_post_process_provider()?.clone();
    let model = settings
        .post_process_models
        .get(&provider.id)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())?;
    let api_key = settings
        .post_process_api_keys
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();
    Some(Llm {
        provider,
        model,
        api_key,
    })
}

/// The model's reply. Errors never include the prompt or the reply.
pub async fn complete(llm: &Llm, prompt: &Prompt) -> Result<String, String> {
    match tokio::time::timeout(TIMEOUT, send(llm, prompt)).await {
        Ok(Ok(Some(reply))) => Ok(reply),
        Ok(Ok(None)) => Err("the provider returned no content".into()),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(format!("no reply within {}s", TIMEOUT.as_secs())),
    }
}

async fn send(llm: &Llm, prompt: &Prompt) -> Result<Option<String>, String> {
    let provider = &llm.provider;
    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        return apple_intelligence(llm, prompt);
    }

    if provider.api_format == PostProcessApiFormat::Anthropic {
        // The Anthropic path takes one message.
        let combined = format!("{}\n\n{}", prompt.system, prompt.user);
        return crate::llm_client::send_chat_completion(
            provider,
            llm.api_key.clone(),
            &llm.model,
            combined,
            false,
        )
        .await;
    }

    let disable_reasoning = matches!(provider.id.as_str(), "custom" | "openrouter");
    crate::llm_client::send_chat_completion_with_schema(
        provider,
        llm.api_key.clone(),
        &llm.model,
        prompt.user.clone(),
        Some(prompt.system.clone()),
        None,
        disable_reasoning,
    )
    .await
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn apple_intelligence(llm: &Llm, prompt: &Prompt) -> Result<Option<String>, String> {
    if !crate::apple_intelligence::check_apple_intelligence_availability() {
        return Err("Apple Intelligence is not available on this Mac".into());
    }
    let token_limit = llm.model.trim().parse::<i32>().unwrap_or(0);
    crate::apple_intelligence::process_text_with_system_prompt(
        &prompt.system,
        &prompt.user,
        token_limit,
    )
    .map(|reply| Some(reply).filter(|r| !r.trim().is_empty()))
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn apple_intelligence(_llm: &Llm, _prompt: &Prompt) -> Result<Option<String>, String> {
    Err("Apple Intelligence is only available on Apple silicon Macs".into())
}
