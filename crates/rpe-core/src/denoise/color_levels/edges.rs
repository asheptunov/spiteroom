//! Blocks on edges and thin lines.
use crate::render::smoothstep;

/// Blocks at least this far from two opposite neighbors in brightness lie on an
/// edge or a thin line. Their color is a mix of both sides, or a lens fringe.
pub(super) const EDGE: f32 = 0.06;
/// How much the difference counts on a thin line, compared to an edge.
const LINE: f32 = 0.8;

/// How far block `k` lies from two opposite neighbors in brightness: between
/// them on an edge, above or below both on a thin line.
pub(super) fn between(y: &[f32], w: usize, h: usize, k: usize) -> f32 {
    let (i, j) = (k % w, k / w);
    if i == 0 || j == 0 || i + 1 >= w || j + 1 >= h {
        return 0.;
    }
    [1, w, w + 1, w - 1].into_iter().fold(0., |most, o| {
        let (a, b) = (y[k - o] - y[k], y[k] - y[k + o]);
        let part = if a * b > 0. { 1. } else { LINE };
        f32::max(most, part * a.abs().min(b.abs()))
    })
}

/// 1 on an edge, 0 inside an area.
#[inline]
fn on_edge(between: f32) -> f32 {
    smoothstep(1., 2., between)
}

/// A block on an edge says little about the color of either side.
#[inline]
pub(super) fn trust(between: f32) -> f32 {
    1. - 0.98 * on_edge(between)
}

/// Squared brightness tolerance. A block or pixel on an edge has few others of
/// its own brightness around it, so accept those of the side it is closer to.
#[inline]
pub(super) fn brightness_limit(tolerance: f32, between: f32) -> f32 {
    tolerance * tolerance + on_edge(between) * (0.8 * EDGE * between).powi(2)
}
