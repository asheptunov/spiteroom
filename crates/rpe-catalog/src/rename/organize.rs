//! Same-volume adoption runs after Add commits. No copy/delete fallback.
use super::{
    group::{self, Group, Observer, Planned},
    journal::{File, Journal},
    problem::name,
    rows::Rows,
    sidecar, *,
};
use crate::{
    organization::{directory, Destination},
    AssetId,
};
use rusqlite::{params, Connection};
use std::{
    collections::{HashMap, HashSet},
    fs,
};

fn failure(e: impl std::fmt::Display) -> Problem {
    Problem::Failed(e.to_string())
}

fn destination(db: &Connection, path: &Path) -> Result<Destination, Problem> {
    let mut stmt = db.prepare("SELECT token,binding FROM library_roots")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let home =
            PathBuf::from(row.get::<_, String>(1)?).join(rpe_core::brand::MANAGED_LIBRARY_DIR);
        let base = home.join("Originals");
        if path.starts_with(&base) {
            let dest = Destination {
                home: home.canonicalize().map_err(failure)?,
                base,
                key: row.get(0)?,
            };
            dest.verify().map_err(failure)?;
            return Ok(dest);
        }
    }
    Err(failure("Reconnect the original library folder."))
}

fn regular(path: &Path) -> Result<(), Problem> {
    let meta = fs::symlink_metadata(path).map_err(failure)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(failure("Skip linked files."));
        }
    }
    if !meta.is_file() {
        return Err(failure("Choose regular files."));
    }
    Ok(())
}

fn parents(path: &Path) -> Result<(), Problem> {
    for dir in path.ancestors().skip(1) {
        directory(dir).map_err(failure)?;
    }
    Ok(())
}

/// Repeat under the catalog lock, including after a crash. Ambiguous states
/// require inspection. Never guess which of two copies belongs to this job.
pub(super) fn validate(db: &Connection, files: &[File], recovering: bool) -> Result<(), Problem> {
    for f in files.iter().filter(|f| f.from.parent() != f.to.parent()) {
        destination(db, &f.to)?;
        parents(&f.to)?;
        parents(&f.from)?;
        for row in &f.rows {
            let current:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM assets WHERE id=? AND path IN (?,?) AND content_hash=?)",params![row.asset,row.from,row.to,f.identity.sha256()],|r|r.get(0))?;
            if !current {
                return Err(Problem::ChangedMeanwhile(name(&f.from)));
            }
        }
        if !f.rows.is_empty() {
            for p in [&f.from, &f.to] {
                for ext in ["xmp", "XMP"] {
                    for x in [
                        p.with_extension(ext),
                        p.with_file_name(format!("{}.{ext}", name(p))),
                    ] {
                        if x.try_exists().map_err(failure)?
                            && !files.iter().any(|item| {
                                [&item.from, &item.to].iter().any(|q| {
                                    **q == x || crate::file_ops::same_file(q, &x).unwrap_or(false)
                                })
                            })
                        {
                            return Err(Problem::SidecarTaken(name(&x)));
                        }
                    }
                }
            }
        }
        let mut found = 0;
        for p in [&f.from, &f.to, &f.aside] {
            match fs::symlink_metadata(p) {
                Ok(_) => {
                    regular(p)?;
                    if recovering
                        && FileIdentity::read_with_hash(p).map_err(failure)?.sha256()
                            != f.identity.sha256()
                    {
                        return Err(Problem::ChangedMeanwhile(name(p)));
                    }
                    found += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(failure(e)),
            }
        }
        if found != 1 {
            return Err(Problem::ChangedMeanwhile(name(&f.from)));
        }
    }
    Ok(())
}
pub(super) fn record(
    db: &Connection,
    files: &[File],
    at: &[Option<PathBuf>],
) -> Result<(), Problem> {
    for (f, place) in files
        .iter()
        .zip(at)
        .filter(|(f, _)| f.from.parent() != f.to.parent())
    {
        let dest = destination(db, &f.to)?;
        for row in &f.rows {
            let committed: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE id=? AND path=?)",
                params![row.asset, row.to],
                |r| r.get(0),
            )?;
            if committed && place.as_ref() == Some(&f.to) {
                db.execute("DELETE FROM managed_files WHERE asset_id=?", [row.asset])?;
                dest.record(db, row.asset, &f.to).map_err(failure)?;
                db.execute_batch("CREATE TABLE IF NOT EXISTS original_locations(asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE, previous_path TEXT NOT NULL)")?;
                db.execute(
                    "INSERT OR IGNORE INTO original_locations VALUES(?,?)",
                    params![row.asset, row.from],
                )?;
            }
        }
    }
    Ok(())
}

type Folder = HashMap<String, Vec<String>>;

#[test]
fn managed_import_reserves_the_entire_stem_including_orphan_sidecars() {
    let temp = tempfile::tempdir().unwrap();
    let c = Catalog::open_in_memory().unwrap();
    let settings = crate::organization::Organization {
        root: temp.path().into(),
        managed: true,
        group: false,
    };
    settings.save(&c).unwrap();
    let dir = settings.destination();
    let dest = destination(&c.conn, &dir).unwrap();
    dest.prepare(&dir).unwrap();
    fs::write(dir.join("PHOTO.arw.XMP"), "unrelated").unwrap();
    let mut reservations = Reservations::default();
    let raw = Path::new("card/PHOTO.arw");
    assert_eq!(
        reservations.reserve(&dest, raw, &dir).unwrap(),
        dir.join("set-2")
    );
    assert_eq!(
        reservations.reserve(&dest, raw, &dir).unwrap(),
        dir.join("set-3")
    );
    assert_eq!(fs::read(dir.join("PHOTO.arw.XMP")).unwrap(), b"unrelated");
}

fn listing(dir: &Path) -> Result<Folder, Problem> {
    let mut map = Folder::new();
    for entry in fs::read_dir(dir).map_err(failure)? {
        let n = entry
            .map_err(failure)?
            .file_name()
            .into_string()
            .map_err(|_| Problem::InvalidName)?;
        map.entry(sidecar::stem(&n)).or_default().push(n);
    }
    Ok(map)
}
/// Shared across managed Copy and Move. An orphan XMP or a different
/// extension with the same stem already owns that name.
#[derive(Default)]
pub(crate) struct Reservations {
    folders: HashMap<PathBuf, Folder>,
    used: HashSet<PathBuf>,
}
impl Reservations {
    pub(crate) fn reserve(
        &mut self,
        dest: &Destination,
        src: &Path,
        base: &Path,
    ) -> Result<PathBuf, Problem> {
        let photo = name(src);
        let key = sidecar::stem(&photo);
        let filename = crate::file_ops::folded(src.file_name().ok_or(Problem::InvalidName)?);
        dest.prepare(base).map_err(failure)?;
        let mut target = base.to_owned();
        // Reserve the whole stem, including orphan XMPs and other RAW extensions.
        for i in 1..=10000 {
            if i > 1 {
                target = base.join(format!("set-{i}"));
                dest.prepare(&target).map_err(failure)?;
            }
            if !self.folders.contains_key(&target) {
                self.folders.insert(target.clone(), listing(&target)?);
            }
            let listing = &self.folders[&target];
            if !listing.contains_key(&key)
                && !listing.contains_key(&filename)
                && self.used.insert(target.join(&key))
            {
                break;
            }
            if i == 10000 {
                return Err(Problem::NameTaken(photo));
            }
        }
        Ok(target)
    }
}
struct MoveBatch {
    rows: Rows,
    folders: HashMap<PathBuf, Folder>,
    reservations: Reservations,
    dest: Destination,
}
impl MoveBatch {
    fn plan(&mut self, src: &Path, time: Option<&str>) -> Result<Group, Problem> {
        if !src.is_absolute() || src.to_str().is_none() {
            return Err(Problem::InvalidName);
        }
        self.dest.check_source(src).map_err(failure)?;
        parents(src)?;
        let dir = src.parent().ok_or(Problem::InvalidName)?;
        let photo = name(src);
        let key = sidecar::stem(&photo);
        if !self.folders.contains_key(dir) {
            self.folders.insert(dir.into(), listing(dir)?);
        }
        let folder = &self.folders[dir];
        let mut family = vec![photo.clone()];
        for k in [&key, &crate::file_ops::folded(src.file_name().unwrap())] {
            for n in folder.get(k).into_iter().flatten() {
                if n == &photo {
                    continue;
                }
                if !n.to_ascii_lowercase().ends_with(".xmp") {
                    return Err(failure(format!(
                        "Check the companion file {n} before moving {photo}."
                    )));
                }
                family.push(n.clone());
            }
        }
        let base = self.dest.base.join(crate::import::dated_subdir(time, src));
        let target = self.reservations.reserve(&self.dest, src, &base)?;
        let mut files = vec![];
        for n in family {
            let from = dir.join(&n);
            regular(&from)?;
            let to = target.join(&n);
            let mut rows = vec![];
            if from == src {
                rows = self.rows.renamed(src, src, &photo);
                if rows.is_empty() {
                    return Err(Problem::NotInCatalog(photo.clone()));
                }
                for (row, _) in &mut rows {
                    row.to = to.to_str().ok_or(Problem::InvalidName)?.to_owned();
                }
            }
            if self.rows.owners(&to.to_string_lossy()).next().is_some() {
                return Err(Problem::CatalogConflict(n));
            }
            files.push(Planned {
                from,
                to,
                rows,
                expected: None,
            });
        }
        Ok(Group { files })
    }
}

/// Only paths explicitly authorized for this run are eligible. A later
/// relink of a selected asset cannot silently authorize another source.
pub fn move_into(
    c: &Catalog,
    root: &Path,
    selected: &[(AssetId, PathBuf)],
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<Outcome, Problem> {
    run(c, root, selected, progress, &mut |_| Ok(()))
}
pub(super) fn run(
    c: &Catalog,
    root: &Path,
    selected: &[(AssetId, PathBuf)],
    progress: &mut dyn FnMut(Progress) -> bool,
    observe: &mut Observer<'_>,
) -> Result<Outcome, Problem> {
    if c.path().is_none() || !Journal::unfinished(c).is_empty() {
        return Err(failure(
            "Open a saved catalog and resolve pending renames first.",
        ));
    }
    let dest = destination(&c.conn, &root.join("Spiteroom/Originals"))?;
    let mut batch = MoveBatch {
        dest,
        rows: Rows::load(c)?,
        folders: HashMap::new(),
        reservations: Reservations::default(),
    };
    let mut out = Outcome::default();
    let mut seen = HashSet::new();
    for (done, (id, path)) in selected.iter().enumerate() {
        if !progress(Progress {
            done,
            total: selected.len(),
        }) || !out.pending.is_empty()
        {
            out.cancelled
                .extend(selected[done..].iter().map(|(_, p)| p.clone()));
            break;
        }
        if !seen.insert(path) {
            continue;
        }
        let mut plan = || {
            let a = c
                .get(*id)
                .map_err(failure)?
                .ok_or_else(|| Problem::NotInCatalog(name(path)))?;
            if a.path != *path || a.hidden {
                return Err(Problem::ChangedMeanwhile(name(path)));
            }
            batch.plan(path, a.captured_at.as_deref())
        };
        match plan()
            .map_err(group::Failed::Refused)
            .and_then(|g| group::run(c, g, Options::default(), observe))
        {
            Ok(items) => out.renamed.extend(items),
            Err(group::Failed::Refused(problem)) => out.failed.push(Failure {
                path: path.clone(),
                problem,
            }),
            Err(group::Failed::Pending(p)) => out.pending.push(p),
            Err(group::Failed::Stopped) => return Err(failure("stopped")),
        }
    }
    Ok(out)
}
