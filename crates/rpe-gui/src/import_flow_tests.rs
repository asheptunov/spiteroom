//! Unit tests for [`ImportFlow`]'s option round-trip (#390).
//!
//! These cover the logic the extraction made directly testable: seeding a
//! dialog from the remembered options, and folding a dialog's options back
//! into the flow. The dialog's *rendering* is UI state with no pure logic and
//! stays covered by the existing `main_smoke.rs` tests
//! (`import_dialog_scans_and_imports_only_the_checked_subset` and its
//! neighbours), which drive the real overlay through `egui_kittest`.

use super::*;

/// A flow ships with Add handling and frame extraction on.
#[test]
fn new_uses_shipped_defaults() {
    let flow = ImportFlow::new();
    assert!(flow.overlay.is_none());
    assert!(flow.extract_frames, "safe per-frame delete is the default");
    assert!(matches!(flow.file_handling, rpe_catalog::FileHandling::Add));
}

/// Opening seeds the dialog from the remembered options.
#[test]
fn open_seeds_dialog_from_remembered_options() {
    let mut flow = ImportFlow::new();
    flow.extract_frames = false;
    flow.file_handling = rpe_catalog::FileHandling::Copy {
        dest: std::path::PathBuf::from("/photos"),
        dated: false,
    };

    assert!(flow.open());
    let ov = flow.overlay.as_ref().expect("dialog opened");
    assert!(ov.copy);
    assert_eq!(
        ov.copy_dest,
        std::path::PathBuf::from("/photos").display().to_string()
    );
    assert!(!ov.dated);
    assert!(!ov.extract_frames);
    assert!(ov.recursive, "subfolders are included by default");
    assert!(!ov.scanned);
}

/// A second open is a no-op, so re-triggering File → Import… can't wipe the
/// dialog the user is already filling in.
#[test]
fn open_is_idempotent_while_a_dialog_is_open() {
    let mut flow = ImportFlow::new();
    assert!(flow.open());
    flow.overlay.as_mut().unwrap().dir = "/cards/eos".to_string();

    assert!(!flow.open(), "second open reports no dialog was created");
    assert_eq!(
        flow.overlay.as_ref().unwrap().dir,
        "/cards/eos",
        "the in-progress dialog survives"
    );
}

/// `remember` folds the dialog's choices back into the flow and describes them
/// as engine `ImportOptions`.
#[test]
fn remember_round_trips_copy_options() {
    let mut flow = ImportFlow::new();
    flow.open();
    {
        let ov = flow.overlay.as_mut().unwrap();
        ov.copy = true;
        ov.copy_dest = "  /dest  ".to_string();
        ov.dated = true;
        ov.extract_frames = false;
        ov.rolls = rpe_catalog::RollPolicy::Unpack;
    }
    let ov = flow.overlay.take().unwrap();
    let options = flow.remember(&ov);

    assert_eq!(options.rolls, rpe_catalog::RollPolicy::Unpack);
    assert!(!options.extract_frames);
    match &flow.file_handling {
        rpe_catalog::FileHandling::Copy { dest, dated } => {
            assert_eq!(dest, &std::path::PathBuf::from("/dest"), "dest is trimmed");
            assert!(dated);
        }
        other => panic!("expected Copy handling, got {other:?}"),
    }
    // The remembered options seed the *next* dialog.
    flow.open();
    let next = flow.overlay.as_ref().unwrap();
    assert!(next.copy);
    assert!(!next.extract_frames);
    assert_eq!(next.rolls, rpe_catalog::RollPolicy::Unpack);
}

/// Unchecking Copy reverts the flow to Add handling.
#[test]
fn remember_reverts_to_add_when_copy_is_unchecked() {
    let mut flow = ImportFlow::new();
    flow.file_handling = rpe_catalog::FileHandling::Copy {
        dest: std::path::PathBuf::from("/photos"),
        dated: true,
    };
    flow.open();
    flow.overlay.as_mut().unwrap().copy = false;
    let ov = flow.overlay.take().unwrap();
    let options = flow.remember(&ov);

    assert!(matches!(options.handling, rpe_catalog::FileHandling::Add));
    assert!(matches!(flow.file_handling, rpe_catalog::FileHandling::Add));
}
