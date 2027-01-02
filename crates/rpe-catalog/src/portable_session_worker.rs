use super::{closed, connect, contention, Catalog, Path, PathBuf, Phase, Result, Shared};
use std::sync::{Arc, Weak};

/// A worker ticket. Scoped tickets hold a weak reference until started;
/// desktop permits retain the legacy counted grant. A queued ticket is refused
/// once draining begins, and an in-flight worker keeps access alive.
pub struct Worker {
    shared: Weak<Shared>,
    retained: Option<Arc<Shared>>,
    bounded: bool,
}

struct ActiveWorker {
    shared: Arc<Shared>,
    counted: bool,
}
impl Drop for ActiveWorker {
    fn drop(&mut self) {
        if self.counted {
            self.shared.state.lock().unwrap().workers -= 1;
        }
    }
}

impl Worker {
    pub(super) fn new(shared: &Arc<Shared>, bounded: bool) -> Self {
        Self {
            shared: Arc::downgrade(shared),
            retained: (!bounded).then(|| shared.clone()),
            bounded,
        }
    }
    fn start(&self) -> Result<ActiveWorker> {
        let shared = self.shared.upgrade().ok_or_else(closed)?;
        let mut state = shared.state.lock().unwrap();
        if state.phase != Phase::Active {
            return Err(closed());
        }
        if self.bounded {
            state.workers += 1;
        }
        drop(state);
        Ok(ActiveWorker {
            shared,
            counted: self.bounded,
        })
    }

    /// Run background database work, including writes, through a separate
    /// FULL-synchronous connection owned by this worker.
    pub fn run<T>(self, operation: impl FnOnce(&Catalog) -> Result<T>) -> Result<T> {
        self.run_declared(&[], operation)
    }
    pub fn run_declared<T>(
        self,
        resources: &[PathBuf],
        operation: impl FnOnce(&Catalog) -> Result<T>,
    ) -> Result<T> {
        let active = self.start()?;
        let shared = &active.shared;
        shared.verify_active()?;
        let coordination = shared.coordinate(resources)?;
        shared.verify_active()?;
        shared.verify_access()?;
        let catalog =
            connect(shared.access.path(), &shared.resolver, false).inspect_err(|error| {
                if !contention(error) {
                    shared.fail();
                }
            })?;
        let result = operation(&catalog);
        drop(catalog);
        let result = shared.complete(result);
        drop(coordination);
        shared.access.check_grant()?;
        result
    }

    /// Hold the catalog directory grant for reads of its DCP, creative look,
    /// or prepared denoise result files without opening a SQLite connection.
    /// All such reads must finish before returning from the operation.
    pub fn read_resources<T>(self, operation: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        if self.bounded {
            return Err(
                std::io::Error::other("Declare catalog resource paths before access.").into(),
            );
        }
        self.read_declared_resources(&[], operation)
    }
    pub fn read_declared_resources<T>(
        self,
        resources: &[PathBuf],
        operation: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        if self.bounded && resources.is_empty() {
            return Err(
                std::io::Error::other("Declare catalog resource paths before access.").into(),
            );
        }
        let active = self.start()?;
        let shared = &active.shared;
        shared.verify_active()?;
        let coordination = shared.coordinate(resources)?;
        shared.verify_active()?;
        shared.verify_access()?;
        let result = operation(shared.access.path());
        let result = shared.complete(result);
        drop(coordination);
        shared.access.check_grant()?;
        result
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(shared) = &self.retained {
            shared.state.lock().unwrap().workers -= 1;
        }
    }
}
