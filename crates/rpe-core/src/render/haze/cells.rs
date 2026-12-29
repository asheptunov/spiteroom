//! Mean sensor color of at most 256 x 256 cells that cover the whole photo.
//! It depends on the RAW alone, so every edit and zoom level shares it.
use super::{field::LIMIT, is_cancelled, roi, scatter::Rgb, AtomicBool, DecodedRaw, Frame};
use rayon::prelude::*;

pub(in crate::render) struct Cells {
    pub(in crate::render) width: usize,
    pub(in crate::render) height: usize,
    pub(in crate::render) camera: Vec<Rgb>,
}

impl Cells {
    pub(super) fn measure(raw: &DecodedRaw, cancel: Option<&AtomicBool>) -> Option<Self> {
        if raw.samples.is_empty() || raw.samples.len() < raw.width.checked_mul(raw.height)? {
            return None;
        }
        let (left, top, w, h) = roi(raw);
        let frame = Frame::new(raw);
        // A cell needs every color of the sensor pattern.
        let step = w.max(h).div_ceil(LIMIT).max(frame.cfa_period());
        let (width, height) = ((w / step).max(1), (h / step).max(1));
        let mut camera = vec![[0.; 3]; width * height];
        camera
            .par_chunks_mut(width)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                let (y0, y1) = (y * h / height, (y + 1) * h / height);
                for (x, cell) in row.iter_mut().enumerate() {
                    let (x0, x1) = (x * w / width, (x + 1) * w / width);
                    // Signed values, or noise would brighten dark cells.
                    *cell = frame.block_mean::<true>(left + x0, top + y0, x1 - x0, y1 - y0);
                }
                Some(())
            })?;
        Some(Self {
            width,
            height,
            camera,
        })
    }
}
