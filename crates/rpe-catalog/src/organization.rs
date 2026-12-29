//! Per-catalog import defaults and portable managed locations.
//! Absolute asset paths are the current desktop binding, never shoot identity.
use crate::{Catalog, FileHandling, ImportOptions, ProbePlan, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Organization {
    pub managed: bool,
    pub group: bool,
    pub root: PathBuf,
}

#[derive(Clone, Debug)]
pub(crate) struct Destination {
    pub(crate) home: PathBuf,
    pub base: PathBuf,
    pub key: String,
}

pub(crate) fn enabled(db: &Connection) -> Result<bool> {
    let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > crate::MAX_READABLE_SCHEMA {
        return Err(crate::CatalogError::SchemaTooNew(
            version,
            crate::MAX_READABLE_SCHEMA,
        ));
    }
    Ok(version == 10)
}
pub fn needs_upgrade(c: &Catalog) -> Result<bool> {
    Ok(!enabled(&c.conn)?)
}

/// Like the first V2 edit, this is an opt-in upgrade. Back up the pinned
/// snapshot before the first write and commit schema and settings together.
pub(crate) fn install(db: &Connection, path: Option<&Path>) -> Result<()> {
    if enabled(db)? {
        return crate::shoots::install(db);
    }
    if let Some(path) = path {
        crate::backup::perform_backup(db, path, crate::BackupReason::PreMigration)?;
    }
    db.execute_batch("
    CREATE TABLE IF NOT EXISTS library_roots(
      token TEXT PRIMARY KEY, binding TEXT NOT NULL UNIQUE);
    CREATE TABLE IF NOT EXISTS import_defaults(
      singleton INTEGER PRIMARY KEY CHECK(singleton=1), managed INTEGER NOT NULL,
      grouping INTEGER NOT NULL, token TEXT REFERENCES library_roots(token));
    CREATE TABLE IF NOT EXISTS managed_files(
      asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
      token TEXT NOT NULL REFERENCES library_roots(token), relative_path TEXT NOT NULL);
    CREATE TRIGGER IF NOT EXISTS detach_moved_original AFTER UPDATE OF path ON assets
      WHEN OLD.path != NEW.path AND NEW.path != ':' || NEW.id
      BEGIN
        -- rename::settle parks each row at :id while exchanging names in place.
        -- A relink to an arbitrary external path drops the managed reference.
        UPDATE managed_files
          SET relative_path=substr(relative_path,1,length(relative_path)-length(OLD.filename)) || NEW.filename
          WHERE asset_id=NEW.id AND OLD.path = ':' || OLD.id;
        DELETE FROM managed_files WHERE asset_id=NEW.id AND OLD.path != ':' || OLD.id;
      END;
    CREATE TABLE IF NOT EXISTS shoot_ranges(
      boundary TEXT PRIMARY KEY, collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE);
    CREATE INDEX IF NOT EXISTS ranges_by_shoot ON shoot_ranges(collection_id);
    PRAGMA user_version=10;
    UPDATE catalog_compatibility SET schema_version=10,minimum_version=NULL WHERE id=1 AND format=1;")?;
    crate::shoots::install(db)
}
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s)
}

impl Organization {
    pub fn load(c: &Catalog) -> Result<Self> {
        if !enabled(&c.conn)? {
            return Ok(Self::default());
        }
        let stored = c
            .conn
            .query_row(
                "SELECT managed,grouping,coalesce(binding,'')
               FROM import_defaults LEFT JOIN library_roots USING(token)",
                [],
                |r| {
                    Ok(Self {
                        managed: r.get(0)?,
                        group: r.get(1)?,
                        root: PathBuf::from(r.get::<_, String>(2)?),
                    })
                },
            )
            .optional()?;
        Ok(stored.unwrap_or_default())
    }
    pub fn destination(&self) -> PathBuf {
        self.root.join("Spiteroom").join("Originals")
    }
    /// Save only after explicit confirmation. Existing bindings must prove
    /// identity again even if a drive letter now points to an empty volume.
    pub fn save(&self, c: &Catalog) -> Result<()> {
        self.configure(c).map(|_| ())
    }
    pub fn load_gap(c: &Catalog) -> Result<u16> {
        if !c.conn.table_exists(None, "shoot_interval")? {
            return Ok(crate::shoots::DEFAULT_GAP_MINUTES);
        }
        Ok(c.conn
            .query_row("SELECT minutes FROM shoot_interval", [], |r| r.get(0))?)
    }
    pub fn save_defaults(&self, c: &Catalog, minutes: u16) -> Result<()> {
        self.configure_with_gap(c, Some(minutes.clamp(1, 1440)))
            .map(|_| ())
    }
    fn configure(&self, c: &Catalog) -> Result<Option<Destination>> {
        self.configure_with_gap(c, None)
    }
    fn configure_with_gap(&self, c: &Catalog, gap: Option<u16>) -> Result<Option<Destination>> {
        if !self.managed && !self.group && !enabled(&c.conn)? {
            return Ok(None);
        }
        let tx = c.conn.unchecked_transaction()?;
        install(&tx, c.path())?;
        let dest = self.managed.then(|| self.bind(&tx)).transpose()?;
        let key = if let Some(d) = &dest {
            Some(d.key.clone())
        } else {
            tx.query_row("SELECT token FROM import_defaults", [], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten()
        };
        tx.execute(
            "INSERT OR REPLACE INTO import_defaults VALUES(1,?1,?2,?3)",
            params![self.managed, self.group, key],
        )?;
        if let Some(minutes) = gap {
            tx.execute_batch("CREATE TABLE IF NOT EXISTS shoot_interval(singleton INTEGER PRIMARY KEY CHECK(singleton=1),minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440))")?;
            tx.execute(
                "INSERT OR REPLACE INTO shoot_interval VALUES(1,?)",
                [minutes],
            )?;
        }
        tx.commit()?;
        Ok(dest)
    }
    fn bind(&self, db: &Connection) -> Result<Destination> {
        let root = &self.root;
        if !root.is_absolute() || !root.is_dir() {
            return Err(invalid("Connect the library drive or choose an existing folder.").into());
        }
        let binding = root
            .to_str()
            .ok_or_else(|| invalid("Choose a folder with a readable name."))?;
        let home = root.join("Spiteroom");
        let marker = home.join(".library-id");
        let known: Option<String> = db
            .query_row(
                "SELECT token FROM library_roots WHERE binding=?",
                [binding],
                |r| r.get(0),
            )
            .optional()?;
        let key = if let Some(k) = known {
            k
        } else {
            // Claim only a new directory. Never adopt a preexisting tree.
            let k: String = db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
            fs::create_dir(&home).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!(
                        "Choose a writable folder without an existing Spiteroom directory. {e}"
                    ),
                )
            })?;
            use std::io::Write;
            let mut f = fs::File::create_new(&marker)?;
            f.write_all(k.as_bytes())?;
            f.sync_all()?;
            crate::file_ops::sync_parent(&marker);
            crate::file_ops::sync_parent(&home);
            db.execute(
                "INSERT INTO library_roots VALUES(?1,?2)",
                params![k, binding],
            )?;
            k
        };
        let dest = Destination {
            home: home.canonicalize()?,
            base: self.destination(),
            key,
        };
        dest.verify()?;
        Ok(dest)
    }
    /// Record source paths first. Move only committed, newly imported assets.
    pub fn plan_move(&self, c: &Catalog, mut options: ImportOptions) -> Result<ProbePlan> {
        if !self.managed || c.path().is_none() {
            return Err(invalid("Choose a saved catalog and library folder.").into());
        }
        options.handling = FileHandling::Add;
        options.extract_frames = false;
        self.save(c)?;
        let mut plan = ProbePlan::new(c, options)?;
        plan.group = self.group.then_some(crate::shoots::DEFAULT_GAP_MINUTES);
        Ok(plan)
    }
    pub fn plan(
        &self,
        c: &Catalog,
        mut options: ImportOptions,
        sources: &[PathBuf],
    ) -> Result<ProbePlan> {
        if self.managed {
            let base = self.destination();
            let root = self.root.canonicalize()?;
            let home = root.join("Spiteroom");
            for source in sources {
                let path = source.canonicalize()?;
                if path.starts_with(&home) || home.starts_with(&path) {
                    return Err(invalid("Choose a source outside the managed library.").into());
                }
            }
            options.handling = FileHandling::Copy {
                dest: base,
                dated: true,
            };
        }
        let mut plan = ProbePlan::new(c, options)?;
        plan.destination = self.configure(c)?;
        plan.group = self.group.then_some(crate::shoots::DEFAULT_GAP_MINUTES);
        Ok(plan)
    }
}

/// Resolve a portable reference against an explicitly supplied mount without
/// changing the catalog's current desktop binding or scanning the volume.
pub fn resolve_at(c: &Catalog, id: crate::AssetId, root: &Path) -> Result<Option<PathBuf>> {
    if !enabled(&c.conn)? {
        return Ok(None);
    }
    let link: Option<(String, String)> = c
        .conn
        .query_row(
            "SELECT token,relative_path FROM managed_files WHERE asset_id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((key, relative)) = link else {
        return Ok(None);
    };
    let folder = root.join("Spiteroom");
    let dest = Destination {
        home: folder.canonicalize()?,
        base: folder.join("Originals"),
        key,
    };
    dest.verify()?;
    let path = Path::new(&relative);
    if path
        .components()
        .any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err(invalid("Invalid managed file path.").into());
    }
    let file = dest.base.join(path);
    let canonical = file.canonicalize()?;
    if !canonical.starts_with(dest.home.join("Originals")) {
        return Err(invalid("Photo is outside the library.").into());
    }
    Ok(Some(file))
}

pub(crate) fn directory(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("Choose a library without folder links."));
        }
    }
    if !meta.is_dir() {
        return Err(invalid("Choose a library without folder links."));
    }
    Ok(())
}
impl Destination {
    pub fn check_source(&self, path: &Path) -> io::Result<()> {
        if path.canonicalize()?.starts_with(&self.home) {
            return Err(invalid("Choose a source outside the managed library."));
        }
        Ok(())
    }
    pub(crate) fn verify(&self) -> io::Result<()> {
        let home = self.base.parent().unwrap();
        directory(home)?;
        let marker = home.join(".library-id");
        let info = fs::symlink_metadata(&marker)?;
        if !info.is_file() || info.len() != 32 || fs::read(marker)? != self.key.as_bytes() {
            return Err(invalid("Reconnect the original library drive."));
        }
        Ok(())
    }
    pub fn prepare(&self, dir: &Path) -> io::Result<()> {
        self.verify()?;
        let mut path = self.base.parent().unwrap().to_owned();
        let tail = dir
            .strip_prefix(&path)
            .map_err(|_| invalid("Invalid destination"))?;
        for part in tail.components() {
            let Component::Normal(name) = part else {
                return Err(invalid("Invalid folder name"));
            };
            path.push(name);
            match fs::create_dir(&path) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                Ok(()) => crate::file_ops::sync_parent(&path),
                Err(_) => directory(&path)?,
            }
        }
        Ok(())
    }
    pub fn record(&self, db: &Connection, id: i64, path: &Path) -> Result<()> {
        if let Ok(rel) = path.strip_prefix(&self.base) {
            let relative = rel
                .iter()
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            db.execute(
                "INSERT INTO managed_files VALUES(?1,?2,?3)",
                params![id, self.key, relative],
            )?;
        }
        Ok(())
    }
}
