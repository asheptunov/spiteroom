//! One accelerated denoise model in memory at a time across every Spiteroom process (#624).
//!
//! A model needs most of an 8 GB graphics card. Two at once can lock up an NVIDIA
//! driver, and with it the whole PC, for minutes. Taking turns only while computing is
//! not enough: the memory stays in use until the model is dropped.
//!
//! The turn is a named Windows object. It exists while its owner keeps a handle, on any
//! thread, and Windows closes the handle if the owner dies.
use crate::AiError;
use std::sync::atomic::{AtomicBool, Ordering};

const NAME: &str = env!("RPE_BRAND_WINDOWS_DENOISE_MUTEX");

/// Waits until no other model is loaded. The turn ends when the result is dropped.
/// `None` means turns are unavailable here; denoising then continues without one.
pub(crate) fn wait(cancel: &AtomicBool) -> Result<Option<Turn>, AiError> {
    wait_for(NAME, cancel)
}

/// Whether someone is waiting for the turn, so an idle model should be dropped.
pub fn wanted() -> bool {
    wanted_by(NAME)
}

fn waiting(name: &str) -> String {
    format!("{name}.Waiting")
}

fn wait_for(name: &str, cancel: &AtomicBool) -> Result<Option<Turn>, AiError> {
    let mut marker = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiError::Inference("denoise canceled".into()));
        }
        match object::create(name) {
            object::Created::New(object) => return Ok(Some(Turn(object))),
            object::Created::Unavailable => return Ok(None),
            object::Created::Taken(shared) => drop(shared),
        }
        if marker.is_none() {
            marker = match object::create(&waiting(name)) {
                object::Created::New(object) => Some(object),
                object::Created::Taken(object) => object,
                object::Created::Unavailable => None,
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn wanted_by(name: &str) -> bool {
    object::exists(&waiting(name))
}

/// Held only for its drop.
pub(crate) struct Turn(#[allow(dead_code)] object::Object);

#[cfg(windows)]
mod object {
    use std::ffi::c_void;

    unsafe extern "system" {
        fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> *mut c_void;
        fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_ALREADY_EXISTS: i32 = 183;

    /// A handle that keeps a named object alive. Only its existence matters, so the
    /// mutex is never locked and any thread may close it.
    pub(super) struct Object(usize);
    impl Drop for Object {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by this module and is closed only here.
            unsafe { CloseHandle(self.0 as *mut c_void) };
        }
    }

    pub(super) enum Created {
        New(Object),
        /// Without a handle when the owner runs as administrator and we do not.
        Taken(Option<Object>),
        Unavailable,
    }

    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().chain([0]).collect()
    }

    pub(super) fn create(name: &str) -> Created {
        let name = wide(name);
        // SAFETY: `name` is null-terminated and outlives the call.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        let error = std::io::Error::last_os_error().raw_os_error();
        match (handle.is_null(), error) {
            (true, Some(ERROR_ACCESS_DENIED)) => Created::Taken(None),
            (true, _) => Created::Unavailable,
            (false, Some(ERROR_ALREADY_EXISTS)) => Created::Taken(Some(Object(handle as usize))),
            (false, _) => Created::New(Object(handle as usize)),
        }
    }

    pub(super) fn exists(name: &str) -> bool {
        let name = wide(name);
        // SAFETY: `name` is null-terminated and outlives the call.
        let handle = unsafe { OpenMutexW(SYNCHRONIZE, 0, name.as_ptr()) };
        if handle.is_null() {
            return false;
        }
        drop(Object(handle as usize));
        true
    }
}

#[cfg(not(windows))]
mod object {
    pub(super) struct Object;
    /// Ending a turn is an explicit drop everywhere, though there is nothing to release here.
    impl Drop for Object {
        fn drop(&mut self) {}
    }
    #[allow(dead_code)] // Only Windows creates turns.
    pub(super) enum Created {
        New(Object),
        Taken(Option<Object>),
        Unavailable,
    }
    pub(super) fn create(_: &str) -> Created {
        Created::Unavailable
    }
    pub(super) fn exists(_: &str) -> bool {
        false
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    fn name(test: &str) -> String {
        format!(
            "{}.{}.{test}",
            env!("RPE_BRAND_WINDOWS_DENOISE_TEST_MUTEX_PREFIX"),
            std::process::id()
        )
    }

    #[test]
    fn a_second_caller_asks_for_the_turn_and_waits_until_it_is_free() {
        let name = name("waits");
        let first = wait_for(&name, &AtomicBool::new(false)).unwrap();
        assert!(first.is_some());
        assert!(!wanted_by(&name), "nobody is waiting yet");
        let (send, receive) = mpsc::channel();
        let second = name.clone();
        thread::spawn(move || {
            send.send(wait_for(&second, &AtomicBool::new(false)).unwrap())
                .unwrap();
        });
        assert!(receive.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(wanted_by(&name));
        drop(first);
        let second = receive.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(second.is_some());
        assert!(!wanted_by(&name), "the request ends with the wait");
    }

    #[test]
    fn waiting_can_be_canceled() {
        let name = name("canceled");
        let _first = wait_for(&name, &AtomicBool::new(false)).unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let (stop, second) = (cancel.clone(), name.clone());
        let second = thread::spawn(move || wait_for(&second, &stop).is_err());
        thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::Relaxed);
        assert!(second.join().unwrap());
        assert!(!wanted_by(&name));
    }

    #[test]
    fn the_turn_can_end_on_another_thread() {
        let name = name("moved");
        let turn = wait_for(&name, &AtomicBool::new(false)).unwrap();
        thread::spawn(move || drop(turn)).join().unwrap();
        assert!(wait_for(&name, &AtomicBool::new(false)).unwrap().is_some());
    }

    #[test]
    fn denoising_continues_when_turns_are_unavailable() {
        // A name in a namespace that does not exist cannot be created.
        let turn = wait_for("NoSuchNamespace\\x", &AtomicBool::new(false)).unwrap();
        assert!(turn.is_none());
    }
}
