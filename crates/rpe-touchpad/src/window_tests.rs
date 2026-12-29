use std::num::NonZeroIsize;

use raw_window_handle::{HandleError, Win32WindowHandle, WindowHandle};
use windows::{
    core::w,
    Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WS_POPUP,
    },
};

use super::*;

/// Never shown, so nothing on the desktop changes.
struct Hidden(HWND);

impl Hidden {
    fn new() -> Self {
        // SAFETY: a system class, and no pointer that outlives the call.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            )
        };
        Self(window.unwrap())
    }

    fn send(&self, message: u32, wparam: usize) {
        // SAFETY: the window is alive, and none of these messages carries a
        // pointer.
        unsafe { SendMessageW(self.0, message, Some(WPARAM(wparam)), None) };
    }

    fn destroy(&self) {
        // SAFETY: created on this thread. Harmless the second time.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        self.destroy();
    }
}

impl HasWindowHandle for Hidden {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let handle = Win32WindowHandle::new(NonZeroIsize::new(self.0 .0 as isize).unwrap());
        // SAFETY: the window lives as long as `self`.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

fn idle(touchpad: &Touchpad) {
    assert!(!touchpad.is_live());
    assert_eq!(touchpad.update().unwrap(), []);
}

#[test]
fn a_window_without_gestures_stays_quiet() {
    let window = Hidden::new();
    let woken = Rc::new(Cell::new(0));
    let count = woken.clone();
    let touchpad = Touchpad::new(&window, move || count.set(count.get() + 1)).unwrap();
    touchpad.want(true);
    // No such pointer, so this is no touchpad contact.
    window.send(DM_POINTERHITTEST, 0xfffe);
    window.send(WM_ACTIVATE, WA_INACTIVE as usize);
    window.send(WM_CANCELMODE, 0);
    touchpad.cancel();
    idle(&touchpad);
    assert_eq!(woken.get(), 0, "an idle app must not be asked for frames");
}

#[test]
fn it_survives_its_window_and_a_new_window_gets_its_own() {
    for _ in 0..2 {
        let window = Hidden::new();
        let touchpad = Touchpad::new(&window, || {}).unwrap();
        touchpad.want(true);
        window.destroy();
        idle(&touchpad);
        touchpad.cancel();
    }
}

#[test]
fn a_failure_is_reported_once_and_then_nothing_happens() {
    let window = Hidden::new();
    let touchpad = Touchpad::new(&window, || {}).unwrap();
    let failed: Option<()> = touchpad.inner.check(Err(E_HANDLE.into()));
    assert!(failed.is_none());
    assert_eq!(touchpad.update().unwrap_err().code(), E_HANDLE);
    idle(&touchpad);
}

#[test]
fn a_window_that_cannot_be_used_is_an_error() {
    struct Unavailable;
    impl HasWindowHandle for Unavailable {
        fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }
    assert!(Touchpad::new(&Unavailable, || {}).is_err());
    let window = Hidden::new();
    window.destroy();
    assert!(Touchpad::new(&window, || {}).is_err());
}
