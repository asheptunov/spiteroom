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

#[path = "ui_shortcut_capture.rs"]
pub(crate) mod capture;
pub(crate) fn settings_binding_cell(
    ui: &mut egui::Ui,
    row: &mut KeybindingEdit,
    binding_width: f32,
) {
    ui.horizontal(|ui| {
        capture::field(ui, row, binding_width);
        if v2::icon(ui, "Clear binding", "close").clicked() {
            row.chord.clear();
        }
        let reset = if v2::enabled(ui.ctx()) {
            ui.add_sized([64., 32.], egui::Button::new("Reset"))
        } else {
            ui.button("Reset")
        };
        if reset
            .on_hover_text("Restore this binding to its default")
            .clicked()
        {
            row.chord = if row.default_chord == "None" {
                String::new()
            } else {
                row.default_chord.clone()
            };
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

/// One cell of the import grid: a thumbnail (decoded off-thread, viewport
/// first), a checkbox with the filename, and an "in catalog" marker on rows
/// that can't re-import.
pub(crate) fn import_cell(
    ui: &mut egui::Ui,
    thumbs: &mut ThumbStore,
    cand: &rpe_catalog::ScanCandidate,
    mut checked: bool,
) -> egui::Response {
    let cell_w = 150.0;
    let thumb_h = 100.0;
    let name = cand
        .path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    ui.allocate_ui(egui::vec2(cell_w, thumb_h + 40.0), |ui| {
        ui.vertical(|ui| {
            // Request only what is on screen. Without this gate the grid
            // decoded in flat scan order regardless of scroll position, so a
            // 500-file folder filled top-to-bottom and the cells under the
            // cursor came last (#345) — the Library grid has had the
            // equivalent gate all along.
            let cell_visible = ui.is_rect_visible(ui.max_rect());
            let (tex, pending) = thumbs.lookup(ThumbKey::Path(cand.path.clone()), cell_visible);
            let thumb = if let Some(tex) = tex {
                let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, thumb_h));
                let mut img =
                    egui::Image::new(SizedTexture::new(tex.id(), size)).maintain_aspect_ratio(true);
                if cand.already_imported {
                    // Grayed like Lightroom's suspected duplicates.
                    img = img.tint(egui::Color32::from_gray(100));
                }
                ui.add(egui::Button::image(img).selected(checked))
                    .on_hover_text(&name)
            } else {
                let label = if pending { "…" } else { "(no preview)" };
                ui.add_sized(
                    egui::vec2(cell_w, thumb_h),
                    egui::Button::new(label).selected(checked),
                )
                .on_hover_text(&name)
            };

            // The selection controller handles image and checkbox activation
            // together, including Shift, so only toggle a local copy here.
            let check = ui
                .add_enabled_ui(!cand.already_imported, |ui| {
                    crate::v2::import_check(ui, &mut checked, truncate(&name, 16))
                })
                .inner
                .on_hover_text(&name);
            if cand.already_imported {
                ui.small("already in catalog");
            }
            thumb.union(check)
        })
        .inner
    })
    .inner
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

fn key_label(key: &str) -> &str {
    match key.trim() {
        "None" => "",
        "Plus" => "+",
        "Minus" => "-",
        "Equals" => "=",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        other => other,
    }
}
pub(crate) fn keycap_width(ui: &egui::Ui, chord: &str) -> f32 {
    let mut width = 4.;
    for label in chord.split('+').map(key_label).filter(|x| !x.is_empty()) {
        let text = ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(13.),
            ui.visuals().text_color(),
        );
        width += (text.size().x + 12.).max(26.) + 4.;
    }
    width
}

pub(crate) fn keycaps(
    ui: &mut egui::Ui,
    chord: &str,
    width: f32,
    editable: bool,
) -> egui::Response {
    use egui::{vec2, Align2, FontId, Rect, Sense, StrokeKind};
    if !v2::enabled(ui.ctx()) {
        // Classic UI shows a shortcut as text, on a button when it can change.
        return if editable {
            let name = if chord.is_empty() { "Unbound" } else { chord };
            let height = ui.spacing().interact_size.y;
            ui.add_sized([width, height], egui::Button::new(name))
        } else {
            ui.monospace(chord)
        };
    }
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 34.),
        if editable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter_at(rect);
    if editable {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                if chord.is_empty() { "Unbound" } else { chord },
            )
        });
        let hover = response.hovered() || response.has_focus();
        p.rect_filled(
            rect,
            9,
            if hover {
                ui.visuals().widgets.hovered.bg_fill
            } else {
                ui.visuals().faint_bg_color
            },
        );
    }
    let mut x = rect.left() + 4.;
    let ink = ui.visuals().text_color();
    for label in chord.split('+').map(key_label).filter(|x| !x.is_empty()) {
        let galley = p.layout_no_wrap(label.to_owned(), FontId::proportional(13.), ink);
        let size = vec2((galley.size().x + 12.).max(26.), 25.);
        let cap = Rect::from_center_size(egui::pos2(x + size.x * 0.5, rect.center().y), size);
        p.rect_stroke(cap, 6, (1., ink.gamma_multiply(0.52)), StrokeKind::Inside);
        p.galley(
            Align2::CENTER_CENTER
                .anchor_size(cap.center(), galley.size())
                .min,
            galley,
            ink,
        );
        x += size.x + 4.;
    }
    response
}

#[test]
fn shortcuts_use_literal_keys_and_hide_unassigned_defaults() {
    assert_eq!(key_label("Equals"), "=");
    assert_eq!(key_label("None"), "");
    assert_eq!(key_label("Shift"), "Shift");
}
