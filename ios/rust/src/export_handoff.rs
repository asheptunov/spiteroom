//! Native handoff borrows only the rendered, private JPEG files. The marker
//! lets launch recovery protect a destination that outlives the app process.
use std::{
    ffi::{c_char, CString},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};
use tempfile::TempDir;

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

#[derive(Default)]
pub(super) struct Handoff {
    // After a scene disconnect, a recipient might still be reading these
    // immutable JPEG URLs. Retain the folder for normal launch recovery even
    // if Gallery retries or discards its prepared result in the meantime.
    retained: bool,
}

impl Handoff {
    pub(super) fn present(
        &self,
        folder: &mut TempDir,
        paths: &[PathBuf],
        destination: Destination,
        open: impl FnOnce(&[*const c_char], bool) -> bool,
    ) -> Result<(), String> {
        if paths.is_empty()
            || paths.iter().any(|path| {
                path.parent() != Some(folder.path())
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
        let marker = folder.path().join("shared");
        std::fs::File::create(&marker).map_err(|error| error.to_string())?;
        if open(&pointers, destination.is_share()) {
            // The native activity can outlive this Rust report. A confirmed
            // terminal callback returns normal cleanup ownership to Gallery.
            folder.disable_cleanup(true);
            Ok(())
        } else {
            if !self.retained {
                let _ = std::fs::remove_file(marker);
            }
            Err(destination.unavailable().into())
        }
    }

    /// A confirmed native completion releases the marker unless an earlier
    /// interrupted destination may still be using these same URLs.
    pub(super) fn finish(&mut self, folder: &mut TempDir, status: i32) -> Option<Outcome> {
        let outcome = match status {
        0 => return None,
        1 => Outcome::Completed,
        2 => Outcome::Retry(None),
        3 => Outcome::Retry(Some(
            "Files saved part of the batch. Choose a destination again or discard the prepared JPEGs.",
        )),
        5 => {
            self.retained = true;
            folder.disable_cleanup(true);
            // Refresh the handoff grace period at interruption, even if the
            // activity was open for a long time before the scene disconnected.
            let _ = std::fs::File::create(folder.path().join("shared"));
            Outcome::Retry(Some("Export destination interrupted. Choose a destination again."))
        }
        _ => Outcome::Retry(Some("Could not complete the export. Try again.")),
    };
        if !self.retained {
            folder.disable_cleanup(false);
            let _ = std::fs::remove_file(folder.path().join("shared"));
        }
        Some(outcome)
    }
}

pub(super) enum Outcome {
    Completed,
    Retry(Option<&'static str>),
}
