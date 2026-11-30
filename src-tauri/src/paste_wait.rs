//! Pending paste: a finished dictation waits here when nothing that takes text
//! has focus, and pastes once something does.
//!
//! The slot holds at most one dictation. A watcher thread polls focus and
//! either pastes it, copies it to the clipboard when the wait runs out, or
//! drops it when the user cancels, starts a new recording, or pastes it with
//! "Paste last transcript". The dictation is already in history either way.

use crate::actions::{self, PasteJob};
use crate::focus::{self, Editability};
use crate::settings::get_settings;
use crate::shortcut;
use crate::tray::{set_tray_state, TrayIconState};
use log::{debug, error};
use once_cell::sync::Lazy;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// How often the watcher checks focus.
const POLL_INTERVAL: Duration = Duration::from_millis(150);

/// Where focus is now.
pub trait FocusSource {
    fn editability(&self) -> Editability;
}

/// Time, so tests can run a wait without sleeping through it.
pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

/// What happens to a dictation when its wait ends.
pub trait Delivery<C> {
    /// Something that takes text has focus.
    fn paste(&self, text: String, context: C);
    /// The wait ran out with nowhere to paste.
    fn expire(&self, text: String, context: C);
}

struct Pending<C> {
    id: u64,
    text: String,
    context: C,
    session: u64,
    deadline: Instant,
}

/// What one poll decided.
#[derive(Debug, PartialEq, Eq)]
pub enum Step<C> {
    Wait,
    Paste(String, C),
    Expire(String, C),
    /// Cancelled, taken, or replaced by a new session.
    Gone,
}

/// Holds at most one pending dictation.
pub struct Slot<C> {
    pending: Mutex<Option<Pending<C>>>,
    next_id: AtomicU64,
}

impl<C> Default for Slot<C> {
    fn default() -> Self {
        Self {
            pending: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }
}

impl<C> Slot<C> {
    fn lock(&self) -> MutexGuard<'_, Option<Pending<C>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds `text` until `deadline`, replacing anything held before. Returns
    /// the id its watcher polls with.
    pub fn hold(&self, text: String, context: C, session: u64, deadline: Instant) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        *self.lock() = Some(Pending {
            id,
            text,
            context,
            session,
            deadline,
        });
        id
    }

    /// Decides what pending dictation `id` does now. Anything but `Wait`
    /// empties the slot.
    pub fn step(&self, id: u64, focus: Editability, now: Instant, session: u64) -> Step<C> {
        let mut slot = self.lock();
        let Some(pending) = slot.as_ref().filter(|p| p.id == id) else {
            return Step::Gone;
        };
        // Unknown pastes too: a click into a browser field reads as Unknown.
        let ready = focus != Editability::NotEditable;
        if pending.session != session {
            *slot = None;
            return Step::Gone;
        }
        if !ready && now < pending.deadline {
            return Step::Wait;
        }
        let Some(pending) = slot.take() else {
            return Step::Gone;
        };
        if ready {
            Step::Paste(pending.text, pending.context)
        } else {
            Step::Expire(pending.text, pending.context)
        }
    }

    /// Takes the pending dictation, so its watcher stops without touching it.
    pub fn take(&self) -> Option<(String, C)> {
        self.lock().take().map(|p| (p.text, p.context))
    }

    pub fn is_pending(&self) -> bool {
        self.lock().is_some()
    }
}

/// Polls until pending dictation `id` pastes, expires or goes.
pub fn watch<C>(
    slot: &Slot<C>,
    id: u64,
    focus: &impl FocusSource,
    clock: &impl Clock,
    delivery: &impl Delivery<C>,
    session: impl Fn() -> u64,
) {
    loop {
        match slot.step(id, focus.editability(), clock.now(), session()) {
            Step::Wait => clock.sleep(POLL_INTERVAL),
            Step::Paste(text, context) => return delivery.paste(text, context),
            Step::Expire(text, context) => return delivery.expire(text, context),
            Step::Gone => return,
        }
    }
}

static PENDING: Lazy<Slot<PasteJob>> = Lazy::new(Slot::default);

struct SystemFocus;

impl FocusSource for SystemFocus {
    fn editability(&self) -> Editability {
        focus::current()
    }
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

struct AppDelivery(AppHandle);

impl AppDelivery {
    fn release_cancel_shortcut(&self, job: &PasteJob) {
        if job.owns_ui() {
            shortcut::unregister_cancel_shortcut(&self.0);
        }
    }
}

impl Delivery<PasteJob> for AppDelivery {
    fn paste(&self, text: String, job: PasteJob) {
        self.release_cancel_shortcut(&job);
        actions::deliver_paste(&self.0, text, job);
    }

    fn expire(&self, text: String, job: PasteJob) {
        self.release_cancel_shortcut(&job);
        actions::expire_paste(&self.0, text, job);
    }
}

/// Whether this dictation should wait for a text field instead of pasting.
/// Only when the setting is on, the paste method types into the focused app,
/// the session still owns the overlay, and focus is surely not a text field.
pub fn should_wait(app: &AppHandle, job: &PasteJob) -> bool {
    let settings = get_settings(app);
    settings.paste_when_focused
        && crate::clipboard::sends_keys(settings.paste_method)
        && job.owns_ui()
        && focus::current() == Editability::NotEditable
}

/// Holds `text` and shows the waiting overlay until a text field has focus.
pub fn hold(app: &AppHandle, text: String, job: PasteJob) {
    let wait = Duration::from_secs(u64::from(get_settings(app).paste_wait_secs.max(1)));
    let session = job.session();
    let id = PENDING.hold(text, job, session, Instant::now() + wait);
    debug!("No text field has focus; holding the dictation for up to {wait:?}");

    set_tray_state(app, TrayIconState::Idle);
    crate::overlay::show_paste_waiting_overlay(app);
    shortcut::register_cancel_shortcut(app);

    let delivery = AppDelivery(app.clone());
    let spawned = std::thread::Builder::new()
        .name("paste-wait".into())
        .spawn(move || {
            watch(
                &PENDING,
                id,
                &SystemFocus,
                &SystemClock,
                &delivery,
                actions::current_session,
            )
        });
    if let Err(e) = spawned {
        error!("Failed to start the paste watcher: {e}");
        if let Some((text, job)) = PENDING.take() {
            AppDelivery(app.clone()).paste(text, job);
        }
    }
}

/// Drops the pending dictation, if any. The caller owns the overlay.
pub fn cancel() -> bool {
    let cancelled = PENDING.take().is_some();
    if cancelled {
        debug!("Pending paste cancelled");
    }
    cancelled
}

/// Takes the pending dictation to paste it now.
pub fn take() -> Option<(String, PasteJob)> {
    PENDING.take()
}

pub fn is_pending() -> bool {
    PENDING.is_pending()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct FakeClock(Cell<Instant>);

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.0.get()
        }
        fn sleep(&self, duration: Duration) {
            self.0.set(self.0.get() + duration);
        }
    }

    /// Reports `NotEditable` until the clock reaches `editable_at`.
    struct FakeFocus<'a> {
        clock: &'a FakeClock,
        editable_at: Option<Instant>,
    }

    impl FocusSource for FakeFocus<'_> {
        fn editability(&self) -> Editability {
            match self.editable_at {
                Some(at) if self.clock.now() >= at => Editability::Editable,
                _ => Editability::NotEditable,
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Delivered {
        Pasted(String, u8),
        Copied(String, u8),
    }

    #[derive(Default)]
    struct Recorder(RefCell<Vec<Delivered>>);

    impl Delivery<u8> for Recorder {
        fn paste(&self, text: String, context: u8) {
            self.0.borrow_mut().push(Delivered::Pasted(text, context));
        }
        fn expire(&self, text: String, context: u8) {
            self.0.borrow_mut().push(Delivered::Copied(text, context));
        }
    }

    const WAIT: Duration = Duration::from_secs(60);

    #[test]
    fn waits_then_pastes_once_a_text_field_has_focus() {
        let start = Instant::now();
        let clock = FakeClock(Cell::new(start));
        let focus = FakeFocus {
            clock: &clock,
            editable_at: Some(start + Duration::from_secs(3)),
        };
        let slot = Slot::default();
        let id = slot.hold("hello".into(), 7, 1, start + WAIT);
        assert!(slot.is_pending());

        let delivered = Recorder::default();
        watch(&slot, id, &focus, &clock, &delivered, || 1);

        assert_eq!(
            delivered.0.into_inner(),
            vec![Delivered::Pasted("hello".into(), 7)]
        );
        assert!(clock.now() >= start + Duration::from_secs(3));
        assert!(clock.now() < start + WAIT);
        assert!(!slot.is_pending());
    }

    #[test]
    fn a_new_session_cancels_the_wait() {
        let start = Instant::now();
        let slot = Slot::default();
        let id = slot.hold("hello".into(), 0u8, 1, start + WAIT);

        assert_eq!(
            slot.step(id, Editability::NotEditable, start, 1),
            Step::Wait
        );
        assert_eq!(slot.step(id, Editability::Editable, start, 2), Step::Gone);
        assert!(!slot.is_pending());
    }

    #[test]
    fn expiry_copies_instead_of_pasting() {
        let start = Instant::now();
        let clock = FakeClock(Cell::new(start));
        let focus = FakeFocus {
            clock: &clock,
            editable_at: None,
        };
        let slot = Slot::default();
        let id = slot.hold("hello".into(), 3, 1, start + WAIT);

        let delivered = Recorder::default();
        watch(&slot, id, &focus, &clock, &delivered, || 1);

        assert_eq!(
            delivered.0.into_inner(),
            vec![Delivered::Copied("hello".into(), 3)]
        );
        assert!(clock.now() >= start + WAIT);
        assert!(!slot.is_pending());
    }

    #[test]
    fn taking_or_cancelling_stops_the_watcher_quietly() {
        let start = Instant::now();
        let slot = Slot::default();
        let id = slot.hold("hello".into(), 0u8, 1, start + WAIT);

        assert_eq!(slot.take(), Some(("hello".into(), 0)));
        assert_eq!(slot.step(id, Editability::Editable, start, 1), Step::Gone);
        assert_eq!(slot.take(), None);
    }

    #[test]
    fn a_newer_hold_replaces_the_older_one() {
        let start = Instant::now();
        let slot = Slot::default();
        let old = slot.hold("old".into(), 0u8, 1, start + WAIT);
        let new = slot.hold("new".into(), 0u8, 1, start + WAIT);

        assert_eq!(slot.step(old, Editability::Editable, start, 1), Step::Gone);
        assert_eq!(
            slot.step(new, Editability::Unknown, start, 1),
            Step::Paste("new".into(), 0)
        );
    }
}
