//! Tests that drive a real browser. They need Chrome or Chromium (set
//! `HEED_BOT_BROWSER` to its executable if it isn't found) and a network,
//! so they only run when asked:
//!
//! ```sh
//! cargo test --test browser -- --ignored --nocapture
//! ```

use heed_bot::{Bot, BotOptions, BotStatus, MeetingTarget};
use std::time::Duration;

/// The capture path end to end: injected agent, AudioWorklet, CDP binding,
/// PCM framing. A 440 Hz tone played into the page must come back as 440 Hz.
#[tokio::test]
#[ignore = "starts a browser and loads a public page"]
async fn audio_comes_back_through_the_binding() {
    let _ = env_logger::builder().is_test(true).try_init();
    let url = std::env::var("HEED_BOT_TEST_PAGE").unwrap_or_else(|_| "https://example.com".into());
    let report = Bot::self_test(&url, BotOptions::default()).await.unwrap();
    println!("{report:#?}");
    assert!(report.frames >= 20, "only {} frames", report.frames);
    assert!(report.rms > 0.1, "too quiet: {}", report.rms);
    assert!(
        (report.frequency_hz - 440.0).abs() < 15.0,
        "{} Hz",
        report.frequency_hz
    );
    assert_eq!(report.media, vec!["audio", "video 1280"]);
}

/// Joins the meeting in `HEED_BOT_TEST_MEETING` and stays until let in, or
/// for two minutes. Watch with `HEED_BOT_HEADFUL=1`.
#[tokio::test]
#[ignore = "joins a real meeting"]
async fn joins_a_meeting() {
    let Ok(link) = std::env::var("HEED_BOT_TEST_MEETING") else {
        eprintln!("Set HEED_BOT_TEST_MEETING to a meeting link");
        return;
    };
    let target = MeetingTarget::from_link(&link).unwrap();
    let options = BotOptions {
        headless: std::env::var_os("HEED_BOT_HEADFUL").is_none(),
        disclosure: Some(heed_bot::disclosure_message("Heed Notetaker")),
        ..BotOptions::default()
    };
    let mut bot = Bot::join(target, options).await.unwrap();
    let mut status = bot.status_changes();
    let mut frames = 0usize;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            Some(_) = bot.audio.recv() => frames += 1,
            Some(change) = bot.speakers.recv() => println!("speaker: {change:?}"),
            changed = status.changed() => {
                if changed.is_err() { break; }
                let now = status.borrow().clone();
                println!("status: {now:?}");
                if now.is_finished() { break; }
            }
        }
    }
    println!("{frames} audio frames");
    bot.leave();
    let last = bot.finished().await;
    println!("finished: {last:?}");
    assert!(!matches!(
        last,
        BotStatus::Failed(heed_bot::FailReason::Browser(_))
    ));
}
