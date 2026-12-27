//! The part of the app log that can go with a problem report.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use rpe_diagnostics::RedactionContext;

/// Read from the end of the log. Far more than fits, so that lines which
/// shrink when names are removed still fill the excerpt.
const READ_BYTES: u64 = 256 * 1024;

/// What the log doesn't say about this window.
pub(super) fn about(ctx: &egui::Context) -> String {
    let size = ctx.content_rect().size();
    format!(
        "{}, window {:.0} x {:.0} points at {:.0}% scale",
        if crate::v2::enabled(ctx) {
            "New UI"
        } else {
            "Classic UI"
        },
        size.x,
        size.y,
        ctx.pixels_per_point() * 100.
    )
}

/// `about` and the newest lines of the log, in at most `max` bytes. `None`
/// when there is no log to read.
pub(super) fn excerpt(
    log: &Path,
    about: &str,
    redaction: &RedactionContext,
    max: usize,
) -> Option<String> {
    let mut file = File::open(log).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(READ_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(READ_BYTES).read_to_end(&mut bytes).ok()?;
    let room = max.checked_sub(about.len() + 1)?;
    let lines = rpe_diagnostics::log_excerpt(&bytes, start > 0, redaction, room)?;
    Some(format!("{about}\n{lines}"))
}
