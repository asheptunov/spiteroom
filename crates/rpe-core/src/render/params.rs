use super::{roi, DecodedRaw};

/// A `downsample` of 1 preserves sensor resolution. At coarser scales
/// the standard path averages mosaic blocks and V2 Recover fine detail
/// averages reconstructed camera RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderParams {
    pub downsample: usize,
    /// Develop only this `(x, y, w, h)` sub-rectangle of the rendered area
    /// (sensor pixels, relative to the roi origin, **before** orientation and
    /// crop geometry). A full-res 512px crop renders in milliseconds where the
    /// whole 50MP frame takes seconds — this is what makes per-crop metrics
    /// (`micro`) and their fitting loops affordable. Clamped to the roi;
    /// `None` renders everything.
    pub region: Option<(usize, usize, usize, usize)>,
}

impl Default for RenderParams {
    fn default() -> Self {
        RenderParams {
            downsample: 1,
            region: None,
        }
    }
}

impl RenderParams {
    /// Full-resolution render.
    pub fn full() -> Self {
        RenderParams::default()
    }

    /// Pick a downsample factor so the rendered image fits within `max_dim` on
    /// its longer side — for an interactive preview that needn't be full-res.
    pub fn for_max_dim(raw: &DecodedRaw, max_dim: usize) -> Self {
        let (_, _, w, h) = roi(raw);
        let longest = w.max(h);
        let downsample = if max_dim == 0 {
            1
        } else {
            longest.div_ceil(max_dim).max(1)
        };
        RenderParams {
            downsample,
            ..Default::default()
        }
    }

    /// Full-resolution render of one sub-rectangle (see [`Self::region`]).
    pub fn for_region(x: usize, y: usize, w: usize, h: usize) -> Self {
        RenderParams {
            region: Some((x, y, w, h)),
            ..Default::default()
        }
    }
}
