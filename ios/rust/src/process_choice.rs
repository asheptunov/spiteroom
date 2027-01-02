//! A deliberate photo process change uses the same version-preserving catalog
//! operation as desktop. The target includes the selected version so a delayed
//! confirmation cannot upgrade a different version.
use super::*;
use rpe_catalog::{compatibility, v2_choice, AssetId};
use rpe_core::{ProcessVersion, V2Minor};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Target {
    path: PathBuf,
    asset: AssetId,
    version: DevelopVersionId,
    identity: crate::pending_journal::Identity,
    latest: Option<DevelopHistoryId>,
    base: DevelopSettings,
    pub edited: bool,
    pub backs_up_catalog: bool,
}

impl Target {
    pub fn switch(&self, report: &mut dyn FnMut(v2_choice::Progress)) -> Result<(), String> {
        if !self.identity.matches_path(&self.path) {
            return Err("The photo library changed. Reopen the upgrade dialog.".into());
        }
        let catalog = v2_choice::connect(&self.path).map_err(|error| error.to_string())?;
        ensure_released_process(&catalog)?;
        let asset = catalog
            .get(self.asset)
            .map_err(|error| error.to_string())?
            .ok_or("The photo is unavailable.")?;
        let latest = history_steps(&catalog, self.version)
            .map_err(|error| error.to_string())?
            .first()
            .map(|step| step.id);
        if crate::pending_journal::Identity::new(&catalog, &asset).as_ref() != Some(&self.identity)
            || latest != self.latest
            || !recovery::stored_equivalent(&asset.develop, &self.base)
        {
            return Err(
                "The selected photo or its edits changed. Reopen the upgrade dialog.".into(),
            );
        }
        let active = catalog
            .active_develop_version(self.asset)
            .map_err(|error| error.to_string())?;
        if active.id != self.version
            || active.develop.process_version != ProcessVersion::V1
            || (!active.develop.is_identity()) != self.edited
        {
            return Err("The selected photo version changed. Reopen the upgrade dialog.".into());
        }
        v2_choice::switch_with(&catalog, self.asset, report)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// The shared iPad and desktop writer baseline supports V2.1 in format 9.
/// A pre-release catalog must not silently select a later process.
fn ensure_released_process(catalog: &Catalog) -> Result<(), String> {
    let minor = compatibility::upgrade_minor(catalog).map_err(|error| error.to_string())?;
    if minor != V2Minor::V2_1 {
        return Err("Upgrading this photo requires a newer desktop and iPad release.".into());
    }
    Ok(())
}

impl EditHistory {
    pub fn can_switch_process(&self) -> bool {
        !self.save_failed()
            && self.binding.is_some()
            && self.working.process_version == ProcessVersion::V1
    }

    pub fn process_target(&mut self) -> Result<Target, String> {
        if !self.commit() {
            return Err(self.error().unwrap_or("Could not save edit.").to_owned());
        }
        let binding = self.binding.as_ref().ok_or("Open a saved photo first.")?;
        let identity = binding
            .identity
            .clone()
            .filter(|identity| identity.matches_file(&binding.catalog))
            .ok_or("The photo library is unavailable.")?;
        let path = binding
            .catalog
            .path()
            .ok_or("Open a saved catalog first.")?;
        ensure_released_process(&binding.catalog)?;
        let backs_up_catalog = compatibility::needs_process_upgrade(&binding.catalog)
            .map_err(|error| error.to_string())?;
        Ok(Target {
            path: path.to_owned(),
            asset: binding.asset,
            version: binding.version,
            identity,
            latest: binding.latest,
            base: self.working.clone(),
            edited: !self.working.is_identity(),
            backs_up_catalog,
        })
    }

    pub fn reload_process(&mut self) -> Result<(), String> {
        if self.save_failed() {
            return Err("Resolve the unsaved edit before opening the upgraded photo.".into());
        }
        let binding = self.binding.as_ref().ok_or("Open a saved photo first.")?;
        let identity = binding
            .identity
            .as_ref()
            .filter(|identity| identity.matches_file(&binding.catalog))
            .ok_or("The photo library changed.")?;
        let catalog = Rc::clone(&binding.catalog);
        let asset = catalog
            .get(binding.asset)
            .map_err(|error| error.to_string())?
            .ok_or("The photo is unavailable.")?;
        if !identity.matches_photo(&asset) {
            return Err("The original photo changed.".into());
        }
        *self = Self::from_catalog(catalog, &asset).map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "process_choice_tests.rs"]
mod tests;
