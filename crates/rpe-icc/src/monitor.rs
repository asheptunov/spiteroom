//! A single, explicit snapshot of the display containing a window. Never
//! change system settings, choose the primary display or watch other windows.
use raw_window_handle::HasWindowHandle;

#[cfg(windows)]
#[path = "monitor/windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "monitor/macos.rs"]
mod platform;

/// Holds owned data only. Window handles cannot escape the UI callback.
pub struct Snapshot(platform::Capture);

impl Snapshot {
    /// Call on the UI thread with the application window. The OS may
    /// report no screen, or a different profile under automatic management.
    pub fn capture(window: &impl HasWindowHandle) -> Option<Self> {
        platform::capture(window.window_handle().ok()?).map(Self)
    }

    /// Finish on a worker. Parse the returned bytes as untrusted ICC data
    /// before using them, just as for an explicitly chosen local file.
    pub fn read(self) -> Option<(String, Vec<u8>)> {
        self.0.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::{HandleError, WindowHandle};

    #[test]
    fn missing_window_has_no_primary_display_fallback() {
        struct Unavailable;
        impl HasWindowHandle for Unavailable {
            fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
                Err(HandleError::Unavailable)
            }
        }
        assert!(Snapshot::capture(&Unavailable).is_none());
        fn assert_send<T: Send>() {}
        assert_send::<Snapshot>();
    }
}
