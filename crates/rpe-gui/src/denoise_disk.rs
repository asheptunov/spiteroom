//! One atomically replaced result per catalog, original, frame and lens preparation.
//! Amount and manual adjustments are downstream of this camera RGB result.
use super::{Input, Stamp};
use rpe_catalog::denoise_cache::{catalog_dir, source_id};
use rpe_core::denoise_codec as codec;
use rpe_core::AiPlate;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
#[path = "denoise_prune.rs"]
mod prune;
const GIB: u64 = 1 << 30;
#[derive(Default, Clone, Copy)]
pub(crate) struct Usage {
    pub protected: u64,
    pub unused: u64,
    pub low: bool,
    pub failed: bool,
}
#[derive(Default)]
struct State {
    usage: Usage,
    last: Option<(PathBuf, u64, u32)>,
    started: Option<Instant>,
    busy: bool,
}
#[derive(Clone)]
pub(crate) struct Store {
    root: PathBuf,
    state: Arc<Mutex<State>>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            root: crate::app_paths::data_dir().join("denoise-v1"),
            state: Default::default(),
        }
    }
}
fn target(root: &Path, input: &Input) -> Option<PathBuf> {
    Some(legacy(input)?.path(root))
}

fn legacy(input: &Input) -> Option<rpe_catalog::denoise_cache::Input<'_>> {
    Some(rpe_catalog::denoise_cache::Input {
        catalog: input.catalog.as_deref()?,
        original: &input.path,
        frame: input.frame,
        stamp: input.stamp,
        lens: input.lens,
        detail: input.detail,
    })
}

impl Store {
    pub fn usage(&self) -> Usage {
        self.state.lock().unwrap().usage
    }
    fn guard(&self) -> io::Result<fs::File> {
        if !self.root.is_absolute() {
            return Err(io::Error::other("Missing local data directory"));
        }
        fs::create_dir_all(&self.root)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("maintenance.lock"))?;
        lock.lock()?;
        Ok(lock)
    }
    fn update(&self, catalog: &Path) -> io::Result<()> {
        let limit = self.state.lock().unwrap().last.as_ref().map_or(20, |v| v.2);
        let usage = prune::refresh(&self.root, catalog, u64::from(limit) * GIB)?;
        self.state.lock().unwrap().usage = usage;
        Ok(())
    }
    pub fn observe(&self, catalog: &rpe_catalog::Catalog, limit: u32) {
        let Some(path) = catalog.path() else { return };
        let mut state = self.state.lock().unwrap();
        let count = catalog.change_count();
        if state.busy
            || state.last.as_ref().is_some_and(|(p, c, l)| {
                p == path
                    && *l == limit
                    && (*c == count || state.started.is_some_and(|t| t.elapsed().as_secs() < 3))
            })
        {
            return;
        }
        let path = path.to_owned();
        state.last = Some((path.clone(), count, limit));
        state.started = Some(Instant::now());
        state.busy = true;
        let store = self.clone();
        std::thread::spawn(move || {
            let result = store.guard().and_then(|_lock| store.update(&path));
            let mut state = store.state.lock().unwrap();
            state.busy = false;
            if result.is_err() {
                state.usage.failed = true;
            }
        });
    }
    pub(super) fn load(&self, i: &Input, model: &[Stamp], size: (usize, usize)) -> Option<AiPlate> {
        let mut file = fs::File::open(target(&self.root, i)?).ok()?;
        let mut stored = [0; 32];
        file.read_exact(&mut stored).ok()?;
        let expected = legacy(i)?.key(model, size).ok()?;
        if stored != expected {
            return None;
        }
        codec::read(&mut file, size).ok()
    }
    pub(super) fn save(&self, i: &Input, model: &[Stamp], plate: &AiPlate) -> bool {
        let Some(catalog) = i.catalog.as_deref().filter(|p| p.is_file()) else {
            return false;
        };
        let Some(k) =
            legacy(i).and_then(|input| input.key(model, (plate.width, plate.height)).ok())
        else {
            return false;
        };
        let result = (|| -> io::Result<bool> {
            let dir = catalog_dir(&self.root, catalog);
            {
                let _guard = self.guard()?;
                if prune::available(&self.root)? < 2 * GIB + plate.rgb.len() as u64 * 7 {
                    self.state.lock().unwrap().usage.low = true;
                    return Ok(false);
                }
                fs::create_dir_all(&dir)?;
            }
            let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
            temp.write_all(&k)?;
            codec::write(&mut temp, plate)?;
            let _guard = self.guard()?;
            let path = target(&self.root, i).unwrap();
            temp.persist(&path).map_err(|e| e.error)?;
            self.update(catalog)?;
            Ok(path.is_file())
        })();
        result.unwrap_or_else(|_| {
            self.state.lock().unwrap().usage.failed = true;
            false
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_cache_can_export_a_portable_result_on_request() {
        use rpe_catalog::{denoise_attachment as attachment, denoise_cache};
        let tmp = tempfile::tempdir().unwrap();
        let catalog = tmp.path().join("desktop.rpedb");
        let _db = rpe_catalog::Catalog::open(&catalog).unwrap();
        let path = tmp.path().join("photo.raw");
        fs::write(&path, b"raw").unwrap();
        let input = Input {
            catalog: Some(catalog.clone()),
            path: path.clone(),
            frame: 2,
            stamp: (3, fs::metadata(&path).unwrap().modified().ok()),
            lens: true,
            detail: true,
        };
        let store = Store {
            root: tmp.path().join("cache"),
            state: Default::default(),
        };
        let plate = AiPlate::new(4, 3, vec![[4, 8, 12]; 12]).unwrap();
        assert!(store.save(&input, &[], &plate));
        assert!(!attachment::directory(&catalog).unwrap().exists());
        let destination = tmp.path().join("Library.rpedb");
        let exported = denoise_cache::export_attachment(
            &store.root,
            &legacy(&input).unwrap(),
            &[],
            (4, 3),
            &destination,
            None,
        )
        .unwrap();
        let hash = rpe_catalog::import::hash_file(&path).unwrap();
        let identity = attachment::Identity {
            source_hash: &hash,
            frame: 2,
            lens: true,
            detail: true,
        };
        let mut file = fs::File::open(exported).unwrap();
        assert_eq!(
            &*attachment::read(&mut file, identity, (4, 3), 2, 2, None)
                .unwrap()
                .rgb,
            &[[4, 8, 12]; 2]
        );
    }

    #[test]
    fn denoise_restart_checks_original_model_and_integrity() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("test.db");
        let _catalog = rpe_catalog::Catalog::open(&db).unwrap();
        let path = tmp.path().join("photo");
        fs::write(&path, b"raw").unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let input = Input {
            catalog: Some(db),
            path: path.clone(),
            stamp: (3, Some(modified)),
            frame: 0,
            lens: false,
            detail: false,
        };
        let root = tmp.path().join("cache");
        let store = || Store {
            root: root.clone(),
            state: Default::default(),
        };
        let plate = AiPlate::new(2, 1, vec![[1, 32768, 65535], [100, 20, 0]]).unwrap();
        assert!(store().save(&input, &[], &plate));
        let load = || store().load(&input, &[], (2, 1));
        assert_eq!(load().unwrap().rgb, plate.rgb);
        let detailed = Input {
            detail: true,
            ..input.clone()
        };
        assert!(store().load(&detailed, &[], (2, 1)).is_none());
        let other = AiPlate::new(2, 1, vec![[67; 3]; 2]).unwrap();
        assert!(store().save(&detailed, &[], &other));
        assert_eq!(store().load(&detailed, &[], (2, 1)).unwrap().rgb, other.rgb);
        assert_eq!(load().unwrap().rgb, plate.rgb);
        assert!(store().load(&input, &[(1, None)], (2, 1)).is_none());
        assert!(store().load(&input, &[], (1, 2)).is_none());
        let result = target(&root, &input).unwrap();
        fs::write(&path, b"alt").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(load().is_none());
        fs::write(result, b"bad").unwrap();
        assert!(load().is_none());
    }
    #[test]
    fn denoise_only_unused_files_count_against_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = catalog_dir(root, Path::new("catalog"));
        fs::create_dir(&dir).unwrap();
        let a = source_id(Path::new("enabled"), 0);
        let b = source_id(Path::new("unused"), 0);
        let original = dir.join(format!("{a}-0.srnr"));
        let spare = dir.join(format!("{b}-3.srnr"));
        fs::write(&original, b"abc").unwrap();
        fs::write(&spare, b"1234").unwrap();
        let manifest = dir.join("enabled.json");
        fs::write(&manifest, b"?").unwrap();
        assert_eq!(prune::trim(root, 0).unwrap().protected, 7);
        let pin = |list: &[&str]| fs::write(&manifest, serde_json::to_vec(list).unwrap()).unwrap();
        pin(&[&a]);
        let before = fs::metadata(&original).unwrap().modified().unwrap();
        let u = prune::trim(root, 4).unwrap();
        assert_eq!((u.protected, u.unused), (3, 4));
        pin(&[]);
        assert_eq!(prune::trim(root, 7).unwrap().unused, 7);
        pin(&[&a]);
        assert_eq!(prune::trim(root, 0).unwrap().protected, 3);
        assert!(!spare.exists());
        let detailed = dir.join(format!("{a}-2.srnr"));
        fs::write(&detailed, b"new!").unwrap();
        pin(&[&format!("{a}:0")]);
        let usage = prune::trim(root, 4).unwrap();
        assert_eq!((usage.protected, usage.unused), (3, 4));
        pin(&[&format!("{a}:1")]);
        assert_eq!(prune::trim(root, 3).unwrap().protected, 4);
        assert_eq!(fs::metadata(original).unwrap().modified().unwrap(), before);
    }
}
