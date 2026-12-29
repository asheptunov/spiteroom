//! Which contacts to take over, decided as the window hears about them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    core::{Error, Result},
    Win32::{
        Foundation::{E_HANDLE, HWND, LPARAM, LRESULT, RPC_E_CHANGED_MODE, WPARAM},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::{
            Input::{
                KeyboardAndMouse::{
                    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
                },
                Pointer::GetPointerType,
            },
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                DM_POINTERHITTEST, PT_TOUCHPAD, WA_INACTIVE, WM_ACTIVATE, WM_CANCELMODE,
                WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE,
            },
        },
    },
};

use crate::{
    gesture::{takes, Event},
    viewport::Viewport,
};

const SUBCLASS: usize = 768;

/// Touchpad gestures for one window. Lives on the window's thread.
pub struct Touchpad {
    window: HWND,
    inner: Rc<Inner>,
    _com: Com,
}

struct Inner {
    /// Gone once the window is, or after a failure.
    viewport: RefCell<Option<Rc<Viewport>>>,
    failure: Cell<Option<Error>>,
    wanted: Cell<bool>,
    wake: Box<dyn Fn()>,
}

impl Touchpad {
    /// Listen to `window`, which must belong to this thread. `wake` is called
    /// when a gesture begins, and must lead to [`Self::update`].
    pub fn new(window: &impl HasWindowHandle, wake: impl Fn() + 'static) -> Result<Self> {
        let handle = window.window_handle().map(|handle| handle.as_raw());
        let Ok(RawWindowHandle::Win32(handle)) = handle else {
            return Err(Error::from(E_HANDLE));
        };
        let window = HWND(handle.hwnd.get() as *mut _);
        let com = Com::start()?;
        let inner = Rc::new(Inner {
            viewport: RefCell::new(Some(Rc::new(Viewport::new(window)?))),
            failure: Cell::new(None),
            wanted: Cell::new(false),
            wake: Box::new(wake),
        });
        let data = Rc::as_ptr(&inner) as usize;
        // SAFETY: `inner` outlives the subclass, which `drop` removes first.
        // This fails for a window that belongs to another thread.
        if !unsafe { SetWindowSubclass(window, Some(procedure), SUBCLASS, data) }.as_bool() {
            return Err(Error::from(E_HANDLE));
        }
        Ok(Self {
            window,
            inner,
            _com: com,
        })
    }

    /// Whether to take over a contact that begins from now on.
    pub fn want(&self, wanted: bool) {
        self.inner.wanted.set(wanted);
    }

    /// Whether fingers or momentum may still move the content, so that
    /// [`Self::update`] needs calling every frame.
    pub fn is_live(&self) -> bool {
        self.inner.viewport().is_some_and(|v| v.is_live())
    }

    /// Everything the gesture did since the last call. After an error, which
    /// comes only once, every gesture arrives as wheel messages again.
    pub fn update(&self) -> Result<Vec<Event>> {
        let events = match self.inner.viewport() {
            Some(viewport) if viewport.is_live() => {
                let events = viewport.update();
                self.inner.check(events).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        match self.inner.failure.take() {
            Some(error) => Err(error),
            None => Ok(events),
        }
    }

    /// End the gesture. Its fingers do nothing more until they lift.
    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

impl Drop for Touchpad {
    fn drop(&mut self) {
        // SAFETY: the same window, procedure and id as in `new`. It fails if
        // the window is gone, and then nothing can call `procedure` either.
        let _ = unsafe { RemoveWindowSubclass(self.window, Some(procedure), SUBCLASS) };
        self.inner.close();
    }
}

impl Inner {
    /// A handle of its own, so that no `RefCell` stays borrowed while Direct
    /// Manipulation runs and may send this window another message.
    fn viewport(&self) -> Option<Rc<Viewport>> {
        self.viewport.borrow().clone()
    }

    fn close(&self) {
        let viewport = self.viewport.borrow_mut().take();
        drop(viewport);
    }

    fn check<T>(&self, result: Result<T>) -> Option<T> {
        result
            .map_err(|error| {
                self.close();
                self.failure.set(Some(error));
                (self.wake)();
            })
            .ok()
    }

    fn cancel(&self) {
        if let Some(viewport) = self.viewport().filter(|v| v.is_live()) {
            self.check(viewport.cancel());
            // The end of the pan is still to be collected.
            (self.wake)();
        }
    }

    /// Returns whether the contact is ours from now on.
    fn contact(&self, pointer: u32) -> bool {
        let mut kind = Default::default();
        // SAFETY: `kind` is a valid place to write to.
        let known = unsafe { GetPointerType(pointer, &mut kind) }.is_ok();
        let touchpad = known && kind == PT_TOUCHPAD;
        if !takes(touchpad, self.wanted.get(), modifier_held()) {
            // Whatever it is, a touch stops momentum.
            self.cancel();
            return false;
        }
        let Some(viewport) = self.viewport() else {
            return false;
        };
        let taken = self.check(viewport.take(pointer)).is_some();
        if taken {
            (self.wake)();
        }
        taken
    }
}

/// Read from the hardware: another app may have the keyboard.
fn modifier_held() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .iter()
        // SAFETY: takes any key code and touches no memory of ours.
        .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

/// # Safety
///
/// `data` must point to a live [`Inner`], as [`Touchpad::new`] arranges.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // Kept alive here too, in case the message drops the `Touchpad`.
    // SAFETY: `data` came from `Rc::as_ptr`, and the `Touchpad` still holds
    // its reference as this starts.
    let inner = unsafe {
        let inner = data as *const Inner;
        Rc::increment_strong_count(inner);
        Rc::from_raw(inner)
    };
    match message {
        DM_POINTERHITTEST => {
            // The low word is the pointer id, as in WM_POINTER messages.
            if inner.contact((wparam.0 & 0xffff) as u32) {
                return LRESULT(0);
            }
        }
        WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => inner.cancel(),
        WM_CANCELMODE | WM_ENTERSIZEMOVE | WM_DPICHANGED => inner.cancel(),
        WM_DESTROY => inner.close(),
        _ => {}
    }
    // SAFETY: passes on exactly what this procedure was called with.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// COM on this thread for as long as this lives. winit has usually started it
/// already, and then this only counts.
struct Com(bool);

impl Com {
    fn start() -> Result<Self> {
        // SAFETY: no pointer is passed, and `drop` balances a success.
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if started == RPC_E_CHANGED_MODE {
            // Started another way, which Direct Manipulation also accepts.
            return Ok(Self(false));
        }
        started.ok()?;
        Ok(Self(true))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the success in `start`, on the same thread, as
            // a `Touchpad` cannot leave it.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
