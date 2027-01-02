//! Native batch handoff contract, with private generated files and no UIKit.
#[path = "../src/export_handoff.rs"]
mod handoff;

use handoff::{Destination, Handoff, Outcome};
use std::{ffi::CStr, os::unix::ffi::OsStrExt, path::Path};

#[test]
fn cancel_or_fail_preserves_exact_jpegs_for_retry_and_success_releases_marker() {
    let mut folder = tempfile::tempdir().unwrap();
    let mut handoff = Handoff::default();
    let first = folder.path().join("test.jpg");
    let second = folder.path().join("test-2.jpg");
    std::fs::write(&first, b"generated first JPEG").unwrap();
    std::fs::write(&second, b"generated second JPEG").unwrap();
    let paths = [first.clone(), second.clone()];
    let marker = folder.path().join("shared");
    let open = |pointers: &[*const std::ffi::c_char], share: bool| {
        assert!(share);
        assert!(marker.exists());
        assert_eq!(pointers.len(), 2);
        for (pointer, expected) in pointers.iter().zip(&paths) {
            let name = unsafe { CStr::from_ptr(*pointer) };
            assert_eq!(name.to_bytes(), expected.as_os_str().as_bytes());
        }
        true
    };
    handoff
        .present(&mut folder, &paths, Destination::Share, open)
        .unwrap();
    assert!(handoff.finish(&mut folder, 0).is_none());
    assert!(marker.exists());
    assert!(matches!(
        handoff.finish(&mut folder, 2),
        Some(Outcome::Retry(None))
    ));
    assert!(!marker.exists());
    handoff
        .present(&mut folder, &paths, Destination::Share, open)
        .unwrap();
    assert!(matches!(
        handoff.finish(&mut folder, 4),
        Some(Outcome::Retry(Some(_)))
    ));
    assert!(!marker.exists());
    assert_eq!(std::fs::read(&first).unwrap(), b"generated first JPEG");
    assert_eq!(std::fs::read(&second).unwrap(), b"generated second JPEG");
    handoff
        .present(&mut folder, &paths, Destination::Share, open)
        .unwrap();
    assert!(matches!(
        handoff.finish(&mut folder, 1),
        Some(Outcome::Completed)
    ));
    assert!(!marker.exists());
    // The owning Gallery report drops its TempDir only on completed handoff.
    let root = folder.path().to_owned();
    drop(folder);
    assert!(!root.exists());
}

#[test]
fn only_prepared_regular_jpegs_are_offered_and_failed_presentation_is_retryable() {
    let original = tempfile::tempdir().unwrap();
    let external = original.path().join("private.jpg");
    std::fs::write(&external, b"private source").unwrap();
    let mut stage = tempfile::tempdir().unwrap();
    let mut handoff = Handoff::default();
    let raw = stage.path().join("raw.dng");
    std::fs::write(&raw, b"private raw").unwrap();
    let link = stage.path().join("link.jpg");
    std::os::unix::fs::symlink(&external, &link).unwrap();
    for path in [&external, &raw, &link, &stage.path().join("missing.jpg")] {
        assert!(handoff
            .present(
                &mut stage,
                &[path.to_owned()],
                Destination::Share,
                |_, _| { panic!("unprepared path reached native handoff") }
            )
            .is_err());
    }
    assert!(!stage.path().join("shared").exists());
    let jpeg = stage.path().join("prepared.jpg");
    std::fs::write(&jpeg, b"generated JPEG").unwrap();
    assert!(handoff
        .present(&mut stage, &[jpeg.clone()], Destination::Share, |_, _| {
            false
        })
        .is_err());
    assert!(!stage.path().join("shared").exists());
    handoff
        .present(
            &mut stage,
            &[jpeg.clone()],
            Destination::Files,
            |_, share| !share,
        )
        .unwrap();
    assert!(matches!(
        handoff.finish(&mut stage, 3),
        Some(Outcome::Retry(Some(_)))
    ));
    assert_eq!(std::fs::read(&jpeg).unwrap(), b"generated JPEG");
    assert_eq!(std::fs::read(&external).unwrap(), b"private source");
    assert!(Path::exists(&raw));
}

#[test]
fn disconnected_recipient_keeps_recovery_marker_and_original_urls_through_retry() {
    let root = tempfile::tempdir().unwrap();
    let mut folder = tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(root.path())
        .unwrap();
    let jpeg = folder.path().join("prepared.jpg");
    let marker = folder.path().join("shared");
    std::fs::write(&jpeg, b"generated JPEG").unwrap();
    let mut handoff = Handoff::default();
    let paths = [jpeg.clone()];
    handoff
        .present(&mut folder, &paths, Destination::Share, |_, _| true)
        .unwrap();
    assert!(handoff.finish(&mut folder, 0).is_none());
    assert!(matches!(
        handoff.finish(&mut folder, 5),
        Some(Outcome::Retry(Some(_)))
    ));
    assert!(marker.exists());
    assert!(handoff
        .present(&mut folder, &paths, Destination::Share, |_, _| false)
        .is_err());
    assert!(marker.exists());
    handoff
        .present(&mut folder, &paths, Destination::Files, |_, _| true)
        .unwrap();
    assert!(matches!(
        handoff.finish(&mut folder, 1),
        Some(Outcome::Completed)
    ));
    // Gallery can release the result while a previous recipient has a URL.
    drop(folder);
    assert!(marker.exists());
    assert_eq!(std::fs::read(jpeg).unwrap(), b"generated JPEG");
}

#[test]
fn active_native_handoff_outlives_a_dropped_gallery_report() {
    let root = tempfile::tempdir().unwrap();
    let mut folder = tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(root.path())
        .unwrap();
    let jpeg = folder.path().join("prepared.jpg");
    let marker = folder.path().join("shared");
    std::fs::write(&jpeg, b"generated JPEG").unwrap();
    let handoff = Handoff::default();
    handoff
        .present(&mut folder, &[jpeg.clone()], Destination::Share, |_, _| {
            true
        })
        .unwrap();
    drop(folder);
    assert!(marker.exists());
    assert_eq!(std::fs::read(jpeg).unwrap(), b"generated JPEG");
}
