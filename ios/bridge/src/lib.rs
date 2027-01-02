//! Platform-independent lifecycle and cooperative cancellation for the iPad host.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, Weak,
};

#[derive(Clone, Default)]
pub struct Lifecycle(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    attached: bool,
    foreground: bool,
    generation: u64,
    flags: Vec<Weak<AtomicBool>>,
}

#[derive(Clone)]
pub struct Request {
    lifecycle: Lifecycle,
    generation: u64,
}

impl State {
    fn invalidate(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("generation exhausted");
        for flag in self.flags.drain(..).filter_map(|flag| flag.upgrade()) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl Lifecycle {
    /// Track the single supported scene and its window attachment.
    pub fn set_attached(&self, attached: bool) {
        let mut state = self.0.lock().unwrap();
        if state.attached != attached {
            state.attached = attached;
            state.invalidate();
        }
    }

    pub fn set_active(&self, active: bool) {
        let mut state = self.0.lock().unwrap();
        if state.foreground != active {
            state.foreground = active;
            state.invalidate();
        }
    }

    /// Cancel outstanding work, including on interruption or memory pressure.
    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap();
        state.invalidate();
    }

    pub fn request(&self) -> Option<Request> {
        let state = self.0.lock().unwrap();
        (state.attached && state.foreground).then(|| Request {
            lifecycle: self.clone(),
            generation: state.generation,
        })
    }
}

impl Request {
    /// Connect a renderer's existing cooperative flag to native interruption.
    pub fn bind_cancellation(&self, flag: &Arc<AtomicBool>) {
        let mut state = self.lifecycle.0.lock().unwrap();
        if state.generation != self.generation {
            flag.store(true, Ordering::Relaxed);
        } else {
            state.flags.retain(|flag| flag.strong_count() != 0);
            state.flags.push(Arc::downgrade(flag));
        }
    }

    pub fn cancelled(&self) -> bool {
        let state = self.lifecycle.0.lock().unwrap();
        !state.attached || !state.foreground || state.generation != self.generation
    }

    /// Apply a completed result only while its generation is current. The
    /// callback must be nonblocking and must not call back into Lifecycle.
    pub fn complete<T>(&self, value: T, apply: impl FnOnce(T)) -> bool {
        let state = self.lifecycle.0.lock().unwrap();
        if !state.attached || !state.foreground || state.generation != self.generation {
            return false;
        }
        apply(value);
        true
    }
}

/// Provider failures are classified by the platform adapter before crossing
/// the bridge. A stale grant is distinct from a missing original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessError {
    Cancelled,
    StaleGrant,
    Permission,
    Offline,
    Missing,
    Other,
}

/// The native implementation keeps both security scope and file coordination
/// alive for the full lifetime of its returned lease.
pub trait Provider: Send + Sync {
    type Lease: Send + Sync + 'static;
    fn acquire(
        &self,
        bookmark: &[u8],
        relative: &std::path::Path,
        request: &Request,
    ) -> Result<Self::Lease, AccessError>;
}

/// Run a potentially long read on a worker. Neither the UI thread nor the
/// lifecycle lock is occupied while the provider waits or the consumer reads.
pub fn scoped_read<P: Provider, T>(
    provider: &P,
    bookmark: &[u8],
    relative: &std::path::Path,
    request: &Request,
    read: impl FnOnce(&P::Lease) -> Result<T, AccessError>,
) -> Result<T, AccessError> {
    use std::path::Component;
    if request.cancelled() {
        return Err(AccessError::Cancelled);
    }
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(AccessError::Permission);
    }
    let lease = provider.acquire(bookmark, relative, request)?;
    if request.cancelled() {
        return Err(AccessError::Cancelled);
    }
    let result = read(&lease);
    drop(lease);
    if request.cancelled() {
        return Err(AccessError::Cancelled);
    }
    result
}

#[cfg(target_os = "ios")]
pub mod native;
pub mod resolver;
pub mod subject;

pub mod portable_host;
