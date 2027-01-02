//! One atomically replaced result per catalog, original, frame and lens preparation.
//! Amount and manual adjustments are downstream of this camera RGB result.
use super::{Input, Stamp};
use rpe_core::denoise_codec as codec;
use rpe_core::AiPlate;
use sha2::{Digest, Sha256};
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
fn digest(p: &Path, tag: u32) -> String {
    let path: PathBuf = p.components().collect();
    format!(
        "{:x}",
        Sha256::new()
            .chain_update(path.as_os_str().as_encoded_bytes())
            .chain_update(tag.to_le_bytes())
            .finalize()
    )
}
fn source_id(p: &Path, f: u32) -> String {
    digest(p, f)
}
fn catalog_dir(root: &Path, p: &Path) -> PathBuf {
    root.join(digest(p, 0))
}
fn target(root: &Path, i: &Input) -> Option<PathBuf> {
    let dir = catalog_dir(root, i.catalog.as_deref()?);
    Some(dir.join(format!(
        "{}-{}.srnr",
        source_id(&i.path, i.frame),
        u8::from(i.lens) | (u8::from(i.detail) << 1)
    )))
}
fn key(input: &Input, model: &[Stamp], size: (usize, usize)) -> Option<([u8; 32], String)> {
    let mut file = fs::File::open(&input.path).ok()?;
    let matches = |m: fs::Metadata| (m.len(), m.modified().ok()) == input.stamp;
    if !matches(file.metadata().ok()?) {
        return None;
    }
    let mut hash = Sha256::new()
        .chain_update(if input.detail { b"srnr-v2" } else { b"srnr-v1" })
        .chain_update(
            serde_json::to_vec(&(input.stamp, input.frame, input.lens, model, size)).ok()?,
        );
    let mut source_hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        source_hash.update(&buf[..n]);
    }
    matches(file.metadata().ok()?).then(|| {
        (
            hash.finalize().into(),
            format!("{:x}", source_hash.finalize()),
        )
    })
}
/// A sibling directory is an explicit opt-in to carrying verified results.
/// Ordinary cache maintenance does not prune the portable attachments.
fn attach(input: &Input, source_hash: &str, plate: &AiPlate) {
    use rpe_catalog::denoise_attachment as attachment;
    let identity = attachment::Identity {
        source_hash,
        frame: input.frame,
        lens: input.lens,
        detail: input.detail,
    };
    let Some(path) = input
        .catalog
        .as_deref()
        .and_then(|catalog| attachment::path(catalog, identity))
    else {
        return;
    };
    let Some(dir) = path.parent().filter(|dir| dir.is_dir()) else {
        return;
    };
    let result = (|| -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        attachment::write(&mut tmp, identity, plate)?;
        tmp.persist(path).map_err(|err| err.error)?;
        Ok(())
    })();
    if let Err(error) = result {
        log::warn!("Could not save portable AI denoise result: {error}");
    }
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
        let (expected, source_hash) = key(i, model, size)?;
        if stored != expected {
            return None;
        }
        let plate = codec::read(&mut file, size).ok()?;
        attach(i, &source_hash, &plate);
        Some(plate)
    }
    pub(super) fn save(&self, i: &Input, model: &[Stamp], plate: &AiPlate) -> bool {
        let Some(catalog) = i.catalog.as_deref().filter(|p| p.is_file()) else {
            return false;
        };
        let Some((k, source_hash)) = key(i, model, (plate.width, plate.height)) else {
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
            attach(i, &source_hash, plate);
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
