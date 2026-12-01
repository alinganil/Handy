//! Heed's meeting bot: joins a Google Meet, Zoom or Teams call as a guest
//! in a Chromium browser driven over CDP, and streams the call's audio out
//! as 16 kHz mono PCM, with who is speaking when the page shows it.
//!
//! The same core runs inside Heed on the user's Mac and in
//! `heed-bot-server`, which speaks the subset of Vexa's API Heed uses.
//!
//! ```no_run
//! # async fn demo() -> anyhow::Result<()> {
//! use heed_bot::{Bot, BotOptions, MeetingTarget};
//! let target = MeetingTarget::from_link("https://meet.google.com/abc-defg-hij")?;
//! let mut bot = Bot::join(target, BotOptions::default()).await?;
//! while let Some(frame) = bot.audio.recv().await {
//!     // frame.samples: 16 kHz mono i16
//! #   let _ = frame;
//! }
//! let status = bot.finished().await;
//! # let _ = status;
//! # Ok(()) }
//! ```

mod bot;
pub mod browser;
pub mod chunker;
pub mod lifecycle;
pub mod pcm;
pub mod platforms;
pub mod speakers;
pub mod target;

pub use bot::{
    disclosure_message, Bot, BotHandle, BotOptions, Leaver, SelfTest, SpeakerChange, TileLabels,
};
pub use browser::InstalledBrowser;
pub use lifecycle::{BotStatus, EndReason, FailReason, Timeouts};
pub use pcm::{AudioFrame, SAMPLE_RATE};
pub use target::{LinkError, MeetingTarget, Platform};
