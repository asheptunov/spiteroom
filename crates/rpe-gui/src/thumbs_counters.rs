//! Queue depths and decode counts, for the stress harness (#529).

use super::*;

impl ThumbStore {
    /// Queued, running and uploaded counts.
    pub(crate) fn depths(&self) -> (usize, usize, usize) {
        (
            self.pending.len(),
            self.in_flight.len(),
            self.textures.len(),
        )
    }
}

/// Thumbnails decoded so far in this run.
pub(crate) fn decoded(ctx: &Context) -> u64 {
    ctx.data(|d| d.get_temp(decoded_id()).unwrap_or_default())
}

pub(super) fn decoded_id() -> egui::Id {
    egui::Id::new("stress thumbnails decoded")
}
