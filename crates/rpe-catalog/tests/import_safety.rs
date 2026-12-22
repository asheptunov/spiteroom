//! #526: importing never costs an original, and never overwrites a file.

mod burst_support;

use std::sync::{Arc, Barrier};

use burst_support::*;
use rpe_catalog::Catalog;

#[test]
fn a_failed_middle_frame_never_marks_the_burst_as_replaceable() {
    let dir = tempfile::tempdir().unwrap();
    let burst = write(dir.path().join("burst.cr3"), b"original burst");
    let cat = Catalog::open_in_memory().unwrap();
    let backend = FakeBackend {
        fail_probe: Some(1),
        ..Default::default()
    };
    let report = import(&cat, &[burst], &plan(&cat, add(), backend));
    assert_eq!(report.failed.len(), 1);
    assert_eq!(
        report.replaced_containers,
        Vec::<std::path::PathBuf>::new(),
        "frame 1 exists only in the original"
    );
}

/// Two bursts with one name, extracted into one folder by two workers that
/// reach the write together.
#[test]
fn parallel_extractions_with_one_name_keep_every_frame() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [
        write(dir.path().join("a/burst.cr3"), b"first burst"),
        write(dir.path().join("b/burst.cr3"), b"second burst"),
    ];
    let dest = dir.path().join("library");
    let cat = Catalog::open_in_memory().unwrap();
    let together = Barrier::new(2);
    let backend = FakeBackend {
        extract: Some(Box::new(move |src, frame, dst| {
            together.wait();
            write_dng(src, frame, dst)
        })),
        ..Default::default()
    };
    let report = import(&cat, &paths, &plan(&cat, copy_to(&dest), backend));
    assert_eq!(report.imported_count(), 2 * FRAMES);

    let files = snapshot(&dest);
    let mut expected: Vec<_> = paths
        .iter()
        .flat_map(|p| (0..FRAMES).map(|f| dng_bytes(p, f)))
        .collect();
    let mut landed: Vec<_> = files.values().cloned().collect();
    expected.sort();
    landed.sort();
    assert_eq!(landed, expected);
}

/// Two separate imports (say, the app and the command line) copying different
/// photos with one name into one folder.
#[test]
fn concurrent_imports_with_one_name_keep_both_photos() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path().join("a/photo.arw"), b"first photo");
    let b = write(dir.path().join("b/photo.arw"), b"second photo");
    let dest = dir.path().join("library");
    let together = Arc::new(Barrier::new(2));
    std::thread::scope(|s| {
        for path in [&a, &b] {
            let (dest, together) = (&dest, together.clone());
            s.spawn(move || {
                let cat = Catalog::open_in_memory().unwrap();

                let backend = FakeBackend {
                    copy: Some(Box::new(move |src, dst| {
                        together.wait();
                        std::fs::copy(src, dst).map(drop)
                    })),
                    ..Default::default()
                };
                let report = import(&cat, &[path.clone()], &plan(&cat, copy_to(dest), backend));
                assert_eq!(report.imported_count(), 1, "{:?}", report.failed);
            });
        }
    });
    let mut landed: Vec<_> = snapshot(&dest).into_values().collect();
    landed.sort();
    assert_eq!(landed, [b"first photo".to_vec(), b"second photo".to_vec()]);
}
