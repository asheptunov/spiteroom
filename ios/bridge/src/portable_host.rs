//! Opt-in host for an existing catalog on a separately granted writable folder.
//! All session ownership and scope teardown run off the UIKit thread. The live
//! app must route every catalog operation through this host before enabling it.
use crate::{AccessError, Request};
use rpe_catalog::{
    organization::locations::LocationResolver,
    portable_session::{CloseStatus, Coordination, PortableSession, Worker},
    Catalog, Result,
};
use std::{
    io,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

/// The directory grant includes the database and its sibling SQLite files.
/// Implementations must finish coordination when dropped and report revocation
/// independently of media grants. `valid` must not perform a blocking read.
pub trait WritableCatalogLease: Send + Sync + 'static {
    fn directory(&self) -> &Path;
    fn valid(&self) -> bool;
    /// A bounded write-capable coordination interval. The session must finish
    /// catalog/sidecar work and drop it before going idle.
    fn coordinate(
        &self,
        resources: &[PathBuf],
        request: &Request,
    ) -> std::result::Result<Coordination, AccessError>;
}

pub trait CatalogFolderProvider: Send + 'static {
    type Lease: WritableCatalogLease;
    fn acquire(
        &self,
        bookmark: &[u8],
        filename: &Path,
        request: &Request,
    ) -> std::result::Result<Self::Lease, AccessError>;
}

type LeaseAnchor = Option<Arc<dyn WritableCatalogLease>>;
type Job = Box<dyn FnOnce(&mut PortableSession, &mut LeaseAnchor) -> bool + Send>;

/// Session handle. Calls that wait for a response must run on a worker.
/// Dropping the handle disconnects the owner thread. It never reports a clean
/// eject unless the caller explicitly receives `CloseStatus::Ready`.
pub struct PortableHost {
    jobs: mpsc::Sender<Job>,
    identity: String,
    ready: Arc<AtomicBool>,
    request: Request,
}

impl PortableHost {
    /// The filename is relative to a separately selected catalog folder. On
    /// rebind, pass the identity obtained from the previous successful open.
    pub fn open<P: CatalogFolderProvider>(
        provider: P,
        bookmark: Vec<u8>,
        filename: &Path,
        expected_identity: Option<String>,
        resolver: Arc<dyn LocationResolver>,
        request: Request,
    ) -> Result<Self> {
        let mut components = filename.components();
        if !matches!(components.next(), Some(Component::Normal(_)))
            || components.next().is_some()
            || filename.extension().and_then(|value| value.to_str()) != Some("rpedb")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a catalog in the granted folder.",
            )
            .into());
        }
        let filename = filename.to_owned();
        let delivery_request = request.clone();
        let (jobs, receiver) = mpsc::channel::<Job>();
        let (ready, response) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("portable-catalog".into())
            .spawn(move || {
                let initialized = (|| {
                    let lease =
                        Arc::new(provider.acquire(&bookmark, &filename, &request).map_err(
                            |error| {
                                io::Error::other(format!("Catalog folder unavailable: {error:?}"))
                            },
                        )?);
                    let path = lease.directory().join(&filename);
                    let lease: Arc<dyn WritableCatalogLease> = lease;
                    let weak = Arc::downgrade(&lease);
                    let lifetime = request.clone();
                    let valid = move || {
                        !lifetime.cancelled() && weak.upgrade().is_some_and(|lease| lease.valid())
                    };
                    let weak = Arc::downgrade(&lease);
                    let coordinate = move |resources: &[PathBuf]| {
                        let lease = weak.upgrade().ok_or_else(unavailable)?;
                        lease.coordinate(resources, &request).map_err(|error| {
                            io::Error::other(format!("Catalog coordination failed: {error:?}"))
                                .into()
                        })
                    };
                    let session = PortableSession::open_coordinated(
                        &path,
                        expected_identity.as_deref(),
                        lease.clone(),
                        resolver,
                        valid.clone(),
                        coordinate,
                    )?;
                    Ok::<_, rpe_catalog::CatalogError>((session, valid, lease))
                })();
                let (mut session, valid, lease) = match initialized {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                if ready.send(Ok(session.identity().to_owned())).is_err() {
                    return;
                }
                let mut anchor = Some(lease);
                // Revocation or backgrounding also closes an idle host, without
                // waiting for a UI callback to wake and close its catalog handle.
                while valid() && !session.failed() {
                    match receiver.recv_timeout(Duration::from_millis(200)) {
                        Ok(job) if valid() => {
                            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                job(&mut session, &mut anchor)
                            })) {
                                Ok(true) => {}
                                Ok(false) => return,
                                Err(_) => break,
                            }
                        }
                        Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if session.check_access().is_err() {
                                break;
                            }
                        }
                    }
                }
                session.invalidate();
                drop(receiver);
                drop(session);
                // Retain the final native handle on this owner thread even if
                // a queued permit is discarded by the UI after revocation.
                // No coordination teardown may run on the UIKit thread.
                release_anchor(anchor);
            })?;
        let identity = response.recv().map_err(|_| unavailable())??;
        Ok(Self {
            jobs,
            identity,
            ready: Arc::new(AtomicBool::new(false)),
            request: delivery_request,
        })
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub fn with_catalog<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Catalog) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.call(move |session, _| (session.with_catalog(operation), true))
    }

    /// Pass every catalog-relative resource path the operation will access.
    pub fn with_catalog_declared<T: Send + 'static>(
        &self,
        resources: Vec<PathBuf>,
        operation: impl FnOnce(&Catalog) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.call(move |session, _| (session.with_catalog_declared(&resources, operation), true))
    }

    /// Schedule this permit promptly. Cancel and drop unstarted permits on
    /// revocation or backgrounding as part of the host's job-queue drain.
    pub fn worker(&self) -> Result<Worker> {
        self.call(|session, _| (session.worker(), true))
    }

    pub fn close(&self) -> Result<CloseStatus> {
        if self.ready.load(Ordering::Acquire) {
            return Ok(CloseStatus::Ready);
        }
        let ready = self.ready.clone();
        let status = self.call(move |session, anchor| {
            let status = session.close();
            let keep = !matches!(status, Ok(CloseStatus::Ready));
            if !keep {
                // Core released its grant and drained every permit before
                // Ready. We release the actor's final anchor synchronously.
                release_anchor(anchor.take());
                ready.store(true, Ordering::Release);
            }
            (status, keep)
        });
        if self.ready.load(Ordering::Acquire) {
            Ok(CloseStatus::Ready)
        } else {
            status
        }
    }

    fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut PortableSession, &mut LeaseAnchor) -> (Result<T>, bool)
            + Send
            + 'static,
    ) -> Result<T> {
        let (send, receive) = mpsc::sync_channel(1);
        self.jobs
            .send(Box::new(move |session, anchor| {
                let (result, keep) = operation(session, anchor);
                let _ = send.send(result);
                keep
            }))
            .map_err(|_| unavailable())?;
        let result = receive.recv().map_err(|_| unavailable())?;
        if self.request.cancelled() {
            return Err(unavailable());
        }
        result
    }
}

fn release_anchor(anchor: LeaseAnchor) {
    if let Some(lease) = anchor {
        while Arc::strong_count(&lease) > 1 {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(lease);
    }
}

fn unavailable() -> rpe_catalog::CatalogError {
    io::Error::other("The catalog folder was disconnected. Reconnect the same catalog to resume.")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Lifecycle;
    use rpe_catalog::organization::locations::{Access, Location, Unavailable};
    use std::path::PathBuf;

    struct Resolver;
    impl LocationResolver for Resolver {
        fn access(&self, _: &Location) -> Vec<Access> {
            Vec::new()
        }
        fn enumerate(
            &self,
            _: &Location,
            _: bool,
        ) -> std::result::Result<Vec<Location>, Unavailable> {
            Ok(Vec::new())
        }
    }
    struct Grant(PathBuf, mpsc::Sender<()>);
    impl Drop for Grant {
        fn drop(&mut self) {
            let _ = self.1.send(());
        }
    }
    impl WritableCatalogLease for Grant {
        fn directory(&self) -> &Path {
            &self.0
        }
        fn valid(&self) -> bool {
            true
        }
        fn coordinate(
            &self,
            _: &[PathBuf],
            _: &Request,
        ) -> std::result::Result<Coordination, AccessError> {
            Ok(Box::new(()))
        }
    }
    struct Provider(PathBuf, mpsc::Sender<()>);
    impl CatalogFolderProvider for Provider {
        type Lease = Grant;
        fn acquire(
            &self,
            _: &[u8],
            _: &Path,
            _: &Request,
        ) -> std::result::Result<Grant, AccessError> {
            Ok(Grant(self.0.clone(), self.1.clone()))
        }
    }
    #[test]
    fn revoke_drops_queued_job_and_worker_before_waiting_for_grant() {
        let dir = tempfile::tempdir().unwrap();
        Catalog::open(dir.path().join("Library.rpedb")).unwrap();
        let lifecycle = Lifecycle::default();
        lifecycle.set_attached(true);
        lifecycle.set_active(true);
        let (released, release) = mpsc::channel();
        let host = PortableHost::open(
            Provider(dir.path().to_owned(), released),
            vec![],
            Path::new("Library.rpedb"),
            None,
            Arc::new(Resolver),
            lifecycle.request().unwrap(),
        )
        .unwrap();
        let worker = host.worker().unwrap();
        let (entered, enter) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        host.jobs
            .send(Box::new(move |_, _| {
                entered.send(()).unwrap();
                finished.recv().unwrap();
                true
            }))
            .unwrap();
        enter.recv_timeout(Duration::from_secs(5)).unwrap();
        let (response, answer) = mpsc::channel();
        host.jobs
            .send(Box::new(move |_, _| {
                drop(worker);
                response.send(()).unwrap();
                true
            }))
            .unwrap();
        lifecycle.set_active(false);
        finish.send(()).unwrap();
        assert!(matches!(
            answer.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        release.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(host.with_catalog(|catalog| catalog.count()).is_err());
    }
}
