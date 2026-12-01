//! The subset of Vexa's API that Heed's Vexa client calls, with the same
//! paths, `X-API-Key` header and response shapes:
//!
//! - `POST /bots` `{platform?, native_meeting_id?, meeting_url?, bot_name?, passcode?}`
//! - `GET /transcripts/{platform}/{native_meeting_id}`
//! - `DELETE /bots/{platform}/{native_meeting_id}`
//! - `GET /bots/status`
//!
//! Errors are `{"detail": "..."}` with Vexa's status codes.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use heed_bot::{disclosure_message, BotOptions, MeetingTarget, Platform};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

use crate::runner::{self, Job, Running};
use crate::AppState;

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/bots", post(send_bot))
        .route("/bots/status", get(bots_status))
        .route("/bots/{platform}/{native_id}", delete(stop_bot))
        .route("/transcripts/{platform}/{native_id}", get(transcript))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_key,
        ));
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .merge(api)
        .with_state(state)
}

fn error(status: StatusCode, detail: impl Into<String>) -> Response {
    (status, Json(json!({ "detail": detail.into() }))).into_response()
}

/// Compares without stopping at the first difference, so response time
/// doesn't leak how much of a guessed key was right.
fn same_key(given: &[u8], expected: &[u8]) -> bool {
    given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

async fn require_key(State(state): State<Arc<AppState>>, request: Request, next: Next) -> Response {
    let given = request
        .headers()
        .get("x-api-key")
        .map(|v| v.as_bytes())
        .unwrap_or_default();
    if same_key(given, state.config.api_key.as_bytes()) {
        next.run(request).await
    } else {
        error(StatusCode::UNAUTHORIZED, "Invalid or missing X-API-Key")
    }
}

#[derive(Deserialize)]
struct SendBot {
    platform: Option<String>,
    native_meeting_id: Option<String>,
    meeting_url: Option<String>,
    bot_name: Option<String>,
    passcode: Option<String>,
}

fn target_of(request: &SendBot) -> Result<MeetingTarget, String> {
    if let Some(url) = request
        .meeting_url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
    {
        let mut target = MeetingTarget::from_link(url).map_err(|e| e.to_string())?;
        if target.passcode.is_none() {
            if let Some(passcode) = request.passcode.as_deref() {
                if let Some(with) =
                    MeetingTarget::from_parts(target.platform, &target.native_id, Some(passcode))
                {
                    target = with;
                }
            }
        }
        return Ok(target);
    }
    let platform = request
        .platform
        .as_deref()
        .and_then(Platform::parse)
        .ok_or("Send meeting_url, or platform and native_meeting_id")?;
    let native_id = request
        .native_meeting_id
        .as_deref()
        .ok_or("Send meeting_url, or platform and native_meeting_id")?;
    MeetingTarget::from_parts(platform, native_id, request.passcode.as_deref())
        .ok_or_else(|| format!("Can't join {platform} meeting {native_id:?} without its link"))
}

async fn send_bot(State(state): State<Arc<AppState>>, Json(request): Json<SendBot>) -> Response {
    if state.shutting_down.load(Ordering::Acquire) {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "The server is shutting down",
        );
    }
    let target = match target_of(&request) {
        Ok(target) => target,
        Err(detail) => return error(StatusCode::UNPROCESSABLE_ENTITY, detail),
    };
    let key = (
        target.platform.as_str().to_string(),
        target.native_id.clone(),
    );
    let bot_name = request
        .bot_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| n.chars().take(60).collect::<String>())
        .unwrap_or_else(|| state.config.bot_name.clone());

    let (stop, stop_rx) = watch::channel(false);
    let status = Arc::new(Mutex::new("requested".to_string()));
    let meeting_id = {
        let mut bots = state.bots.lock().unwrap();
        if bots.contains_key(&key) {
            return error(StatusCode::CONFLICT, "A bot is already in this meeting");
        }
        if bots.len() >= state.config.max_bots {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                format!("{} bots are already running", bots.len()),
            );
        }
        let id = match state
            .store
            .create(&key.0, &key.1, &target.join_url, &bot_name)
        {
            Ok(id) => id,
            Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };
        bots.insert(
            key.clone(),
            Running {
                meeting_id: id,
                status: Arc::clone(&status),
                stop,
            },
        );
        id
    };

    let options = BotOptions {
        disclosure: state
            .config
            .disclosure
            .then(|| disclosure_message(&bot_name)),
        name: bot_name,
        browser: state.config.browser.clone(),
        no_sandbox: state.config.no_sandbox,
        ..BotOptions::default()
    };
    let job = Job {
        key: key.clone(),
        meeting_id,
        target,
        options,
        status,
        stop: stop_rx,
    };
    state.tracker.spawn(runner::run(Arc::clone(&state), job));

    (
        StatusCode::CREATED,
        Json(json!({
            "id": meeting_id,
            "platform": key.0,
            "native_meeting_id": key.1,
            "status": "requested",
        })),
    )
        .into_response()
}

async fn stop_bot(
    State(state): State<Arc<AppState>>,
    Path((platform, native_id)): Path<(String, String)>,
) -> Response {
    let bots = state.bots.lock().unwrap();
    match bots.get(&(platform, native_id)) {
        Some(running) => {
            let _ = running.stop.send(true);
            (
                StatusCode::ACCEPTED,
                Json(json!({ "message": "The bot is leaving" })),
            )
                .into_response()
        }
        None => error(StatusCode::NOT_FOUND, "No bot is in this meeting"),
    }
}

async fn transcript(
    State(state): State<Arc<AppState>>,
    Path((platform, native_id)): Path<(String, String)>,
) -> Response {
    let meeting = match state.store.latest(&platform, &native_id) {
        Ok(Some(meeting)) => meeting,
        Ok(None) => return error(StatusCode::NOT_FOUND, "No bot has joined this meeting"),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let segments = match state.store.segments(meeting.id) {
        Ok(segments) => segments,
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let mut body: Value = json!(meeting);
    body["segments"] = json!(segments);
    Json(body).into_response()
}

async fn bots_status(State(state): State<Arc<AppState>>) -> Response {
    let running: Vec<Value> = state
        .bots
        .lock()
        .unwrap()
        .iter()
        .map(|((platform, native_id), bot)| {
            json!({
                "meeting_id": bot.meeting_id,
                "platform": platform,
                "native_meeting_id": native_id,
                "status": *bot.status.lock().unwrap(),
            })
        })
        .collect();
    Json(json!({
        "running_bots": running,
        "max_bots": state.config.max_bots,
        "server": "heed-bot",
        "version": env!("CARGO_PKG_VERSION"),
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_keys_whole() {
        assert!(same_key(b"abc", b"abc"));
        assert!(!same_key(b"abd", b"abc"));
        assert!(!same_key(b"ab", b"abc"));
        assert!(!same_key(b"", b"abc"));
    }

    #[test]
    fn reads_targets_as_vexa_clients_send_them() {
        let request = |platform: Option<&str>, id: Option<&str>, url: Option<&str>| SendBot {
            platform: platform.map(Into::into),
            native_meeting_id: id.map(Into::into),
            meeting_url: url.map(Into::into),
            bot_name: None,
            passcode: None,
        };
        // What Heed's client sends for a Meet link.
        let meet = target_of(&request(
            Some("google_meet"),
            Some("abc-defg-hij"),
            Some("https://meet.google.com/abc-defg-hij"),
        ))
        .unwrap();
        assert_eq!(meet.native_id, "abc-defg-hij");
        // A Teams link comes with only the platform.
        let teams = target_of(&request(
            Some("teams"),
            None,
            Some("https://teams.microsoft.com/meet/123456789012?p=abc"),
        ))
        .unwrap();
        assert_eq!(teams.native_id, "123456789012");
        // No link: built from the id.
        let zoom = target_of(&request(Some("zoom"), Some("812345678"), None)).unwrap();
        assert_eq!(zoom.join_url, "https://app.zoom.us/wc/join/812345678");
        assert!(target_of(&request(Some("teams"), Some("1"), None)).is_err());
        assert!(target_of(&request(None, None, Some("https://example.com"))).is_err());
    }
}
