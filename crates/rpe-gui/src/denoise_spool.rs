//! Per-catalog backing for selected results. Only workers perform disk I/O.
//! Anonymous files disappear on last close, including process termination.
use super::Input;
use crate::denoise_recent::Stamp;
use rpe_core::AiPlate;
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const LIMIT: usize = 16 * 1024 * 1024 * 1024;
const CHUNK: usize = 16_384;

struct Saved {
    input: Input,
    dir: PathBuf,
    model: Vec<Stamp>,
    size: (usize, usize),
    file: Arc<Mutex<File>>,
}
impl Saved {
    fn bytes(&self) -> usize {
        self.size.0 * self.size.1 * 6
    }
}

#[derive(Default)]
pub(crate) struct Session {
    wanted: Mutex<Vec<(PathBuf, u32)>>,
    files: Mutex<Vec<Saved>>,
    writer: Mutex<()>,
    warning: Mutex<Option<String>>,
}

impl Session {
    pub fn select(&self, path: &Path, frame: u32) -> bool {
        let mut wanted = self.wanted.lock().unwrap();
        if !wanted.iter().any(|(p, f)| p == path && *f == frame) {
            wanted.push((path.to_owned(), frame));
            return true;
        }
        false
    }

    pub fn take_warning(&self) -> Option<String> {
        self.warning.lock().unwrap().take()
    }

    fn warn(&self, reason: impl std::fmt::Display) {
        *self.warning.lock().unwrap() = Some(format!(
            "Could not keep a temporary denoise result. Export may denoise again. {reason}"
        ));
    }

    pub(super) fn save(&self, input: &Input, dir: &Path, model: &[Stamp], plate: &AiPlate) {
        if !self
            .wanted
            .lock()
            .unwrap()
            .iter()
            .any(|(p, f)| p == &input.path && *f == input.frame)
        {
            return;
        }
        let _writer = self.writer.lock().unwrap();
        let size = (plate.width, plate.height);
        let used = {
            let mut files = self.files.lock().unwrap();
            if files
                .iter()
                .any(|e| e.input == *input && e.dir == dir && e.model == model && e.size == size)
            {
                return;
            }
            files.retain(|e| {
                e.input.path != input.path
                    || e.input.frame != input.frame
                    || e.input.lens != input.lens
                    || e.input.detail != input.detail
            });
            files.iter().map(Saved::bytes).sum::<usize>()
        };
        if used + std::mem::size_of_val(plate.rgb.as_slice()) > LIMIT {
            self.warn("The 16 GiB session limit was reached.");
            return;
        }
        match store(plate) {
            Ok(file) => self.files.lock().unwrap().push(Saved {
                input: input.clone(),
                dir: dir.to_owned(),
                model: model.to_vec(),
                size,
                file: Arc::new(Mutex::new(file)),
            }),
            Err(e) => self.warn(e),
        }
    }

    pub(super) fn load(
        &self,
        input: &Input,
        dir: &Path,
        model: &[Stamp],
        size: (usize, usize),
    ) -> Option<AiPlate> {
        let file = self
            .files
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.input == *input && e.dir == dir && e.model == model && e.size == size)?
            .file
            .clone();
        let result = restore(&mut file.lock().unwrap(), size);
        match result {
            Ok(plate) => Some(plate),
            Err(e) => {
                self.files
                    .lock()
                    .unwrap()
                    .retain(|s| !Arc::ptr_eq(&s.file, &file));
                self.warn(e);
                None
            }
        }
    }
}

fn store(plate: &AiPlate) -> io::Result<File> {
    let mut file = tempfile::tempfile()?;
    let mut bytes = Vec::with_capacity(CHUNK * 6);
    for chunk in plate.rgb.chunks(CHUNK) {
        bytes.clear();
        for p in chunk {
            for c in p {
                bytes.extend_from_slice(&c.to_ne_bytes());
            }
        }
        file.write_all(&bytes)?;
    }
    Ok(file)
}

fn restore(file: &mut File, (w, h): (usize, usize)) -> io::Result<AiPlate> {
    file.rewind()?;
    let mut pixels = vec![[0; 3]; w * h];
    let mut bytes = vec![0; CHUNK * 6];
    for chunk in pixels.chunks_mut(CHUNK) {
        file.read_exact(&mut bytes[..chunk.len() * 6])?;
        for (p, b) in chunk.iter_mut().zip(bytes.chunks_exact(6)) {
            *p = std::array::from_fn(|i| u16::from_ne_bytes([b[2 * i], b[2 * i + 1]]));
        }
    }
    AiPlate::new(w, h, pixels).ok_or_else(|| io::Error::other("Invalid denoise result size"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::denoise_reuse::Plates;
    #[test]
    fn denoise_session_reuses_a_selection_after_every_preview_is_evicted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let plates = Plates::default();
        let session = Arc::new(Session::default());
        let key = |id| Input {
            path: dir.join(format!("{id}.raw")),
            catalog: Some(dir.join("a.db")),
            frame: 0,
            lens: false,
            detail: false,
            stamp: (3, None),
        };
        let dims = (CHUNK + 1, 1);
        let model = rpe_ai::denoise_store::stamp(dir);
        let mut runs = 0;
        for i in [1, 2, 3, 4, 2, 3, 1, 4] {
            let input = key(i);
            plates.select(&session, &input.path, 0);
            if plates.find(&input, dir, dims).is_none() {
                runs += 1;
                let plate = AiPlate::new(dims.0, dims.1, vec![[i, 256, u16::MAX]; dims.0]).unwrap();
                plates.publish(input, dir.to_owned(), model.clone(), &plate);
            }
        }
        assert_eq!(runs, 4);
        for i in 1..=4 {
            let input = key(i);
            let plate = plates.find(&input, dir, dims).unwrap();
            assert_eq!(plate.rgb.as_slice(), vec![[i, 256, u16::MAX]; dims.0]);
            assert!(plates
                .find(
                    &Input {
                        stamp: (4, None),
                        ..input.clone()
                    },
                    dir,
                    dims
                )
                .is_none());
            assert!(plates
                .find(
                    &Input {
                        lens: true,
                        ..input.clone()
                    },
                    dir,
                    dims
                )
                .is_none());
            assert!(plates
                .find(
                    &Input {
                        frame: 1,
                        ..input.clone()
                    },
                    dir,
                    dims
                )
                .is_none());
            assert!(plates.find(&input, dir, (1, dims.0)).is_none());
        }
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
        session.files.lock().unwrap()[0]
            .file
            .lock()
            .unwrap()
            .set_len(0)
            .unwrap();
        assert!(plates.find(&key(1), dir, dims).is_none());
        assert!(session
            .take_warning()
            .unwrap()
            .contains("Export may denoise again"));
        std::fs::write(dir.join(rpe_ai::denoise::GRAPH.name), b"changed").unwrap();
        assert!(plates.find(&key(2), dir, dims).is_none());
        drop(session);
        assert!(plates.session().is_none());
    }
}
