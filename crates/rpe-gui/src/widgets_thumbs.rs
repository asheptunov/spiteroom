//! histogram drawing, clip colors and thumbnail/label/flag glyph helpers
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// Paint a develop histogram (luma or overlaid R/G/B) into the next ~96px-tall
/// strip of `ui`. Bars are normalized to the peak of the drawn channel(s).
/// Which end a histogram clip-triangle click toggles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ClipEnd {
    High,
    Low,
}

/// Side length (screen px) of each corner clip-indicator triangle.
pub(crate) const CLIP_TRIANGLE_SIZE: f32 = 14.0;

/// Passive corner clip color for a channel bitmask (bit 2=R, bit 1=G, bit 0=B):
/// white if no channel clips, the single/blended channel color(s) otherwise -
/// this is a cheap "does it clip at all" indicator, not the full per-pixel
/// tint table `rpe_core::HIGH_CLIP_COLORS`/`LOW_CLIP_COLORS` use for the image
/// overlay (see `RenderedImage::clip_summary`'s doc comment for why the two
/// can't share a table: histogram bins are per-channel independent, so this
/// mask is only ever an OR of "does R/G/B clip somewhere", never itself a
/// per-pixel co-occurrence value).
pub(crate) fn clip_indicator_color(channels: u8) -> egui::Color32 {
    if channels == 0 {
        return egui::Color32::from_gray(90); // no clipping: dim, inert triangle
    }
    let r = channels & 0b100 != 0;
    let g = channels & 0b010 != 0;
    let b = channels & 0b001 != 0;
    egui::Color32::from_rgb(
        if r { 255 } else { 40 },
        if g { 255 } else { 40 },
        if b { 255 } else { 40 },
    )
}

pub(crate) fn clip_summary(hist: &RgbHistogram) -> ClipSummary {
    // The histogram's own edge bins already tell us per-channel clip
    // membership (bin 0 = clipped-low, bin `bins-1` = clipped-high) —
    // cheaper than a second full-image scan just for the triangle
    // color. This is an OR-across-pixels summary only ("does R clip
    // anywhere"), not the per-pixel co-occurrence table the image
    // overlay needs (see `ClipSummary`'s doc comment).
    let last = hist.r.len().saturating_sub(1);
    let clips = |bins: &[u32]| bins.first().copied().unwrap_or(0) > 0;
    let clips_high = |bins: &[u32]| bins.get(last).copied().unwrap_or(0) > 0;
    ClipSummary {
        high_channels: (clips_high(&hist.r) as u8) << 2
            | (clips_high(&hist.g) as u8) << 1
            | (clips_high(&hist.b) as u8),
        low_channels: (clips(&hist.r) as u8) << 2
            | (clips(&hist.g) as u8) << 1
            | (clips(&hist.b) as u8),
    }
}

/// Draw the develop histogram with two passive corner clip-indicator triangles
/// (bottom-left = shadow/low, top-right = highlight/high), colored by which
/// channels clip anywhere (`summary`). The triangles don't toggle themselves,
/// but a click on one reports which end to flip; the caller owns the sticky
/// overlay state (Basic-panel triangles just report, App applies).
pub(crate) fn draw_histogram(
    ui: &mut egui::Ui,
    hist: &RgbHistogram,
    view: HistogramView,
    summary: ClipSummary,
) -> Option<ClipEnd> {
    draw_histogram_strip(ui, hist, view, summary, 96.)
}

pub(crate) fn draw_histogram_strip(
    ui: &mut egui::Ui,
    hist: &RgbHistogram,
    view: HistogramView,
    summary: ClipSummary,
    height: f32,
) -> Option<ClipEnd> {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let ppp = ui.ctx().pixels_per_point();
    let rect = egui::Rect::from_min_max(
        (rect.min * ppp).round() / ppp,
        (rect.max * ppp).round() / ppp,
    );
    let painter = ui.painter_at(rect);
    if !crate::v2::enabled(ui.ctx()) {
        painter.rect_filled(rect, 4., egui::Color32::from_gray(20));
    }

    // Draw one channel's bars, normalizing counts against `peak`. Translucent
    // fills mean overlapping channels brighten toward white (additive-ish).
    let bars = |bins: &[u32], peak: u32, color: egui::Color32| {
        if peak == 0 || bins.is_empty() {
            return;
        }
        let bw = rect.width() / bins.len() as f32;
        for (i, &c) in bins.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let frac = (c as f32 / peak as f32).clamp(0.0, 1.0);
            let h = frac * rect.height();
            let x = rect.left() + i as f32 * bw;
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, rect.bottom() - h),
                    egui::pos2(x + bw + 0.75, rect.bottom()),
                ),
                0.0,
                color,
            );
        }
    };

    match view {
        HistogramView::Luma => bars(&hist.luma, hist.luma_peak(), ui.visuals().text_color()),
        HistogramView::Rgb => {
            let peak = hist.rgb_peak();
            bars(
                &hist.r,
                peak,
                egui::Color32::from_rgba_unmultiplied(255, 70, 70, 150),
            );
            bars(
                &hist.g,
                peak,
                egui::Color32::from_rgba_unmultiplied(70, 230, 70, 150),
            );
            bars(
                &hist.b,
                peak,
                egui::Color32::from_rgba_unmultiplied(80, 130, 255, 150),
            );
        }
    }

    // Corner triangles: bottom-left = shadow/low, top-right = highlight/high.

    let s = CLIP_TRIANGLE_SIZE.min(rect.width()).min(rect.height());
    let low_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - s),
        egui::pos2(rect.left() + s, rect.bottom()),
    );
    let high_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - s, rect.top()),
        egui::pos2(rect.right(), rect.top() + s),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            low_rect.left_top(),
            low_rect.left_bottom(),
            low_rect.right_bottom(),
        ],
        clip_indicator_color(summary.low_channels).gamma_multiply(0.74),
        egui::Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![
            high_rect.right_top(),
            high_rect.right_bottom(),
            high_rect.left_top(),
        ],
        clip_indicator_color(summary.high_channels).gamma_multiply(0.74),
        egui::Stroke::NONE,
    ));

    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            if low_rect.contains(pos) {
                return Some(ClipEnd::Low);
            }
            if high_rect.contains(pos) {
                return Some(ClipEnd::High);
            }
        }
    }
    None
}

/// Fit `tex` inside `bounds` preserving aspect ratio.
pub(crate) fn fit_size(tex: egui::Vec2, bounds: egui::Vec2) -> egui::Vec2 {
    if tex.x <= 0.0 || tex.y <= 0.0 {
        return bounds;
    }
    // Thumbnails never upscale (unlike the preview's fit, which must).
    tex * zoom::fit_scale(tex, bounds).min(1.0)
}

pub(crate) fn stars(n: u8) -> String {
    let n = n.min(5) as usize;
    format!("{}{}", "★".repeat(n), "·".repeat(5 - n))
}

pub(crate) fn flag_glyph(f: Flag) -> &'static str {
    // U+2713/U+2717 (✓/✗) aren't covered by any of egui's bundled default
    // fonts and render as tofu boxes; U+2714/U+2716 (✔/✖) are in
    // NotoEmoji-Regular and emoji-icon-font, so use those instead.
    match f {
        Flag::Pick => "✔",
        Flag::Reject => "✖",
        Flag::Unflagged => " ",
    }
}

/// Compact `×N` text indicator for a photo with more than one Develop version
/// (Primary + alternatives, #276), shown in the Library grid and filmstrip.
/// `None` for the common case (exactly one version) so callers can skip
/// rendering anything rather than showing a no-op `×1`. Versions never appear
/// as separate grid/filmstrip items — this is the only per-photo trace of
/// there being more than one.
pub(crate) fn version_count_indicator(version_count: usize) -> Option<String> {
    (version_count > 1).then(|| format!("×{version_count}"))
}

pub(crate) fn label_color(l: ColorLabel) -> egui::Color32 {
    match l {
        ColorLabel::Red => egui::Color32::from_rgb(220, 60, 60),
        ColorLabel::Yellow => egui::Color32::from_rgb(220, 200, 60),
        ColorLabel::Green => egui::Color32::from_rgb(70, 200, 90),
        ColorLabel::Blue => egui::Color32::from_rgb(70, 130, 220),
        ColorLabel::Purple => egui::Color32::from_rgb(160, 90, 210),
        ColorLabel::None => egui::Color32::GRAY,
    }
}

/// Border stroke for a labeled thumbnail (grid + filmstrip), so a color label
/// reads at a glance instead of relying on the tiny `●` swatch. `None` draws
/// nothing rather than a gray ring.
pub(crate) fn thumb_border(label: ColorLabel) -> Option<egui::Stroke> {
    (label != ColorLabel::None).then(|| egui::Stroke::new(3.0_f32, label_color(label)))
}

/// Paints a [`thumb_border`] stroke around a thumbnail's response rect, shared
/// by the grid and filmstrip so both draw the same corner radius/kind.
pub(crate) fn paint_thumb_border(ui: &egui::Ui, rect: egui::Rect, border: Option<egui::Stroke>) {
    if let Some(stroke) = border {
        ui.painter()
            .rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
    }
}

/// Tint applied to a rejected thumbnail so it reads as dull/culled
/// (Lightroom's grayed rejects), shared by the grid and filmstrip. Matches
/// the "already imported" dim used for suspected duplicates in the import
/// dialog.
pub(crate) fn thumb_tint(flag: Flag) -> Option<egui::Color32> {
    (flag == Flag::Reject).then(|| egui::Color32::from_gray(100))
}

pub(crate) fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}
