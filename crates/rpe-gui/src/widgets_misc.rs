//! badges, binding cells, export/import path helpers and byte formatting
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

pub(crate) fn comparison_badge(ui: &egui::Ui, pos: egui::Pos2, label: &str) {
    let rect = egui::Rect::from_min_size(pos + egui::vec2(8.0, 8.0), egui::vec2(58.0, 22.0));
    ui.painter()
        .rect_filled(rect, 4.0, egui::Color32::from_black_alpha(170));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
}

pub(crate) fn settings_binding_cell(
    ui: &mut egui::Ui,
    row: &mut KeybindingEdit,
    binding_width: f32,
) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut row.chord)
                .desired_width(binding_width)
                .hint_text("Unbound"),
        );
        if ui
            .small_button("x")
            .on_hover_text("Clear binding")
            .clicked()
        {
            row.chord.clear();
        }
        if ui
            .small_button("Reset")
            .on_hover_text("Restore this binding to its default")
            .clicked()
        {
            row.chord = row.default_chord.clone();
        }
    });
}
/// Default export filename: the source's stem with `format`'s extension
/// (e.g. `IMG_1234.CR2` → `IMG_1234.jpg`).
pub(crate) fn export_filename(original: &str, format: ExportFormat) -> String {
    let stem = std::path::Path::new(original)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export");
    format!("{stem}.{}", format.extension())
}

/// A destination path for `name` in `dir` that clashes with neither an existing
/// file nor another job in the same batch (tracked in `used`): `name`, else
/// `stem-1.ext`, `-2`, … So two selected photos sharing a stem, or a re-export
/// into the same folder, never silently overwrite. Names claimed here are added
/// to `used`.
pub(crate) fn unique_export_path(
    dir: &Path,
    name: &str,
    used: &mut std::collections::HashSet<PathBuf>,
) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    for n in 0.. {
        let candidate = match (n, ext) {
            (0, _) => name.to_string(),
            (n, Some(e)) => format!("{stem}-{n}.{e}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let path = dir.join(candidate);
        if !used.contains(&path) && !path.exists() {
            used.insert(path.clone());
            return path;
        }
    }
    unreachable!("0.. yields a free name")
}

// ---- small view helpers ------------------------------------------------

/// Greppable marker embedded in the release binary so packaging can verify a
/// real git SHA survived the build (see `scripts/check_git_sha.py`). At
/// `opt-level = 3` (this workspace's release profile, independent of LTO)
/// rustc/LLVM proves the string is never observably read and drops the data
/// entirely — neither `#[used] static` (vs. `const`) nor routing the read
/// through `debug_overlay_rows` is sufficient on its own. The read site must
/// wrap this in `std::hint::black_box` to defeat that; `#[used]` is kept as
/// defense in depth against the static itself being dropped if the read site
/// ever changes.
#[used]
pub(crate) static GIT_SHA_MARKER: &str = concat!("rpe-git-sha:", env!("RPE_GIT_SHA"));

/// Fraction of a drag applied in fine-adjustment mode (Shift held), so small
/// mouse movements translate to small value changes.
pub(crate) const FINE_ADJUST_SCALE: f32 = 0.2;

/// Horizontal space (px) reserved to the right of a slider rail for its value
/// box and text label, so the rail itself can fill the rest of the pane.
pub(crate) const SLIDER_LABEL_RESERVE: f32 = 140.0;

/// Initial height (px) of the Develop filmstrip panel, used only to seed the
/// very first render (#323 made the panel resizable — after that, the live
/// height comes from `RpeApp::filmstrip_height`, which tracks the user's
/// drag). Matches the pre-#323 fixed height so existing sessions don't jump.
pub(crate) const FILMSTRIP_DEFAULT_HEIGHT: f32 = 106.0;

/// Minimum height (px) the Develop filmstrip panel can be dragged to. A bit
/// below the pre-#323 fixed height (106px): enough for a legible thumbnail
/// plus the rating/flag row, without the thumbnail collapsing to unreadable.
pub(crate) const FILMSTRIP_MIN_HEIGHT: f32 = 90.0;

/// Maximum height (px) the Develop filmstrip panel can be dragged to. Large
/// enough for a genuinely useful "browse at a glance" strip (Lightroom's own
/// filmstrip caps out in a similar range) while still leaving the central
/// preview and the develop controls sidebar usable on a typical display.
pub(crate) const FILMSTRIP_MAX_HEIGHT: f32 = 320.0;

/// Height (px) reserved below a filmstrip cell's thumbnail for the
/// always-visible rating/flag row (#8 follow-up — the filmstrip previously
/// showed no cull metadata). Fixed regardless of panel height so the row
/// stays legible at every size in [`FILMSTRIP_MIN_HEIGHT`,
/// `FILMSTRIP_MAX_HEIGHT`]; see [`RpeApp::filmstrip_thumb_height`].
pub(crate) const FILMSTRIP_METADATA_ROW_HEIGHT: f32 = 40.0;

/// Height (pt) of the zoom readout strip under the develop preview.
pub(crate) const ZOOM_BAR_HEIGHT: f32 = 22.0;

/// Width (pt) of the Library folder-tree collapse/expand triangle slot. Leaf
/// folders reserve the same width so every label lines up regardless of whether
/// a row can be collapsed (#230).
pub(crate) const FOLDER_TOGGLE_WIDTH: f32 = 14.0;

/// The asset `delta` steps away from `active` in `assets` order (the order the
/// Library grid shows). `None` when `active` isn't in the list or the step
/// walks off an end — navigation stops there rather than wrapping.
pub(crate) fn neighbor(assets: &[AssetId], active: AssetId, delta: isize) -> Option<AssetId> {
    let idx = assets.iter().position(|id| *id == active)?;
    idx.checked_add_signed(delta)
        .and_then(|i| assets.get(i))
        .copied()
}

/// How many *new* import-grid thumbnails may decode in one frame. Cached ones
/// are free; fresh embedded-JPEG decodes are what would stall the UI.
pub(crate) const IMPORT_THUMB_BUDGET: usize = 4;

/// How many new Library thumbnails may decode in one frame. Keep this small:
/// filter changes can reveal many uncached photos, and decoding is synchronous.
pub(crate) const LIBRARY_THUMB_BUDGET: usize = 4;

/// How many new Develop filmstrip thumbnails may decode in one frame, for the
/// same reason as [`LIBRARY_THUMB_BUDGET`]: `ImageStore::thumb` decodes an
/// embedded JPEG (or renders from RAW) synchronously on the UI thread, and
/// entering Develop lays out the whole strip at once. Unbudgeted, the first
/// Develop frame decoded *every* visible photo — a 5-10s freeze on a folder of
/// ~126 RAWs, long enough for Windows to grey the window out (#427).
pub(crate) const FILMSTRIP_THUMB_BUDGET: usize = 4;

/// One cell of the import grid: a thumbnail (budgeted lazy decode), a checkbox
/// with the filename, and an "in catalog" marker on rows that can't re-import.
pub(crate) fn import_cell(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    images: &mut ImageStore,
    cand: &rpe_catalog::ScanCandidate,
    checked: &mut bool,
    budget: &mut usize,
) {
    let cell_w = 150.0;
    let thumb_h = 100.0;
    let name = cand
        .path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    ui.allocate_ui(egui::vec2(cell_w, thumb_h + 40.0), |ui| {
        ui.vertical(|ui| {
            let cached = images.path_thumb_cached(&cand.path);
            let tex = if cached {
                images.path_thumb(ctx, &cand.path)
            } else if *budget > 0 {
                *budget -= 1;
                images.path_thumb(ctx, &cand.path)
            } else {
                None // pending: over this frame's decode budget
            };
            let clicked = if let Some(tex) = tex {
                let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, thumb_h));
                let mut img =
                    egui::Image::new(SizedTexture::new(tex.id(), size)).maintain_aspect_ratio(true);
                if cand.already_imported {
                    // Grayed like Lightroom's suspected duplicates.
                    img = img.tint(egui::Color32::from_gray(100));
                }
                ui.add(egui::Button::image(img).selected(*checked))
                    .on_hover_text(&name)
                    .clicked()
            } else {
                let label = if cached { "(no preview)" } else { "…" };
                ui.add_sized(
                    egui::vec2(cell_w, thumb_h),
                    egui::Button::new(label).selected(*checked),
                )
                .on_hover_text(&name)
                .clicked()
            };

            if cand.already_imported {
                let mut dummy = false;
                ui.add_enabled(false, egui::Checkbox::new(&mut dummy, truncate(&name, 16)));
                ui.small("already in catalog");
            } else {
                ui.checkbox(checked, truncate(&name, 16));
                if clicked {
                    *checked = !*checked;
                }
            }
        });
    });
}

/// Human-readable file size for the import summary.
pub(crate) fn fmt_bytes(b: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let b = b as f64;
    if b >= 1000.0 * MB {
        format!("{:.2} GB", b / (1000.0 * MB))
    } else {
        format!("{:.1} MB", b / MB)
    }
}
