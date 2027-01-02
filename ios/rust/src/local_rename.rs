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
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

#[path = "local_rename_family.rs"]
mod family;
use family::{Intent, Member};

const INTENT: &str = "OriginalRename.json";
const COMPLETED: &str = "OriginalRenameCompleted.json";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    Intent,
    File,
    Catalog,
    Registry,
    Acknowledged,
    AcknowledgementSynced,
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

#[derive(Debug)]
pub enum RenameFailure {
    Refused(String),
    Published(String),
}

pub fn rename(
    catalog: &Catalog,
    path: &Path,
    selected: AssetId,
    expected_name: &str,
    stem: &str,
) -> std::result::Result<(), RenameFailure> {
    rename_with(catalog, path, selected, expected_name, stem, |_| Ok(()))
}

fn rename_with(
    catalog: &Catalog,
    path: &Path,
    selected: AssetId,
    expected_name: &str,
    stem: &str,
    checkpoint: impl Fn(Boundary) -> Result<()>,
) -> std::result::Result<(), RenameFailure> {
    let intent =
        prepare(catalog, path, selected, expected_name, stem).map_err(RenameFailure::Refused)?;
    let directory = root(path).map_err(RenameFailure::Refused)?;
    let published = publish(directory, &intent);
    if let Err(error) = published {
        return Err(if pending(path).unwrap_or(true) {
            RenameFailure::Published(error)
        } else {
            RenameFailure::Refused(error)
        });
    }
    sync(directory)
        .and_then(|_| checkpoint(Boundary::Intent))
        .and_then(|_| complete(catalog, path, &intent, &checkpoint))
        .map_err(RenameFailure::Published)
}

fn prepare(
    catalog: &Catalog,
    path: &Path,
    selected: AssetId,
    expected_name: &str,
    stem: &str,
) -> Result<Intent> {
    if pending(path)? || crate::local_backup::replacement_pending(path)? {
        return Err("Finish the interrupted library task first.".into());
    }
    discard_completion(root(path)?)?;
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
    if intent
        .locations(&directory)?
        .iter()
        .any(|location| location.at_new)
    {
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
    Ok(intent)
}

fn publish(root: &Path, intent: &Intent) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(message)?;
    file.write_all(&serde_json::to_vec(intent).map_err(message)?)
        .and_then(|_| file.as_file().sync_all())
        .map_err(message)?;
    file.persist_noclobber(root.join(INTENT)).map_err(message)?;
    Ok(())
}

/// A previous completion may retain its receipt after cleanup fails; remove it
/// and durably sync the directory before publishing another intent. Even a
/// receipt that appears absent can reappear after an unsynced removal.
fn discard_completion(root: &Path) -> Result<()> {
    let completed = root.join(COMPLETED);
    if exists(&completed)? {
        read_record(&completed)?;
        fs::remove_file(completed).map_err(message)?;
    }
    sync(root)
}

/// The synced rename of the intent to the completion receipt acknowledges all
/// three previously durable stores. Deleting an acknowledged receipt is optional
/// and may be retried on startup or before the next rename.
fn acknowledge(root: &Path, checkpoint: &impl Fn(Boundary) -> Result<()>) -> Result<()> {
    rename_noreplace(&root.join(INTENT), &root.join(COMPLETED)).map_err(message)?;
    checkpoint(Boundary::Acknowledged)?;
    sync(root)?;
    checkpoint(Boundary::AcknowledgementSynced)?;
    let _ = discard_completion(root);
    Ok(())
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
    for (member, location) in record.members.iter().zip(&locations) {
        if !location.at_new {
            let from = directory.join(&member.old);
            let to = directory.join(&member.new);
            if location.identity.compare(&identity(&from)?) != IdentityMatch::Same {
                return Err("A file changed during the rename.".into());
            }
            rename_noreplace(&from, &to).map_err(message)?;
            if !identity(&to)
                .is_ok_and(|actual| location.identity.compare(&actual) == IdentityMatch::Same)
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
    if record
        .locations(&directory)?
        .iter()
        .zip(&locations)
        .any(|(current, before)| {
            !current.at_new || before.identity.compare(&current.identity) != IdentityMatch::Same
        })
    {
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
    acknowledge(root, checkpoint)
}

fn read_record(path: &Path) -> Result<Intent> {
    if fs::metadata(path).map_err(message)?.len() > 64 * 1024 {
        return Err("The unfinished rename record is too large.".into());
    }
    let record: Intent =
        serde_json::from_reader(File::open(path).map_err(message)?).map_err(message)?;
    if record.version != 1 || record.members.is_empty() || record.members.len() > 3 {
        return Err("The unfinished rename cannot be verified.".into());
    }
    Ok(record)
}

/// Complete a previously confirmed operation before normal library access.
pub fn resume(path: &Path) -> Result<bool> {
    let directory = root(path)?;
    let completed = exists(&directory.join(COMPLETED))?;
    if !pending(path)? {
        // A receipt proves catalog, registry and family were durably committed
        // before the intent was retired. Sync its name before allowing the
        // ordinary Gallery path, even if its optional cleanup cannot finish.
        if completed {
            read_record(&directory.join(COMPLETED))?;
        }
        sync(directory)?;
        if completed {
            let _ = discard_completion(directory);
        }
        return Ok(completed);
    }
    if completed {
        return Err("Conflicting original rename records require recovery.".into());
    }
    if crate::local_backup::replacement_pending(path)? {
        return Err("Conflicting interrupted library tasks require recovery.".into());
    }
    let record = read_record(&directory.join(INTENT))?;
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
