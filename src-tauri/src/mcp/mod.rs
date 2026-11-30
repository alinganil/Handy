//! An MCP server (Streamable HTTP, `POST /mcp`) that lets AI agents read the
//! user's meetings, transcripts and tasks. Off by default; every request
//! needs the bearer token from settings.

mod tools;

use std::convert::Infallible;
use std::fmt::Display;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use base64::Engine;
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use hyper::body::{Body, Bytes};
use hyper::header::{HeaderMap, HeaderValue, AUTHORIZATION, ORIGIN, WWW_AUTHENTICATE};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use log::{error, info, warn};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

use crate::settings::{get_settings, write_settings, AppSettings};
use tools::{AppLibrary, HeedMcp, Library};

pub const DEFAULT_PORT: u16 = 47180;
const PATH: &str = "/mcp";
const MAX_BODY_BYTES: usize = 1024 * 1024;

type HttpResponse = Response<BoxBody<Bytes, Infallible>>;

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct McpStatus {
    pub enabled: bool,
    pub running: bool,
    /// The local address clients connect to.
    pub url: String,
    pub token: String,
    pub port: u16,
    pub bind_all: bool,
    /// Why the server isn't running, e.g. the port is taken.
    pub error: Option<String>,
}

struct Running {
    addr: SocketAddr,
    cancel: CancellationToken,
    task: tauri::async_runtime::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    error: Option<String>,
}

/// The server's lifecycle. The token is shared with the running server, so
/// a new one takes effect on the next request.
#[derive(Default)]
pub struct McpServer {
    state: tokio::sync::Mutex<State>,
    token: Arc<RwLock<String>>,
}

fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

fn bind_addr(settings: &AppSettings) -> SocketAddr {
    let ip = if settings.mcp_bind_all {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    SocketAddr::from((ip, settings.mcp_port))
}

fn local_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}{PATH}")
}

impl McpServer {
    /// Starts, stops or restarts the server to match the settings.
    async fn apply(&self, app: &AppHandle) {
        let mut state = self.state.lock().await;
        let mut settings = get_settings(app);

        if settings.mcp_enabled && settings.mcp_token.is_empty() {
            match new_token() {
                Ok(token) => {
                    settings.mcp_token = token.into();
                    write_settings(app, settings.clone());
                }
                Err(e) => {
                    error!("Couldn't generate an MCP token: {e}");
                    state.error = Some(e);
                    return;
                }
            }
        }
        *self.token.write().unwrap() = settings.mcp_token.to_string();

        let wanted = settings.mcp_enabled.then(|| bind_addr(&settings));
        if state.running.as_ref().map(|r| r.addr) == wanted {
            return;
        }
        if let Some(running) = state.running.take() {
            running.cancel.cancel();
            // The port is free again once the accept loop has dropped it.
            let _ = running.task.await;
            info!("MCP server stopped");
        }
        state.error = None;
        let Some(addr) = wanted else {
            return;
        };

        let listener = match std::net::TcpListener::bind(addr)
            .and_then(|l| l.set_nonblocking(true).map(|_| l))
            .and_then(tokio::net::TcpListener::from_std)
        {
            Ok(listener) => listener,
            Err(e) => {
                warn!("MCP server couldn't listen on {addr}: {e}");
                state.error = Some(e.to_string());
                return;
            }
        };

        let gate = Arc::new(Gate::new(
            Arc::new(AppLibrary(app.clone())),
            Arc::clone(&self.token),
            !settings.mcp_bind_all,
        ));
        let cancel = CancellationToken::new();
        let task = tauri::async_runtime::spawn(serve(listener, gate, cancel.clone()));
        info!("MCP server listening on {addr}");
        state.running = Some(Running { addr, cancel, task });
    }

    async fn status(&self, app: &AppHandle) -> McpStatus {
        let state = self.state.lock().await;
        let settings = get_settings(app);
        McpStatus {
            enabled: settings.mcp_enabled,
            running: state.running.is_some(),
            url: local_url(settings.mcp_port),
            token: settings.mcp_token.to_string(),
            port: settings.mcp_port,
            bind_all: settings.mcp_bind_all,
            error: state.error.clone(),
        }
    }
}

/// Starts the server at launch if it's enabled.
pub fn init(app: &AppHandle) {
    app.manage(McpServer::default());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        app.state::<McpServer>().apply(&app).await;
    });
}

async fn serve<L: Library>(
    listener: tokio::net::TcpListener,
    gate: Arc<Gate<L>>,
    cancel: CancellationToken,
) {
    loop {
        let stream = tokio::select! {
            _ = cancel.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(e) => {
                    warn!("MCP server accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let gate = Arc::clone(&gate);
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |req| {
                let gate = Arc::clone(&gate);
                async move { Ok::<_, Infallible>(gate.handle(req).await) }
            });
            let conn = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service);
            tokio::select! {
                _ = conn => {}
                _ = cancel.cancelled() => {}
            }
        });
    }
}

/// Checks each request before rmcp sees it.
struct Gate<L: Library> {
    service: StreamableHttpService<HeedMcp<L>, LocalSessionManager>,
    token: Arc<RwLock<String>>,
    local_only: bool,
}

impl<L: Library> Gate<L> {
    fn new(library: Arc<L>, token: Arc<RwLock<String>>, local_only: bool) -> Self {
        let mut config = StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_sse_keep_alive(None)
            .with_max_request_body_bytes(MAX_BODY_BYTES);
        if !local_only {
            // Reached by LAN/Tailscale address or through a proxy; the bearer
            // token is the guard there.
            config = config.disable_allowed_hosts();
        }
        let service = StreamableHttpService::new(
            move || Ok(HeedMcp::new(Arc::clone(&library))),
            Default::default(),
            config,
        );
        Self {
            service,
            token,
            local_only,
        }
    }

    async fn handle<B>(&self, req: Request<B>) -> HttpResponse
    where
        B: Body + Send + 'static,
        B::Error: Display,
        B::Data: Send + 'static,
    {
        if self.local_only && !origin_is_local(req.headers()) {
            return plain(StatusCode::FORBIDDEN, "Origin not allowed");
        }
        if !authorized(req.headers(), &self.token.read().unwrap()) {
            let mut response = plain(StatusCode::UNAUTHORIZED, "Unauthorized");
            response
                .headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            return response;
        }
        if req.uri().path() != PATH {
            return plain(StatusCode::NOT_FOUND, "Not found");
        }
        self.service.handle(req).await
    }
}

fn plain(status: StatusCode, body: &'static str) -> HttpResponse {
    let mut response = Response::new(Full::new(Bytes::from_static(body.as_bytes())).boxed());
    *response.status_mut() = status;
    response
}

/// Browsers send `Origin`; a page on another site must not reach a server
/// bound to this machine (DNS rebinding). Non-browser clients send none.
fn origin_is_local(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let Some(url) = origin
        .to_str()
        .ok()
        .and_then(|o| reqwest::Url::parse(o).ok())
    else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && matches!(
            url.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
        )
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let Some(value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some((scheme, presented)) = value.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer")
        && bool::from(presented.trim().as_bytes().ct_eq(token.as_bytes()))
}

async fn update(
    app: &AppHandle,
    change: impl FnOnce(&mut AppSettings) -> Result<(), String>,
) -> Result<McpStatus, String> {
    let mut settings = get_settings(app);
    change(&mut settings)?;
    write_settings(app, settings);
    let server = app.state::<McpServer>();
    server.apply(app).await;
    Ok(server.status(app).await)
}

#[tauri::command]
#[specta::specta]
pub async fn get_mcp_status(app: AppHandle) -> McpStatus {
    app.state::<McpServer>().status(&app).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_mcp_enabled(app: AppHandle, enabled: bool) -> Result<McpStatus, String> {
    update(&app, |s| {
        s.mcp_enabled = enabled;
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_mcp_port(app: AppHandle, port: u16) -> Result<McpStatus, String> {
    update(&app, |s| {
        if port == 0 {
            return Err("Port must be between 1 and 65535".into());
        }
        s.mcp_port = port;
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_mcp_bind_all(app: AppHandle, bind_all: bool) -> Result<McpStatus, String> {
    update(&app, |s| {
        s.mcp_bind_all = bind_all;
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn regenerate_mcp_token(app: AppHandle) -> Result<McpStatus, String> {
    let token = new_token()?;
    update(&app, |s| {
        s.mcp_token = token.into();
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::tools::tests::TestLibrary;
    use super::*;
    use serde_json::{json, Value};

    const TOKEN: &str = "test-token-0123456789";

    fn new_gate(local_only: bool) -> (Gate<TestLibrary>, Arc<TestLibrary>) {
        let library = Arc::new(TestLibrary::new());
        let gate = Gate::new(
            Arc::clone(&library),
            Arc::new(RwLock::new(TOKEN.to_string())),
            local_only,
        );
        (gate, library)
    }

    fn request(body: Value, token: Option<&str>, origin: Option<&str>) -> Request<Full<Bytes>> {
        let mut builder = Request::post(format!("http://127.0.0.1:{DEFAULT_PORT}{PATH}"))
            .header("host", format!("127.0.0.1:{DEFAULT_PORT}"))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18");
        if let Some(token) = token {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(origin) = origin {
            builder = builder.header(ORIGIN, origin);
        }
        builder
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    }

    fn rpc(method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
    }

    async fn call(gate: &Gate<TestLibrary>, body: Value) -> Value {
        let response = gate.handle(request(body, Some(TOKEN), None)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn tool_text(response: &Value) -> Value {
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    #[tokio::test]
    async fn requests_need_the_right_token() {
        let (gate, _) = new_gate(true);
        let list = rpc("tools/list", json!({}));
        for token in [None, Some("wrong"), Some("")] {
            let response = gate.handle(request(list.clone(), token, None)).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()[WWW_AUTHENTICATE], "Bearer");
        }
        let response = gate.handle(request(list, Some(TOKEN), None)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn serves_over_tcp() {
        let (gate, _) = new_gate(true);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}{PATH}", listener.local_addr().unwrap());
        let cancel = CancellationToken::new();
        let server = tokio::spawn(serve(listener, Arc::new(gate), cancel.clone()));

        let client = reqwest::Client::new();
        let post = |token: &str| {
            client
                .post(&url)
                .bearer_auth(token)
                .header("accept", "application/json, text/event-stream")
                .json(&rpc("tools/list", json!({})))
                .send()
        };
        assert_eq!(post("wrong").await.unwrap().status(), 401);
        let response: Value = post(TOKEN).await.unwrap().json().await.unwrap();
        assert_eq!(response["result"]["tools"].as_array().unwrap().len(), 7);

        cancel.cancel();
        server.await.unwrap();
        assert!(post(TOKEN).await.is_err(), "stopped server still answers");
    }

    #[test]
    fn authorization_header_is_checked_exactly() {
        let headers = |value: &str| {
            let mut h = HeaderMap::new();
            h.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
            h
        };
        assert!(authorized(&headers("Bearer abc"), "abc"));
        assert!(authorized(&headers("bearer abc"), "abc"));
        assert!(!authorized(&headers("Bearer abcd"), "abc"));
        assert!(!authorized(&headers("Basic abc"), "abc"));
        assert!(!authorized(&headers("abc"), "abc"));
        assert!(!authorized(&headers("Bearer "), ""));
        assert!(!authorized(&HeaderMap::new(), "abc"));
    }

    #[tokio::test]
    async fn foreign_origins_are_rejected_on_localhost() {
        let (gate, _) = new_gate(true);
        let list = rpc("tools/list", json!({}));
        for origin in [
            "https://evil.example",
            "http://localhost.evil.example",
            "null",
        ] {
            let response = gate
                .handle(request(list.clone(), Some(TOKEN), Some(origin)))
                .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}");
        }
        for origin in [
            "http://localhost:3000",
            "http://127.0.0.1",
            "http://[::1]:8080",
        ] {
            let response = gate
                .handle(request(list.clone(), Some(TOKEN), Some(origin)))
                .await;
            assert_eq!(response.status(), StatusCode::OK, "{origin}");
        }

        let (open_gate, _) = new_gate(false);
        let response = open_gate
            .handle(request(list, Some(TOKEN), Some("https://evil.example")))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn other_paths_are_not_found() {
        let (gate, _) = new_gate(true);
        let mut req = request(rpc("tools/list", json!({})), Some(TOKEN), None);
        *req.uri_mut() = "/other".parse().unwrap();
        assert_eq!(gate.handle(req).await.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn oversized_bodies_are_refused() {
        let (gate, _) = new_gate(true);
        let big = rpc(
            "tools/call",
            json!({ "name": "search", "arguments": { "query": "x".repeat(MAX_BODY_BYTES) } }),
        );
        let response = gate.handle(request(big, Some(TOKEN), None)).await;
        assert!(response.status().is_client_error(), "{}", response.status());
    }

    #[tokio::test]
    async fn initialize_and_list_tools() {
        let (gate, _) = new_gate(true);
        let init = call(
            &gate,
            rpc(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" },
                }),
            ),
        )
        .await;
        assert_eq!(init["result"]["serverInfo"]["name"], "heed");
        assert!(init["result"]["capabilities"]["tools"].is_object());

        let list = call(&gate, rpc("tools/list", json!({}))).await;
        let names: Vec<_> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            [
                "list_meetings",
                "get_meeting",
                "search",
                "list_tasks",
                "add_task",
                "complete_task",
                "get_dictation_stats",
            ]
        );
    }

    #[tokio::test]
    async fn tools_read_and_update_meetings() {
        let (gate, library) = new_gate(true);
        let id = library
            .store
            .create_bot("Roadmap sync", 1_700_000_000, "zoom", "1")
            .unwrap();
        library
            .store
            .set_transcript(id, "Priya: the Q3 budget is approved.")
            .unwrap();
        let task = library.store.add_task(id, "Send the deck").unwrap();

        let tool = |name: &str, arguments: Value| {
            rpc(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
        };

        let meetings = tool_text(&call(&gate, tool("list_meetings", json!({}))).await);
        assert_eq!(meetings[0]["id"], id);
        assert_eq!(meetings[0]["title"], "Roadmap sync");

        let meeting = tool_text(&call(&gate, tool("get_meeting", json!({ "id": id }))).await);
        assert_eq!(meeting["transcript"], "Priya: the Q3 budget is approved.");
        assert_eq!(meeting["tasks"][0]["text"], "Send the deck");

        let hits = tool_text(&call(&gate, tool("search", json!({ "query": "BUDGET" }))).await);
        assert_eq!(hits[0]["meeting_id"], id);
        assert_eq!(hits[0]["field"], "transcript");

        let added = tool_text(
            &call(
                &gate,
                tool("add_task", json!({ "meeting_id": id, "text": "Book room" })),
            )
            .await,
        );
        assert_eq!(added["text"], "Book room");

        call(
            &gate,
            tool("complete_task", json!({ "task_id": task.id, "done": true })),
        )
        .await;
        let open = tool_text(&call(&gate, tool("list_tasks", json!({}))).await);
        let open: Vec<_> = open
            .as_array()
            .unwrap()
            .iter()
            .map(|t| &t["text"])
            .collect();
        assert_eq!(open, [&json!("Book room")]);

        let missing = call(&gate, tool("get_meeting", json!({ "id": 999 }))).await;
        assert_eq!(missing["result"]["isError"], true);

        let stats = tool_text(&call(&gate, tool("get_dictation_stats", json!({}))).await);
        assert_eq!(stats["total_words"], 1200);
    }
}
