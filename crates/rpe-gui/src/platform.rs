//! OS-specific seams for the GUI, isolated here so the rest of the crate
//! (`RpeApp` and the view code) stays platform-agnostic.
//!
//! Everything that differs across Windows, macOS, and Linux/WSL lives behind
//! this module's small surface:
//!
//! - [`prepare`] — one-time startup tweaks to the windowing backend.
//! - [`renderer`] — which eframe rendering backend to request.
//! - [`pick_folder`] — a native folder-selection dialog.
//! - [`pick_save_file`] — a native save-file dialog.
//! - [`open_url`] — open a URL in the default browser.
//! - [`reveal_path`] — show a file in the system file browser.
//!
//! The same `eframe`/`egui` view runs natively on all three platforms; only the
//! glue below is conditional.

use std::path::PathBuf;

/// One-time startup preparation of the windowing backend, before
/// [`eframe::run_native`]. No-op except under WSL (see [`prefer_x11_under_wsl`]).
pub fn prepare() {
    prefer_x11_under_wsl();
}

/// V2 uses the native GPU backend on desktop. Preserve the X11 workaround on
/// Linux, and allow recovery on machines with driver issues via RPE_GLOW=1.
pub fn renderer(gallery: bool) -> eframe::Renderer {
    if gallery
        && cfg!(any(target_os = "windows", target_os = "macos"))
        && std::env::var_os("RPE_GLOW").is_none()
    {
        eframe::Renderer::Wgpu
    } else {
        eframe::Renderer::Glow
    }
}

// ---- WSL backend workaround --------------------------------------------

/// WSLg's Wayland backend crashes winit on window resize (egui#4938,
/// winit#4306/#1231); its XWayland (X11) path is stable. winit 0.30 prefers
/// Wayland whenever `WAYLAND_DISPLAY` is set, so under WSL we drop it and let
/// winit fall back to the X11 `DISPLAY`. Set `RPE_KEEP_WAYLAND=1` to opt out.
/// No-op off Linux and on non-WSL Linux, where Wayland is fine.
// `main` calls this during single-threaded startup, before eframe or workers.
#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "WSLg backend selection must happen in the current process before windowing starts"
)]
fn prefer_x11_under_wsl() {
    let is_wsl = std::env::var_os("WSL_DISTRO_NAME").is_some();
    let opted_out = std::env::var_os("RPE_KEEP_WAYLAND").is_some();
    let has_x11 = std::env::var_os("DISPLAY").is_some();
    if is_wsl && !opted_out && has_x11 && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        std::env::remove_var("WAYLAND_DISPLAY");
        crate::logging::log_line(
            "WSL detected: using the X11/XWayland backend (resize-stable). \
             Set RPE_KEEP_WAYLAND=1 to keep Wayland.",
        );
    }
}

#[cfg(not(target_os = "linux"))]
fn prefer_x11_under_wsl() {}

// ---- native folder picker (per platform) -------------------------------

/// Open a native folder-selection dialog, returning the chosen directory.
///
/// On Windows/macOS this uses `rfd` (native Win32/Cocoa dialogs, no system
/// deps). On Linux it shells out to `zenity`, which works under WSLg without
/// `libgtk-3-dev` or an xdg portal; if `zenity` is absent it returns `None`
/// and the user falls back to the manual path field.
#[cfg(not(target_os = "linux"))]
pub fn pick_folder() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose folder")
        .pick_folder()
}

#[cfg(target_os = "linux")]
pub fn pick_folder() -> Option<PathBuf> {
    zenity_path(&["--file-selection", "--directory", "--title=Choose folder"])
}

/// Open a native file-selection dialog, returning the chosen file. Used for
/// relinking one missing photo to a specific replacement original.
#[cfg(not(target_os = "linux"))]
pub fn pick_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Find missing photo")
        .pick_file()
}

#[cfg(not(target_os = "linux"))]
pub fn pick_camera_profile() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Import camera profile")
        .add_filter("Camera profile", &["dcp"])
        .pick_file()
}

#[cfg(target_os = "linux")]
pub fn pick_camera_profile() -> Option<PathBuf> {
    zenity_path(&[
        "--file-selection",
        "--title=Import camera profile",
        "--file-filter=Camera profile | *.dcp *.DCP",
    ])
}

#[cfg(not(target_os = "linux"))]
pub fn pick_rgb_profile() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose an RGB profile")
        .add_filter("ICC profile", &["icc", "icm"])
        .pick_file()
}

#[cfg(target_os = "linux")]
pub fn pick_rgb_profile() -> Option<PathBuf> {
    zenity_path(&[
        "--file-selection",
        "--title=Choose an RGB profile",
        "--file-filter=ICC profile | *.icc *.icm *.ICC *.ICM",
    ])
}

/// Catalog dialogs use native Win32/Cocoa pickers on supported desktops.
#[cfg(not(target_os = "linux"))]
pub fn pick_catalog(create: bool) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new()
        .set_title(if create {
            "New Catalog"
        } else {
            "Open Catalog"
        })
        .add_filter("Spiteroom catalog", &["rpedb"]);
    if create {
        dialog
            .set_file_name("catalog.rpedb")
            .save_file()
            .map(catalog_extension)
    } else {
        dialog.pick_file()
    }
}

#[cfg(target_os = "linux")]
pub fn pick_catalog(create: bool) -> Option<PathBuf> {
    if create {
        zenity_path(&[
            "--file-selection",
            "--save",
            "--title=New Catalog",
            "--filename=catalog.rpedb",
        ])
        .map(catalog_extension)
    } else {
        zenity_path(&["--file-selection", "--title=Open Catalog"])
    }
}

fn catalog_extension(mut path: PathBuf) -> PathBuf {
    if path.extension().is_none() {
        path.set_extension("rpedb");
    }
    path
}

#[cfg(target_os = "linux")]
pub fn pick_file() -> Option<PathBuf> {
    zenity_path(&["--file-selection", "--title=Find missing photo"])
}

/// Run `zenity` with `args` and return the path it printed, or `None` if the
/// user cancelled or `zenity` isn't installed. Shared by the folder/save
/// pickers under Linux/WSLg, where `rfd`'s GTK/portal backends aren't viable.
#[cfg(target_os = "linux")]
fn zenity_path(args: &[&str]) -> Option<PathBuf> {
    let output = std::process::Command::new("zenity")
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None; // user cancelled, or zenity missing
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Open a native save-file dialog seeded with `default_name`, returning the
/// chosen destination. Same platform split as [`pick_folder`]: `rfd` natively,
/// `zenity --save` under Linux/WSLg, `None` if cancelled or unavailable.
#[cfg(not(target_os = "linux"))]
pub fn pick_save_file(default_name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Export image")
        .set_file_name(default_name)
        .add_filter("JPEG", &["jpg", "jpeg"])
        .save_file()
}

#[cfg(target_os = "linux")]
pub fn pick_save_file(default_name: &str) -> Option<PathBuf> {
    zenity_path(&[
        "--file-selection",
        "--save",
        "--confirm-overwrite",
        "--title=Export image",
        &format!("--filename={default_name}"),
    ])
}

/// Choose a local destination for a privacy-reviewed diagnostic ZIP.
#[cfg(not(target_os = "linux"))]
pub fn pick_diagnostics_bundle(default_name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Save diagnostic bundle")
        .set_file_name(default_name)
        .add_filter("SpiteRoom diagnostic bundle", &["zip"])
        .save_file()
}

#[cfg(target_os = "linux")]
pub fn pick_diagnostics_bundle(default_name: &str) -> Option<PathBuf> {
    zenity_path(&[
        "--file-selection",
        "--save",
        "--confirm-overwrite",
        "--title=Save diagnostic bundle",
        &format!("--filename={default_name}"),
        "--file-filter=SpiteRoom diagnostic bundle | *.zip",
    ])
}

/// Opens `url` in the platform's default browser (issue #180's "open release
/// page" button). Uses the `open` crate, which shells out to each platform's
/// native opener (`cmd /C start`, `open`, `xdg-open`) — no extra runtime deps.
pub fn open_url(url: &str) -> Result<(), String> {
    open::that(url).map_err(|e| format!("failed to open {url}: {e}"))
}

/// Reveal `path` in the system file browser, selecting the file itself where
/// the OS supports it (#229's right-click "Reveal" entry).
///
/// macOS uses `open -R` (Finder reveals *and* highlights the file); Windows
/// uses `explorer /select,` (same behavior in File Explorer, and it exits
/// non-zero even on success, so we don't check the status). Elsewhere
/// (Linux/WSLg) there is no portable file-selection verb, so we open the
/// parent directory via the `open` crate's `xdg-open` shell-out. Returns an
/// error string the caller can surface in the status line.
pub fn reveal_path(path: &std::path::Path) -> Result<(), String> {
    let absolute = std::path::absolute(path)
        .map_err(|e| format!("Could not resolve {}. {e}", path.display()))?;
    let path = absolute.as_path();
    let meta =
        std::fs::metadata(path).map_err(|e| format!("Could not find {}. {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", path.display()));
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to reveal {}: {e}", path.display()))
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .raw_arg(explorer_selection(path)?)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to reveal {}: {e}", path.display()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let dir = path.parent().unwrap_or(path);
        open::that(dir).map_err(|e| format!("failed to open {}: {e}", dir.display()))
    }
}

// Explorer parses its own switch grammar. Command::arg quotes the *entire*
// switch for a filename with spaces, but Explorer needs /select,"path".
// Preserve the native filename, including names that cannot round-trip as UTF-8.
#[cfg(windows)]
fn explorer_selection(path: &std::path::Path) -> Result<std::ffi::OsString, String> {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let invalid = || "File Explorer cannot select this path.".to_owned();
    if !path.is_absolute() || path.as_os_str().encode_wide().any(|c| c == 34 || c == 0) {
        return Err(invalid());
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid());
    };
    let mut normal = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            PathBuf::from(format!("{}:\\", char::from(letter)))
        }
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
            PathBuf::from(r"\\").join(host).join(share)
        }
        _ => return Err(invalid()),
    };
    for part in parts {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => normal.push(name),
            _ => return Err(invalid()),
        }
    }
    let mut arg = OsString::from("/select,\"");
    arg.push(normal);
    arg.push("\"");
    Ok(arg)
}

#[cfg(test)]
mod reveal_tests {
    use super::*;
    #[test]
    fn reveal_rejects_missing_files_and_folders_before_launch() {
        let dir = tempfile::tempdir().unwrap();
        assert!(reveal_path(&dir.path().join("DSC08132.ARW")).is_err());
        assert!(reveal_path(dir.path()).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn explorer_quotes_only_the_filename_and_handles_extended_paths() {
        for (input, expected) in [
            (
                r"H:/Photos to cull/DSC08132.ARW",
                r#"/select,"H:\Photos to cull\DSC08132.ARW""#,
            ),
            (
                r"\\?\H:\Photos\IMG, 5.arw",
                r#"/select,"H:\Photos\IMG, 5.arw""#,
            ),
            (
                r"\\?\UNC\NAS\Photos\東京 1.arw",
                r#"/select,"\\NAS\Photos\東京 1.arw""#,
            ),
            (r"\\NAS\Photos\img.arw", r#"/select,"\\NAS\Photos\img.arw""#),
        ] {
            assert_eq!(explorer_selection(input.as_ref()).unwrap(), expected);
        }
        assert!(explorer_selection(r#"H:\Photos\a"b.arw"#.as_ref()).is_err());
    }
}
