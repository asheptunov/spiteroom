//! Startup migration of pre-rename per-user data, driven through a real child
//! process.
//!
//! The pure move is unit-tested in `app_paths`, but the bug this guards against
//! was *ordering*, not logic: `logging::init` creates the data directory, so
//! running it before the migration made the "only when the new location does
//! not exist" guard bail and strand the user's catalog under the old name. Only
//! a real launch can catch that, and the environment is process-global, so it
//! has to be a child process with `Command::env` rather than an in-process test.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Run the GUI binary with an isolated per-user environment, up to the point
/// just after the migration and the start of logging. `--test-panic` stops it
/// there, so no window opens on the desktop of whoever runs the tests.
fn launch_with_env(local_app_data: &Path, app_data: &Path, home: &Path) {
    let run = Command::new(env!("CARGO_BIN_EXE_rpe-gui"))
        .arg("--test-panic")
        .env("LOCALAPPDATA", local_app_data)
        .env("APPDATA", app_data)
        .env("HOME", home)
        .env("XDG_DATA_HOME", local_app_data)
        .env("XDG_CONFIG_HOME", app_data)
        .output()
        .expect("launch rpe-gui");
    assert!(!run.status.success(), "--test-panic should stop the app");
    // Without this, a launch that failed earlier would look like "left alone".
    let root = local_app_data.parent().unwrap();
    let log = find(root, "app.log").expect("startup reached logging");
    let log = fs::read_to_string(log).unwrap();
    assert!(
        log.contains(concat!(env!("RPE_BRAND_DISPLAY_NAME"), " starting")),
        "{log}"
    );
    assert!(log.contains("panic log written"), "{log}");
}

fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if path.is_dir() {
            find(&path, name)
        } else {
            (entry.file_name() == name).then_some(path)
        }
    })
}

/// The directory the app stores data in, for the platform under test.
fn data_dir(root: &Path) -> PathBuf {
    if cfg!(target_os = "windows") {
        root.join(rpe_core::brand::APP_DIR)
    } else if cfg!(target_os = "macos") {
        root.join("Library")
            .join("Application Support")
            .join(rpe_core::brand::APP_DIR)
    } else {
        root.join(rpe_core::brand::UNIX_APP_DIR)
    }
}

fn legacy_dir(root: &Path) -> PathBuf {
    if cfg!(target_os = "windows") {
        root.join(rpe_core::brand::LEGACY_APP_DIRS[0])
    } else if cfg!(target_os = "macos") {
        root.join("Library")
            .join("Application Support")
            .join(rpe_core::brand::LEGACY_APP_DIRS[0])
    } else {
        root.join(rpe_core::brand::LEGACY_UNIX_APP_DIRS[0])
    }
}

/// A catalog left by a pre-rename build must survive the upgrade — the exact
/// regression that shipped past the unit tests.
#[test]
fn startup_moves_a_pre_rename_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("local");
    let roaming = tmp.path().join("roaming");
    let home = tmp.path().join("home");

    let legacy = legacy_dir(if cfg!(target_os = "macos") {
        &home
    } else {
        &local
    });
    fs::create_dir_all(&legacy).unwrap();
    fs::create_dir_all(&roaming).unwrap();
    fs::create_dir_all(&home).unwrap();
    // Distinctive contents, so "moved" is provable rather than inferred from a
    // directory merely existing.
    fs::write(legacy.join("catalog.rpedb"), b"pre-rename catalog").unwrap();

    launch_with_env(&local, &roaming, &home);

    let current = data_dir(if cfg!(target_os = "macos") {
        &home
    } else {
        &local
    });
    assert_eq!(
        fs::read(current.join("catalog.rpedb")).unwrap(),
        b"pre-rename catalog",
        "the pre-rename catalog should be moved across intact, not replaced \
         by a fresh empty one"
    );
    assert!(
        !legacy.exists(),
        "the pre-rename directory should be gone after a successful move"
    );
}

/// Current data always wins: a half-finished rename must never clobber it.
#[test]
fn startup_leaves_current_data_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("local");
    let roaming = tmp.path().join("roaming");
    let home = tmp.path().join("home");
    let base = if cfg!(target_os = "macos") {
        &home
    } else {
        &local
    };

    let legacy = legacy_dir(base);
    let current = data_dir(base);
    fs::create_dir_all(&legacy).unwrap();
    fs::create_dir_all(&current).unwrap();
    fs::create_dir_all(&roaming).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(legacy.join("catalog.rpedb"), b"old").unwrap();
    fs::write(current.join("catalog.rpedb"), b"current").unwrap();

    launch_with_env(&local, &roaming, &home);

    assert_eq!(
        fs::read(current.join("catalog.rpedb")).unwrap(),
        b"current",
        "existing current data must not be overwritten"
    );
    assert!(
        legacy.exists(),
        "the old directory should be left on disk for the user to deal with"
    );
}
