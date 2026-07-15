//! Handing a verified installer artifact off to the platform's installer
//! (issue #183 on Windows; #184 will add macOS).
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
//! shells out to a real installer). macOS (#184) slots in by adding a
//! [`Platform::MacOs`] arm to `for_platform`, no new abstraction.
//!
//! ## Relaunch story
//!
//! We deliberately do **not** ship a detached "wait for the installer, then
//! relaunch" helper. On Windows the MSI's `MajorUpgrade` (see
//! `wix/RawPhotoEditor.wxs`) removes the old product and installs the new one;
//! a helper process spawned from the *old* install would be racing its own
//! uninstall, and any relaunch it did would risk launching a half-written or
//! just-removed binary. The Start Menu / desktop shortcut the MSI (re)creates
//! is the correct, race-free entry point, so the user relaunches from there.
//! This keeps the hand-off a single fire-and-forget spawn with no lifetime
//! coupling to the app we're about to exit.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::asset::Platform;
use crate::error::{Result, UpdateError};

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
    /// Returns [`UpdateError::Unsupported`] for a platform with no hand-off
    /// implemented yet (macOS, #184), so a caller on an unhandled platform
    /// gets a clear error instead of a silently missing action.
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
                "one-click install is not implemented for macOS yet (see #184)".to_string(),
            )),
        }
    }

    /// Builds the installer command for the platform this binary runs on.
    ///
    /// Returns [`UpdateError::Unsupported`] if the running platform isn't one
    /// we ship an installer for (see [`Platform::current`]).
    pub fn for_current_platform(artifact: &Path) -> Result<Self> {
        let platform = Platform::current().ok_or_else(|| {
            UpdateError::Unsupported(format!(
                "no installer hand-off for {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        })?;
        Self::for_platform(platform, artifact)
    }

    /// Spawns the installer detached from this process and returns immediately,
    /// leaving it running after the app exits.
    ///
    /// The child is intentionally *not* waited on: the app is about to close
    /// (catalog and settings already flushed by the caller), and on Windows the
    /// MSI will replace the very binary this process is running from, so the
    /// only correct move is to launch and let go. Standard I/O is left inherited
    /// — `msiexec` drives its own window, not our streams.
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
    fn macos_is_unsupported_for_now() {
        let dmg = Path::new("/tmp/RawPhotoEditor-9.9.9-universal.dmg");
        let err = InstallCommand::for_platform(Platform::MacOs, dmg).unwrap_err();
        assert!(matches!(err, UpdateError::Unsupported(_)));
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
