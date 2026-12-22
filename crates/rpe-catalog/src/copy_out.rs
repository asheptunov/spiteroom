//! Copying a photo's file out of the library, into any folder.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::file_ops::{OnCollision, PendingFile, Publication, PublishError};

/// Copy `src` into the existing folder `dir` and return the copy's path. A
/// taken name gets a suffix, `photo-1.arw`, even if it is taken at the last
/// moment. Nothing is overwritten, and a failure leaves no partial copy.
pub fn copy_to_folder(src: &Path, dir: &Path) -> Result<PathBuf, PublishError> {
    let failed = |source: io::Error| PublishError::Io {
        path: src.to_path_buf(),
        source,
    };
    let file = File::open(src).map_err(failed)?;
    let modified = file.metadata().and_then(|m| m.modified()).ok();
    copy_reader(file, modified, src, dir)
}

fn copy_reader(
    reader: impl Read,
    modified: Option<SystemTime>,
    src: &Path,
    dir: &Path,
) -> Result<PathBuf, PublishError> {
    let mut pending = PendingFile::create(dir)?;
    pending.copy_from(reader, modified)?;
    let name = src.file_name().unwrap_or_default();
    Ok(match pending.publish(name, OnCollision::Suffix)? {
        Publication::Created(file) => file.keep().0,
        Publication::Existing(path) => path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Another program writes a file with the same name while this one copies.
    struct Interrupted<'a> {
        bytes: &'a [u8],
        taken: &'a Path,
    }

    impl Read for Interrupted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            fs::write(self.taken, b"theirs")?;
            self.bytes.read(buf)
        }
    }

    #[test]
    fn a_name_taken_during_the_copy_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("IMG.arw");
        let reader = Interrupted {
            bytes: b"ours",
            taken: &taken,
        };
        let copy = copy_reader(reader, None, Path::new("card/IMG.arw"), dir.path()).unwrap();
        assert_eq!(copy, dir.path().join("IMG-1.arw"));
        assert_eq!(fs::read(copy).unwrap(), b"ours");
        assert_eq!(fs::read(taken).unwrap(), b"theirs");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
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
                    let copy = copy_to_folder(src, out).unwrap();
                    assert_eq!(fs::read(copy).unwrap(), [n as u8; 9]);
                });
            }
        });
        assert_eq!(fs::read_dir(&out).unwrap().count(), sources.len());
    }

    #[test]
    fn a_failed_copy_leaves_nothing() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("unplugged"))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        copy_reader(Broken, None, Path::new("IMG.arw"), dir.path()).unwrap_err();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
