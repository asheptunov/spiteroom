use super::{connect, contention, Catalog, Path, PathBuf, Result, Shared};
use std::sync::Arc;

/// A counted worker permit. A queued permit that has not yet started is
/// refused once draining begins. An in-flight worker keeps access alive.
pub struct Worker {
    pub(super) shared: Arc<Shared>,
}

impl Worker {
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
        self.shared.verify_active()?;
        let coordination = self.shared.coordinate(resources)?;
        self.shared.verify_active()?;
        self.shared.verify_access()?;
        let catalog = connect(self.shared.access.path(), &self.shared.resolver, false)
            .inspect_err(|error| {
                if !contention(error) {
                    self.shared.fail();
                }
            })?;
        let result = operation(&catalog);
        drop(catalog);
        let result = self.shared.complete(result);
        drop(coordination);
        self.shared.access.check_grant()?;
        result
    }

    /// Hold the catalog directory grant for reads of its DCP, creative look,
    /// or prepared denoise result files without opening a SQLite connection.
    /// All such reads must finish before returning from the operation.
    pub fn read_resources<T>(self, operation: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        if self.shared.bounded {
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
        if self.shared.bounded && resources.is_empty() {
            return Err(
                std::io::Error::other("Declare catalog resource paths before access.").into(),
            );
        }
        self.shared.verify_active()?;
        let coordination = self.shared.coordinate(resources)?;
        self.shared.verify_active()?;
        self.shared.verify_access()?;
        let result = operation(self.shared.access.path());
        let result = self.shared.complete(result);
        drop(coordination);
        self.shared.access.check_grant()?;
        result
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().workers -= 1;
    }
}
