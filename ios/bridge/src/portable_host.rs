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
    path::{Component, Path},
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
    fn coordinate(&self, request: &Request) -> std::result::Result<Coordination, AccessError>;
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
                    let coordinate = move || {
                        let lease = weak.upgrade().ok_or_else(unavailable)?;
                        lease.coordinate(&request).map_err(|error| {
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
        receive.recv().map_err(|_| unavailable())?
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
