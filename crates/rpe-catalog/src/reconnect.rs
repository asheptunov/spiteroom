//! Reconnect the current managed library after its mount point changes.
//! The verifier owns only a snapshot. No database handle crosses threads.
use super::{directory, enabled, invalid, Destination};
use crate::{
    file_ops::{CheckDepth, FileIdentity},
    AssetId, Catalog, Result,
};
use rusqlite::{params, OptionalExtension};
use std::{
    collections::BTreeMap,
    io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, PartialEq)]
struct Photo {
    id: AssetId,
    uid: String,
    old: String,
    relative: String,
    hash: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    library: String,
    token: String,
    previous: PathBuf,
    catalog: PathBuf,
    photos: Arc<Vec<Photo>>,
}

/// Only a fully checked plan can change the catalog.
pub struct Verified {
    plan: Plan,
    root: PathBuf,
}

fn destination(root: &Path, token: &str) -> io::Result<Destination> {
    if !root.is_absolute() || root.to_str().is_none() {
        return Err(invalid(concat!(
            "Choose the folder containing ",
            env!("RPE_BRAND_MANAGED_LIBRARY_DIR"),
            "."
        )));
    }
    let folder = root.join(rpe_core::brand::MANAGED_LIBRARY_DIR);
    let dest = Destination {
        home: folder.canonicalize()?,
        base: folder.join("Originals"),
        key: token.to_owned(),
    };
    dest.verify()?;
    Ok(dest)
}

fn original(dest: &Destination, relative: &Path) -> io::Result<PathBuf> {
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(invalid("Invalid managed photo location."));
    }
    let file = dest.base.join(relative);
    if !file
        .canonicalize()?
        .starts_with(dest.home.join("Originals"))
    {
        return Err(invalid("Photo is outside the managed library."));
    }
    // Reject aliases even if a link happens to point back into this library.
    directory(&dest.base)?;
    let mut parent = dest.base.clone();
    for part in relative.parent().unwrap().components() {
        parent.push(part);
        directory(&parent)?;
    }
    Ok(file)
}

impl Plan {
    /// The ordinary open checks one small marker and never reads photo data.
    pub fn pending(c: &Catalog) -> Result<Option<Self>> {
        Self::snapshot(c, true)
    }

    fn snapshot(c: &Catalog, skip_connected: bool) -> Result<Option<Self>> {
        let Some(path) = c.path() else {
            return Ok(None);
        };
        if !enabled(&c.conn)? {
            return Ok(None);
        }
        let root = c
            .conn
            .query_row(
                "SELECT uid, token, binding FROM import_defaults JOIN library_roots USING(token)
             CROSS JOIN library_identity WHERE managed=1 OR EXISTS
             (SELECT 1 FROM managed_files m WHERE m.token=library_roots.token)",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((library, token, binding)) = root else {
            return Ok(None);
        };
        let previous = PathBuf::from(binding);
        if skip_connected && destination(&previous, &token).is_ok() {
            return Ok(None);
        }
        let mut query = c.conn.prepare(
            "SELECT a.id, i.uid, a.path, m.relative_path, a.content_hash FROM managed_files m
             LEFT JOIN assets a ON a.id=m.asset_id LEFT JOIN assets_identity i ON i.id=a.id
             WHERE m.token=? ORDER BY a.id",
        )?;
        let photos = query
            .query_map([&token], |r| {
                Ok(Photo {
                    id: r.get(0)?,
                    uid: r.get(1)?,
                    old: r.get(2)?,
                    relative: r.get(3)?,
                    hash: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some(Self {
            library,
            token,
            previous,
            catalog: std::path::absolute(path)?,
            photos: Arc::new(photos),
        }))
    }

    pub fn previous(&self) -> &Path {
        &self.previous
    }
    pub fn count(&self) -> usize {
        self.photos.len()
    }

    // Only probe known locations beside or above the catalog. Never recurse
    // through a disk, guess from a filename or follow the old drive letter.
    fn nearby(&self) -> io::Result<PathBuf> {
        // Try again also covers plugging the drive back in at its old mount.
        if destination(&self.previous, &self.token).is_ok() {
            return Ok(self.previous.clone());
        }
        let mut found = None;
        let leaf = self.previous.file_name();
        for parent in self.catalog.ancestors().skip(1) {
            for root in std::iter::once(parent.to_owned()).chain(leaf.map(|name| parent.join(name)))
            {
                if destination(&root, &self.token).is_err() {
                    continue;
                }
                if let Some(other) = &found {
                    if other != &root {
                        return Err(invalid("Choose which copy of the library to use."));
                    }
                } else {
                    found = Some(root);
                }
            }
        }
        found.ok_or_else(|| {
            invalid(concat!(
                "Connect the drive or choose the folder containing ",
                env!("RPE_BRAND_MANAGED_LIBRARY_DIR"),
                "."
            ))
        })
    }

    /// Run on a worker. Returning false from progress cancels before the next file.
    pub fn verify(
        &self,
        chosen: Option<&Path>,
        mut progress: impl FnMut(usize) -> bool,
    ) -> io::Result<Verified> {
        let root = match chosen {
            Some(path)
                if path.ends_with(rpe_core::brand::MANAGED_LIBRARY_DIR)
                    && path.join(".library-id").is_file() =>
            {
                path.parent()
                    .ok_or_else(|| invalid("Choose the library folder."))?
                    .to_owned()
            }
            Some(path) => path.to_owned(),
            None => self.nearby()?,
        };
        let dest = destination(&root, &self.token)?;
        let mut files = BTreeMap::<PathBuf, FileIdentity>::new();
        for (index, photo) in self.photos.iter().enumerate() {
            if !progress(index) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let relative = Path::new(&photo.relative);
            if !files.contains_key(relative) {
                let file = original(&dest, relative)?;
                files.insert(relative.to_owned(), FileIdentity::read_with_hash(&file)?);
            }
            if files[relative].sha256() != Some(photo.hash.as_str()) {
                return Err(invalid("A photo differs from the imported original."));
            }
        }
        // On removable filesystems a quick check may need a second read.
        // Keep the whole pass on the cancellable worker, outside SQLite.
        for (relative, checked) in files {
            if !progress(self.count()) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let path = original(&dest, &relative)?;
            if !checked.recheck(&path, CheckDepth::Quick)?.is_same() {
                return Err(invalid("A photo changed during verification."));
            }
        }
        dest.verify()?;
        Ok(Verified {
            plan: self.clone(),
            root,
        })
    }
}

impl Verified {
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A cancellation, changed snapshot or failed update leaves every old
    /// path intact. The source card, references and edits are never rewritten.
    pub fn apply(self, c: &Catalog, view: Option<(&str, &str)>) -> Result<()> {
        let plan = self.plan;
        let dest = destination(&self.root, &plan.token)?;
        let tx = c.conn.unchecked_transaction()?;
        if Plan::snapshot(c, false)?.as_ref() != Some(&plan) {
            return Err(invalid("The library changed. Reopen the catalog and try again.").into());
        }
        tx.execute(
            "UPDATE library_roots SET binding=? WHERE token=?",
            params![self.root.to_str(), plan.token],
        )?;
        if let Some((expected, updated)) = view {
            if crate::management::load_library_state(c)?.as_deref() != Some(expected) {
                return Err(
                    invalid("The saved view changed. Reopen the catalog and try again.").into(),
                );
            }
            crate::management::save_library_state(c, updated)?;
        }
        for photo in plan.photos.iter() {
            // SQLite path lookups compare literal strings. Rebuild the portable
            // slash-separated suffix with the same separators as a local scan.
            let mut path = dest.base.clone();
            path.extend(Path::new(&photo.relative).components());
            c.relink_path(photo.id, &path)?;
            // The path change trigger detaches arbitrary external relinks.
            tx.execute(
                "INSERT OR REPLACE INTO managed_files(asset_id,token,relative_path) VALUES(?,?,?)",
                params![photo.id, plan.token, photo.relative],
            )?;
        }
        dest.verify()?;
        tx.commit()?;
        Ok(())
    }
}
