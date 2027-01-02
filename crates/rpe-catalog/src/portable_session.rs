//! In-place editing of one authoritative catalog on a removable volume.
//! The host owns native access to the writable catalog directory, independent
//! of access to originals. Every database connection used by this session
//! holds its session lock and directory grant until it is closed.
//!
//! This API is opt-in pending physical filesystem and platform validation.
//! A host must coordinate external document access, route its catalog work
//! through the session, and invalidate it on loss of the native grant or mount.
//! Legacy readers opening the database directly do not know the session lock.
//! Checking checkpoint results and sidecars cannot prove that such a reader
//! will not reopen the database. All host entry points must participate.
use crate::{
    organization::locations::LocationResolver, Catalog, CatalogError, Result, MAX_READABLE_SCHEMA,
    SCHEMA_VERSION,
};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[path = "portable_session_access.rs"]
mod access;

/// A clean handoff requires both SQLite and the native directory grant to be
/// closed. Waiting states allow the host to drain or cancel remaining workers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseStatus {
    DrainingWorkers(usize),
    WaitingForConnections,
    Ready,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Active,
    Draining,
    Failed,
}

struct State {
    phase: Phase,
    workers: usize,
}

struct Shared {
    access: access::CatalogAccess,
    resolver: Arc<dyn LocationResolver>,
    state: Mutex<State>,
}

/// The main connection and the session-wide native directory lease.
/// Background catalog work must request a [`Worker`] from this same session.
/// Original resolution is verified by the supplied, independent host resolver.
pub struct PortableSession {
    catalog: Option<Catalog>,
    shared: Option<Arc<Shared>>,
    identity: String,
}

impl PortableSession {
    /// Open an existing catalog without upgrading its schema or automatically
    /// recovering another device's original-file rename journals. The host's
    /// `grant` keeps a coordinated writable scope to the catalog directory
    /// (including SQLite sidecars) alive until every connection closes. Its
    /// destructor must finish native coordination before returning. On
    /// reconnect the host supplies the previously recorded identity.
    pub fn open(
        path: &Path,
        expected_identity: Option<&str>,
        grant: impl Send + Sync + 'static,
        resolver: Arc<dyn LocationResolver>,
    ) -> Result<Self> {
        let mut access = access::CatalogAccess::acquire(path, grant)?;
        access.verify_expected(expected_identity)?;
        access.reject_renames()?;
        let catalog = connect(access.path(), &resolver, true)?;
        let identity = access.establish_identity(&catalog.conn)?;
        access.verify()?;
        let shared = Shared {
            access,
            resolver,
            state: Mutex::new(State {
                phase: Phase::Active,
                workers: 0,
            }),
        };
        Ok(Self {
            catalog: Some(catalog),
            shared: Some(Arc::new(shared)),
            identity,
        })
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Run a main-connection operation while the catalog volume is available.
    /// A SQLite storage fault freezes further operations until a fresh open.
    /// Loss of an original only affects the operation that needs that original.
    pub fn with_catalog<T>(&mut self, operation: impl FnOnce(&Catalog) -> Result<T>) -> Result<T> {
        let shared = self.shared.as_ref().ok_or_else(closed)?;
        shared.verify_active()?;
        let catalog = self.catalog.as_ref().ok_or_else(closed)?;
        shared.complete(operation(catalog))
    }

    /// Obtain a one-operation worker permit before starting a thread. The
    /// permit holds the directory grant until its connection has been closed.
    pub fn worker(&self) -> Result<Worker> {
        let shared = self.shared.as_ref().ok_or_else(closed)?;
        shared.verify_active()?;
        let mut state = shared.state.lock().unwrap();
        if state.phase != Phase::Active {
            return Err(closed());
        }
        state.workers += 1;
        Ok(Worker {
            shared: Arc::clone(shared),
        })
    }

    /// Called by the host immediately when the catalog scope is revoked or
    /// the catalog volume is unplugged. Do not use an old SQLite connection
    /// after a remount, even if the volume has the same identity.
    pub fn invalidate(&self) {
        if let Some(shared) = &self.shared {
            shared.fail();
        }
    }

    /// First commit pending editing gestures and stop producing new jobs.
    /// Calling this begins draining even if there are still active workers.
    /// After all workers finish, checkpoint, close and sync the database;
    /// release the scope and lock only when `Ready` is returned.
    pub fn close(&mut self) -> Result<CloseStatus> {
        let Some(shared) = &self.shared else {
            return Ok(CloseStatus::Ready);
        };
        let workers = shared.begin_drain()?;
        if workers != 0 {
            return Ok(CloseStatus::DrainingWorkers(workers));
        }
        shared.verify_access()?;
        shared.access.reject_renames()?;
        if let Some(catalog) = &self.catalog {
            let checkpoint =
                catalog
                    .conn
                    .query_row("PRAGMA main.wal_checkpoint(TRUNCATE)", [], |row| {
                        Ok((
                            row.get::<_, i32>(0)?,
                            row.get::<_, i32>(1)?,
                            row.get::<_, i32>(2)?,
                        ))
                    });
            let (busy, written, copied) = shared.observe(checkpoint.map_err(CatalogError::from))?;
            if busy != 0 || written != copied {
                return Ok(CloseStatus::WaitingForConnections);
            }
        }
        if let Some(Catalog {
            conn,
            path,
            resolver,
        }) = self.catalog.take()
        {
            if let Err((conn, error)) = conn.close() {
                self.catalog = Some(Catalog {
                    conn,
                    path,
                    resolver,
                });
                return shared.observe(Err(error.into()));
            }
        }
        // A connection outside the session may still be attached. Never
        // remove SQLite journals to achieve the appearance of a clean close.
        if shared
            .access
            .has_sidecars()
            .inspect_err(|_| shared.fail())?
        {
            return Ok(CloseStatus::WaitingForConnections);
        }
        shared.access.sync_closed().inspect_err(|_| shared.fail())?;
        shared.verify_access()?;
        self.shared = None;
        Ok(CloseStatus::Ready)
    }
}

impl Drop for PortableSession {
    fn drop(&mut self) {
        self.invalidate();
    }
}

/// A counted worker permit. A queued permit that has not yet started is
/// refused once draining begins. An in-flight worker keeps access alive.
pub struct Worker {
    shared: Arc<Shared>,
}

impl Worker {
    /// Run background database work, including writes, through a separate
    /// FULL-synchronous connection owned by this worker.
    pub fn run<T>(self, operation: impl FnOnce(&Catalog) -> Result<T>) -> Result<T> {
        self.shared.verify_active()?;
        let catalog = connect(self.shared.access.path(), &self.shared.resolver, false)
            .inspect_err(|error| {
                if !contention(error) {
                    self.shared.fail();
                }
            })?;
        let result = self.shared.complete(operation(&catalog));
        drop(catalog);
        result
    }

    /// Hold the catalog directory grant for reads of its DCP, creative look,
    /// or prepared denoise result files without opening a SQLite connection.
    /// All such reads must finish before returning from the operation.
    pub fn read_resources<T>(self, operation: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        self.shared.verify_active()?;
        self.shared.complete(operation(self.shared.access.path()))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().workers -= 1;
    }
}

impl Shared {
    fn verify_active(&self) -> Result<()> {
        if self.state.lock().unwrap().phase != Phase::Active {
            return Err(closed());
        }
        self.verify_access()
    }

    fn verify_access(&self) -> Result<()> {
        self.access.verify().inspect_err(|_| self.fail())
    }

    fn begin_drain(&self) -> Result<usize> {
        let mut state = self.state.lock().unwrap();
        if state.phase == Phase::Failed {
            return Err(closed());
        }
        state.phase = Phase::Draining;
        Ok(state.workers)
    }

    fn fail(&self) {
        self.state.lock().unwrap().phase = Phase::Failed;
    }

    fn complete<T>(&self, result: Result<T>) -> Result<T> {
        let value = self.observe(result)?;
        self.verify_access()?;
        // A worker already running may finish during an orderly drain. A
        // revoked scope, however, must never deliver a stale successful result.
        if self.state.lock().unwrap().phase == Phase::Failed {
            return Err(closed());
        }
        Ok(value)
    }

    fn observe<T>(&self, result: Result<T>) -> Result<T> {
        if result.as_ref().is_err_and(storage_fault) {
            self.fail();
        }
        result
    }
}

fn connect(path: &Path, resolver: &Arc<dyn LocationResolver>, main: bool) -> Result<Catalog> {
    // READ_WRITE without CREATE cannot silently replace a missing catalog.
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > MAX_READABLE_SCHEMA {
        return Err(CatalogError::SchemaTooNew(version, MAX_READABLE_SCHEMA));
    }
    if version < SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Open this older catalog in a compatible version before using it on a portable drive.",
        )
        .into());
    }
    if main {
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(io::Error::other("The catalog drive cannot use SQLite WAL.").into());
        }
        let report = crate::integrity::check_quick(&conn)?;
        if !report.is_clean() {
            return Err(CatalogError::IntegrityFailed(report));
        }
        crate::schema::index_links(&conn)?;
    } else {
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(io::Error::other(
                "The catalog journaling mode changed. Reopen the catalog.",
            )
            .into());
        }
    }
    crate::compatibility::attach(&conn, version)?;
    Ok(Catalog {
        conn,
        path: Some(path.to_owned()),
        resolver: Some(Arc::clone(resolver)),
    })
}

fn contention(error: &CatalogError) -> bool {
    matches!(error, CatalogError::Db(rusqlite::Error::SqliteFailure(failure, _))
        if matches!(failure.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
}

fn storage_fault(error: &CatalogError) -> bool {
    // A missing original, invalid setting, or ordinary contention must not
    // close the working catalog. Storage errors from SQLite require reopening.
    matches!(
        error,
        CatalogError::Db(rusqlite::Error::SqliteFailure(failure, _))
            if matches!(failure.code,
                ErrorCode::SystemIoFailure | ErrorCode::DiskFull | ErrorCode::CannotOpen |
                ErrorCode::ReadOnly | ErrorCode::PermissionDenied | ErrorCode::DatabaseCorrupt |
                ErrorCode::NotADatabase | ErrorCode::FileLockingProtocolFailed)
    ) || matches!(error, CatalogError::IntegrityFailed(_))
}

fn closed() -> CatalogError {
    io::Error::other("The catalog is unavailable or closing. Reconnect or open another catalog.")
        .into()
}

#[cfg(test)]
#[path = "portable_session_tests.rs"]
mod tests;
