//! #526: importing never costs an original, and never overwrites a file.

use super::burst_support;

use std::fs;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};

use burst_support::*;
use rpe_catalog::{insert_probed, Catalog, ImportOptions, ImportReport, RollPolicy};

#[test]
fn a_failed_middle_frame_never_marks_the_burst_as_replaceable() {
    let dir = tempfile::tempdir().unwrap();
    let burst = write(dir.path().join("burst.cr3"), b"original burst");
    let cat = Catalog::open_in_memory().unwrap();
    let backend = FakeBackend {
        fail_probe: Some(1),
        ..Default::default()
    };
    let report = import(&cat, &[burst], plan(&cat, add(), backend));
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.not_extracted.len(), 1);
    assert!(
        report.extracted_bursts.is_empty(),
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
    let report = import(&cat, &paths, plan(&cat, copy_to(&dest), backend));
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
                let report = import(
                    &cat,
                    std::slice::from_ref(path),
                    plan(&cat, copy_to(dest), backend),
                );
                assert_eq!(report.imported_count(), 1, "{:?}", report.failed);
            });
        }
    });
    let mut landed: Vec<_> = snapshot(&dest).into_values().collect();
    landed.sort();
    assert_eq!(landed, [b"first photo".to_vec(), b"second photo".to_vec()]);
}

/// One burst and one photo to import, in a folder with files that must not
/// change, going to a library where their names are already taken.
struct Scene {
    dir: tempfile::TempDir,
    paths: Vec<PathBuf>,
    before: std::collections::BTreeMap<PathBuf, Vec<u8>>,
}

impl Scene {
    fn new() -> Scene {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let paths = vec![
            write(at("card/burst.cr3"), b"original burst"),
            write(at("card/photo.arw"), b"original photo"),
        ];
        for bystander in ["card", "library"] {
            write(at(&format!("{bystander}/burst_000.dng")), b"someone's dng");
            write(at(&format!("{bystander}/photo-1.arw")), b"someone's raw");
        }
        write(at("library/photo.arw"), b"another photo");
        let before = snapshot(dir.path());
        Scene { dir, paths, before }
    }

    /// Adding in place, then copying into the occupied library.
    fn modes(&self) -> [ImportOptions; 2] {
        [add(), copy_to(&self.dir.path().join("library"))]
    }

    /// Every file from before is still there, byte for byte, nothing was left
    /// half-written, and no original could be removed.
    fn assert_intact(&self, cat: &Catalog, report: &ImportReport, what: &str) {
        let after = snapshot(self.dir.path());
        for (path, bytes) in &self.before {
            assert_eq!(after.get(path), Some(bytes), "{what}: {}", path.display());
        }
        for path in after.keys().filter(|p| !self.before.contains_key(*p)) {
            let used = cat.find_by_path(path).unwrap().is_some();
            assert!(used, "{what}: left {} behind", path.display());
        }
        let trash = FakeTrash::default();
        let consent = rpe_catalog::Consent::given_by_user();
        rpe_catalog::remove_bursts(cat, &report.extracted_bursts, consent, &mut trash.batch());
        assert_eq!(trash.moved(), Vec::<PathBuf>::new(), "{what}");
    }
}

type Fault = (&'static str, fn() -> FakeBackend);

#[test]
fn every_failed_step_keeps_originals_and_bystanders() {
    let faults: [Fault; 6] = [
        ("middle frame unreadable", || FakeBackend {
            fail_probe: Some(1),
            ..Default::default()
        }),
        ("extraction fails part-way through a frame", || {
            FakeBackend {
                extract: Some(Box::new(|src, frame, dst| {
                    if frame == 1 {
                        fs::write(dst, b"half a d").unwrap();
                        return Err("injected".into());
                    }
                    write_dng(src, frame, dst)
                })),
                ..Default::default()
            }
        }),
        ("disk full", || FakeBackend {
            extract: Some(Box::new(|_, _, dst| {
                fs::write(dst, b"h").unwrap();
                Err(Error::from(ErrorKind::StorageFull).to_string())
            })),
            copy: Some(Box::new(|_, dst| {
                fs::write(dst, b"h").unwrap();
                Err(ErrorKind::StorageFull.into())
            })),
            ..Default::default()
        }),
        ("short write reported as success", || FakeBackend {
            fail_probe: Some(1),
            copy: Some(Box::new(|_, dst| fs::write(dst, b"orig"))),
            ..Default::default()
        }),
        ("write refused", || FakeBackend {
            extract: Some(Box::new(|_, _, _| Err("read-only".into()))),
            copy: Some(Box::new(|_, _| Err(ErrorKind::PermissionDenied.into()))),
            ..Default::default()
        }),
        ("extracted file vanishes", || FakeBackend {
            extract: Some(Box::new(|_, _, _| Ok(()))),
            ..Default::default()
        }),
    ];
    for (what, fault) in faults {
        let scene = Scene::new();
        for options in scene.modes() {
            let cat = Catalog::open_in_memory().unwrap();
            let report = import(&cat, &scene.paths, plan(&cat, options, fault()));
            assert_eq!(report.not_extracted.len(), 1, "{what}");
            assert_eq!(report.rolls_extracted, 0, "{what}");
            scene.assert_intact(&cat, &report, what);
            // The next mode starts from the same folder.
            for asset in cat.all_assets().unwrap() {
                if !scene.before.contains_key(&asset.path) {
                    let _ = fs::remove_file(&asset.path);
                }
            }
        }
    }
}

#[test]
fn a_failed_copy_is_reported_and_nothing_is_catalogued() {
    let scene = Scene::new();
    let [_, copy] = scene.modes();
    let cat = Catalog::open_in_memory().unwrap();
    let backend = FakeBackend {
        extract: Some(Box::new(|_, _, _| Err("disk full".into()))),
        copy: Some(Box::new(|_, dst| fs::write(dst, b"short"))),
        ..Default::default()
    };
    let report = import(&cat, &scene.paths, plan(&cat, copy, backend));
    assert_eq!((report.imported_count(), report.copied), (0, 0));
    assert_eq!(report.failed.len(), 2, "{:?}", report.failed);
    assert_eq!(cat.count().unwrap(), 0);
}

#[test]
fn an_unwritable_destination_fails_every_file_and_changes_nothing() {
    let scene = Scene::new();
    let cat = Catalog::open_in_memory().unwrap();
    // A file where the folder should be: cannot be created on any platform.
    let blocked = scene.dir.path().join("library/photo.arw/inside");
    let backend = FakeBackend::default();
    let report = import(&cat, &scene.paths, plan(&cat, copy_to(&blocked), backend));
    assert_eq!(report.failed.len(), 2);
    assert_eq!(cat.count().unwrap(), 0);
    scene.assert_intact(&cat, &report, "unwritable destination");
}

#[test]
fn cancelling_at_any_step_undoes_the_unfinished_burst() {
    for stop_at in 0..FRAMES {
        let scene = Scene::new();
        for options in scene.modes() {
            let cat = Catalog::open_in_memory().unwrap();
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let backend = FakeBackend {
                extract: Some(Box::new(move |src, frame, dst| {
                    flag.fetch_or(frame == stop_at, Ordering::Relaxed);
                    write_dng(src, frame, dst)
                })),
                ..Default::default()
            };
            let probed = probe(&scene.paths[..1], &plan(&cat, options, backend), &cancel);
            assert!(probed.is_empty(), "the burst was not finished");
            let report = ImportReport::default();
            scene.assert_intact(&cat, &report, "cancelled");
        }
    }
}

/// Files already written when an import is abandoned, before the catalog has
/// them, are taken back.
#[test]
fn results_that_never_reach_the_catalog_leave_no_files() {
    let scene = Scene::new();
    for options in scene.modes() {
        let cat = Catalog::open_in_memory().unwrap();
        let plan = plan(&cat, options, FakeBackend::default());
        let probed = probe(&scene.paths, &plan, &AtomicBool::new(false));
        assert!(snapshot(scene.dir.path()).len() > scene.before.len());
        drop((probed, plan));
        scene.assert_intact(&cat, &ImportReport::default(), "abandoned");
    }
}

#[test]
fn a_failed_catalog_commit_takes_back_the_whole_burst() {
    let scene = Scene::new();
    for (n, options) in scene.modes().into_iter().enumerate() {
        let db = tempfile::tempdir().unwrap();
        let cat = Catalog::open(db.path().join(format!("{n}.rpedb"))).unwrap();
        let raw = rusqlite::Connection::open(cat.path().unwrap()).unwrap();
        raw.execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON assets WHEN instr(NEW.filename, '_002') > 0
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
        )
        .unwrap();
        let plan = plan(&cat, options, FakeBackend::default());
        let burst = probe(&scene.paths[..1], &plan, &AtomicBool::new(false)).remove(0);
        let mut report = ImportReport::default();
        insert_probed(&cat, burst, None, &mut report).unwrap_err();
        drop(plan);
        assert_eq!(cat.count().unwrap(), 0, "no frame without the others");
        assert_eq!(report.failed.len(), 1);
        assert_eq!((report.imported_count(), report.rolls_extracted), (0, 0));
        scene.assert_intact(&cat, &report, "commit failed");
    }
}

#[test]
fn a_source_that_changes_or_vanishes_mid_import_is_not_trusted() {
    type Meddle = fn(&Path);
    let meddles: [Meddle; 2] = [
        |src| fs::write(src, b"rewritten while being read").unwrap(),
        |src| fs::remove_file(src).unwrap(),
    ];
    for meddle in meddles {
        let scene = Scene::new();
        let [_, copy] = scene.modes();
        let cat = Catalog::open_in_memory().unwrap();
        let backend = FakeBackend {
            extract: Some(Box::new(move |src, frame, dst| {
                write_dng(src, frame, dst)?;
                if frame == FRAMES - 1 {
                    meddle(src);
                }
                Ok(())
            })),
            copy: Some(Box::new(move |src, dst| {
                if src.ends_with("photo.arw") {
                    meddle(src);
                }
                fs::copy(src, dst).map(drop)
            })),
            ..Default::default()
        };
        let report = import(&cat, &scene.paths, plan(&cat, copy, backend));
        assert_eq!(report.failed.len(), 2, "{:?}", report.failed);
        assert_eq!(cat.count().unwrap(), 0);
        let library: Vec<_> = snapshot(&scene.dir.path().join("library"))
            .into_keys()
            .collect();
        assert_eq!(library.len(), 3, "only what was there: {library:?}");
    }
}

/// Some drives cannot take a published file back safely.
#[test]
fn unused_files_that_cannot_be_removed_are_reported() {
    let scene = Scene::new();
    let stuck = || FakeBackend {
        undeletable: true,
        ..Default::default()
    };
    let cat = Catalog::open_in_memory().unwrap();
    let dest = |name: &str| copy_to(&scene.dir.path().join(name));
    let photo = &scene.paths[1..];

    // Nothing is reported while everything written is in use.
    let first_plan = plan(&cat, dest("one"), stuck());
    let late_plan = plan(&cat, dest("two"), stuck());
    let first = import(&cat, photo, first_plan);
    assert_eq!((first.copied, first.left_behind.len()), (1, 0));
    // This plan was made before the photo was catalogued, so it copies again.
    let late = import(&cat, photo, late_plan);
    assert_eq!(late.skipped_duplicates, 1);
    let unused = scene.dir.path().join("two").join("photo.arw");
    assert_eq!(late.left_behind[0].0, unused);
    assert!(unused.exists());

    // A burst that is abandoned after its frames were published.
    let burst_plan = plan(&cat, dest("three"), stuck());
    let left_behind = burst_plan.left_behind();
    let never = AtomicBool::new(false);
    drop(probe(&scene.paths[..1], &burst_plan, &never));
    drop(burst_plan);
    let left = left_behind.take();
    assert_eq!(left.len(), FRAMES);
    assert!(left.iter().all(|(path, _)| path.exists()));
}

/// Two imports copy one photo to one place. The second finds the first one's
/// file and catalogues it, so the first may no longer take it back.
#[test]
fn a_file_that_another_import_catalogued_is_not_taken_back() {
    let scene = Scene::new();
    let photo = &scene.paths[1..];
    let cat = Catalog::open_in_memory().unwrap();
    let dest = copy_to(&scene.dir.path().join("new"));
    let slow = plan(&cat, dest.clone(), FakeBackend::default());
    let written = probe(photo, &slow, &AtomicBool::new(false)).remove(0);

    let fast = import(&cat, photo, plan(&cat, dest, FakeBackend::default()));
    assert_eq!((fast.imported_count(), fast.copied), (1, 0));

    let mut report = ImportReport::default();
    insert_probed(&cat, written, None, &mut report).unwrap();
    drop(slow);
    assert_eq!(report.skipped_duplicates, 1);
    let home = cat.get(fast.imported[0]).unwrap().unwrap().path;
    assert_eq!(fs::read(home).unwrap(), b"original photo");
}

/// Two identical photos share one copy, which must survive as long as either is
/// in the catalog, whichever of them made it.
#[test]
fn a_shared_copy_outlives_the_file_that_made_it() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ["a/a.arw", "b/b.arw"].map(|p| write(dir.path().join(p), b"same photo"));
    for keep in 0..2 {
        let cat = Catalog::open_in_memory().unwrap();
        let dest = dir.path().join(format!("library{keep}"));
        let plan = plan(&cat, copy_to(&dest), FakeBackend::default());
        let mut probed = probe(&paths, &plan, &AtomicBool::new(false));
        let kept = probed.remove(keep);
        drop(probed);
        let mut report = ImportReport::default();
        insert_probed(&cat, kept, None, &mut report).unwrap();
        drop(plan);
        let assets = cat.all_assets().unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(fs::read(&assets[0].path).unwrap(), b"same photo");
    }
}

/// The original stays next to its DNGs now, so importing the folder again is
/// ordinary. It must not extract everything a second time.
#[test]
fn importing_a_kept_burst_again_writes_nothing() {
    let scene = Scene::new();
    let burst = &scene.paths[..1];
    let cat = Catalog::open_in_memory().unwrap();
    let first = import(&cat, burst, plan(&cat, add(), FakeBackend::default()));
    assert_eq!(first.imported_count(), FRAMES);
    let after = snapshot(scene.dir.path());
    let backend = FakeBackend {
        extract: Some(Box::new(|_, _, _| panic!("already extracted"))),
        ..Default::default()
    };
    let again = import(&cat, burst, plan(&cat, add(), backend));
    assert_eq!(again.skipped_duplicates, FRAMES);
    assert_eq!((again.imported_count(), again.rolls_extracted), (0, 0));
    assert_eq!(again.extracted_bursts, first.extracted_bursts);
    assert_eq!(snapshot(scene.dir.path()), after);
}

/// "Duplicate" tells people the card can be wiped, so it has to be true.
#[test]
fn a_duplicate_whose_library_file_is_gone_is_reported_as_failed() {
    let scene = Scene::new();
    let photo = &scene.paths[1..];
    let [_, copy] = scene.modes();
    let cat = Catalog::open_in_memory().unwrap();
    let first = import(
        &cat,
        photo,
        plan(&cat, copy.clone(), FakeBackend::default()),
    );
    let home = cat.get(first.imported[0]).unwrap().unwrap().path;
    fs::remove_file(home).unwrap();
    let again = import(&cat, photo, plan(&cat, copy, FakeBackend::default()));
    assert_eq!((again.skipped_duplicates, again.failed.len()), (0, 1));
    assert!(again.failed[0].1.contains("unavailable"));
}

#[test]
fn unfinished_work_left_by_a_crash_is_never_scanned() {
    let dir = tempfile::tempdir().unwrap();
    for private in [".spiteroom-import-1-0", ".spiteroom-1-2.partial"] {
        write(dir.path().join(private).join("half.dng"), b"half");
    }
    let cat = Catalog::open_in_memory().unwrap();
    assert!(rpe_catalog::scan_dir(&cat, dir.path(), true)
        .unwrap()
        .is_empty());
}

#[test]
fn only_unpacked_bursts_are_extracted() {
    let scene = Scene::new();
    let cat = Catalog::open_in_memory().unwrap();
    let options = ImportOptions {
        rolls: RollPolicy::First,
        ..add()
    };
    let report = import(
        &cat,
        &scene.paths,
        plan(&cat, options, FakeBackend::default()),
    );
    assert_eq!(report.imported_count(), 2);
    assert!(report.extracted_bursts.is_empty() && report.not_extracted.is_empty());
}

#[test]
fn new_photos_use_v2_once_the_catalog_does() {
    use rpe_catalog::v2_choice;
    use rpe_core::{ProcessVersion, V2Minor};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    let cat = Catalog::open(&path).unwrap();
    let photo = |n: u8| {
        let path = write(dir.path().join(format!("{n}.arw")), &[n]);
        let report = import(&cat, &[path], plan(&cat, add(), FakeBackend::default()));
        cat.get(report.imported[0]).unwrap().unwrap()
    };
    assert_eq!(photo(1).develop.process_version, ProcessVersion::V1);
    v2_choice::turn_on_with_version(&cat, V2Minor::V2_1).unwrap();
    let new = photo(2);
    assert_eq!(new.develop.process_version, ProcessVersion::V2);
    assert!(!new.is_edited());
    assert_eq!(new.develop.v2_minor, V2Minor::V2_1);
    assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, 9);
    v2_choice::turn_off(&cat).unwrap();
    assert_eq!(photo(3).develop.process_version, ProcessVersion::V1);
}
