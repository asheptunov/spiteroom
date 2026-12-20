use crate::MAX_PROFILE_BYTES;
use objc2::MainThreadMarker;
use objc2_app_kit::NSView;
use raw_window_handle::{RawWindowHandle, WindowHandle};

pub(super) struct Capture(String, Vec<u8>);

pub(super) fn capture(handle: WindowHandle<'_>) -> Option<Capture> {
    let _main = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(app) = handle.as_raw() else {
        return None;
    };
    // SAFETY: AppKitWindowHandle supplies an NSView pointer borrowed from
    // this live window. Only access it on the main thread, within that borrow.
    let view = unsafe { app.ns_view.cast::<NSView>().as_ref() };
    let screen = view.window()?.screen()?;
    let space = screen.colorSpace()?;
    let data = space.ICCProfileData()?;
    if !(1..=MAX_PROFILE_BYTES).contains(&data.len()) {
        return None;
    }
    let name = space
        .localizedName()
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Display profile".into());
    Some(Capture(name, data.to_vec()))
}

impl Capture {
    pub(super) fn read(self) -> Option<(String, Vec<u8>)> {
        Some((self.0, self.1))
    }
}
