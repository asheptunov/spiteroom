use crate::MAX_PROFILE_BYTES;
use raw_window_handle::{RawWindowHandle, WindowHandle};
use std::fs::OpenOptions;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::ptr::null;
use windows_sys::Win32::{
    Graphics::Gdi::{
        CreateDCW, DeleteDC, GetMonitorInfoW, MonitorFromWindow, HDC, MONITORINFOEXW,
        MONITOR_DEFAULTTONULL,
    },
    Storage::FileSystem::{
        GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    },
    System::WindowsProgramming::DRIVE_FIXED,
    UI::ColorSystem::{GetColorDirectoryW, GetICMProfileW},
};

pub(super) struct Capture([u16; 32]);

pub(super) fn capture(handle: WindowHandle<'_>) -> Option<Capture> {
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return None;
    };
    // SAFETY: the HWND is borrowed for this call. Use only the monitor
    // intersecting the greatest part of this window, or fail if offscreen.
    let monitor = unsafe { MonitorFromWindow(win.hwnd.get() as _, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of_val(&info) as u32;
    // SAFETY: the extended structure begins with MONITORINFO and its
    // cbSize advertises exactly the size of our writable allocation.
    if monitor.is_null()
        || unsafe { GetMonitorInfoW(monitor, std::ptr::from_mut(&mut info).cast()) } == 0
        || info.szDevice[0] == 0
        || !info.szDevice.contains(&0)
    {
        return None;
    }
    Some(Capture(info.szDevice))
}

struct DeviceContext(HDC);

impl Drop for DeviceContext {
    fn drop(&mut self) {
        // SAFETY: this owns one non-null CreateDCW result on the same thread.
        unsafe {
            DeleteDC(self.0);
        }
    }
}

fn text(buffer: &[u16]) -> Option<String> {
    let end = buffer.iter().position(|v| *v == 0)?;
    String::from_utf16(&buffer[..end])
        .ok()
        .filter(|s| !s.is_empty())
}

fn directory() -> Option<String> {
    let mut path = vec![0u16; 32768];
    // GetColorDirectoryW counts bytes, unlike GetICMProfileW.
    let mut size = std::mem::size_of_val(path.as_slice()) as u32;
    // SAFETY: null selects this machine and the buffer has size bytes.
    if unsafe { GetColorDirectoryW(null(), path.as_mut_ptr(), &mut size) } == 0 {
        return None;
    }
    text(&path)
}

// The OS association is not permission to open remote files, devices,
// arbitrary local paths or alternate data streams. Use the manual picker
// for profiles installed outside the system color directory.
fn local_name<'a>(dir: &str, path: &'a str) -> Option<&'a str> {
    let (parent, name) = path.rsplit_once('\\')?;
    let dir = dir.trim_end_matches('\\');
    if !dir.as_bytes().first()?.is_ascii_alphabetic()
        || !dir[1..].starts_with(":\\")
        || !parent.eq_ignore_ascii_case(dir)
        || name.contains(['/', ':', '\0'])
    {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || !(ext.eq_ignore_ascii_case("icc") || ext.eq_ignore_ascii_case("icm")) {
        return None;
    }
    Some(name)
}

fn read_local(path: &str) -> Option<(String, Vec<u8>)> {
    let dir = directory()?;
    let name = local_name(&dir, path)?;
    let root = [dir.as_bytes()[0] as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root holds a terminated drive-root path.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    // Use a verbatim path from the trusted directory plus one filename.
    // This also disables DOS device-name expansion (e.g. NUL.icm).
    let file = format!(r"\\?\{}\{}", dir.trim_end_matches('\\'), name);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(file)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > MAX_PROFILE_BYTES as u64
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (1..=MAX_PROFILE_BYTES)
        .contains(&bytes.len())
        .then(|| (name.to_owned(), bytes))
}

impl Capture {
    pub(super) fn read(self) -> Option<(String, Vec<u8>)> {
        // SAFETY: capture validated a terminated device name. Both
        // parameters identify that monitor. Null requests default settings.
        let dc = unsafe { CreateDCW(self.0.as_ptr(), self.0.as_ptr(), null(), null()) };
        if dc.is_null() {
            return None;
        }
        let dc = DeviceContext(dc);
        let mut path = vec![0u16; 32768];
        let mut chars = path.len() as u32;
        // SAFETY: this thread owns the DC. The path has chars UTF-16 slots.
        if unsafe { GetICMProfileW(dc.0, &mut chars, path.as_mut_ptr()) } == 0 {
            return None;
        }
        drop(dc);
        read_local(&text(&path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_direct_profile_files_in_the_local_color_directory() {
        let dir = r"C:\Windows\Color\";
        assert_eq!(
            local_name(dir, r"c:\windows\color\Display.ICM"),
            Some("Display.ICM")
        );
        for bad in [
            r"\\server\share\x.icc",
            r"\\?\C:\Windows\Color\x.icc",
            r"\\.\nul",
            r"C:\Other\x.icc",
            r"C:\Windows\Color\..\x.icc",
            r"C:\Windows\Color\x.bin",
            r"C:\Windows\Color\folder/x.icc",
            r"C:\Windows\Color\evil:alt.icc",
            "x.icc",
        ] {
            assert_eq!(local_name(dir, bad), None, "{bad}");
        }
        assert_eq!(local_name(r"\\server\color", r"\\server\color\x.icc"), None);
    }

    #[test]
    fn handles_empty_invalid_and_unterminated_os_strings() {
        assert_eq!(text(&[65, 0, 66]), Some("A".into()));
        assert_eq!(text(&[0]), None);
        assert_eq!(text(&[0xd800, 0]), None);
        assert_eq!(text(&[65]), None);
    }

    #[test]
    fn color_directory_rejects_nested_files_and_bounds_installed_profiles() {
        let dir = directory().expect("Windows color directory");
        let file = |name: &str| format!(r"{}\{}", dir.trim_end_matches('\\'), name);
        assert!(read_local(&file("nested\\other.icm")).is_none());
        // The generic sRGB profile can be present even without an assignment.
        let name = "sRGB Color Space Profile.icm";
        let path = file(name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return;
        };
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !(1..=MAX_PROFILE_BYTES as u64).contains(&meta.len())
        {
            assert!(read_local(&path).is_none());
            return;
        }
        let (label, bytes) = read_local(&path).expect("regular local color profile");
        assert_eq!(label, name);
        assert_eq!(bytes.len() as u64, meta.len());
    }

    #[test]
    fn snapshot_can_be_read_after_the_hidden_window_is_destroyed() {
        use crate::monitor::Snapshot;
        use raw_window_handle::Win32WindowHandle;
        use std::{num::NonZeroIsize, ptr::null_mut};
        use windows_sys::Win32::{
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetSystemMetrics, IsWindowVisible, SM_CMONITORS,
                WS_POPUP,
            },
        };
        // SAFETY: no pointers or handles are passed to this query.
        if unsafe { GetSystemMetrics(SM_CMONITORS) } == 0 {
            return;
        }
        // SAFETY: STATIC is a predefined class. The only string is
        // terminated, and no parent, callback data or menu is borrowed.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                32,
                32,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        let raw = RawWindowHandle::Win32(Win32WindowHandle::new(
            NonZeroIsize::new(hwnd as isize).expect("hidden test window"),
        ));
        // SAFETY: the creating thread owns this HWND and only lends it
        // to capture. The snapshot holds no reference to the window.
        let (visible, snapshot, destroyed) = unsafe {
            let visible = IsWindowVisible(hwnd);
            let snapshot = Snapshot::capture(&WindowHandle::borrow_raw(raw));
            (visible, snapshot, DestroyWindow(hwnd))
        };
        assert_eq!(visible, 0);
        assert_ne!(destroyed, 0);
        let snapshot = snapshot.expect("display containing the origin");
        let result = std::thread::spawn(move || snapshot.read()).join().unwrap();
        if let Some((label, bytes)) = result {
            assert!(!label.is_empty());
            assert!((1..=MAX_PROFILE_BYTES).contains(&bytes.len()));
        }
    }
}
