//! Resource identities are derived from the captured edit state or the typed
//! catalog-local store. Neither a catalog path field nor a manifest can add
//! arbitrary filesystem paths to a transfer.
use super::{invalid, sync_directory, write_new};
use crate::{dcp::ProfileStore, look::LookStore, Result};
use rpe_core::{
    dcp::{CameraProfile, CreativeLook, LookId, ProfileId},
    DevelopSettings, Profile,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::Path};

#[derive(Serialize, Deserialize)]
pub(super) struct Inventory {
    profiles: Vec<ProfileId>,
    looks: Vec<LookId>,
}

pub(super) fn discover(catalog: &Path, db: &Connection) -> Result<Inventory> {
    let (mut profiles, mut looks) = references(db)?;
    // Carry registered choices as well as the resources required to reproduce
    // saved edits, including inactive versions, history and snapshots.
    let dcp = ProfileStore::for_catalog(catalog);
    profiles.extend(dcp.ids().map_err(resource_error)?);
    let xmp = LookStore::for_catalog(catalog);
    looks.extend(xmp.ids().map_err(resource_error)?);
    let mut profiles: Vec<_> = profiles.into_iter().collect();
    let mut looks: Vec<_> = looks.into_iter().collect();
    profiles.sort_by_cached_key(ToString::to_string);
    looks.sort_by_cached_key(ToString::to_string);
    Ok(Inventory { profiles, looks })
}

pub(super) fn validate_references(db: &Connection, inventory: &Inventory) -> Result<()> {
    let (profiles, looks) = references(db)?;
    let supplied_profiles: HashSet<_> = inventory.profiles.iter().copied().collect();
    let supplied_looks: HashSet<_> = inventory.looks.iter().copied().collect();
    if !profiles.is_subset(&supplied_profiles) || !looks.is_subset(&supplied_looks) {
        return Err(invalid(
            "Some saved editing resources are absent from the snapshot.",
        ));
    }
    Ok(())
}

fn references(db: &Connection) -> Result<(HashSet<ProfileId>, HashSet<LookId>)> {
    let mut profiles = HashSet::new();
    let mut looks = HashSet::new();
    let mut statement = db.prepare(
        "SELECT current_develop_json FROM develop_versions
         UNION ALL SELECT develop_json FROM develop_history
         UNION ALL SELECT develop_json FROM develop_snapshots",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let edit = DevelopSettings::from_json(&row.get::<_, String>(0)?)?;
        if let Profile::Dcp(id) = edit.profile {
            profiles.insert(id);
        }
        if let Some(id) = edit.creative_look {
            looks.insert(id);
        }
    }
    Ok((profiles, looks))
}

pub(super) fn transfer(source: &Path, destination: &Path, inventory: &Inventory) -> Result<()> {
    let profiles = ProfileStore::for_catalog(source);
    if !inventory.profiles.is_empty() {
        let root = destination.with_file_name("dcp-profiles");
        fs::create_dir(&root)?;
        for id in &inventory.profiles {
            // The existing store validates the SHA-256 and regular file form.
            // Parse and copy the same verified bytes, without a second read.
            let bytes = profiles.load(*id).map_err(resource_error)?;
            CameraProfile::parse(&bytes)?;
            write_new(&root.join(format!("{id}.dcp")), &bytes)?;
        }
        sync_directory(&root)?;
    }
    let looks = LookStore::for_catalog(source);
    if !inventory.looks.is_empty() {
        let root = destination.with_file_name("xmp-looks");
        fs::create_dir(&root)?;
        for id in &inventory.looks {
            let bytes = looks.load(*id).map_err(resource_error)?;
            CreativeLook::parse(&bytes)?;
            write_new(&root.join(format!("{id}.xmp")), &bytes)?;
        }
        sync_directory(&root)?;
    }
    Ok(())
}

fn resource_error(error: impl std::fmt::Display) -> crate::CatalogError {
    invalid(error.to_string())
}
