use super::AiTarget;
use rpe_core::MaskGeometry;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

const MAX_ENTRIES: usize = 8;

#[derive(PartialEq, Eq)]
pub(super) struct SelectionKey {
    // Hash the actual model input, after rendering at the requested frame.
    // This includes the effects of crop, orientation and all render settings.
    rgb: [u8; 32],
    dimensions: (usize, usize),
    model_digest: &'static str,
    target: AiTarget,
}

impl SelectionKey {
    pub(super) fn new(
        target: AiTarget,
        model: &rpe_ai::ModelSpec,
        width: usize,
        height: usize,
        rgb: &[u8],
    ) -> Self {
        Self {
            rgb: Sha256::digest(rgb).into(),
            dimensions: (width, height),
            model_digest: model.sha256,
            target,
        }
    }
}

/// Session-local coverage only. Keep model inputs and unbounded photo data
/// out of the cache. Entries are invalidated by actual rendered pixel changes.
#[derive(Default)]
pub(crate) struct SelectionCache(VecDeque<(SelectionKey, MaskGeometry)>);

impl SelectionCache {
    pub(super) fn get(&mut self, key: &SelectionKey) -> Option<MaskGeometry> {
        let index = self.0.iter().position(|(stored, _)| stored == key)?;
        let entry = self.0.remove(index)?;
        let geometry = entry.1.clone();
        self.0.push_back(entry);
        Some(geometry)
    }

    pub(super) fn insert(&mut self, key: SelectionKey, geometry: MaskGeometry) {
        self.0.retain(|(stored, _)| stored != &key);
        if self.0.len() == MAX_ENTRIES {
            self.0.pop_front();
        }
        self.0.push_back((key, geometry));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_reuse_requires_the_same_image_input_and_target() {
        let mut cache = SelectionCache::default();
        let model = rpe_ai::SUBJECT_MODEL;
        let key = |kind, dims: (usize, usize), pixels: &[u8]| {
            SelectionKey::new(kind, &model, dims.0, dims.1, pixels)
        };
        let subject = AiTarget::Subject;
        let pixels = &[1, 2, 3, 4, 5, 6];
        let geometry = MaskGeometry::raster_from_coverage(2, 1, &[0., 1.]);
        cache.insert(key(subject, (2, 1), pixels), geometry.clone());
        assert_eq!(cache.get(&key(subject, (2, 1), pixels)), Some(geometry));
        assert!(cache.get(&key(subject, (1, 2), pixels)).is_none());
        assert!(cache
            .get(&key(AiTarget::Background, (2, 1), pixels))
            .is_none());
        assert!(cache.get(&key(subject, (2, 1), &[0; 6])).is_none());
        assert!(cache
            .get(&SelectionKey::new(
                subject,
                &rpe_ai::SEMANTIC_MODEL,
                2,
                1,
                pixels
            ))
            .is_none());
    }
}
