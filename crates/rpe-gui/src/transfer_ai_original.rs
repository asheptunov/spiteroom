use rpe_catalog::file_ops::FileIdentity;
use std::path::Path;

/// Detect changes between worker byte verification and the UI commit without
/// rereading the entire original on the UI thread. On Unix, ctime also catches
/// rewrites that restore mtime.
#[derive(PartialEq, Eq)]
pub(super) struct FileStamp {
    identity: FileIdentity,
    #[cfg(unix)]
    change_time: (i64, i64),
}

impl FileStamp {
    pub(super) fn read(path: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        let change_time = {
            use std::os::unix::fs::MetadataExt;
            let meta = path.metadata()?;
            (meta.ctime(), meta.ctime_nsec())
        };
        Ok(Self {
            identity: FileIdentity::read(path)?,
            #[cfg(unix)]
            change_time,
        })
    }
}

pub(super) fn verified_file(path: &Path, expected_hash: &str) -> Result<FileIdentity, String> {
    let identity = FileIdentity::read_with_hash(path).map_err(|error| error.to_string())?;
    if identity.sha256() != Some(expected_hash) {
        return Err("A destination original differs from the catalog.".into());
    }
    Ok(identity)
}
