//! macOS one-click update: swapping the installed `.app` bundle for the one
//! inside a verified DMG (issue #184).
//!
//! Windows hands a verified `.msi` to `msiexec` and lets the OS installer do
//! the replace (see [`crate::install`]). macOS has no equivalent external
//! installer for a drag-install DMG — *we* are the installer. So this module
//! builds the swap itself: attach the DMG, stage the new bundle next to the
//! installed one, atomically rename it into place, detach, and relaunch.
//!
//! ## Why a detached helper script, not in-process work
//!
//! The swap has to outlive the running app: the whole point is to replace the
//! bundle this very process launched from, then relaunch it. So, exactly like
//! the Windows hand-off, the app builds a fire-and-forget child and exits. The
//! child here is a small `/bin/sh` script (written next to the DMG) that
//! *waits for our PID to exit* before touching anything, then does the swap
//! and `open`s the new bundle. Waiting first means the running Mach-O is gone
//! before the rename, and the app is never racing its own replacement.
//!
//! ## Why this is safe against a half-copied bundle
//!
//! The script copies the DMG's bundle to a `*.new` sibling **of the target**
//! (same filesystem, so the final move is a rename, not a cross-device copy),
//! verifies the copy, and only then does two renames: current → `*.old`, then
//! `*.new` → current. `mv` within a directory is atomic, so the target path is
//! never a partially-written bundle. Any failure before the final rename
//! leaves the installed app exactly as it was and exits non-zero; the `*.old`
//! backup is removed only after the new bundle is in place.
//!
//! ## Testability
//!
//! The bug-prone part — the exact command sequence and quoting — is
//! [`swap_script`], a pure function of its inputs, unit-tested up to the
//! `hdiutil`/`cp`/`mv` boundary (we assert the generated script text, we don't
//! run it). Resolving the *running* bundle path ([`running_bundle_path`]) and
//! actually spawning the script are the only host-specific, untested lines.

use std::path::{Path, PathBuf};

use crate::error::{Result, UpdateError};

/// The `.app` bundle name we install and swap. Matches
/// `scripts/make_macos_bundle.sh` and the DMG volume layout (the bundle sits
/// at the volume root next to an `/Applications` symlink).
pub const BUNDLE_NAME: &str = "RawPhotoEditor.app";

/// Resolves the `.app` bundle directory the running process was launched from,
/// by walking up from the executable to the enclosing `*.app`.
///
/// A bundled launch runs `…/RawPhotoEditor.app/Contents/MacOS/rpe-gui`, so the
/// bundle is the executable's `…/Contents/MacOS` parent's grandparent. Returns
/// `None` when not running from a bundle at all (e.g. `cargo run`, a bare
/// `target/release/rpe-gui`) — the caller then reports that one-click update
/// needs an installed `.app`, rather than swapping a directory that isn't one.
pub fn running_bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundle_from_exe(&exe)
}

/// Pure core of [`running_bundle_path`]: given an executable path, return the
/// enclosing `*.app` bundle, or `None` if the layout isn't
/// `…/<name>.app/Contents/MacOS/<exe>`.
fn bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    // exe = <bundle>/Contents/MacOS/<exe>
    let macos_dir = exe.parent()?; // <bundle>/Contents/MacOS
    if macos_dir.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos_dir.parent()?; // <bundle>/Contents
    if contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?; // <bundle>
    if bundle
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        Some(bundle.to_path_buf())
    } else {
        None
    }
}

/// Single-quotes `path` for safe inclusion in the generated `/bin/sh` script.
///
/// POSIX single quotes suppress every metacharacter, so a bundle path with
/// spaces or shell-special characters (`$`, `&`, `;`, `` ` ``) can't break out
/// of the argument. The one character single quotes can't contain is `'`
/// itself, handled with the standard `'\''` splice. Applied to every path the
/// script interpolates so the swap is injection-proof regardless of where the
/// app is installed.
fn shell_quote(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Builds the `/bin/sh` swap script that replaces `target_bundle` with the
/// `RawPhotoEditor.app` inside `dmg`, once process `app_pid` has exited.
///
/// The script is self-contained and idempotent-on-failure:
///
/// 1. Wait for `app_pid` to exit (bounded), so the running Mach-O is released
///    before we rename its bundle.
/// 2. `hdiutil attach` the DMG read-only to a private mountpoint.
/// 3. `cp -R` the volume's bundle to `<target>.new` (a sibling of the target,
///    same volume → the later `mv` is an atomic rename, never a cross-device
///    copy that could half-write).
/// 4. Swap by rename: `<target>` → `<target>.old`, then `<target>.new` →
///    `<target>`. On any earlier failure the script `hdiutil detach`es and
///    exits non-zero **without** having touched `<target>`.
/// 5. `hdiutil detach`, remove the `.old` backup, `open` the new bundle.
///
/// The mountpoint, `.new`, and `.old` paths are derived from the inputs so
/// each run is isolated. Every interpolated path is [`shell_quote`]d.
pub fn swap_script(dmg: &Path, target_bundle: &Path, app_pid: u32) -> String {
    let dmg_q = shell_quote(dmg);
    let target_q = shell_quote(target_bundle);
    // Staging + backup are siblings of the target so the final move is a
    // same-directory rename. Suffixes are fixed strings appended in-script.
    let new_q = shell_quote(&with_suffix(target_bundle, ".new"));
    let old_q = shell_quote(&with_suffix(target_bundle, ".old"));
    let mount_q = shell_quote(&mountpoint(dmg));

    format!(
        r#"#!/bin/sh
# Auto-generated by RawPhotoEditor to swap the installed app bundle for a
# verified update (issue #184). Waits for the running app to exit, then
# atomically replaces the bundle and relaunches. Any failure before the final
# rename leaves the installed app untouched.
set -eu

dmg={dmg_q}
target={target_q}
staged={new_q}
backup={old_q}
mount={mount_q}
app_pid={app_pid}

log() {{ echo "rpe-update: $1" >&2; }}

detach_quietly() {{
    # Detach if mounted; ignore errors so cleanup never masks the real one.
    [ -d "$mount" ] && hdiutil detach "$mount" -quiet >/dev/null 2>&1 || true
}}

# 1. Wait for the app we were spawned from to exit so its Mach-O is released
# before we rename the bundle. Bounded so a stuck process can't hang forever.
i=0
while kill -0 "$app_pid" >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -ge 300 ] && {{ log "app pid $app_pid still running after 30s; aborting"; exit 1; }}
    sleep 0.1
done

# 2. Attach the verified DMG read-only to a private mountpoint. Detach first in
# case a previous aborted run left this mountpoint attached, so the stale mount
# can't wedge the fresh attach or the cleanup below.
hdiutil detach "$mount" -quiet >/dev/null 2>&1 || true
rm -rf "$mount"
if ! hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$mount" -quiet; then
    log "hdiutil attach failed"
    exit 1
fi
trap detach_quietly EXIT

src="$mount/{bundle}"
if [ ! -d "$src" ]; then
    log "no {bundle} inside the DMG"
    exit 1
fi

# 3. Stage the new bundle next to the target (same volume → atomic rename
# later). Copy into a clean staging path.
rm -rf "$staged"
if ! cp -R "$src" "$staged"; then
    log "failed to copy new bundle into place"
    rm -rf "$staged"
    exit 1
fi

# 4. Swap by rename. Move the current bundle aside first so the target path is
# free, then move the staged bundle in. Both are same-directory renames, so the
# target is never a partially-written bundle. If moving the current one aside
# fails, nothing has changed yet.
rm -rf "$backup"
if [ -e "$target" ] && ! mv "$target" "$backup"; then
    log "failed to move current bundle aside; install untouched"
    rm -rf "$staged"
    exit 1
fi
if ! mv "$staged" "$target"; then
    log "failed to move new bundle in; restoring previous install"
    [ -e "$backup" ] && mv "$backup" "$target"
    exit 1
fi

# 5. Success: detach, drop the backup, relaunch the new bundle.
trap - EXIT
detach_quietly
rm -rf "$backup"
log "swapped bundle at $target; relaunching"
open "$target"
"#,
        bundle = BUNDLE_NAME,
    )
}

/// Appends `suffix` to a path's final component (`…/Foo.app` + `.new` →
/// `…/Foo.app.new`), keeping it a sibling in the same directory.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut suffixed = path.as_os_str().to_os_string();
    suffixed.push(suffix);
    PathBuf::from(suffixed)
}

/// A path named `name` next to the DMG, in the same temp dir the download used,
/// so the swap's scratch (mountpoint, script) is cleaned up with the rest of
/// the update artifacts and can't collide across downloads.
fn dmg_sibling(dmg: &Path, name: &str) -> PathBuf {
    dmg.parent().unwrap_or_else(|| Path::new("/tmp")).join(name)
}

/// The private per-DMG mountpoint the swap attaches to.
fn mountpoint(dmg: &Path) -> PathBuf {
    dmg_sibling(dmg, "rpe-update-mnt")
}

/// Where the swap script is written before it's spawned.
pub fn script_path(dmg: &Path) -> PathBuf {
    dmg_sibling(dmg, "rpe-update-swap.sh")
}

/// Writes the swap script for `dmg`/`target_bundle` to disk (next to the DMG),
/// marks it executable, and returns its path. The caller spawns `/bin/sh`
/// against it detached (see [`crate::install::InstallCommand`]).
pub fn write_swap_script(dmg: &Path, target_bundle: &Path, app_pid: u32) -> Result<PathBuf> {
    let path = script_path(dmg);
    let body = swap_script(dmg, target_bundle, app_pid);
    std::fs::write(&path, body).map_err(|e| UpdateError::InstallLaunchFailed {
        program: "/bin/sh".to_string(),
        message: format!("could not write swap script {}: {e}", path.display()),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&path, perms).map_err(|e| UpdateError::InstallLaunchFailed {
            program: "/bin/sh".to_string(),
            message: format!("could not chmod swap script {}: {e}", path.display()),
        })?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_bundle_from_standard_layout() {
        let exe = Path::new("/Applications/RawPhotoEditor.app/Contents/MacOS/rpe-gui");
        assert_eq!(
            bundle_from_exe(exe),
            Some(PathBuf::from("/Applications/RawPhotoEditor.app"))
        );
    }

    #[test]
    fn resolves_bundle_when_installed_outside_applications() {
        // The issue requires resolving the *running* app, not assuming
        // /Applications — a bundle in ~/Applications must resolve too.
        let exe = Path::new("/Users/me/Applications/RawPhotoEditor.app/Contents/MacOS/rpe-gui");
        assert_eq!(
            bundle_from_exe(exe),
            Some(PathBuf::from("/Users/me/Applications/RawPhotoEditor.app"))
        );
    }

    #[test]
    fn no_bundle_for_bare_binary() {
        // `cargo run` / a bare target/release/rpe-gui is not inside a .app.
        let exe = Path::new("/Users/me/rpe/target/release/rpe-gui");
        assert_eq!(bundle_from_exe(exe), None);
    }

    #[test]
    fn no_bundle_when_parent_is_not_macos_dir() {
        let exe = Path::new("/Applications/RawPhotoEditor.app/Contents/bin/rpe-gui");
        assert_eq!(bundle_from_exe(exe), None);
    }

    #[test]
    fn with_suffix_keeps_sibling_directory() {
        let bundle = Path::new("/Applications/RawPhotoEditor.app");
        assert_eq!(
            with_suffix(bundle, ".new"),
            PathBuf::from("/Applications/RawPhotoEditor.app.new")
        );
        assert_eq!(
            with_suffix(bundle, ".old"),
            PathBuf::from("/Applications/RawPhotoEditor.app.old")
        );
    }

    #[test]
    fn posix_suffix_paths_stay_siblings_in_generated_script() {
        let target = Path::new("/Users/me/My Apps/RawPhotoEditor.app");
        let staged = with_suffix(target, ".new");
        let backup = with_suffix(target, ".old");
        assert_eq!(staged.parent(), target.parent());
        assert_eq!(backup.parent(), target.parent());
        assert_eq!(
            staged.as_os_str(),
            "/Users/me/My Apps/RawPhotoEditor.app.new"
        );
        assert_eq!(
            backup.as_os_str(),
            "/Users/me/My Apps/RawPhotoEditor.app.old"
        );

        let s = swap_script(Path::new("/tmp/u/app.dmg"), target, 1);
        assert!(s.contains("staged='/Users/me/My Apps/RawPhotoEditor.app.new'"));
        assert!(s.contains("backup='/Users/me/My Apps/RawPhotoEditor.app.old'"));
    }

    #[test]
    fn mountpoint_and_script_sit_next_to_the_dmg() {
        let dmg = Path::new("/var/tmp/rpe-updates/RawPhotoEditor-9.9.9-universal.dmg");
        assert_eq!(
            mountpoint(dmg),
            PathBuf::from("/var/tmp/rpe-updates/rpe-update-mnt")
        );
        assert_eq!(
            script_path(dmg),
            PathBuf::from("/var/tmp/rpe-updates/rpe-update-swap.sh")
        );
    }

    #[test]
    fn shell_quote_wraps_and_escapes() {
        assert_eq!(shell_quote(Path::new("/plain/path")), "'/plain/path'");
        assert_eq!(
            shell_quote(Path::new("/has space/RawPhotoEditor.app")),
            "'/has space/RawPhotoEditor.app'"
        );
        // A single quote in the path is spliced, not left to break out.
        assert_eq!(shell_quote(Path::new("/o'brien/app")), "'/o'\\''brien/app'");
    }

    fn script(dmg: &str, target: &str, pid: u32) -> String {
        swap_script(Path::new(dmg), Path::new(target), pid)
    }

    #[cfg(unix)]
    #[test]
    fn generated_script_is_valid_shell_syntax() {
        // `sh -n` parses without executing — catches quoting/structure bugs the
        // substring assertions can't (an unbalanced quote from a nasty path, a
        // broken `if`/`while`). Stress it with spaces and a single quote in both
        // the DMG and target paths.
        let s = script(
            "/tmp/u d/RawPhotoEditor 9.9.9.dmg",
            "/Users/o'brien/My Apps/RawPhotoEditor.app",
            4321,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("swap.sh");
        std::fs::write(&path, &s).unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg("-n")
            .arg(&path)
            .output()
            .expect("spawn /bin/sh -n");
        assert!(
            out.status.success(),
            "swap script has a shell syntax error:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn script_waits_for_the_app_pid_before_swapping() {
        let s = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 4321);
        assert!(s.contains("app_pid=4321"));
        // The wait loop must precede the attach so the Mach-O is released first.
        let wait = s.find("kill -0").expect("wait loop");
        let attach = s.find("hdiutil attach").expect("attach");
        assert!(wait < attach, "must wait before attaching/swapping");
    }

    #[test]
    fn script_attaches_readonly_and_detaches() {
        let s = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 1);
        assert!(s.contains("hdiutil attach"));
        assert!(s.contains("-readonly"));
        assert!(s.contains("-nobrowse"));
        assert!(s.contains("hdiutil detach"));
    }

    #[test]
    fn script_stages_then_renames_never_copies_onto_target() {
        let s = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 1);
        // Copy goes to the staged sibling, then rename into place — never a
        // cp straight onto the live target.
        let cp = s.find("cp -R \"$src\" \"$staged\"").expect("stage copy");
        let mv_in = s.find("mv \"$staged\" \"$target\"").expect("rename in");
        assert!(cp < mv_in, "must copy to staging before renaming in");
        // The current bundle is moved aside (backup) before the new one lands.
        let mv_aside = s
            .find("mv \"$target\" \"$backup\"")
            .expect("move current aside");
        assert!(
            mv_aside < mv_in,
            "must move current aside before new one in"
        );
    }

    #[test]
    fn script_restores_backup_if_final_rename_fails() {
        let s = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 1);
        assert!(
            s.contains("mv \"$backup\" \"$target\""),
            "must restore the previous install if the final move fails"
        );
    }

    #[test]
    fn script_relaunches_the_new_bundle() {
        let s = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 1);
        assert!(s.contains("open \"$target\""));
    }

    #[test]
    fn script_quotes_paths_with_spaces() {
        let s = script(
            "/tmp/u/RawPhotoEditor 9.9.9.dmg",
            "/Users/me/My Apps/RawPhotoEditor.app",
            1,
        );
        assert!(s.contains("dmg='/tmp/u/RawPhotoEditor 9.9.9.dmg'"));
        assert!(s.contains("target='/Users/me/My Apps/RawPhotoEditor.app'"));
        assert!(s.contains("staged='/Users/me/My Apps/RawPhotoEditor.app.new'"));
        assert!(s.contains("backup='/Users/me/My Apps/RawPhotoEditor.app.old'"));
    }

    #[test]
    fn script_is_pure_no_hidden_state() {
        // Same inputs → byte-identical script (no timestamps/random tmp).
        let a = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 7);
        let b = script("/tmp/u/app.dmg", "/Applications/RawPhotoEditor.app", 7);
        assert_eq!(a, b);
    }

    #[test]
    fn write_swap_script_is_executable() {
        let dir = tempfile::tempdir().unwrap();
        let dmg = dir.path().join("app.dmg");
        std::fs::write(&dmg, b"not a real dmg").unwrap();
        let target = Path::new("/Applications/RawPhotoEditor.app");
        let path = write_swap_script(&dmg, target, 42).unwrap();
        assert_eq!(path, script_path(&dmg));
        assert!(path.exists());
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.starts_with("#!/bin/sh"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "script must be executable");
        }
    }
}
