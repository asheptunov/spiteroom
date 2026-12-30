use super::*;

#[test]
fn resolves_bundle_from_standard_layout() {
    let exe = Path::new("/Applications/Spiteroom.app/Contents/MacOS/rpe-gui");
    assert_eq!(
        bundle_from_exe(exe),
        Some(PathBuf::from("/Applications/Spiteroom.app"))
    );
}

#[test]
fn resolves_bundle_when_installed_outside_applications() {
    // The issue requires resolving the *running* app, not assuming
    // /Applications — a bundle in ~/Applications must resolve too.
    let exe = Path::new("/Users/me/Applications/Spiteroom.app/Contents/MacOS/rpe-gui");
    assert_eq!(
        bundle_from_exe(exe),
        Some(PathBuf::from("/Users/me/Applications/Spiteroom.app"))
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
    let exe = Path::new("/Applications/Spiteroom.app/Contents/bin/rpe-gui");
    assert_eq!(bundle_from_exe(exe), None);
}

#[test]
fn with_suffix_keeps_sibling_directory() {
    let bundle = Path::new("/Applications/Spiteroom.app");
    assert_eq!(
        with_suffix(bundle, ".new"),
        PathBuf::from("/Applications/Spiteroom.app.new")
    );
    assert_eq!(
        with_suffix(bundle, ".old"),
        PathBuf::from("/Applications/Spiteroom.app.old")
    );
}

#[test]
fn posix_suffix_paths_stay_siblings_in_generated_script() {
    let target = Path::new("/Users/me/My Apps/Spiteroom.app");
    let staged = with_suffix(target, ".new");
    let backup = with_suffix(target, ".old");
    assert_eq!(staged.parent(), target.parent());
    assert_eq!(backup.parent(), target.parent());
    assert_eq!(staged.as_os_str(), "/Users/me/My Apps/Spiteroom.app.new");
    assert_eq!(backup.as_os_str(), "/Users/me/My Apps/Spiteroom.app.old");

    let s = swap_script(Path::new("/tmp/u/app.dmg"), target, 1);
    assert!(s.contains("staged='/Users/me/My Apps/Spiteroom.app.new'"));
    assert!(s.contains("backup='/Users/me/My Apps/Spiteroom.app.old'"));
}

#[test]
fn mountpoint_and_script_sit_next_to_the_dmg() {
    let dmg = Path::new("/var/tmp/rpe-updates/Spiteroom-9.9.9-universal.dmg");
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
        shell_quote(Path::new("/has space/Spiteroom.app")),
        "'/has space/Spiteroom.app'"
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
        "/tmp/u d/Spiteroom 9.9.9.dmg",
        "/Users/o'brien/My Apps/Spiteroom.app",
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
    let s = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 4321);
    assert!(s.contains("app_pid=4321"));
    // The wait loop must precede the attach so the Mach-O is released first.
    let wait = s.find("kill -0").expect("wait loop");
    let attach = s.find("hdiutil attach").expect("attach");
    assert!(wait < attach, "must wait before attaching/swapping");
}

#[test]
fn script_attaches_readonly_and_detaches() {
    let s = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 1);
    assert!(s.contains("hdiutil attach"));
    assert!(s.contains("-readonly"));
    assert!(s.contains("-nobrowse"));
    assert!(s.contains("hdiutil detach"));
}

#[test]
fn script_stages_then_renames_never_copies_onto_target() {
    let s = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 1);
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
    let s = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 1);
    assert!(
        s.contains("mv \"$backup\" \"$target\""),
        "must restore the previous install if the final move fails"
    );
}

#[test]
fn script_relaunches_the_new_bundle() {
    let s = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 1);
    assert!(s.contains("open \"$target\""));
}

#[test]
fn script_quotes_paths_with_spaces() {
    let s = script(
        "/tmp/u/Spiteroom 9.9.9.dmg",
        "/Users/me/My Apps/Spiteroom.app",
        1,
    );
    assert!(s.contains("dmg='/tmp/u/Spiteroom 9.9.9.dmg'"));
    assert!(s.contains("target='/Users/me/My Apps/Spiteroom.app'"));
    assert!(s.contains("staged='/Users/me/My Apps/Spiteroom.app.new'"));
    assert!(s.contains("backup='/Users/me/My Apps/Spiteroom.app.old'"));
}

#[test]
fn script_is_pure_no_hidden_state() {
    // Same inputs → byte-identical script (no timestamps/random tmp).
    let a = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 7);
    let b = script("/tmp/u/app.dmg", "/Applications/Spiteroom.app", 7);
    assert_eq!(a, b);
}

#[test]
fn write_swap_script_is_executable() {
    let dir = tempfile::tempdir().unwrap();
    let dmg = dir.path().join("app.dmg");
    std::fs::write(&dmg, b"not a real dmg").unwrap();
    let target = Path::new("/Applications/Spiteroom.app");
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

#[test]
fn swap_script_uses_branded_bundle_and_display_name() {
    assert_eq!(BUNDLE_NAME, env!("RPE_BRAND_BUNDLE_NAME"));
    let body = script(
        "/tmp/u/app.dmg",
        &format!("/Applications/{}", env!("RPE_BRAND_BUNDLE_NAME")),
        7,
    );
    assert!(body.contains(env!("RPE_BRAND_DISPLAY_NAME")));
    assert!(body.contains(env!("RPE_BRAND_BUNDLE_NAME")));
}
