//! Native handoff borrows only the rendered, private JPEG files. The marker
//! lets launch recovery protect a destination that outlives the app process.
use std::{
    ffi::{c_char, CString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(super) enum Destination {
    Files,
    Share,
}

impl Destination {
    pub(super) fn is_share(self) -> bool {
        matches!(self, Self::Share)
    }

    fn unavailable(self) -> &'static str {
        match self {
            Self::Files => "Could not open Files. Try again.",
            Self::Share => "Could not open the share sheet. Try again.",
        }
    }
}

pub(super) fn present(
    folder: &Path,
    paths: &[PathBuf],
    destination: Destination,
    open: impl FnOnce(&[*const c_char], bool) -> bool,
) -> Result<(), String> {
    if paths.is_empty()
        || paths.iter().any(|path| {
            path.parent() != Some(folder)
                || path.extension() != Some("jpg".as_ref())
                || !path.symlink_metadata().is_ok_and(|meta| meta.is_file())
        })
    {
        return Err("Prepared JPEGs are unavailable. Export the photos again.".into());
    }
    let paths = paths
        .iter()
        .map(|path| CString::new(path.as_os_str().as_bytes()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let pointers = paths.iter().map(|path| path.as_ptr()).collect::<Vec<_>>();
    let marker = folder.join("shared");
    std::fs::File::create(&marker).map_err(|error| error.to_string())?;
    if open(&pointers, destination.is_share()) {
        Ok(())
    } else {
        let _ = std::fs::remove_file(marker);
        Err(destination.unavailable().into())
    }
}

pub(super) enum Outcome {
    Completed,
    Retry(Option<&'static str>),
}

/// The native side reports completion only after the Files picker or share
/// activity has finished. Cancelled and failed activities can retry the bytes.
pub(super) fn finish(folder: &Path, status: i32) -> Option<Outcome> {
    let outcome = match status {
        0 => return None,
        1 => Outcome::Completed,
        2 => Outcome::Retry(None),
        3 => Outcome::Retry(Some(
            "Files saved part of the batch. Choose a destination again or discard the prepared JPEGs.",
        )),
        _ => Outcome::Retry(Some("Could not share the JPEGs. Try again.")),
    };
    let _ = std::fs::remove_file(folder.join("shared"));
    Some(outcome)
}
