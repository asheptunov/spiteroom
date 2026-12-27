//! Weak index over live results with catalog-scoped backing for selections.
#[path = "denoise_disk.rs"]
pub(crate) mod disk;
#[path = "denoise_spool.rs"]
mod spool;
use crate::denoise_recent::Stamp;
use rpe_core::AiPlate;
pub(crate) use spool::Session;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone, PartialEq)]
pub(crate) struct Input {
    pub catalog: Option<PathBuf>,
    pub path: PathBuf,
    pub frame: u32,
    pub stamp: Stamp,
    pub lens: bool,
    pub detail: bool,
}

struct Entry {
    input: Input,
    dir: PathBuf,
    model: Vec<Stamp>,
    size: (usize, usize),
    rgb: Weak<Vec<[u16; 3]>>,
}

#[derive(Default)]
pub(crate) struct Plates {
    entries: Mutex<Vec<Entry>>,
    session: Mutex<Weak<Session>>,
    pub disk: disk::Store,
}

impl Plates {
    fn session(&self) -> Option<Arc<Session>> {
        self.session.lock().ok()?.upgrade()
    }

    // Include already completed previews without blocking the selection UI.
    pub fn select(&self, session: &Arc<Session>, path: &Path, frame: u32) {
        *self.session.lock().unwrap() = Arc::downgrade(session);
        if !session.select(path, frame) {
            return;
        }
        let entries = self.entries.lock().unwrap();
        if let Some((input, dir, model, plate)) = entries.iter().rev().find_map(|e| {
            if e.input.path != path || e.input.frame != frame {
                return None;
            }
            Some((
                e.input.clone(),
                e.dir.clone(),
                e.model.clone(),
                AiPlate {
                    width: e.size.0,
                    height: e.size.1,
                    rgb: e.rgb.upgrade()?,
                },
            ))
        }) {
            if input.catalog.as_ref().is_some_and(|p| p.is_absolute()) {
                return;
            }
            let session = Arc::downgrade(session);
            std::thread::spawn(move || {
                if let Some(s) = session.upgrade() {
                    s.save(&input, &dir, &model, &plate);
                }
            });
        }
    }

    pub fn publish(&self, input: Input, dir: PathBuf, model: Vec<Stamp>, plate: &AiPlate) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.retain(|item| item.rgb.strong_count() != 0);
        entries.push(Entry {
            input: input.clone(),
            dir: dir.clone(),
            model: model.clone(),
            size: (plate.width, plate.height),
            rgb: Arc::downgrade(&plate.rgb),
        });
        drop(entries);
        if self.disk.save(&input, &model, plate) || self.disk.usage().low {
            return;
        }
        if let Some(session) = self.session() {
            session.save(&input, &dir, &model, plate);
        }
    }

    pub fn find(&self, input: &Input, dir: &Path, size: (usize, usize)) -> Option<AiPlate> {
        let model = rpe_ai::denoise_store::stamp(dir);
        let hot = self.entries.lock().ok()?.iter().rev().find_map(|entry| {
            if entry.input != *input
                || entry.dir != dir
                || entry.size != size
                || entry.model != model
            {
                return None;
            }
            Some(AiPlate {
                width: size.0,
                height: size.1,
                rgb: entry.rgb.upgrade()?,
            })
        });
        hot.or_else(|| self.session()?.load(input, dir, &model, size))
            .or_else(|| self.disk.load(input, &model, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_same_source_and_model_can_supply_export_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let input = Input {
            catalog: None,
            path: "a.raw".into(),
            frame: 0,
            stamp: (42, None),
            lens: false,
            detail: false,
        };
        let plate = AiPlate::new(2, 1, vec![[0; 3]; 2]).unwrap();
        let plates = Plates::default();
        plates.publish(
            input.clone(),
            path.into(),
            rpe_ai::denoise_store::stamp(path),
            &plate,
        );
        let lookup = |key: &Input| plates.find(key, path, (2, 1));
        assert!(Arc::ptr_eq(&lookup(&input).unwrap().rgb, &plate.rgb));
        for mismatch in [
            Input {
                detail: true,
                ..input.clone()
            },
            Input {
                frame: 1,
                ..input.clone()
            },
            Input {
                catalog: Some("other".into()),
                ..input.clone()
            },
            Input {
                path: "b.raw".into(),
                ..input.clone()
            },
            Input {
                stamp: (43, None),
                ..input.clone()
            },
            Input {
                lens: true,
                ..input.clone()
            },
        ] {
            assert!(lookup(&mismatch).is_none());
        }
        assert!(plates.find(&input, path, (1, 2)).is_none());
        std::fs::write(path.join(rpe_ai::denoise::GRAPH.name), b"replacement").unwrap();
        assert!(lookup(&input).is_none());
    }
}
