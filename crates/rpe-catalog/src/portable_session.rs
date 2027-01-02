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
use crate::{organization::locations::LocationResolver, Catalog, CatalogError, Result};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[path = "portable_session_access.rs"]
mod access;
#[path = "portable_session_connection.rs"]
mod connection;
#[path = "portable_session_worker.rs"]
mod worker;
use connection::{connect, contention, storage_fault};
pub use worker::Worker;

/// Native hosts can hold a per-operation file coordination lease that ends
/// before the catalog is idle. Its destructor must finish coordination.
pub type Coordination = Box<dyn Send>;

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
    bounded: bool,
}

/// The main connection and the session-wide native directory lease.
/// Background catalog work must request a [`Worker`] from this same session.
/// Original resolution is verified by the supplied, independent host resolver.
pub struct PortableSession {
    catalog: Option<Catalog>,
    shared: Option<Arc<Shared>>,
    identity: String,
    bounded: bool,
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
        Self::open_internal(
            path,
            expected_identity,
            grant,
            resolver,
            || true,
            |_| Ok(Box::new(())),
            false,
        )
    }

    /// For native file-presenter hosts, coordinate bounded operations rather
    /// than blocking other coordinated access for the entire session lifetime.
    /// The validity predicate also guards worker operations and must be cheap
    /// and independent of SQLite.
    pub fn open_coordinated(
        path: &Path,
        expected_identity: Option<&str>,
        grant: impl Send + Sync + 'static,
        resolver: Arc<dyn LocationResolver>,
        valid: impl Fn() -> bool + Send + Sync + 'static,
        coordinate: impl Fn(&[PathBuf]) -> Result<Coordination> + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::open_internal(
            path,
            expected_identity,
            grant,
            resolver,
            valid,
            coordinate,
            true,
        )
    }

    fn open_internal(
        path: &Path,
        expected_identity: Option<&str>,
        grant: impl Send + Sync + 'static,
        resolver: Arc<dyn LocationResolver>,
        valid: impl Fn() -> bool + Send + Sync + 'static,
        coordinate: impl Fn(&[PathBuf]) -> Result<Coordination> + Send + Sync + 'static,
        bounded: bool,
    ) -> Result<Self> {
        if !valid() {
            return Err(closed());
        }
        let grant = Arc::new(grant);
        let coordination = coordinate(&[])?;
        let mut access = access::CatalogAccess::acquire(path, grant.clone(), valid, coordinate)?;
        access.verify_expected(expected_identity)?;
        access.reject_renames()?;
        access.check_grant()?;
        let catalog = connect(access.path(), &resolver, true)?;
        access.check_grant()?;
        let identity = access.establish_identity(&catalog.conn, bounded)?;
        let catalog = if bounded {
            drop(catalog);
            None
        } else {
            Some(catalog)
        };
        access.verify()?;
        drop(coordination);
        access.check_grant()?;
        let shared = Shared {
            access,
            resolver,
            bounded,
            state: Mutex::new(State {
                phase: Phase::Active,
                workers: 0,
            }),
        };
        Ok(Self {
            catalog,
            shared: Some(Arc::new(shared)),
            identity,
            bounded,
        })
    }

    /// Probe the live catalog identity and host grant while the UI is idle.
    /// This also works during an orderly drain.
    pub fn check_access(&self) -> Result<()> {
        let shared = self.shared.as_ref().ok_or_else(closed)?;
        if self.bounded {
            shared.access.check_grant()
        } else {
            shared.verify_access()
        }
    }

    /// The host may release a failed session without falsely reporting that
    /// it completed the clean close protocol.
    pub fn failed(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|shared| shared.state.lock().unwrap().phase == Phase::Failed)
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Run a main-connection operation while the catalog volume is available.
    /// A SQLite storage fault freezes further operations until a fresh open.
    /// Loss of an original only affects the operation that needs that original.
    pub fn with_catalog<T>(&mut self, operation: impl FnOnce(&Catalog) -> Result<T>) -> Result<T> {
        self.with_catalog_declared(&[], operation)
    }

    /// Resource paths are relative to the catalog folder and must cover every
    /// side effect outside the fixed SQLite/identity paths.
    pub fn with_catalog_declared<T>(
        &mut self,
        resources: &[PathBuf],
        operation: impl FnOnce(&Catalog) -> Result<T>,
    ) -> Result<T> {
        let shared = self.shared.as_ref().ok_or_else(closed)?;
        shared.verify_active()?;
        let coordination = shared.coordinate(resources)?;
        shared.verify_active()?;
        shared.verify_access()?;
        let result = if self.bounded {
            let catalog =
                connect(shared.access.path(), &shared.resolver, false).inspect_err(|error| {
                    if !contention(error) {
                        shared.fail();
                    }
                })?;
            let result = operation(&catalog);
            drop(catalog);
            result
        } else {
            operation(self.catalog.as_ref().ok_or_else(closed)?)
        };
        let result = shared.complete(result);
        drop(coordination);
        shared.access.check_grant()?;
        result
    }

    /// Obtain a one-operation worker permit. Scoped tickets hold only a weak
    /// reference until the operation starts; desktop permits retain the grant.
    pub fn worker(&self) -> Result<Worker> {
        let shared = self.shared.as_ref().ok_or_else(closed)?;
        shared.verify_active()?;
        let mut state = shared.state.lock().unwrap();
        if state.phase != Phase::Active {
            return Err(closed());
        }
        if !self.bounded {
            state.workers += 1;
        }
        Ok(Worker::new(shared, self.bounded))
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
        // A Worker destructor decrements the counter before dropping its Arc.
        // Observing zero alone cannot guarantee the native grant will release
        // synchronously when this session discards its own shared reference.
        if Arc::strong_count(shared) != 1 {
            return Ok(CloseStatus::WaitingForConnections);
        }
        let coordination = shared.coordinate(&[])?;
        shared.verify_access()?;
        shared.access.reject_renames()?;
        let temporary = if self.bounded {
            Some(connect(shared.access.path(), &shared.resolver, false)?)
        } else {
            None
        };
        if let Some(catalog) = self.catalog.as_ref().or(temporary.as_ref()) {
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
        drop(temporary);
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
        drop(coordination);
        self.shared = None;
        Ok(CloseStatus::Ready)
    }
}

impl Drop for PortableSession {
    fn drop(&mut self) {
        self.invalidate();
    }
}

impl Shared {
    fn coordinate(&self, resources: &[PathBuf]) -> Result<Coordination> {
        self.access
            .coordinate(resources)
            .inspect_err(|_| self.fail())
    }

    fn verify_active(&self) -> Result<()> {
        if self.state.lock().unwrap().phase != Phase::Active {
            return Err(closed());
        }
        if self.bounded {
            self.access.check_grant().inspect_err(|_| self.fail())
        } else {
            self.verify_access()
        }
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

fn closed() -> CatalogError {
    io::Error::other("The catalog is unavailable or closing. Reconnect or open another catalog.")
        .into()
}

#[cfg(test)]
#[path = "portable_session_tests.rs"]
mod tests;
