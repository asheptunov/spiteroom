//! One inference permit and one healthy session shared across preview/catalog lifetimes.
use rpe_ai::{denoise::Model, denoise_session::SessionSlot};
use std::sync::{atomic::AtomicBool, Mutex};

#[derive(Default)]
pub(crate) struct DenoiseGate {
    busy: AtomicBool,
    pub session: Mutex<SessionSlot<Model>>,
}
impl std::ops::Deref for DenoiseGate {
    type Target = AtomicBool;
    fn deref(&self) -> &Self::Target {
        &self.busy
    }
}
