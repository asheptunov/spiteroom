//! Put finished export bytes on disk without risking a file the user did not
//! agree to replace (#528).
//!
//! * A new name is created exclusively, so a file that appeared while the photo
//!   was rendering is kept and the export takes the next free name.
//! * A replacement the user confirmed is written beside the target and renamed
//!   over it, so a failure leaves the previous file whole.
//!
//! An interrupted *new* export can still leave a partial file. Closing that gap
//! needs an atomic no-overwrite publish (`rpe_catalog::file_ops`, #523).

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// What to write. A seam so tests can fail part-way, as a full disk does.
pub(crate) type Fill<'a> = dyn Fn(&mut File) -> io::Result<()> + 'a;

/// Write to `dest`, returning the name actually used. With `replace`, `dest`
/// may be overwritten; otherwise an existing file is never touched.
pub(crate) fn publish(dest: &Path, replace: bool, fill: &Fill<'_>) -> io::Result<PathBuf> {
    if replace {
        replace_file(dest, fill)?;
        return Ok(dest.to_owned());
    }
    let dir = dest.parent().unwrap_or(Path::new(""));
    let name = dest
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
        .to_string_lossy();
    let mut used = HashSet::new();
    let mut candidate = dest.to_owned();
    loop {
        match create(&candidate, fill) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                used.insert(candidate);
                candidate = crate::unique_export_path(dir, &name, &mut used);
            }
            result => return result.map(|()| candidate),
        }
    }
}

/// Create `path`, which must not exist, and remove it again if filling fails.
fn create(path: &Path, fill: &Fill<'_>) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let result = fill(&mut file)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn replace_file(dest: &Path, fill: &Fill<'_>) -> io::Result<()> {
    let mut temp = dest.as_os_str().to_owned();
    temp.push(format!(".{}.exporting", std::process::id()));
    let temp = PathBuf::from(temp);
    // A leftover from an interrupted run of this process id is ours to reuse.
    let _ = std::fs::remove_file(&temp);
    create(&temp, fill)?;
    std::fs::rename(&temp, dest).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// Whether writing `dest` would land on the original at `original`.
pub(crate) fn is_original(dest: &Path, original: &Path) -> bool {
    if dest == original {
        return true;
    }
    matches!(
        (dest.canonicalize(), original.canonicalize()),
        (Ok(a), Ok(b)) if a == b
    )
}
