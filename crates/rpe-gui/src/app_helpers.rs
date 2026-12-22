//! import status/label formatting and preview-size and wheel-step helpers
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// The status line a finished import leaves behind (the same report line the
/// old blocking import showed, prefixed when the user stopped it early).
pub(crate) fn import_status(report: &rpe_catalog::ImportReport, cancelled: bool) -> String {
    let stopped = if cancelled { "import stopped — " } else { "" };
    let rolls = if report.rolls_detected > 0 {
        format!(
            ", {} roll(s) to {} frame(s)",
            report.rolls_detected, report.roll_frames_imported
        )
    } else {
        String::new()
    };
    let copied = if report.copied > 0 {
        format!(", copied {} file(s)", report.copied)
    } else {
        String::new()
    };
    let extracted = if report.rolls_extracted > 0 {
        format!(", extracted {} roll(s)", report.rolls_extracted)
    } else {
        String::new()
    };
    let restored = if report.restored > 0 {
        format!(", restored {} hidden", report.restored)
    } else {
        String::new()
    };
    let whole = if report.not_extracted.is_empty() {
        String::new()
    } else {
        let n = report.not_extracted.len();
        format!(", imported {n} roll(s) without separate DNGs")
    };
    let not_started = if report.not_started > 0 {
        format!(", {} not started", report.not_started)
    } else {
        String::new()
    };
    let left = match report.left_behind.as_slice() {
        [] => String::new(),
        [(path, reason), more @ ..] => {
            let more = match more.len() {
                0 => String::new(),
                n => format!(" (and {n} more)"),
            };
            let path = path.display();
            format!(", could not remove the unused file {path}: {reason}{more}")
        }
    };
    format!(
        "{stopped}imported {}, skipped {} dup(s), {} failed{rolls}{copied}{extracted}{whole}{restored}{not_started}{left}",
        report.imported_count(),
        report.skipped_duplicates,
        report.failed.len()
    )
}

/// Sidebar row label for one import event: `YYYY-MM-DD HH:MM — <folder> (N)`,
/// or without the `— <folder>` part when no source was recorded. `<folder>`
/// is the source path's last component (falling back to the full string for
/// a path with none, e.g. a drive root).
pub(crate) fn import_row_label(info: &ImportInfo) -> String {
    let when = info.started_at.get(..16).unwrap_or(&info.started_at);
    let when = when.replacen('T', " ", 1);
    match &info.source {
        Some(source) => {
            let folder = std::path::Path::new(source)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| source.clone());
            format!("{when} — {folder} ({})", info.asset_count)
        }
        None => format!("{when} ({})", info.asset_count),
    }
}

/// A short one-line summary of a release's (Markdown) notes body, shown under
/// the "Update available" message in the Updates tab: the first non-empty
/// line, stripped of a leading Markdown heading marker, capped so a long
/// paragraph doesn't blow out the settings window.
pub(crate) fn notes_summary(notes: &str) -> String {
    const MAX_CHARS: usize = 160;
    let first_line = notes
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .trim_start_matches('#')
        .trim();
    truncate(first_line, MAX_CHARS)
}

pub(crate) fn asset_preview_full_size(asset: &Asset) -> egui::Vec2 {
    let size = egui::vec2(asset.metadata.width as f32, asset.metadata.height as f32);
    if asset.metadata.orientation.swaps_dimensions() {
        egui::vec2(size.y, size.x)
    } else {
        size
    }
}

pub(crate) fn wheel_step_from_lines(delta_y: f32) -> isize {
    if delta_y < 0.0 {
        1
    } else if delta_y > 0.0 {
        -1
    } else {
        0
    }
}

pub(crate) fn consume_point_wheel_steps(points: &mut f32) -> isize {
    const POINTS_PER_PHOTO: f32 = 120.0;

    let mut steps = 0isize;
    while *points >= POINTS_PER_PHOTO {
        steps += 1;
        *points -= POINTS_PER_PHOTO;
    }
    while *points <= -POINTS_PER_PHOTO {
        steps -= 1;
        *points += POINTS_PER_PHOTO;
    }
    steps
}
