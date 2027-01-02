//! Local content-addressed storage for standalone creative XMP looks (#587).
//! Only the SHA-256 digest belongs to a version, history entry, snapshot or saved edit.
//! Never substitutes or resolves a base DCP by the look's CameraProfile name.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rpe_core::{
    dcp::{CreativeLook, LookId, ResolvedLook},
    CoreError, DevelopSettings, ProcessVersion, Profile,
};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum LookError {
    #[error("Switch to V2 before choosing a creative look.")]
    RequiresV2,
    #[error("Select a local camera profile before applying a creative look.")]
    RequiresDcp,
    #[error("This creative look is missing. Select the original look again.")]
    Missing(LookId),
    #[error("The saved creative look has changed. Check the local looks folder.")]
    Changed(LookId),
    #[error("The creative look must be a regular file in the local looks folder.")]
    InvalidStore,
    #[error("Unable to access the local creative look. {0}")]
    Io(#[from] io::Error),
    #[error("Unable to use the creative look. {0}")]
    Invalid(#[from] CoreError),
}

type Result<T> = std::result::Result<T, LookError>;

#[derive(Clone, Debug)]
pub struct LookStore {
    root: PathBuf,
}

impl LookStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Use the actual catalog path selected by the application.
    pub fn for_catalog(catalog_path: &Path) -> Self {
        Self::new(catalog_path.with_file_name("xmp-looks"))
    }

    /// Validate, register by SHA-256, and bind a local XMP look onto a V2 DCP edit.
    pub fn bind(&self, settings: &mut DevelopSettings, selected: &Path) -> Result<LookId> {
        require_v2_dcp(settings)?;
        if !selected.metadata()?.is_file() {
            return Err(LookError::InvalidStore);
        }
        let bytes = CreativeLook::read_bytes(selected)?;
        CreativeLook::parse(&bytes)?;
        let id = digest(&bytes);
        self.register(id, &bytes)?;
        settings.creative_look = Some(id);
        Ok(id)
    }

    /// Verify a saved look copy and return its display name.
    pub fn name(&self, id: LookId) -> Result<String> {
        Ok(CreativeLook::parse(&self.load(id)?)?.name)
    }

    /// List verified looks stored beside this catalog.
    pub fn available(&self) -> Result<Vec<(LookId, String)>> {
        let mut choices = Vec::new();
        for id in self.ids()? {
            if let Ok(name) = self.name(id) {
                choices.push((id, name));
            }
        }
        choices.sort_by_cached_key(|(id, name)| (name.to_lowercase(), id.to_string()));
        Ok(choices)
    }

    /// Registered IDs, including copies that fail validation, for diagnostics.
    pub fn ids(&self) -> Result<Vec<LookId>> {
        match self.check_root() {
            Err(LookError::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            other => other?,
        }
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let file = entry?.file_name();
            if let Some(id) = file
                .to_str()
                .and_then(|s| s.strip_suffix(".xmp"))
                .and_then(|s| s.parse().ok())
            {
                ids.push(id);
            }
        }
        ids.sort_by_key(|id: &LookId| id.to_string());
        Ok(ids)
    }

    /// Resolve a saved creative look for rendering. Returns `Ok(None)` when absent.
    pub fn resolve(&self, settings: &DevelopSettings) -> Result<Option<Arc<ResolvedLook>>> {
        let Some(id) = settings.creative_look else {
            return Ok(None);
        };
        require_v2_dcp(settings)?;
        let bytes = self.load(id)?;
        let look = CreativeLook::parse(&bytes)?;
        Ok(Some(Arc::new(ResolvedLook::new(id, look))))
    }

    fn register(&self, id: LookId, bytes: &[u8]) -> Result<()> {
        match self.load(id) {
            Ok(_) => return Ok(()),
            Err(LookError::Missing(_)) => {}
            Err(error) => return Err(error),
        }
        fs::create_dir_all(&self.root)?;
        self.check_root()?;
        let path = self.path(id);
        match File::create_new(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(path);
                    return Err(error.into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.load(id)?;
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn path(&self, id: LookId) -> PathBuf {
        self.root.join(format!("{id}.xmp"))
    }

    fn check_root(&self) -> Result<()> {
        if !self.root.symlink_metadata()?.is_dir() {
            return Err(LookError::InvalidStore);
        }
        Ok(())
    }

    pub(crate) fn load(&self, id: LookId) -> Result<Vec<u8>> {
        let read = || -> Result<Vec<u8>> {
            self.check_root()?;
            let path = self.path(id);
            if !path.symlink_metadata()?.is_file() {
                return Err(LookError::InvalidStore);
            }
            let bytes = CreativeLook::read_bytes(&path)?;
            if digest(&bytes) != id {
                return Err(LookError::Changed(id));
            }
            Ok(bytes)
        };
        match read() {
            Err(LookError::Io(e) | LookError::Invalid(CoreError::Io(e)))
                if e.kind() == io::ErrorKind::NotFound =>
            {
                Err(LookError::Missing(id))
            }
            result => result,
        }
    }
}

fn digest(bytes: &[u8]) -> LookId {
    LookId::from_sha256(Sha256::digest(bytes).into())
}

fn require_v2_dcp(settings: &DevelopSettings) -> Result<()> {
    if settings.process_version != ProcessVersion::V2 {
        return Err(LookError::RequiresV2);
    }
    if !matches!(settings.profile, Profile::Dcp(_)) {
        return Err(LookError::RequiresDcp);
    }
    Ok(())
}
