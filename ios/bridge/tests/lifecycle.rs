use spiteroom_ios_bridge::{scoped_read, AccessError, Lifecycle, Provider, Request};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
};

struct Lease(Arc<AtomicUsize>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Fake {
    dropped: Arc<AtomicUsize>,
    error: Option<AccessError>,
}
impl Provider for Fake {
    type Lease = Lease;
    fn acquire(&self, _: &[u8], _: &Path, _: &Request) -> Result<Lease, AccessError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(Lease(self.dropped.clone()))
    }
}

#[test]
fn lifecycle_cancels_and_rejects_late_completion() {
    let lifecycle = Lifecycle::default();
    assert!(lifecycle.request().is_none());
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let old = lifecycle.request().unwrap();
    lifecycle.set_active(false);
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    assert!(old.cancelled());
    assert!(!old.complete((), |_| panic!("stale completion")));
    let fresh = lifecycle.request().unwrap();
    assert!(fresh.complete((), |_| {}));
    lifecycle.cancel();
    assert!(fresh.cancelled());
}

#[test]
fn read_holds_lease_until_worker_finishes_despite_background() {
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let request = lifecycle.request().unwrap();
    let fake = Fake::default();
    let drops = fake.dropped.clone();
    let (read_started, started) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        scoped_read(&fake, b"grant", Path::new("photo.raw"), &request, |_| {
            read_started.send(()).unwrap();
            resumed.recv().unwrap();
            Ok(42)
        })
    });
    started.recv().unwrap();
    lifecycle.set_active(false);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    resume.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), Err(AccessError::Cancelled));
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn successful_failed_and_refused_reads_release_acquired_leases_only() {
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let request = lifecycle.request().unwrap();
    let fake = Fake::default();
    let path = Path::new("photo.raw");
    assert_eq!(
        scoped_read(&fake, b"grant", path, &request, |_| Ok(42)),
        Ok(42)
    );
    assert_eq!(
        scoped_read(&fake, b"grant", path, &request, |_| Err::<(), _>(
            AccessError::Other
        )),
        Err(AccessError::Other)
    );
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 2);
    for error in [AccessError::StaleGrant, AccessError::Permission] {
        let fake = Fake {
            error: Some(error),
            ..Default::default()
        };
        assert_eq!(
            scoped_read(&fake, b"grant", path, &request, |_| Ok(())),
            Err(error)
        );
        assert_eq!(fake.dropped.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn attachment_and_memory_pressure_cancel_bound_work() {
    let lifecycle = Lifecycle::default();
    lifecycle.set_active(true);
    assert!(lifecycle.request().is_none());
    lifecycle.set_attached(true);
    let old = lifecycle.request().unwrap();
    let running = Arc::new(AtomicBool::new(false));
    old.bind_cancellation(&running);
    lifecycle.cancel();
    assert!(running.load(Ordering::Relaxed));
    assert!(!old.complete((), |_| panic!("stale completion")));
    let raced = Arc::new(AtomicBool::new(false));
    old.bind_cancellation(&raced);
    assert!(raced.load(Ordering::Relaxed));
    let fresh = lifecycle.request().unwrap();
    lifecycle.set_attached(false);
    assert!(fresh.cancelled());
    assert!(lifecycle.request().is_none());
}

#[test]
fn individual_request_flag_cancels_only_that_operation() {
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let ordinary = lifecycle.request().unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let scoped = ordinary.clone().with_cancellation_flag(flag.clone());
    flag.store(true, Ordering::Relaxed);
    assert!(scoped.cancelled());
    assert!(!scoped.complete((), |_| panic!("late completion")));
    assert!(!ordinary.cancelled());
    let fresh_flag = Arc::new(AtomicBool::new(false));
    let fresh = ordinary.with_cancellation_flag(fresh_flag.clone());
    lifecycle.cancel();
    assert!(fresh_flag.load(Ordering::Relaxed));
    assert!(fresh.cancelled());
}
