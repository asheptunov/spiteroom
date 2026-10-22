//! Fixed as-shot encoding for photographic denoisers, independent of develop edits.
use crate::{color, ImageMetadata};

pub struct DenoiseColor {
    forward: [[f32; 3]; 3],
    inverse: [[f32; 3]; 3],
    wb: [f32; 3],
}
impl DenoiseColor {
    pub fn new(metadata: &ImageMetadata) -> Self {
        let forward = color::cam_to_srgb(&metadata.color_matrix);
        let inverse =
            color::invert3(&forward).unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let green = metadata.wb_coeffs[1];
        let wb = std::array::from_fn(|c| {
            let v = metadata.wb_coeffs[c] / green;
            if v.is_finite() && v > 0.0 {
                v
            } else {
                1.0
            }
        });
        Self {
            forward,
            inverse,
            wb,
        }
    }
    pub fn encode(&self, camera: [f32; 3]) -> [f32; 3] {
        color::mat3_apply(
            &self.forward,
            std::array::from_fn(|c| camera[c] * self.wb[c]),
        )
        .map(|v| color::srgb_gamma(v.clamp(0.0, 1.0)))
    }
    pub fn decode(&self, source: [f32; 3], clean: [f32; 3]) -> [u16; 3] {
        self.decode_prepared(source, self.prepare(source), clean)
    }
    /// Cached model input and its exact inverse transfer function, before inference.
    pub fn prepare(&self, source: [f32; 3]) -> [[f32; 3]; 2] {
        let encoded = self.encode(source);
        [encoded, encoded.map(linear)]
    }
    pub fn decode_prepared(
        &self,
        source: [f32; 3],
        prepared: [[f32; 3]; 2],
        clean: [f32; 3],
    ) -> [u16; 3] {
        // Apply only the model's change, preserving out-of-gamut/highlight source data.
        let delta = std::array::from_fn(|c| linear(clean[c].clamp(0.0, 1.0)) - prepared[1][c]);
        let camera_delta = color::mat3_apply(&self.inverse, delta);
        std::array::from_fn(|c| {
            ((source[c] + camera_delta[c] / self.wb[c]).clamp(0.0, 1.0) * 65535.0).round() as u16
        })
    }
}

fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_prediction_preserves_camera_color_and_highlights() {
        let Some(paths) = crate::test_support::fixtures_or_skip(&["canon.CR2"]) else {
            return;
        };
        let mut metadata = crate::probe(&paths[0]).unwrap();
        metadata.wb_coeffs = [2.0, 1.0, 1.5, 1.0];
        let color = DenoiseColor::new(&metadata);
        for p in [[0.1, 0.2, 0.7], [1.0, 0.8, 0.4], [0.0; 3]] {
            assert_eq!(
                color.decode(p, color.encode(p)),
                p.map(|v| (v * 65535.0).round() as u16)
            );
        }
        metadata.wb_coeffs = [0.0; 4];
        assert_eq!(DenoiseColor::new(&metadata).wb, [1.0; 3]);
    }

    #[test]
    fn prepared_color_belongs_to_the_current_photo_white_balance() {
        let Some(paths) = crate::test_support::fixtures_or_skip(&["canon.CR2"]) else {
            return;
        };
        let mut metadata = crate::probe(&paths[0]).unwrap();
        metadata.wb_coeffs = [2.0, 1.0, 1.5, 1.0];
        let first = DenoiseColor::new(&metadata);
        metadata.wb_coeffs = [1.5, 1.0, 2.5, 1.0];
        let second = DenoiseColor::new(&metadata);
        let source = [0.14, 0.23, 0.34];
        let prepared = second.prepare(source);
        assert_ne!(first.prepare(source), prepared);
        assert_eq!(
            second.decode_prepared(source, prepared, second.encode(source)),
            source.map(|v| (v * 65535.0).round() as u16)
        );
        assert_ne!(
            second.decode_prepared(source, first.prepare(source), second.encode(source)),
            source.map(|v| (v * 65535.0).round() as u16)
        );
    }
}
