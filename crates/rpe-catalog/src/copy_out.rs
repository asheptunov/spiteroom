//! Copying photos' files out of the library, into any folder.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::file_ops::{OnCollision, PendingFile, Publication, PublishError};

/// A file opened to be copied.
pub struct Source {
    pub reader: Box<dyn Read>,
    pub modified: Option<SystemTime>,
}

impl Source {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let modified = file.metadata().and_then(|m| m.modified()).ok();
        let reader = Box::new(file);
        Ok(Self { reader, modified })
    }
}

/// What became of every file in a [`copy_files`] run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CopyReport {
    /// The new files.
    pub copied: Vec<PathBuf>,
    /// Originals that could not be copied, and why.
    pub failed: Vec<(PathBuf, String)>,
    /// Originals that a cancellation left out.
    pub cancelled: Vec<PathBuf>,
}

const GONE: &str = "the destination folder is not available. Check that its drive is connected";

/// Copy `files` into the existing folder `dir`. A taken name gets a suffix,
/// `photo-1.arw`, even if it is taken at the last moment. Nothing is
/// overwritten, and a file that fails or is cancelled leaves no partial copy.
///
/// `cancel` is checked between reads. A file already read to its end is still
/// verified and published. `progress` receives the number of files dealt with.
pub fn copy_files(
    files: &[PathBuf],
    dir: &Path,
    open: &dyn Fn(&Path) -> io::Result<Source>,
    cancel: &AtomicBool,
    progress: &dyn Fn(usize),
) -> CopyReport {
    let mut report = CopyReport::default();
    for (n, src) in files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled.extend_from_slice(&files[n..]);
            break;
        }
        let copy = open(src)
            .map_err(|e| e.to_string())
            .and_then(|source| copy_file(source, src, dir, cancel).map_err(reason));
        match copy {
            Ok(copy) => report.copied.push(copy),
            Err(_) if cancel.load(Ordering::Relaxed) => report.cancelled.push(src.clone()),
            // An unplugged drive gives a different system error at each step.
            Err(_) if !dir.is_dir() => report.failed.push((src.clone(), GONE.into())),
            Err(reason) => report.failed.push((src.clone(), reason)),
        }
        progress(n + 1);
    }
    report
}

fn copy_file(
    source: Source,
    src: &Path,
    dir: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, PublishError> {
    let mut pending = PendingFile::create(dir)?;
    let reader = Cancellable {
        reader: source.reader,
        cancel,
    };
    pending.copy_from(reader, source.modified)?;
    let name = src.file_name().unwrap_or_default();
    Ok(match pending.publish(name, OnCollision::Suffix)? {
        Publication::Created(file) => file.keep().0,
        Publication::Existing(path) => path,
    })
}

/// Fails once `cancel` is set, which makes [`PendingFile`] clean up.
struct Cancellable<'a> {
    reader: Box<dyn Read>,
    cancel: &'a AtomicBool,
}

impl Read for Cancellable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        Ok(n)
    }
}

/// Leaves out the private filename, which means nothing to the person.
fn reason(error: PublishError) -> String {
    match error {
        PublishError::Io { source, .. } => source.to_string(),
        PublishError::VerificationFailed { .. } => "the copy did not match the original".into(),
        other => other.to_string(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Runs `during` at every read, like something else happening mid-copy.
    struct Meanwhile<F> {
        bytes: &'static [u8],
        during: F,
    }

    impl<F: FnMut() -> io::Result<()>> Read for Meanwhile<F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (self.during)()?;
            // Small reads, so that a file takes several.
            let n = buf.len().min(2);
            self.bytes.read(&mut buf[..n])
        }
    }

    fn meanwhile(during: impl FnMut() -> io::Result<()> + 'static) -> io::Result<Source> {
        Ok(Source {
            reader: Box::new(Meanwhile {
                bytes: b"ours",
                during,
            }),
            modified: None,
        })
    }

    fn files(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|n| Path::new("card").join(n)).collect()
    }

    fn entries(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn a_name_taken_during_the_copy_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("IMG.arw");
        let open = |_: &Path| {
            let taken = taken.clone();
            meanwhile(move || fs::write(&taken, b"theirs"))
        };
        let cancel = AtomicBool::new(false);
        let report = copy_files(&files(&["IMG.arw"]), dir.path(), &open, &cancel, &|_| {});
        let copy = dir.path().join("IMG-1.arw");
        assert_eq!(report.copied, std::slice::from_ref(&copy));
        assert_eq!(fs::read(copy).unwrap(), b"ours");
        assert_eq!(fs::read(&taken).unwrap(), b"theirs");
        assert_eq!(entries(dir.path()), 2);
    }

    #[test]
    fn a_destination_that_disappears_is_the_reason_for_every_file_left() {
        let parent = tempfile::tempdir().unwrap();
        let dir = parent.path().join("stick");
        fs::create_dir(&dir).unwrap();
        let (stick, opened) = (dir.clone(), std::cell::Cell::new(0));
        let open = move |_: &Path| {
            if opened.replace(opened.get() + 1) == 1 {
                fs::remove_dir_all(&stick)?;
            }
            meanwhile(|| Ok(()))
        };
        let names = files(&["a.arw", "b.arw", "c.arw"]);
        let cancel = AtomicBool::new(false);
        let report = copy_files(&names, &dir, &open, &cancel, &|_| {});
        assert_eq!(report.copied, [dir.join("a.arw")]);
        let failed = names[1..].iter().map(|n| (n.clone(), GONE.to_string()));
        assert_eq!(report.failed, failed.collect::<Vec<_>>());
        assert!(!dir.exists(), "not created again");
    }

    #[test]
    fn simultaneous_copies_with_one_name_all_land() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let sources: Vec<_> = (0..4u8)
            .map(|n| {
                let folder = dir.path().join(n.to_string());
                fs::create_dir(&folder).unwrap();
                fs::write(folder.join("IMG.arw"), [n; 9]).unwrap();
                folder.join("IMG.arw")
            })
            .collect();
        let start = std::sync::Barrier::new(sources.len());
        std::thread::scope(|s| {
            for (n, src) in sources.iter().enumerate() {
                let (start, out) = (&start, &out);
                s.spawn(move || {
                    start.wait();
                    let src = std::slice::from_ref(src);
                    let cancel = AtomicBool::new(false);
                    let report = copy_files(src, out, &Source::open, &cancel, &|_| {});
                    assert_eq!(fs::read(&report.copied[0]).unwrap(), [n as u8; 9]);
                });
            }
        });
        assert_eq!(entries(&out), sources.len());
    }

    #[test]
    fn a_failed_file_leaves_nothing_and_the_rest_are_copied() {
        let dir = tempfile::tempdir().unwrap();
        let open = |path: &Path| match path.file_stem().unwrap().to_str().unwrap() {
            "gone" => Err(io::Error::other("not there")),
            "broken" => {
                let mut reads = 0;
                meanwhile(move || {
                    reads += 1;
                    if reads > 1 {
                        return Err(io::Error::other("unplugged"));
                    }
                    Ok(())
                })
            }
            _ => meanwhile(|| Ok(())),
        };
        let files = files(&["gone.arw", "broken.arw", "good.arw"]);
        let seen = std::cell::RefCell::new(Vec::new());
        let progress = |n| seen.borrow_mut().push(n);
        let cancel = AtomicBool::new(false);
        let report = copy_files(&files, dir.path(), &open, &cancel, &progress);
        assert_eq!(report.copied, [dir.path().join("good.arw")]);
        let failed = [
            (files[0].clone(), "not there".into()),
            (files[1].clone(), "unplugged".into()),
        ];
        assert_eq!(report.failed, failed);
        assert_eq!(entries(dir.path()), 1);
        assert_eq!(*seen.borrow(), [1, 2, 3]);
    }

    #[test]
    fn cancelling_removes_the_unfinished_file_and_names_what_was_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let open = |path: &Path| {
            let (cancel, stop) = (cancel.clone(), path.ends_with("b.arw"));
            meanwhile(move || {
                cancel.fetch_or(stop, Ordering::Relaxed);
                Ok(())
            })
        };
        let files = files(&["a.arw", "b.arw", "c.arw"]);
        let report = copy_files(&files, dir.path(), &open, &cancel, &|_| {});
        assert_eq!(report.copied, [dir.path().join("a.arw")]);
        assert_eq!(report.cancelled, files[1..]);
        assert!(report.failed.is_empty());
        assert_eq!(entries(dir.path()), 1);
    }
}
