//! Durable, single-container rename inside the app's private originals folder.
//! Only the device registry can authorize access. Paths in the shared catalog
//! and archived registries are never used to access files.
use crate::{
    card_copy, catalog_session,
    file_registry::{PhotoSource, Registry},
};
use rpe_catalog::{
    file_ops::{rename_noreplace, FileIdentity, IdentityMatch},
    rename::private_copy,
    AssetId, Catalog,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

const INTENT: &str = "OriginalRename.json";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Member {
    old: String,
    new: String,
    identity: FileIdentity,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Intent {
    version: u32,
    hash: String,
    members: Vec<Member>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    Intent,
    File,
    Catalog,
    Registry,
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn root(path: &Path) -> Result<&Path> {
    path.parent()
        .ok_or_else(|| "Photo library storage is unavailable.".into())
}
fn sync(path: &Path) -> Result<()> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(message)
}
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err("An original or recovery file is not a regular file.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(message(error)),
    }
}

pub fn pending(path: &Path) -> Result<bool> {
    exists(&root(path)?.join(INTENT))
}

fn relative(hash: &str, name: &str) -> Result<PathBuf> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || !matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
        || Path::new(name).components().count() != 1
    {
        return Err("Invalid original location.".into());
    }
    Ok(PathBuf::from(card_copy::ORIGINALS).join(hash).join(name))
}

fn identity(path: &Path) -> Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path).map_err(message)?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err("Choose an original and sidecars that are regular private files.".into());
    }
    FileIdentity::read_with_hash(path).map_err(message)
}

fn name(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .ok_or_else(|| "Invalid filename.".into())
}

fn fold(name: &str) -> String {
    name.chars().flat_map(char::to_uppercase).collect()
}

impl Intent {
    fn directory(&self, root: &Path) -> Result<PathBuf> {
        if self.version != 1 || self.members.is_empty() || self.members.len() > 3 {
            return Err("The unfinished rename cannot be verified.".into());
        }
        let primary = &self.members[0];
        if primary.identity.sha256() != Some(&self.hash)
            || !rpe_core::is_supported(Path::new(&primary.old))
        {
            return Err("The unfinished rename has an invalid original identity.".into());
        }
        let stem = Path::new(&primary.new)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Invalid new filename.")?;
        if private_copy::filename(Path::new(&primary.old), stem).map_err(message)? != primary.new {
            return Err("The new filename does not match the original's extension.".into());
        }
        let old_stem = Path::new(&primary.old)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Invalid original filename.")?;
        let mut names = HashSet::new();
        for (index, file) in self.members.iter().enumerate() {
            for n in [&file.old, &file.new] {
                relative(&self.hash, n)?;
                if !names.insert(fold(n)) {
                    return Err("Choose a different filename.".into());
                }
            }
            if file.identity.sha256().is_none() {
                return Err("The unfinished rename lacks a file checksum.".into());
            }
            if index > 0 {
                let path = Path::new(&file.old);
                let extension = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid sidecar.")?;
                let base = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid sidecar.")?;
                let target = if fold(base) == fold(old_stem) {
                    stem
                } else if fold(base) == fold(&primary.old) {
                    &primary.new
                } else {
                    return Err("Invalid sidecar.".into());
                };
                if !extension.eq_ignore_ascii_case("xmp")
                    || file.new != format!("{target}.{extension}")
                {
                    return Err("Invalid sidecar.".into());
                }
            }
        }
        let path =
            card_copy::managed_location(root, &relative(&self.hash, &primary.old)?, &self.hash)
                .map_err(message)?;
        Ok(path.parent().unwrap().to_owned())
    }

    /// Verify every file before moving any. Only exact directory entries can
    /// identify a file; aliases, unexpected companions and collisions fail closed.
    fn locations(&self, directory: &Path) -> Result<Vec<bool>> {
        let mut listed = HashSet::new();
        for entry in fs::read_dir(directory).map_err(message)? {
            let entry = entry.map_err(message)?;
            let filename = name(&entry.path())?;
            if !self
                .members
                .iter()
                .any(|f| f.old == filename || f.new == filename)
            {
                return Err(format!(
                    "Check the companion file {filename} before renaming this original."
                ));
            }
            listed.insert(filename);
        }
        self.members
            .iter()
            .map(|file| {
                let old = directory.join(&file.old);
                let new = directory.join(&file.new);
                let at_new = listed.contains(&file.new);
                if listed.contains(&file.old) == at_new || exists(&old)? == exists(&new)? {
                    return Err(format!("Could not verify the names for {}.", file.old));
                }
                let found = identity(if at_new { &new } else { &old })?;
                if file.identity.compare(&found) != IdentityMatch::Same {
                    return Err(format!("{} changed during the rename.", file.old));
                }
                Ok(at_new)
            })
            .collect()
    }
}

pub fn rename(
    catalog: &Catalog,
    path: &Path,
    selected: AssetId,
    expected_name: &str,
    stem: &str,
) -> Result<()> {
    rename_with(catalog, path, selected, expected_name, stem, |_| Ok(()))
}

fn rename_with(
    catalog: &Catalog,
    path: &Path,
    selected: AssetId,
    expected_name: &str,
    stem: &str,
    checkpoint: impl Fn(Boundary) -> Result<()>,
) -> Result<()> {
    if pending(path)? || crate::local_backup::replacement_pending(path)? {
        return Err("Finish the interrupted library task first.".into());
    }
    let asset = catalog
        .get(selected)
        .map_err(message)?
        .ok_or("The photo is unavailable.")?;
    if asset.hidden {
        return Err("The photo is unavailable.".into());
    }
    let registry = Registry::load(path)?;
    let managed: Vec<PhotoSource> = registry
        .candidates(&asset.content_hash)
        .into_iter()
        .filter(|p| p.grant.managed)
        .collect();
    let [source] = managed.as_slice() else {
        return Err("Choose a photo copied to this iPad with one verified local original.".into());
    };
    if source.name() != expected_name {
        return Err("The original name changed. Select the photo again.".into());
    }
    let root = root(path)?;
    let original =
        card_copy::managed_path(root, &source.relative, &source.hash).map_err(message)?;
    let members = private_copy::family(&original, stem)
        .map_err(message)?
        .into_iter()
        .map(|(old, new)| {
            Ok(Member {
                old: name(&old)?,
                new: name(&new)?,
                identity: identity(&old)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let intent = Intent {
        version: 1,
        hash: source.hash.clone(),
        members,
    };
    let directory = intent.directory(root)?;
    if intent.locations(&directory)?.iter().any(|at_new| *at_new) {
        return Err("The new filename already exists.".into());
    }
    let primary = &intent.members[0];
    check_catalog(
        catalog,
        &intent.hash,
        &relative(&intent.hash, &primary.old)?,
        &relative(&intent.hash, &primary.new)?,
        root,
    )?;
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(message)?;
    file.write_all(&serde_json::to_vec(&intent).map_err(message)?)
        .and_then(|_| file.as_file().sync_all())
        .map_err(message)?;
    file.persist_noclobber(root.join(INTENT)).map_err(message)?;
    sync(root)?;
    checkpoint(Boundary::Intent)?;
    complete(catalog, path, &intent, &checkpoint)
}

fn check_catalog(
    catalog: &Catalog,
    hash: &str,
    old: &Path,
    new: &Path,
    root: &Path,
) -> Result<Option<PathBuf>> {
    let paths = private_copy::paths_for_hash(catalog, hash).map_err(message)?;
    if paths.is_empty() {
        return Err("The original is no longer in the catalog.".into());
    }
    let managed = paths
        .into_iter()
        .filter(|path| path.ends_with(old) || path.ends_with(new))
        .collect::<Vec<_>>();
    match managed.as_slice() {
        [] => Ok(None), // Existing portable references still describe their separately granted source.
        [stored] => {
            private_copy::check_relink(catalog, hash, stored, &root.join(new)).map_err(message)?;
            Ok(Some(stored.clone()))
        }
        _ => Err("Several catalog locations refer to this private original.".into()),
    }
}

fn complete(
    catalog: &Catalog,
    path: &Path,
    record: &Intent,
    checkpoint: &impl Fn(Boundary) -> Result<()>,
) -> Result<()> {
    let root = root(path)?;
    let directory = record.directory(root)?;
    let primary = &record.members[0];
    let old = relative(&record.hash, &primary.old)?;
    let new = relative(&record.hash, &primary.new)?;
    let mut registry = Registry::load(path)?;
    let managed = registry
        .candidates(&record.hash)
        .into_iter()
        .filter(|p| p.grant.managed)
        .collect::<Vec<_>>();
    if managed.len() != 1 || ![&old, &new].contains(&&managed[0].relative) {
        return Err("The original's local access has changed.".into());
    }
    let stored = check_catalog(catalog, &record.hash, &old, &new, root)?;
    let locations = record.locations(&directory)?;
    for (member, at_new) in record.members.iter().zip(locations) {
        if !at_new {
            let from = directory.join(&member.old);
            let to = directory.join(&member.new);
            if member.identity.compare(&identity(&from)?) != IdentityMatch::Same {
                return Err("A file changed during the rename.".into());
            }
            rename_noreplace(&from, &to).map_err(message)?;
            if !identity(&to)
                .is_ok_and(|actual| member.identity.compare(&actual) == IdentityMatch::Same)
            {
                // Never leave an unexpectedly replaced file under a new name.
                rename_noreplace(&to, &from).map_err(message)?;
                sync(&directory)?;
                return Err("A file changed during the rename.".into());
            }
            sync(&directory)?;
            checkpoint(Boundary::File)?;
        }
    }
    if record.locations(&directory)?.iter().any(|at_new| !at_new) {
        return Err("Could not verify the renamed files.".into());
    }
    sync(&directory)?;
    if let Some(stored) = stored {
        private_copy::relink_container(catalog, &record.hash, &stored, &root.join(&new))
            .map_err(message)?;
    }
    checkpoint(Boundary::Catalog)?;
    registry.map_managed_paths(|hash, relative| {
        Ok((hash == record.hash && relative == old).then(|| new.clone()))
    })?;
    registry.save_durable(path)?;
    checkpoint(Boundary::Registry)?;
    fs::remove_file(root.join(INTENT)).map_err(message)?;
    sync(root)
}

/// Complete a previously confirmed operation before normal library access.
pub fn resume(path: &Path) -> Result<bool> {
    if !pending(path)? {
        sync(root(path)?)?;
        return Ok(false);
    }
    if crate::local_backup::replacement_pending(path)? {
        return Err("Conflicting interrupted library tasks require recovery.".into());
    }
    let intent = root(path)?.join(INTENT);
    if fs::metadata(&intent).map_err(message)?.len() > 64 * 1024 {
        return Err("The unfinished rename record is too large.".into());
    }
    let record: Intent =
        serde_json::from_reader(File::open(intent).map_err(message)?).map_err(message)?;
    let catalog =
        rpe_catalog::management::connect(&catalog_session::catalog_path(path)).map_err(message)?;
    complete(&catalog, path, &record, &|_| Ok(()))?;
    Ok(true)
}

#[cfg(test)]
#[path = "local_rename_tests.rs"]
mod tests;

#[path = "local_rename_repair.rs"]
mod repair;
pub use repair::repair_archived;
