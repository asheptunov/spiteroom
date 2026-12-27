//! One inference permit and one healthy session shared across preview/catalog lifetimes.
#[path = "denoise_acceleration.rs"]
pub(crate) mod acceleration;
use rpe_ai::{denoise::Model, denoise_session::SessionSlot, denoise_turn};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

/// A loaded model holds several gigabytes. Loading it again takes seconds.
const IDLE: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct DenoiseGate {
    #[cfg(feature = "stress-harness")]
    pub runs: std::sync::atomic::AtomicUsize,
    pub last_provider: Mutex<Option<String>>,
    #[cfg(any(windows, test))]
    pub install: acceleration::Install,
    pub plates: crate::denoise_reuse::Plates,
    busy: AtomicBool,
    watched: AtomicBool,
    pub session: Mutex<SessionSlot<Model>>,
}
impl std::ops::Deref for DenoiseGate {
    type Target = AtomicBool;
    fn deref(&self) -> &Self::Target {
        &self.busy
    }
}

/// Keeps the session for the next photo, but drops it between photos once it was idle
/// for a while (#572) or another Spiteroom needs the graphics card (#624).
pub(crate) fn watch(gate: &Arc<DenoiseGate>) {
    if gate.watched.swap(true, Ordering::AcqRel) {
        return;
    }
    let gate = Arc::downgrade(gate);
    thread::spawn(move || {
        let mut used = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(250));
            let Some(gate) = gate.upgrade() else { return };
            if gate.load(Ordering::Acquire) {
                used = Instant::now();
            }
            give_up(
                &gate.session,
                unneeded(used.elapsed(), denoise_turn::wanted()),
            );
        }
    });
}

fn unneeded(idle: Duration, wanted: bool) -> bool {
    wanted || idle >= IDLE
}

/// Never waits: a session that is working keeps its turn.
fn give_up<T>(session: &Mutex<SessionSlot<T>>, unneeded: bool) {
    if unneeded {
        if let Ok(mut session) = session.try_lock() {
            session.discard(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_unloaded_when_idle_or_wanted_elsewhere() {
        assert!(!unneeded(Duration::from_secs(60), false));
        assert!(unneeded(Duration::from_secs(120), false));
        assert!(unneeded(Duration::ZERO, true));
    }

    #[test]
    fn only_an_idle_session_gives_up_the_graphics_card() {
        let key = (std::path::PathBuf::from("model"), Vec::new());
        let session = Mutex::new(SessionSlot::default());
        let load = |value| {
            let mut slot = session.lock().unwrap();
            *slot.acquire(key.clone(), |rtx| Ok((value, rtx))).unwrap()
        };
        assert_eq!(load(1), (1, true));
        give_up(&session, false);
        assert_eq!(load(2), (1, true), "nobody waits, so the session is reused");
        {
            let _working = session.lock().unwrap();
            give_up(&session, true);
        }
        assert_eq!(load(3), (1, true), "a working session is kept");
        give_up(&session, true);
        assert_eq!(load(4), (4, true), "acceleration is still allowed");
    }
}
