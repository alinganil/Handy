//! heed-bot-server: Heed's meeting bot as a service. It answers the part of
//! Vexa's API that Heed uses, so Heed's Vexa client works against it by
//! pointing its URL here. See README.md for deployment.

mod api;
mod config;
mod runner;
mod store;
mod transcribe;

use anyhow::{Context, Result};
use log::{info, warn};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::task::TaskTracker;

use config::Config;
use runner::Running;
use store::Store;
use transcribe::Transcriber;

pub struct AppState {
    pub config: Config,
    pub store: Store,
    pub transcriber: Transcriber,
    /// Running bots by (platform, native meeting id).
    pub bots: Mutex<HashMap<(String, String), Running>>,
    pub tracker: TaskTracker,
    pub shutting_down: AtomicBool,
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let config = Config::from_env()?;

    std::fs::create_dir_all(&config.data_dir)
        .with_context(|| format!("Couldn't create {}", config.data_dir.display()))?;
    let store = Store::open(&config.data_dir.join("heed-bot.db"))?;
    let abandoned = store.fail_unfinished()?;
    if abandoned > 0 {
        warn!("{abandoned} meetings were unfinished when the server last stopped");
    }
    match heed_bot::browser::find() {
        Some(browser) => info!(
            "Bots will use {} at {}",
            browser.name,
            browser.executable.display()
        ),
        None if config.browser.is_none() => {
            warn!("No Chromium found; set HEED_BOT_BROWSER, or bots will fail to start")
        }
        None => {}
    }
    if config.transcribe.api_key.is_empty() {
        warn!("TRANSCRIBE_API_KEY is empty; fine for a local server, not for a hosted one");
    }

    let state = Arc::new(AppState {
        transcriber: Transcriber::new(config.transcribe.clone())?,
        store,
        bots: Mutex::new(HashMap::new()),
        tracker: TaskTracker::new(),
        shutting_down: AtomicBool::new(false),
        config,
    });

    let listener = tokio::net::TcpListener::bind(&state.config.bind)
        .await
        .with_context(|| format!("Couldn't listen on {}", state.config.bind))?;
    info!(
        "heed-bot-server on {} (up to {} bots, KEEP_AUDIO={})",
        state.config.bind, state.config.max_bots, state.config.keep_audio
    );

    let app = api::router(Arc::clone(&state));
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    // Every bot leaves its call and finishes its transcript before exit.
    state.shutting_down.store(true, Ordering::Release);
    let running = {
        let bots = state.bots.lock().unwrap();
        for bot in bots.values() {
            let _ = bot.stop.send(true);
        }
        bots.len()
    };
    if running > 0 {
        info!("Asked {running} bots to leave; waiting for their transcripts");
    }
    state.tracker.close();
    if tokio::time::timeout(state.config.shutdown_grace, state.tracker.wait())
        .await
        .is_err()
    {
        warn!("Some bots didn't finish within the shutdown grace period");
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("Shutting down");
}
