//! Finished denoise results of the photos opened last, so that returning to one
//! doesn't run the model again. Kept in memory only.
use rpe_catalog::AssetId;
use rpe_core::AiPlate;
use std::{collections::VecDeque, path::PathBuf, time::SystemTime};

pub(crate) type Stamp = (u64, Option<SystemTime>);

/// The exact pixels a result was made from. A missing file has no identity.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Source {
    pub id: AssetId,
    pub path: PathBuf,
    pub frame: u32,
    pub stamp: Stamp,
}

pub(crate) struct Finished {
    pub plate: AiPlate,
    pub lens: bool,
    pub detail: bool,
    pub model: Vec<Stamp>,
}

/// Two 50-megapixel results.
pub(crate) const MAX_BYTES: usize = 640 << 20;

#[derive(Default)]
pub(crate) struct Recent(VecDeque<(Source, Finished)>);

fn bytes(finished: &Finished) -> usize {
    std::mem::size_of_val(finished.plate.rgb.as_slice())
}

impl Recent {
    pub fn keep(&mut self, source: Source, finished: Finished) {
        self.keep_within(source, finished, MAX_BYTES);
    }
    fn keep_within(&mut self, source: Source, finished: Finished, limit: usize) {
        self.0.retain(|(kept, _)| *kept != source);
        self.0.push_back((source, finished));
        let mut total: usize = self.0.iter().map(|(_, finished)| bytes(finished)).sum();
        while total > limit {
            let Some((_, oldest)) = self.0.pop_front() else {
                return;
            };
            total -= bytes(&oldest);
        }
    }
    pub fn take(&mut self, source: &Source) -> Option<Finished> {
        let index = self.0.iter().position(|(kept, _)| kept == source)?;
        self.0.remove(index).map(|(_, finished)| finished)
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: AssetId) -> Source {
        Source {
            id,
            path: format!("{id}.arw").into(),
            frame: 0,
            stamp: (1, None),
        }
    }
    fn finished(pixels: usize) -> Finished {
        Finished {
            plate: AiPlate::new(pixels, 1, vec![[1; 3]; pixels]).unwrap(),
            lens: false,
            detail: false,
            model: Vec::new(),
        }
    }

    #[test]
    fn the_oldest_results_make_room_and_an_oversized_one_is_not_kept() {
        let mut recent = Recent::default();
        for id in 1..=3 {
            recent.keep_within(source(id), finished(10), 120);
        }
        assert!(recent.take(&source(1)).is_none());
        assert!(recent.take(&source(2)).is_some());
        assert!(recent.take(&source(3)).is_some());
        recent.keep_within(source(4), finished(21), 120);
        assert!(recent.take(&source(4)).is_none());
    }

    #[test]
    fn a_changed_file_or_another_frame_is_a_different_photo() {
        let mut recent = Recent::default();
        recent.keep(source(1), finished(1));
        let edited = Source {
            stamp: (2, None),
            ..source(1)
        };
        let frame = Source {
            frame: 1,
            ..source(1)
        };
        assert!(recent.take(&edited).is_none());
        assert!(recent.take(&frame).is_none());
        assert!(recent.take(&source(1)).is_some());
        assert!(recent.take(&source(1)).is_none(), "taken only once");
    }
}
