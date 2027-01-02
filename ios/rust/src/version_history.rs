use super::*;
use rpe_catalog::{DevelopSnapshotId, HistoryStep, NamedSnapshot, NamedVersion, SnapshotSource};

pub struct VersionLists {
    pub version: DevelopVersionId,
    pub versions: Vec<NamedVersion>,
    pub snapshots: Vec<NamedSnapshot>,
    pub steps: Vec<HistoryStep>,
}

#[derive(Clone, Copy)]
pub enum Source {
    History(DevelopHistoryId),
    Snapshot(DevelopSnapshotId),
    Version(DevelopVersionId),
}

pub enum VersionAction {
    Restore(Source),
    Compare(Source),
    Original,
    Select(DevelopVersionId),
    Create,
    CreateFromHistory(DevelopHistoryId),
    RenameVersion(DevelopVersionId, String),
    DeleteVersion(DevelopVersionId),
    Snapshot(SnapshotSource, String),
    RenameSnapshot(DevelopSnapshotId, String),
    DeleteSnapshot(DevelopSnapshotId),
}

impl EditHistory {
    pub fn before(&self) -> &DevelopSettings {
        self.reference
            .as_ref()
            .map_or(&self.initial, |(_, settings)| settings)
    }

    pub fn before_name(&self) -> &str {
        self.reference.as_ref().map_or("Original", |(name, _)| name)
    }

    pub fn version_lists(&self) -> Result<Option<VersionLists>, String> {
        let Some(binding) = &self.binding else {
            return Ok(None);
        };
        let catalog = &binding.catalog;
        (|| {
            Ok::<_, rpe_catalog::CatalogError>(Some(VersionLists {
                version: binding.version,
                versions: rpe_catalog::version_names(catalog, binding.asset)?,
                snapshots: rpe_catalog::snapshot_names(catalog, binding.version)?,
                steps: history_steps(catalog, binding.version)?,
            }))
        })()
        .map_err(|error| error.to_string())
    }

    pub fn version_action(&mut self, action: VersionAction) -> Result<bool, String> {
        if !self.commit() {
            return Err(self.error().unwrap_or("Could not save edit").to_owned());
        }
        if matches!(action, VersionAction::Original) {
            self.reference = None;
            return Ok(true);
        }
        let Some(binding) = &self.binding else {
            return Ok(false);
        };
        let catalog = Rc::clone(&binding.catalog);
        let (asset, version) = (binding.asset, binding.version);
        let result = self.apply_version_action(&catalog, asset, version, action);
        result.map_err(|error| error.to_string())
    }
}

impl EditHistory {
    fn apply_version_action(
        &mut self,
        catalog: &Rc<Catalog>,
        asset: rpe_catalog::AssetId,
        version: DevelopVersionId,
        action: VersionAction,
    ) -> rpe_catalog::Result<bool> {
        match action {
            VersionAction::Compare(source) => {
                self.reference = Some(match source {
                    Source::History(id) => {
                        let label = history_steps(catalog, version)?
                            .into_iter()
                            .find(|step| step.id == id)
                            .ok_or(rpe_catalog::CatalogError::DevelopHistoryNotFound(id))?
                            .label;
                        (label, history_develop(catalog, version, id)?)
                    }
                    Source::Snapshot(id) => rpe_catalog::snapshot_reference(catalog, version, id)?,
                    Source::Version(id) => rpe_catalog::version_reference(catalog, asset, id)?,
                });
                return Ok(true);
            }
            VersionAction::Restore(source) => {
                let previous = self.snapshot(&self.working);
                let entry = match source {
                    Source::History(id) => catalog.restore_history(version, id)?,
                    Source::Snapshot(id) => catalog.restore_snapshot(version, id)?,
                    Source::Version(_) => return Ok(false),
                };
                self.past.push(previous);
                self.future.clear();
                self.working = entry.develop;
                self.binding.as_mut().unwrap().latest = Some(entry.id);
                return Ok(true);
            }
            VersionAction::Select(id) => catalog.select_develop_version(asset, id)?,
            VersionAction::CreateFromHistory(id) => {
                rpe_catalog::create_version_from_history(catalog, asset, version, id)?;
            }
            VersionAction::Create => {
                catalog.create_develop_version(asset)?;
            }
            VersionAction::RenameVersion(id, name) => {
                catalog.rename_develop_version(asset, id, &name)?;
                return Ok(false);
            }
            VersionAction::DeleteVersion(id) => catalog.delete_develop_version(asset, id)?,
            VersionAction::Snapshot(source, name) => {
                catalog.create_snapshot(version, source, &name)?;
                return Ok(false);
            }
            VersionAction::RenameSnapshot(id, name) => {
                catalog.rename_snapshot(version, id, &name)?;
                return Ok(false);
            }
            VersionAction::DeleteSnapshot(id) => {
                catalog.delete_snapshot(version, id)?;
                return Ok(false);
            }
            VersionAction::Original => unreachable!(),
        }
        let updated = catalog
            .get(asset)?
            .ok_or(rpe_catalog::CatalogError::AssetNotFound(asset))?;
        if updated.versions.active_version_id == version {
            return Ok(false);
        }
        *self = Self::from_catalog(Rc::clone(catalog), &updated)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_versions_history_snapshots_and_references_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("fixture.dng");
        std::fs::write(
            &original,
            rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
        )
        .unwrap();
        let path = directory.path().join("catalog.rpedb");
        let catalog = Rc::new(Catalog::open(&path).unwrap());
        let report = rpe_catalog::import::import_files(
            &catalog,
            &[original],
            rpe_catalog::RollPolicy::First,
        )
        .unwrap();
        let asset = catalog.get(report.imported[0]).unwrap().unwrap();
        let primary = asset.versions.active_version_id;
        let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
        edits.working_mut().exposure = 1.0;
        assert!(edits.commit());
        let first = edits.version_lists().unwrap().unwrap().steps[0].id;
        edits
            .version_action(VersionAction::Snapshot(
                SnapshotSource::History(first),
                "Warm".into(),
            ))
            .unwrap();
        let snapshot = edits.version_lists().unwrap().unwrap().snapshots[0].id;
        edits.working_mut().exposure = 2.0;
        assert!(edits.commit());
        let previous_count = edits.version_lists().unwrap().unwrap().steps.len();
        assert!(edits
            .version_action(VersionAction::Compare(Source::Snapshot(snapshot)))
            .unwrap());
        assert_eq!(edits.before().exposure, 1.0);
        assert_eq!(edits.before_name(), "Warm");
        assert_eq!(edits.working().exposure, 2.0);
        assert_eq!(
            edits.version_lists().unwrap().unwrap().steps.len(),
            previous_count
        );
        assert!(edits
            .version_action(VersionAction::Restore(Source::History(first)))
            .unwrap());
        assert_eq!(edits.working().exposure, 1.0);
        assert!(edits.undo());
        assert_eq!(edits.working().exposure, 2.0);
        assert!(edits
            .version_action(VersionAction::CreateFromHistory(first))
            .unwrap());
        let alternate = edits.version_lists().unwrap().unwrap().version;
        assert_ne!(primary, alternate);
        assert_eq!(edits.working().exposure, 1.0);
        edits
            .version_action(VersionAction::RenameVersion(
                alternate,
                "Warm alternate".into(),
            ))
            .unwrap();
        edits.working_mut().contrast = 35.0;
        assert!(edits.commit());
        assert!(edits
            .version_action(VersionAction::Compare(Source::Version(primary)))
            .unwrap());
        assert_eq!(edits.before().exposure, 2.0);
        assert_eq!(edits.working().contrast, 35.0);
        drop(edits);
        drop(catalog);
        let catalog = Rc::new(Catalog::open(path).unwrap());
        let asset = catalog.get(asset.id).unwrap().unwrap();
        assert_eq!(asset.versions.active_version_name, "Warm alternate");
        assert_eq!(asset.develop.contrast, 35.0);
        let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
        assert!(edits
            .version_action(VersionAction::Select(primary))
            .unwrap());
        assert_eq!(edits.working().exposure, 2.0);
        assert!(edits
            .version_action(VersionAction::Restore(Source::Snapshot(snapshot)))
            .unwrap());
        assert_eq!(edits.working().exposure, 1.0);
        assert!(edits
            .version_action(VersionAction::DeleteVersion(primary))
            .is_err());
        edits
            .version_action(VersionAction::DeleteVersion(alternate))
            .unwrap();
        assert_eq!(catalog.develop_versions(asset.id).unwrap().len(), 1);
        assert_eq!(catalog.develop_snapshots(primary).unwrap().len(), 1);
    }
}
