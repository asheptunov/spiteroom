//! Build whole-frame AI denoise planes from bounded source bands.
use super::*;

impl DenoisePlanes {
    /// Fill the exact whole-frame quarter-resolution planes in bounded bands.
    /// The caller supplies one band of complete 4×4 block means at a time.
    pub(crate) fn build_banded(
        (w, h): (usize, usize),
        wb: [f32; 2],
        calib: &Calibration,
        cancel: Option<&AtomicBool>,
        mut band: impl FnMut(usize, usize) -> crate::Result<Option<Vec<[f32; 3]>>>,
    ) -> crate::Result<Option<Self>> {
        let (qw, qh) = (w.div_ceil(SCALE), h.div_ceil(SCALE));
        let mut planes = std::array::from_fn(|_| Vec::with_capacity(qw * qh));
        for y in (0..h).step_by(32) {
            if is_cancelled(cancel) {
                return Ok(None);
            }
            let height = (h - y).min(32);
            let Some(blocks) = band(y, height)? else {
                return Ok(None);
            };
            if blocks.len() != qw * height.div_ceil(SCALE) {
                return Err(crate::CoreError::Decode("Invalid AI guide band".into()));
            }
            for [r, g, b] in blocks {
                let (r, b) = (r * wb[0], b * wb[1]);
                let y = (r + 2.0 * g + b) / 4.0;
                planes[0].push(y);
                planes[1].push(r - y);
                planes[2].push(b - y);
            }
        }
        Ok(Self::finish((0, 0, w, h), wb, calib, planes, cancel))
    }
}
