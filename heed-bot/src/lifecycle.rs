//! The bot's life in a call, as a pure state machine: what the page shows
//! and how long it has shown it go in, the bot's status comes out. Time is
//! passed in, so it tests without a browser or a clock.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Where the bot is in the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "reason", rename_all = "snake_case")]
pub enum BotStatus {
    /// Opening the meeting page and filling in the join form.
    Joining,
    /// Asked to join; waiting for someone in the call to let it in.
    WaitingRoom,
    /// In the call and capturing audio.
    Active,
    /// Left the call. The audio so far is complete.
    Ended(EndReason),
    /// Never got in, or the browser broke.
    Failed(FailReason),
}

impl BotStatus {
    pub fn is_finished(&self) -> bool {
        matches!(self, Self::Ended(_) | Self::Failed(_))
    }

    /// A short machine name, as the server's API reports it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Joining => "joining",
            Self::WaitingRoom => "awaiting_admission",
            Self::Active => "active",
            Self::Ended(_) => "completed",
            Self::Failed(_) => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// `leave()` was called.
    Stopped,
    /// Someone typed the stop phrase in the meeting chat.
    StoppedFromChat,
    /// A host removed the bot from the call.
    Removed,
    /// The host ended the meeting for everyone.
    MeetingEnded,
    /// Everyone else left and the bot was alone for the timeout.
    Alone,
}

impl EndReason {
    /// A participant, not the bot's owner, ended the bot's stay.
    pub fn by_participant(self) -> bool {
        matches!(self, Self::StoppedFromChat | Self::Removed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailReason {
    /// Someone in the call declined the request to join.
    NotAdmitted,
    /// Nobody let the bot in before the lobby timeout.
    LobbyTimeout,
    /// The join form never got the bot as far as the lobby or the call.
    JoinTimeout,
    /// The platform refuses guests here, such as a Meet that only lets in
    /// people from its organisation.
    GuestsBlocked,
    /// The link leads to no meeting, or to one that is already over.
    NoMeeting,
    /// Stopped before it got in.
    Cancelled,
    /// The browser couldn't start or crashed.
    Browser(String),
}

/// What the bot saw on the page, or was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// The page says the bot is waiting to be let in.
    InLobby,
    /// The page shows the call itself.
    InCall,
    /// The request to join was declined.
    Denied,
    /// The platform won't let a guest join this meeting.
    GuestsBlocked,
    /// The page says the bot was removed.
    Removed,
    /// The page says the meeting is over.
    MeetingEnded,
    /// The page says there's no such meeting.
    NotFound,
    /// How many people the call shows, the bot included, when the page says.
    Participants(usize),
    /// Someone typed the stop phrase in the chat.
    ChatStop,
    /// The owner asked the bot to leave.
    Stop,
    /// The browser or page broke.
    Crashed(String),
    /// Time passed; checks the timeouts.
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// From launch until the bot is in the lobby or the call.
    pub join: Duration,
    /// How long to wait in the lobby to be let in.
    pub lobby: Duration,
    /// How long to stay once nobody else is in the call.
    pub alone: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            join: Duration::from_secs(90),
            lobby: Duration::from_secs(10 * 60),
            alone: Duration::from_secs(2 * 60),
        }
    }
}

#[derive(Debug)]
pub struct Lifecycle {
    status: BotStatus,
    timeouts: Timeouts,
    /// When the current status began.
    since: Instant,
    /// When the bot found itself the only one in the call.
    alone_since: Option<Instant>,
}

impl Lifecycle {
    pub fn new(timeouts: Timeouts, now: Instant) -> Self {
        Self {
            status: BotStatus::Joining,
            timeouts,
            since: now,
            alone_since: None,
        }
    }

    pub fn status(&self) -> &BotStatus {
        &self.status
    }

    /// Applies `signal`. Returns the new status when it changed.
    pub fn on(&mut self, signal: Signal, now: Instant) -> Option<BotStatus> {
        use BotStatus::*;
        use Signal as S;
        let next = match (&self.status, signal) {
            (Ended(_) | Failed(_), _) => None,

            (_, S::Crashed(error)) => Some(match self.status {
                Active => Ended(EndReason::MeetingEnded),
                _ => Failed(FailReason::Browser(error)),
            }),
            (Active, S::Stop) => Some(Ended(EndReason::Stopped)),
            (_, S::Stop) => Some(Failed(FailReason::Cancelled)),
            (Active, S::ChatStop) => Some(Ended(EndReason::StoppedFromChat)),
            (Active, S::Removed) => Some(Ended(EndReason::Removed)),
            (Active, S::MeetingEnded) => Some(Ended(EndReason::MeetingEnded)),
            (_, S::Denied | S::Removed) => Some(Failed(FailReason::NotAdmitted)),
            (_, S::GuestsBlocked) => Some(Failed(FailReason::GuestsBlocked)),
            (_, S::NotFound | S::MeetingEnded) => Some(Failed(FailReason::NoMeeting)),
            (Joining, S::InLobby) => Some(WaitingRoom),
            (Joining | WaitingRoom, S::InCall) => Some(Active),

            (Active, S::Participants(count)) => {
                if count > 1 {
                    self.alone_since = None;
                } else if self.alone_since.is_none() {
                    self.alone_since = Some(now);
                }
                self.timed_out(now)
            }
            (_, S::Tick) => self.timed_out(now),
            _ => None,
        };
        let next = next?;
        if next == self.status {
            return None;
        }
        self.status = next.clone();
        self.since = now;
        self.alone_since = None;
        Some(next)
    }

    fn timed_out(&self, now: Instant) -> Option<BotStatus> {
        let waited = now.saturating_duration_since(self.since);
        match self.status {
            BotStatus::Joining if waited >= self.timeouts.join => {
                Some(BotStatus::Failed(FailReason::JoinTimeout))
            }
            BotStatus::WaitingRoom if waited >= self.timeouts.lobby => {
                Some(BotStatus::Failed(FailReason::LobbyTimeout))
            }
            BotStatus::Active => self
                .alone_since
                .filter(|since| now.saturating_duration_since(*since) >= self.timeouts.alone)
                .map(|_| BotStatus::Ended(EndReason::Alone)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Signal::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn machine() -> (Lifecycle, Instant) {
        let now = Instant::now();
        let timeouts = Timeouts {
            join: secs(60),
            lobby: secs(300),
            alone: secs(120),
        };
        (Lifecycle::new(timeouts, now), now)
    }

    #[test]
    fn joins_through_the_lobby() {
        let (mut bot, t) = machine();
        assert_eq!(bot.on(InLobby, t), Some(BotStatus::WaitingRoom));
        assert_eq!(bot.on(InLobby, t + secs(1)), None);
        assert_eq!(bot.on(InCall, t + secs(30)), Some(BotStatus::Active));
        assert_eq!(
            bot.on(Stop, t + secs(40)),
            Some(BotStatus::Ended(EndReason::Stopped))
        );
        // Finished is final.
        assert_eq!(bot.on(InCall, t + secs(50)), None);
    }

    #[test]
    fn walks_straight_in_when_the_meeting_is_open() {
        let (mut bot, t) = machine();
        assert_eq!(bot.on(InCall, t), Some(BotStatus::Active));
    }

    #[test]
    fn gives_up_on_the_form_and_the_lobby() {
        let (mut bot, t) = machine();
        assert_eq!(bot.on(Tick, t + secs(59)), None);
        assert_eq!(
            bot.on(Tick, t + secs(60)),
            Some(BotStatus::Failed(FailReason::JoinTimeout))
        );

        let (mut bot, t) = machine();
        bot.on(InLobby, t + secs(50));
        // The lobby's clock starts when the bot reaches it.
        assert_eq!(bot.on(Tick, t + secs(120)), None);
        assert_eq!(
            bot.on(Tick, t + secs(350)),
            Some(BotStatus::Failed(FailReason::LobbyTimeout))
        );
    }

    #[test]
    fn a_declined_request_fails() {
        let (mut bot, t) = machine();
        bot.on(InLobby, t);
        assert_eq!(
            bot.on(Denied, t),
            Some(BotStatus::Failed(FailReason::NotAdmitted))
        );

        let (mut bot, t) = machine();
        assert_eq!(
            bot.on(GuestsBlocked, t),
            Some(BotStatus::Failed(FailReason::GuestsBlocked))
        );

        let (mut bot, t) = machine();
        assert_eq!(
            bot.on(NotFound, t),
            Some(BotStatus::Failed(FailReason::NoMeeting))
        );
        // Over before the bot got in: nothing to join.
        let (mut bot, t) = machine();
        bot.on(InLobby, t);
        assert_eq!(
            bot.on(MeetingEnded, t),
            Some(BotStatus::Failed(FailReason::NoMeeting))
        );
    }

    #[test]
    fn leaves_after_being_alone_for_the_timeout() {
        let (mut bot, t) = machine();
        bot.on(InCall, t);
        assert_eq!(bot.on(Participants(3), t + secs(10)), None);
        assert_eq!(bot.on(Participants(1), t + secs(20)), None);
        assert_eq!(bot.on(Tick, t + secs(100)), None);
        // Someone came back: the clock restarts.
        assert_eq!(bot.on(Participants(2), t + secs(110)), None);
        assert_eq!(bot.on(Participants(1), t + secs(130)), None);
        assert_eq!(bot.on(Tick, t + secs(240)), None);
        assert_eq!(
            bot.on(Participants(1), t + secs(250)),
            Some(BotStatus::Ended(EndReason::Alone))
        );
    }

    #[test]
    fn participants_can_end_the_bots_stay() {
        let (mut bot, t) = machine();
        bot.on(InCall, t);
        let ended = bot.on(ChatStop, t).unwrap();
        assert_eq!(ended, BotStatus::Ended(EndReason::StoppedFromChat));
        assert!(EndReason::StoppedFromChat.by_participant());

        let (mut bot, t) = machine();
        bot.on(InCall, t);
        assert_eq!(
            bot.on(Removed, t),
            Some(BotStatus::Ended(EndReason::Removed))
        );
        assert!(!EndReason::Alone.by_participant());
    }

    #[test]
    fn a_crash_ends_a_call_but_fails_a_join() {
        let (mut bot, t) = machine();
        bot.on(InCall, t);
        assert_eq!(
            bot.on(Crashed("gone".into()), t),
            Some(BotStatus::Ended(EndReason::MeetingEnded))
        );

        let (mut bot, t) = machine();
        assert_eq!(
            bot.on(Crashed("gone".into()), t),
            Some(BotStatus::Failed(FailReason::Browser("gone".into())))
        );
        let (mut bot, t) = machine();
        assert_eq!(
            bot.on(Stop, t),
            Some(BotStatus::Failed(FailReason::Cancelled))
        );
    }
}
