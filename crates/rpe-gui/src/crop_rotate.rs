//! Crop-mode rotation: the straighten limit, the rotate zone that surrounds
//! the crop rect, the screen-angle math a rotate drag tracks, the ruler
//! line's angle correction, and the curved cursor glyph that stands in for
//! the missing OS rotate cursor.
//!
//! Split out of [`crate::crop`], which owns the rect geometry itself; these
//! are stateless operations over a [`Crop`] and the on-screen image rect, so
//! they unit-test without any `RpeApp`/session state.

use eframe::egui;
use rpe_core::Crop;

use crate::crop::{crop_screen_rect, HANDLE_HIT_RADIUS};

/// Straighten range, degrees either side of level (Lightroom's crop-mode
/// limit; anything past 45° is better expressed as a 90° orientation turn).
pub const MAX_STRAIGHTEN: f32 = 45.0;

/// Outer reach of the rotate zone, in screen pixels: the band of points whose
/// distance to the crop rect is at most this far starts a rotation drag. Its
/// inner edge is [`HANDLE_HIT_RADIUS`], so the resize handles keep the band
/// they grab in (callers try `pick_handle` first regardless).
///
/// Wide on purpose. The band is the only affordance for straightening, and at
/// the corner-era 40px it read as a sliver you had to hunt for; this gives the
/// gesture a target you can hit without aiming. It is wide enough that on a
/// crop inset less than this from the frame edge the band simply runs off the
/// preview, which is fine — the gesture stays reachable from whatever part of
/// the band is on screen.
pub const ROTATE_HIT_RADIUS: f32 = 200.0;

/// Minimum on-screen ruler-line length, in pixels, for a straighten line to
/// carry a readable direction; shorter lines are discarded as pointer noise.
pub const MIN_RULER_LEN: f32 = 8.0;

/// Radius of the drawn rotate glyph's arc, in screen pixels. Fixed rather
/// than the true distance to the crop center: an arc on that circle is
/// visually straight once the pointer is any distance out, which is what made
/// the old glyph read as a plain diagonal arrow (#415).
const GLYPH_RADIUS: f32 = 14.0;

/// Half-sweep of the drawn arc, in radians — a bit over a quarter turn each
/// way, so the curvature is unmistakable.
const GLYPH_HALF_SWEEP: f32 = 0.85;

/// True if a press at `pointer` lands in the rotate zone: the band just
/// outside the crop rect, from [`HANDLE_HIT_RADIUS`] out to
/// [`ROTATE_HIT_RADIUS`]. The band wraps the whole perimeter — Lightroom
/// rotates from outside any edge, not only the corners (#415) — and the
/// distance-to-rect measure makes it radial around the corners and
/// perpendicular along the edges from one formula.
///
/// The inner cutoff mirrors what `pick_handle` claims outward, so the two
/// zones abut without overlapping; callers still try `pick_handle` first, and
/// it owns the boundary itself.
pub fn pick_rotate(img: egui::Rect, crop: &Crop, pointer: egui::Pos2) -> bool {
    let d = distance_to_rect(crop_screen_rect(img, crop), pointer);
    d > HANDLE_HIT_RADIUS && d <= ROTATE_HIT_RADIUS
}

/// Distance from `pointer` to the nearest point of `rect`; zero inside it.
fn distance_to_rect(rect: egui::Rect, pointer: egui::Pos2) -> f32 {
    let dx = (rect.left() - pointer.x)
        .max(pointer.x - rect.right())
        .max(0.0);
    let dy = (rect.top() - pointer.y)
        .max(pointer.y - rect.bottom())
        .max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// Screen angle of `p` about `center`, in degrees: 0° points right and
/// positive sweeps clockwise (y-down screen coordinates) — the same
/// clockwise-positive convention as `Crop.angle`.
pub fn pointer_angle(center: egui::Pos2, p: egui::Pos2) -> f32 {
    (p.y - center.y).atan2(p.x - center.x).to_degrees()
}

/// Shortest signed sweep from screen angle `from` to `to`, in (-180, 180].
pub fn angle_delta(from: f32, to: f32) -> f32 {
    let d = (to - from) % 360.0;
    if d > 180.0 {
        d - 360.0
    } else if d <= -180.0 {
        d + 360.0
    } else {
        d
    }
}

/// The straighten correction for a ruler line drawn from `a` to `b` on
/// screen: the amount to *add* to `Crop.angle` (degrees, clockwise-positive)
/// so the drawn feature becomes axis-aligned — horizontal or vertical,
/// whichever is nearer, so the deviation is always within ±45°. `None` when
/// the line is too short to read a direction from. Because the preview is
/// drawn rotated by the current angle, the correction is purely relative:
/// it composes with whatever straightening is already applied.
pub fn ruler_correction(a: egui::Pos2, b: egui::Pos2) -> Option<f32> {
    let v = b - a;
    if v.length() < MIN_RULER_LEN {
        return None;
    }
    let alpha = v.y.atan2(v.x).to_degrees();
    // Deviation from the nearest 90° multiple, in [-45, 45]. Rotating the
    // image by an extra δ sweeps the feature's screen angle by +δ, so the
    // correction that zeroes the deviation is its negation.
    let beta = alpha - 90.0 * (alpha / 90.0).round();
    Some(-beta)
}

/// Paint the rotate affordance at pointer `p`: a small arc with an arrowhead
/// at each end, drawn on a fixed-radius circle centered just off the pointer
/// so it always reads as visibly curved. The arc's own center sits on the
/// line from `center` (the crop center) through `p`, which keeps the curl
/// oriented as rotation *about the crop center* — Lightroom's cue — without
/// inheriting that circle's near-flat curvature.
///
/// There is no OS rotate cursor, so the caller hides the pointer
/// ([`egui::CursorIcon::None`]) and this glyph stands in for it; it's drawn
/// white over a dark underlay so it reads against any image.
pub fn paint_rotate_cursor(painter: &egui::Painter, center: egui::Pos2, p: egui::Pos2) {
    // Outward direction from the crop center; the arc bulges along it, so the
    // sweep runs tangentially, the way the pointer will actually travel.
    let v = p - center;
    // Degenerate only when the pointer is exactly on the crop center, which
    // no rotate zone contains; fall back to "up" so the glyph still draws.
    let out = if v.length() > 1e-3 {
        v.normalized()
    } else {
        egui::vec2(0.0, -1.0)
    };
    let arc_center = p - GLYPH_RADIUS * out;
    let theta = out.y.atan2(out.x);

    const SEGMENTS: usize = 20;
    let at = |a: f32| arc_center + GLYPH_RADIUS * egui::vec2(a.cos(), a.sin());
    let arc: Vec<egui::Pos2> = (0..=SEGMENTS)
        .map(|i| {
            let t = i as f32 / SEGMENTS as f32;
            at(theta - GLYPH_HALF_SWEEP + 2.0 * GLYPH_HALF_SWEEP * t)
        })
        .collect();

    // Arrowheads: wings sweep back from each tip along the arc's tangent.
    let wings = |tip_angle: f32, outward: f32| {
        let tip = at(tip_angle);
        // Tangent pointing away from the arc, i.e. the arrow's direction.
        let t = outward * egui::vec2(-tip_angle.sin(), tip_angle.cos());
        let wing = |deg: f32| {
            let (sin, cos) = deg.to_radians().sin_cos();
            tip - 7.0 * egui::vec2(t.x * cos - t.y * sin, t.x * sin + t.y * cos)
        };
        [[tip, wing(28.0)], [tip, wing(-28.0)]]
    };
    let ends = [
        wings(theta - GLYPH_HALF_SWEEP, -1.0),
        wings(theta + GLYPH_HALF_SWEEP, 1.0),
    ];

    // Dark underlay first, then the white glyph on top.
    for (width, color) in [
        (3.5_f32, egui::Color32::from_black_alpha(180)),
        (1.5_f32, egui::Color32::WHITE),
    ] {
        let stroke = egui::Stroke::new(width, color);
        painter.add(egui::Shape::line(arc.clone(), stroke));
        for end in ends {
            for seg in end {
                painter.line_segment(seg, stroke);
            }
        }
    }
}

#[cfg(test)]
#[path = "crop_rotate_tests.rs"]
mod tests;
