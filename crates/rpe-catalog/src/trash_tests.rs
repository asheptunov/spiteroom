use super::*;
use crate::recycle_bin::{Bin, BinSettings};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;

const MB: u64 = 1024 * 1024;

/// Two drives, `one` and `two`, named by the file's folder.
struct FakeBins<'a> {
    limit_mb: u32,
    used: u64,
    lookups: &'a Cell<usize>,
}

impl RecycleBins for FakeBins<'_> {
    fn bin_for(&self, path: &Path) -> io::Result<BinState> {
        Ok(BinState::Limited(BinSettings {
            volume: path.parent().unwrap().to_path_buf(),
            bins: vec![Bin {
                max_capacity_mb: Some(self.limit_mb),
                ..Default::default()
            }],
            drive_bytes: 1000 * MB,
            ..Default::default()
        }))
    }

    fn used_bytes(&self, _volume: &Path) -> io::Result<u64> {
        self.lookups.set(self.lookups.get() + 1);
        Ok(self.used)
    }
}

fn files(dir: &Path, drive: &str, count: usize, size: u64) -> Vec<PathBuf> {
    let folder = dir.join(drive);
    fs::create_dir(&folder).unwrap();
    (0..count)
        .map(|n| {
            let path = folder.join(format!("{n}.arw"));
            fs::File::create(&path).unwrap().set_len(size).unwrap();
            path
        })
        .collect()
}

fn erase(path: &Path) -> Sent {
    fs::remove_file(path).map_err(|e| e.to_string())
}

#[test]
fn a_batch_never_overflows_the_bin_with_its_own_files() {
    let dir = tempfile::tempdir().unwrap();
    let one = files(dir.path(), "one", 10, MB);
    let two = files(dir.path(), "two", 1, MB);
    let lookups = Cell::new(0);
    let bins = FakeBins {
        limit_mb: 8,
        used: 2 * MB,
        lookups: &lookups,
    };
    let sent = Cell::new(0u64);
    let mut trash = Trash::with_bins(
        |path| {
            sent.set(sent.get() + fs::metadata(path).unwrap().len());
            erase(path)
        },
        bins,
    );
    let results: Vec<_> = one.iter().map(|path| trash.take(path)).collect();
    let accepted = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(accepted, 5, "each file fits alone, but not all together");
    assert!(2 * MB + sent.get() <= 8 * MB);
    for (path, result) in one.iter().zip(&results).skip(accepted) {
        assert!(result.as_ref().unwrap_err().contains("too full"));
        assert!(path.exists());
    }
    trash.take(&two[0]).expect("another drive has its own bin");
    assert_eq!(lookups.get(), 2, "one slow lookup per drive");
}

#[test]
fn the_bin_is_checked_before_every_file_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let path = files(dir.path(), "one", 1, 1).remove(0);
    struct Refuses(BinStateFn);
    type BinStateFn = fn() -> io::Result<BinState>;
    impl RecycleBins for Refuses {
        fn bin_for(&self, _: &Path) -> io::Result<BinState> {
            (self.0)()
        }
        fn used_bytes(&self, _: &Path) -> io::Result<u64> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
    let states: [BinStateFn; 3] = [
        || Ok(BinState::Absent),
        || Err(io::ErrorKind::PermissionDenied.into()),
        || Ok(BinState::Limited(BinSettings::default())), // usage unknown
    ];
    for state in states {
        let mut trash = Trash::with_bins(|_| panic!("the Trash was called"), Refuses(state));
        trash.take(&path).unwrap_err();
        assert!(path.exists());
    }
}

#[test]
fn a_trash_that_only_claims_success_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = files(dir.path(), "one", 1, 1).remove(0);
    let asked = RefCell::new(Vec::new());
    let mut trash = Trash::with_bins(
        |p| {
            asked.borrow_mut().push(p.to_path_buf());
            Ok(())
        },
        crate::recycle_bin::TrashDecides,
    );
    trash.take(&path).unwrap_err();
    drop(trash);
    assert_eq!(asked.into_inner(), [path]);
}

/// What the app and the command line use. The drive cannot be identified through
/// a folder that does not exist, whatever this computer's settings are.
#[cfg(windows)]
#[test]
fn the_real_recycle_bin_is_consulted_before_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let mut trash = Trash::new(|_| panic!("the Trash was called"));
    let refused = trash.take(&dir.path().join("gone").join("a.arw"));
    assert!(refused.unwrap_err().contains("settings could not be read"));
}
