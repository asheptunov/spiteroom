//! Local paths are bindings. A portable location can be resolved without
//! changing one, even when the catalog is read on a different mount.
use super::{enabled, invalid, Destination};
use crate::{AssetId, Catalog, Result};
use rusqlite::OptionalExtension;
use std::path::{Component, Path, PathBuf};

#[path = "location_access.rs"]
mod access;
pub(crate) use access::first_readable;
pub use access::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Managed { root: String, relative: PathBuf },
    Referenced(PathBuf),
}

/// A provider supplies a readable candidate. The catalog verifies the bytes
/// before using a new location. A missing candidate never means deletion.
pub trait Locator {
    fn locate(&self, location: &Location) -> std::io::Result<Option<PathBuf>>;
}

pub fn location(c: &Catalog, id: AssetId) -> Result<Location> {
    if enabled(&c.conn)? {
        if let Some((root, relative)) = c
            .conn
            .query_row(
                "SELECT token,relative_path FROM managed_files WHERE asset_id=?",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        PathBuf::from(r.get::<_, String>(1)?),
                    ))
                },
            )
            .optional()?
        {
            if !valid_relative(&relative, false) {
                return Err(invalid("Invalid managed file path.").into());
            }
            return Ok(Location::Managed { root, relative });
        }
    }
    let path = c
        .conn
        .query_row("SELECT path FROM assets WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })?;
    Ok(Location::Referenced(path.into()))
}

pub(crate) fn valid_relative(path: &Path, allow_empty: bool) -> bool {
    (allow_empty || !path.as_os_str().is_empty())
        && path.components().all(|p| matches!(p, Component::Normal(_)))
}

pub fn resolve(c: &Catalog, id: AssetId, source: &dyn Locator) -> Result<Option<PathBuf>> {
    let Some(file) = source.locate(&location(c, id)?)? else {
        return Ok(None);
    };
    let expected: String =
        c.conn
            .query_row("SELECT content_hash FROM assets WHERE id=?", [id], |r| {
                r.get(0)
            })?;
    if crate::import::hash_file(&file)? != expected {
        return Err(invalid("The file in this library differs from the imported original.").into());
    }
    Ok(Some(file))
}

struct Mount<'a>(&'a Path);
impl Locator for Mount<'_> {
    fn locate(&self, location: &Location) -> std::io::Result<Option<PathBuf>> {
        let Location::Managed { root, relative } = location else {
            return Ok(None);
        };
        let folder = self.0.join(rpe_core::brand::MANAGED_LIBRARY_DIR);
        let dest = Destination {
            home: folder.canonicalize()?,
            base: folder.join("Originals"),
            key: root.clone(),
        };
        dest.verify()?;
        let file = dest.base.join(relative);
        if !file
            .canonicalize()?
            .starts_with(dest.home.join("Originals"))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Photo is outside the library.",
            ));
        }
        Ok(Some(file))
    }
}

/// Verify a mounted managed original without scanning the drive or rebinding.
pub fn resolve_at(c: &Catalog, id: AssetId, root: &Path) -> Result<Option<PathBuf>> {
    resolve(c, id, &Mount(root))
}

/// Called inside the existing hash-verified relink transaction. An arbitrary
/// replacement becomes a reference. A recognized remount keeps the original
/// managed link, which the path-change trigger would otherwise detach.
pub(crate) fn relink_verified(c: &Catalog, id: AssetId, path: &Path) -> Result<()> {
    let location = location(c, id)?;
    c.relink_path(id, path)?;
    if let Location::Managed {
        ref root,
        ref relative,
    } = location
    {
        let suffix = Path::new(rpe_core::brand::MANAGED_LIBRARY_DIR)
            .join("Originals")
            .join(relative);
        if !path.ends_with(&suffix) {
            return Ok(());
        }
        let Some(mount) = path.ancestors().nth(suffix.components().count()) else {
            return Ok(());
        };
        if Mount(mount).locate(&location).ok().flatten().as_deref() != Some(path) {
            return Ok(());
        }
        let binding = mount
            .to_str()
            .ok_or_else(|| invalid("Choose a readable library folder."))?;
        c.conn.execute(
            "UPDATE library_roots SET binding=? WHERE token=? AND binding<>?",
            [binding, root, binding],
        )?;
        c.conn.execute(
            "INSERT OR IGNORE INTO managed_files VALUES(?,?,?)",
            rusqlite::params![
                id,
                root,
                relative
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/")
            ],
        )?;
    }
    Ok(())
}
