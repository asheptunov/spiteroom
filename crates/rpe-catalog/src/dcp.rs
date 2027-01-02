//! Local DCP registration and lookup for both CLI and GUI. Only the digest
//! belongs to a version, history entry, snapshot or saved edit. The caller
//! selects the store root independently of all serialized photo data.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rpe_core::{
    dcp::{CameraInput, CameraProfile, ProfileId, ResolvedProfile},
    raw::dcp_input,
    CoreError, CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, Profile,
};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("Switch to V2 before choosing a local camera profile.")]
    RequiresV2,
    #[error("This camera profile is missing. Select the original profile again.")]
    Missing(ProfileId),
    #[error("The saved camera profile has changed. Check the local profile folder.")]
    Changed(ProfileId),
    #[error("Choose a profile for this camera.")]
    WrongCamera,
    #[error("HDR camera profiles aren’t supported. Choose an SDR profile.")]
    UnsupportedHdr,
    #[error("Gain maps aren’t supported. Choose another camera profile.")]
    UnsupportedGainMap,
    #[error("Select a local camera profile before enabling Camera tone.")]
    NoSelection,
    #[error(
        "This profile already has a tone curve. Choose a profile without one to use Camera tone."
    )]
    EmbeddedTone,
    #[error("The camera profile must be a regular file in the local profile folder.")]
    InvalidStore,
    #[error("Unable to access the local camera profile. {0}")]
    Io(#[from] io::Error),
    #[error("Unable to use the camera profile. {0}")]
    Invalid(#[from] CoreError),
    #[error("{0}")]
    Look(#[from] crate::look::LookError),
}

type Result<T> = std::result::Result<T, ProfileError>;

/// Common render boundary for command-line and GUI jobs. Only the application
/// supplies the opened catalog path. Built-ins also work in memory-only jobs.
pub fn renderer_for(
    catalog: Option<&Path>,
    raw: &DecodedRaw,
    path: &Path,
    settings: &DevelopSettings,
) -> Result<CpuRenderer> {
    let dcp = match settings.profile {
        Profile::Dcp(id) => {
            let store = ProfileStore::for_catalog(catalog.ok_or(ProfileError::Missing(id))?);
            store.resolve(settings, raw, path)?
        }
        _ => None,
    };
    let creative_look = if settings.creative_look.is_some() {
        let catalog_path = catalog.ok_or_else(|| {
            ProfileError::Look(crate::look::LookError::Missing(
                settings.creative_look.unwrap(),
            ))
        })?;
        crate::look::LookStore::for_catalog(catalog_path).resolve(settings)?
    } else {
        None
    };
    Ok(CpuRenderer {
        dcp,
        creative_look,
        ..Default::default()
    })
}

#[derive(Clone, Debug)]
pub struct ProfileSummary {
    pub name: String,
    pub has_tone_curve: bool,
}

#[derive(Clone, Debug)]
pub struct ProfileStore {
    root: PathBuf,
}

impl ProfileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Use the actual catalog path selected by the application, never a field
    /// read from a catalog row. Catalogs in one folder share registered files.
    pub fn for_catalog(catalog_path: &Path) -> Self {
        Self::new(catalog_path.with_file_name("dcp-profiles"))
    }

    /// Register the bytes of an explicitly selected local file. Check camera
    /// compatibility and the as-shot transform *before* modifying the edit.
    pub fn bind(
        &self,
        settings: &mut DevelopSettings,
        input: &CameraInput,
        selected: &Path,
    ) -> Result<ProfileId> {
        self.select(settings, input, Some(selected), None)
    }

    /// Select a file or revalidate the current local profile. Validate a
    /// simultaneous tone request before registering a new file or editing.
    pub fn select(
        &self,
        settings: &mut DevelopSettings,
        input: &CameraInput,
        selected: Option<&Path>,
        camera_tone: Option<bool>,
    ) -> Result<ProfileId> {
        require_v2(settings)?;
        let (id, bytes) = if let Some(path) = selected {
            if !path.metadata()?.is_file() {
                return Err(ProfileError::InvalidStore);
            }
            let bytes = CameraProfile::read_bytes(path)?;
            (digest(&bytes), bytes)
        } else if let Profile::Dcp(id) = settings.profile {
            (id, self.load(id)?)
        } else {
            return Err(ProfileError::NoSelection);
        };
        let profile = parse(&bytes, input)?;
        profile.transform(input)?;
        if camera_tone == Some(true) && profile.tone_curve.is_some() {
            return Err(ProfileError::EmbeddedTone);
        }
        if selected.is_some() {
            self.register(id, &bytes, settings.profile)?;
        }
        settings.set_profile(Profile::Dcp(id));
        if let Some(enabled) = camera_tone {
            settings.dcp_camera_tone = enabled;
        }
        Ok(id)
    }

    fn register(&self, id: ProfileId, bytes: &[u8], current: Profile) -> Result<()> {
        // A verified local copy or the exact ID in the current edit predates
        // the import check. Allow re-selection and repair without changing
        // the render of any saved version. Never replace a damaged copy.
        if current != Profile::Dcp(id) {
            match self.load(id) {
                Ok(_) => return Ok(()),
                Err(ProfileError::Missing(_)) => {}
                Err(error) => return Err(error),
            }
            let required = CameraProfile::import_requirements(bytes)?;
            if required.hdr {
                return Err(ProfileError::UnsupportedHdr);
            }
            if required.gain_map {
                return Err(ProfileError::UnsupportedGainMap);
            }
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
            // Never replace an existing file or follow an existing symlink.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.load(id)?;
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    /// Read the display name from the verified copy. Names are never identifiers.
    pub fn name(&self, id: ProfileId) -> Result<String> {
        Ok(self.summary(id)?.name)
    }

    /// Read both display properties in one verified parse.
    pub fn summary(&self, id: ProfileId) -> Result<ProfileSummary> {
        let profile = CameraProfile::parse(&self.load(id)?)?;
        Ok(ProfileSummary {
            name: profile.name,
            has_tone_curve: profile.tone_curve.is_some(),
        })
    }

    /// Check a saved selection against a destination photo before applying
    /// it, including the photo's calibration and as-shot white.
    pub fn validate(&self, id: ProfileId, input: &CameraInput) -> Result<String> {
        let profile = parse(&self.load(id)?, input)?;
        profile.transform(input)?;
        Ok(profile.name)
    }

    /// Discover only verified, usable profiles in the catalog's own store.
    /// Revalidate a choice on selection, as the files can change meanwhile.
    pub fn compatible(&self, input: &CameraInput) -> Result<Vec<(ProfileId, String)>> {
        let mut choices = Vec::new();
        for id in self.ids()? {
            if let Ok(name) = self.validate(id, input) {
                choices.push((id, name));
            }
        }
        choices.sort_by_cached_key(|(id, name)| (name.to_lowercase(), id.to_string()));
        Ok(choices)
    }

    /// Registered IDs, including copies that fail validation, for diagnostics.
    pub fn ids(&self) -> Result<Vec<ProfileId>> {
        match self.check_root() {
            Err(ProfileError::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            other => other?,
        }
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let file = entry?.file_name();
            if let Some(id) = file
                .to_str()
                .and_then(|s| s.strip_suffix(".dcp"))
                .and_then(|s| s.parse().ok())
            {
                ids.push(id);
            }
        }
        ids.sort_by_key(|id: &ProfileId| id.to_string());
        Ok(ids)
    }

    /// Prepare the renderer for the same file that was decoded into `raw`.
    /// Built-in looks cost no I/O and clear any previous snapshot.
    pub fn resolve(
        &self,
        settings: &DevelopSettings,
        raw: &DecodedRaw,
        raw_path: &Path,
    ) -> Result<Option<Arc<ResolvedProfile>>> {
        let Profile::Dcp(id) = settings.profile else {
            return Ok(None);
        };
        require_v2(settings)?;
        let bytes = self.load(id)?;
        let input = dcp_input(raw_path, &raw.metadata)?;
        let profile = parse(&bytes, &input)?;
        Ok(Some(Arc::new(ResolvedProfile::new(
            id, profile, input, raw,
        )?)))
    }

    fn path(&self, id: ProfileId) -> PathBuf {
        self.root.join(format!("{id}.dcp"))
    }

    fn check_root(&self) -> Result<()> {
        if !self.root.symlink_metadata()?.is_dir() {
            return Err(ProfileError::InvalidStore);
        }
        Ok(())
    }

    pub(crate) fn load(&self, id: ProfileId) -> Result<Vec<u8>> {
        let read = || -> Result<Vec<u8>> {
            self.check_root()?;
            let path = self.path(id);
            if !path.symlink_metadata()?.is_file() {
                return Err(ProfileError::InvalidStore);
            }
            let bytes = CameraProfile::read_bytes(&path)?;
            if digest(&bytes) != id {
                return Err(ProfileError::Changed(id));
            }
            Ok(bytes)
        };
        match read() {
            Err(ProfileError::Io(e) | ProfileError::Invalid(CoreError::Io(e)))
                if e.kind() == io::ErrorKind::NotFound =>
            {
                Err(ProfileError::Missing(id))
            }
            result => result,
        }
    }
}

fn digest(bytes: &[u8]) -> ProfileId {
    ProfileId::from_sha256(Sha256::digest(bytes).into())
}

fn require_v2(settings: &DevelopSettings) -> Result<()> {
    if settings.process_version == ProcessVersion::V2 {
        Ok(())
    } else {
        Err(ProfileError::RequiresV2)
    }
}

fn parse(bytes: &[u8], input: &CameraInput) -> Result<CameraProfile> {
    let profile = CameraProfile::parse(bytes)?;
    if !profile.matches_camera(&input.unique_camera_model) {
        return Err(ProfileError::WrongCamera);
    }
    Ok(profile)
}
