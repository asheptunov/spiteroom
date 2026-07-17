//! Handing a verified installer artifact off to the platform's installer
//! (issue #183 on Windows; #184 on macOS).
//!
//! The download+verify half of the flow lives in [`crate::download`]; this
//! module is only the *hand-off*: given a verified artifact on disk, build the
//! command that launches the OS installer, then (on the caller's request)
//! spawn it detached so it keeps running after the app exits.
//!
//! ## Platform seam, not `#[cfg]` spaghetti
//!
//! The interesting, bug-prone part is **command construction** — which program
//! and which flags — so that's pulled out as [`InstallCommand::for_platform`],
//! a pure function of [`Platform`] + the artifact path that's unit-tested for
//! every platform regardless of the host running the tests. Only the actual
//! [`InstallCommand::spawn_detached`] call is host-specific and untested (it
//! shells out to a real installer).
//!
//! macOS (#184) has no external installer for a drag-install DMG — the app is
//! its own installer — so its command is `/bin/sh <swap-script>`, where the
//! script does the attach/stage/rename/detach/relaunch. Building that script
//! needs the *running* bundle path (which `for_platform` doesn't take), so the
//! macOS command is constructed by [`InstallCommand::macos_swap`] and reached
//! through [`InstallCommand::for_current_platform`]; `for_platform`'s macOS arm
//! stays [`UpdateError::Unsupported`] because it lacks that host context. The
//! bug-prone script text is a pure, unit-tested function in
//! [`crate::macos_swap`] — same seam philosophy, one layer down.
//!
//! ## Relaunch story
//!
//! On Windows we deliberately do **not** ship a "wait then relaunch" helper:
//! the MSI's `MajorUpgrade` (see `wix/RawPhotoEditor.wxs`) removes the old
//! product and installs the new one, so a helper spawned from the *old*
//! install would race its own uninstall; the Start Menu / desktop shortcut the
//! MSI (re)creates is the race-free entry point.
//!
//! macOS *does* relaunch, because it can do so safely: the swap script waits
//! for our PID to exit before it renames the bundle, so nothing races the
//! running Mach-O, and it `open`s the freshly swapped bundle at the end. Either
//! way the app's own job is a single fire-and-forget spawn with no lifetime
//! coupling to the process we're about to exit.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::asset::Platform;
use crate::error::{Result, UpdateError};
use crate::macos_swap;

/// A ready-to-spawn installer invocation: the program to run and its
/// arguments. Kept as data (rather than launched immediately) so command
/// construction is a pure, testable function and only [`spawn_detached`]
/// touches the OS.
///
/// [`spawn_detached`]: InstallCommand::spawn_detached
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallCommand {
    /// The installer executable to launch (e.g. `msiexec` on Windows).
    pub program: OsString,
    /// Its arguments, in order (e.g. `["/i", "<msi>", "/passive"]`).
    pub args: Vec<OsString>,
    /// The verified artifact being installed, retained for error messages and
    /// so callers can log exactly what was handed off.
    pub artifact: PathBuf,
}

impl InstallCommand {
    /// Builds the installer command for `platform`, installing `artifact`.
    ///
    /// Windows launches `msiexec /i <msi> /passive` — `/passive` shows the
    /// installer's own progress bar (so the user sees the upgrade happening)
    /// but takes no input, which is what a one-click update wants: no wizard
    /// pages, no "are you sure". `msiexec` is resolved off `PATH` (it lives in
    /// `System32`, always present), so we pass the bare name rather than an
    /// absolute path.
    ///
    /// macOS is *not* built here: its command needs the running app's bundle
    /// path (to know what to replace), which this signature doesn't carry, so
    /// its arm returns [`UpdateError::Unsupported`] pointing callers at
    /// [`for_current_platform`], which has that host context. This keeps
    /// `for_platform` a pure function of `(platform, artifact)` for the
    /// platforms whose command genuinely is one.
    ///
    /// [`for_current_platform`]: InstallCommand::for_current_platform
    pub fn for_platform(platform: Platform, artifact: &Path) -> Result<Self> {
        match platform {
            Platform::WindowsX64 => Ok(Self {
                program: OsString::from("msiexec"),
                args: vec![
                    OsString::from("/i"),
                    artifact.as_os_str().to_os_string(),
                    OsString::from("/passive"),
                ],
                artifact: artifact.to_path_buf(),
            }),
            Platform::MacOs => Err(UpdateError::Unsupported(
                "macOS install is built via InstallCommand::macos_swap, which needs the \
                 running bundle path; use InstallCommand::for_current_platform"
                    .to_string(),
            )),
        }
    }

    /// Builds the macOS bundle-swap command: `/bin/sh <swap-script>`, where the
    /// script (written next to `dmg`) waits for `app_pid` to exit, then
    /// replaces `target_bundle` with the `RawPhotoEditor.app` inside `dmg` and
    /// relaunches it. See [`crate::macos_swap`] for the swap's safety model.
    ///
    /// Writing the script is the only side effect; nothing is spawned until
    /// [`spawn_detached`]. A failure to write the script surfaces as
    /// [`UpdateError::InstallLaunchFailed`] so the caller keeps the current
    /// install and reports, exactly like a failed spawn.
    ///
    /// [`spawn_detached`]: InstallCommand::spawn_detached
    pub fn macos_swap(dmg: &Path, target_bundle: &Path, app_pid: u32) -> Result<Self> {
        let script = macos_swap::write_swap_script(dmg, target_bundle, app_pid)?;
        Ok(Self {
            program: OsString::from("/bin/sh"),
            args: vec![script.into_os_string()],
            artifact: dmg.to_path_buf(),
        })
    }

    /// Builds the installer command for the platform this binary runs on.
    ///
    /// On macOS this resolves the *running* `.app` bundle (not `/Applications`
    /// — the app might be installed elsewhere) and builds the swap command via
    /// [`macos_swap`]; if the process isn't running from a bundle (e.g. a bare
    /// `cargo run` binary) it returns [`UpdateError::Unsupported`], since
    /// there's no installed bundle to replace. Returns
    /// [`UpdateError::Unsupported`] on any platform we ship no installer for
    /// (see [`Platform::current`]).
    ///
    /// [`macos_swap`]: InstallCommand::macos_swap
    pub fn for_current_platform(artifact: &Path) -> Result<Self> {
        let platform = Platform::current().ok_or_else(|| {
            UpdateError::Unsupported(format!(
                "no installer hand-off for {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        })?;
        match platform {
            Platform::MacOs => {
                let bundle = macos_swap::running_bundle_path().ok_or_else(|| {
                    UpdateError::Unsupported(
                        "one-click update needs an installed RawPhotoEditor.app; this build \
                         isn't running from a bundle"
                            .to_string(),
                    )
                })?;
                Self::macos_swap(artifact, &bundle, std::process::id())
            }
            _ => Self::for_platform(platform, artifact),
        }
    }

    /// Spawns the installer detached from this process and returns immediately,
    /// leaving it running after the app exits.
    ///
    /// The child is intentionally *not* waited on: the app is about to close
    /// (catalog and settings already flushed by the caller), and it will
    /// replace the very binary this process is running from (Windows via the
    /// MSI, macOS via the swap script that first waits for our exit), so the
    /// only correct move is to launch and let go. Standard I/O is left
    /// inherited — the installer/script drives its own output, not our streams.
    pub fn spawn_detached(&self) -> Result<()> {
        std::process::Command::new(&self.program)
            .args(&self.args)
            .spawn()
            .map(|_child| ())
            .map_err(|e| UpdateError::InstallLaunchFailed {
                program: self.program.to_string_lossy().into_owned(),
                message: e.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_builds_passive_msiexec_command() {
        let msi = Path::new(r"C:\Users\me\AppData\Local\Temp\rpe\RawPhotoEditor-9.9.9-x64.msi");
        let cmd = InstallCommand::for_platform(Platform::WindowsX64, msi).unwrap();

        assert_eq!(cmd.program, OsString::from("msiexec"));
        assert_eq!(
            cmd.args,
            vec![
                OsString::from("/i"),
                msi.as_os_str().to_os_string(),
                OsString::from("/passive"),
            ]
        );
        assert_eq!(cmd.artifact, msi.to_path_buf());
    }

    #[test]
    fn windows_command_passes_the_msi_path_verbatim() {
        // A path with spaces must reach msiexec as a single argument, not be
        // split — Command::args does no shell tokenization, so this holds as
        // long as we pass the path as one OsString (which we do).
        let msi = Path::new(r"C:\Program Files\rpe temp\RawPhotoEditor 1.0.msi");
        let cmd = InstallCommand::for_platform(Platform::WindowsX64, msi).unwrap();
        assert_eq!(cmd.args[1], msi.as_os_str().to_os_string());
    }

    #[test]
    fn for_platform_macos_defers_to_current_platform() {
        // for_platform can't build the macOS command (no bundle path); it must
        // send callers to for_current_platform rather than silently no-op.
        let dmg = Path::new("/tmp/RawPhotoEditor-9.9.9-universal.dmg");
        let err = InstallCommand::for_platform(Platform::MacOs, dmg).unwrap_err();
        assert!(matches!(err, UpdateError::Unsupported(_)));
    }

    #[test]
    fn macos_swap_builds_a_bin_sh_command_over_the_written_script() {
        let dir = tempfile::tempdir().unwrap();
        let dmg = dir.path().join("RawPhotoEditor-9.9.9-universal.dmg");
        std::fs::write(&dmg, b"not a real dmg").unwrap();
        let bundle = Path::new("/Applications/RawPhotoEditor.app");

        let cmd = InstallCommand::macos_swap(&dmg, bundle, 4321).unwrap();
        assert_eq!(cmd.program, OsString::from("/bin/sh"));
        assert_eq!(cmd.args.len(), 1);
        // The single arg is the script path, and the script was actually
        // written and mentions our pid + the target bundle.
        let script_path = PathBuf::from(&cmd.args[0]);
        assert!(script_path.exists());
        let body = std::fs::read_to_string(&script_path).unwrap();
        assert!(body.contains("app_pid=4321"));
        assert!(body.contains("/Applications/RawPhotoEditor.app"));
        assert_eq!(cmd.artifact, dmg);
    }

    #[test]
    fn spawning_a_bogus_program_is_install_launch_failed() {
        // A program name that cannot possibly resolve exercises the error
        // mapping without depending on the host having (or not having) a real
        // installer. This is the one line of `spawn_detached` we can test
        // without launching a real installer.
        let cmd = InstallCommand {
            program: OsString::from("rpe-nonexistent-installer-xyzzy"),
            args: vec![],
            artifact: PathBuf::from("ignored"),
        };
        let err = cmd.spawn_detached().unwrap_err();
        assert!(matches!(err, UpdateError::InstallLaunchFailed { .. }));
    }
}
