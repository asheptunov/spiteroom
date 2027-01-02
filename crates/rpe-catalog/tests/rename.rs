//! Renaming photos and sidecars through the public API, on real files.
use rpe_catalog::{
    rename::{check, journal_dir, rename, undo, Options, Outcome, Problem, Progress, Request},
    AssetId, Catalog, NewAsset,
};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct World {
    dir: tempfile::TempDir,
    catalog: Catalog,
}

fn metadata() -> ImageMetadata {
    ImageMetadata {
        make: "Test".into(),
        model: "Test".into(),
        lens: None,
        iso: None,
        shutter_speed: None,
        aperture: None,
        focal_length: None,
        captured_at: None,
        orientation: Orientation::Normal,
        width: 1,
        height: 1,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 16,
        white_level: 1,
        black_levels: vec![0.0; 4],
        wb_coeffs: [1.0; 4],
        color_matrix: [[0.0; 3]; 3],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    }
}

impl World {
    /// Files contain their own name. RAW files are added to the catalog.
    fn new(names: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("photos")).unwrap();
        let catalog = Catalog::open(dir.path().join("t.rpedb")).unwrap();
        let world = Self { dir, catalog };
        for name in names {
            fs::write(world.path(name), name).unwrap();
            if name.to_lowercase().ends_with(".arw") {
                world.add(name, 0);
            }
        }
        world
    }

    fn add(&self, name: &str, frame_index: u32) -> AssetId {
        let path = self.path(name);
        let bytes = fs::read(&path).unwrap();
        self.catalog
            .insert_asset(&NewAsset {
                path,
                filename: name.into(),
                content_hash: format!("{:x}", Sha256::digest(&bytes)),
                file_size: bytes.len() as u64,
                captured_at: None,
                metadata: metadata(),
                develop: DevelopSettings::default(),
                frame_index,
                import_id: None,
                roll_origin: None,
            })
            .unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join("photos").join(name)
    }

    fn requests(&self, renames: &[(&str, &str)]) -> Vec<Request> {
        renames
            .iter()
            .map(|(from, stem)| Request::with_stem(&self.path(from), stem).unwrap())
            .collect()
    }

    fn rename(&self, renames: &[(&str, &str)]) -> Outcome {
        let requests = self.requests(renames);
        rename(&self.catalog, &requests, Options::default(), &mut |_| true).unwrap()
    }

    /// Expect every photo to be refused and nothing to change.
    fn refused(&self, renames: &[(&str, &str)]) -> Vec<Problem> {
        let before = (self.names(), self.stored());
        let outcome = self.rename(renames);
        assert!(outcome.renamed.is_empty(), "{outcome:?}");
        assert!(outcome.pending.is_empty(), "{outcome:?}");
        assert_eq!((self.names(), self.stored()), before);
        outcome.failed.into_iter().map(|f| f.problem).collect()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.path(""))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Filenames in the catalog, by asset.
    fn stored(&self) -> Vec<String> {
        let mut assets = self.catalog.all_assets().unwrap();
        assets.sort_by_key(|a| a.id);
        assets
            .iter()
            .map(|a| a.path.file_name().unwrap().to_str().unwrap().to_owned())
            .collect()
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }
}

fn everything(_: Progress) -> bool {
    true
}

#[test]
fn renames_photo_sidecar_and_every_frame_and_keeps_catalog_data() {
    let world = World::new(&["IMG_1.ARW", "IMG_1.xmp", "IMG_10.ARW", "IMG_10.xmp"]);
    let first = world.catalog.all_assets().unwrap()[0].id;
    let first = [first, world.add("IMG_1.ARW", 1), world.add("IMG_1.ARW", 2)];
    let first: Vec<_> = first
        .into_iter()
        .filter(|id| world.catalog.get(*id).unwrap().unwrap().path == world.path("IMG_1.ARW"))
        .collect();
    for id in &first {
        world.catalog.set_rating(*id, 5).unwrap();
        world.catalog.add_tag(*id, "sea").unwrap();
    }
    let outcome = world.rename(&[("IMG_1.ARW", "Beach")]);
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(outcome.renamed.len(), 1);
    assert_eq!(
        world.names(),
        ["Beach.ARW", "Beach.xmp", "IMG_10.ARW", "IMG_10.xmp"]
    );
    assert_eq!(world.read("Beach.xmp"), "IMG_1.xmp");
    for id in first {
        let asset = world.catalog.get(id).unwrap().unwrap();
        assert_eq!(asset.path, world.path("Beach.ARW"));
        assert_eq!(asset.filename, "Beach.ARW");
        assert_eq!(asset.cull.rating, 5);
        assert_eq!(asset.cull.tags, ["sea"]);
    }
}

#[test]
fn undo_and_redo_move_photo_and_sidecar_together() {
    let world = World::new(&["a.arw", "a.xmp"]);
    let done = world.rename(&[("a.arw", "b")]).renamed;
    let undone = undo(&world.catalog, &done, &mut everything).unwrap();
    assert!(undone.failed.is_empty(), "{:?}", undone.failed);
    assert_eq!(world.names(), ["a.arw", "a.xmp"]);
    assert_eq!(world.stored(), ["a.arw"]);
    let redone = undo(&world.catalog, &undone.renamed, &mut everything).unwrap();
    assert!(redone.failed.is_empty(), "{:?}", redone.failed);
    assert_eq!(world.names(), ["b.arw", "b.xmp"]);
    assert_eq!(world.stored(), ["b.arw"]);
}

#[test]
fn batch_undo_restores_what_it_can_and_explains_the_rest() {
    let names = ["a.arw", "b.arw", "c.arw", "d.arw", "e.arw", "f.arw"];
    let world = World::new(&names);
    let done = world
        .rename(&[
            ("a.arw", "a2"),
            ("b.arw", "b2"),
            ("c.arw", "c2"),
            ("d.arw", "d2"),
            ("e.arw", "e2"),
            ("f.arw", "f2"),
        ])
        .renamed;
    assert_eq!(done.len(), 6);
    fs::rename(world.path("a2.arw"), world.dir.path().join("moved.arw")).unwrap();
    // The new file must exist before the old one goes, or it may reuse its id.
    fs::write(world.path("new"), "another photo").unwrap();
    fs::remove_file(world.path("b2.arw")).unwrap();
    fs::rename(world.path("new"), world.path("b2.arw")).unwrap();
    fs::write(world.path("c.arw"), "took the old name").unwrap();
    // Editing metadata in place keeps the file recognizable, except on Linux, where
    // file ids are not trusted and only the same contents confirm a file.
    let edited = if cfg!(target_os = "linux") {
        "d.arw"
    } else {
        "d.arw with a new title"
    };
    fs::write(world.path("d2.arw"), edited).unwrap();
    assert_eq!(world.rename(&[("e2.arw", "e3")]).failed, []);

    let outcome = undo(&world.catalog, &done, &mut everything).unwrap();
    let mut problems: Vec<_> = outcome
        .failed
        .iter()
        .map(|f| (f.path.file_name().unwrap().to_str().unwrap(), &f.problem))
        .collect();
    problems.sort_by_key(|p| p.0);
    assert_eq!(
        problems,
        [
            ("a2.arw", &Problem::Missing("a2.arw".into())),
            ("b2.arw", &Problem::ChangedSinceRename("b2.arw".into())),
            ("c2.arw", &Problem::NameTaken("c.arw".into())),
            ("e2.arw", &Problem::NotInCatalog("e2.arw".into())),
        ]
    );
    assert_eq!(
        world.names(),
        ["b2.arw", "c.arw", "c2.arw", "d.arw", "e3.arw", "f.arw"]
    );
    assert_eq!(world.read("b2.arw"), "another photo");
    assert_eq!(world.read("c.arw"), "took the old name");
    assert_eq!(world.read("d.arw"), edited);
}

#[test]
fn undo_includes_a_sidecar_created_after_the_rename() {
    let world = World::new(&["a.arw"]);
    let done = world.rename(&[("a.arw", "b")]).renamed;
    fs::write(world.path("b.xmp"), "later").unwrap();
    let outcome = undo(&world.catalog, &done, &mut everything).unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(world.names(), ["a.arw", "a.xmp"]);
}

#[test]
fn refuses_names_that_are_taken() {
    let world = World::new(&["a.arw", "b.arw", "c.arw"]);
    fs::write(world.path("free.arw"), "not in the catalog").unwrap();
    assert_eq!(
        world.refused(&[("a.arw", "free")]),
        [Problem::NameTaken("free.arw".into())]
    );
    assert_eq!(
        world.refused(&[("a.arw", "new"), ("b.arw", "NEW")]),
        [
            Problem::DuplicateName("new.arw".into()),
            Problem::DuplicateName("NEW.arw".into())
        ]
    );
    assert_eq!(
        world.refused(&[("a.arw", "x"), ("a.arw", "y")]),
        [Problem::TwoNames("a.arw".into())]
    );
    let twice = world.rename(&[("a.arw", "x"), ("a.arw", "x")]);
    assert_eq!((twice.renamed.len(), twice.failed.len()), (1, 0));
}

#[test]
fn a_photo_that_is_missing_still_owns_its_name() {
    let world = World::new(&["a.arw", "gone.arw"]);
    fs::remove_file(world.path("gone.arw")).unwrap();
    assert_eq!(
        world.refused(&[("a.arw", "Gone")]),
        [Problem::CatalogConflict("Gone.arw".into())]
    );
    assert_eq!(
        world.refused(&[("gone.arw", "back")]),
        [Problem::Missing("gone.arw".into())]
    );
}

#[test]
fn a_refused_photo_blocks_only_those_that_need_its_name() {
    let world = World::new(&["a.arw", "b.arw", "c.arw", "taken.arw"]);
    let outcome = world.rename(&[("a.arw", "b"), ("b.arw", "taken"), ("c.arw", "d")]);
    let mut problems: Vec<_> = outcome.failed.iter().map(|f| f.problem.clone()).collect();
    problems.sort_by_key(ToString::to_string);
    assert_eq!(
        problems,
        [
            Problem::NameTaken("b.arw".into()),
            Problem::NameTaken("taken.arw".into())
        ]
    );
    assert_eq!(world.names(), ["a.arw", "b.arw", "d.arw", "taken.arw"]);
    assert_eq!(world.read("b.arw"), "b.arw");
}

#[test]
fn stops_when_another_photo_could_share_the_sidecar() {
    let world = World::new(&["a.arw", "a.JPG", "a.xmp"]);
    assert_eq!(
        world.refused(&[("a.arw", "b")]),
        [Problem::SidecarShared {
            sidecar: "a.xmp".into(),
            photo: "a.JPG".into()
        }]
    );
    // A sidecar named after the whole filename belongs to one photo.
    fs::rename(world.path("a.xmp"), world.path("a.arw.xmp")).unwrap();
    assert!(world.rename(&[("a.arw", "b")]).failed.is_empty());
    assert_eq!(world.names(), ["a.JPG", "b.arw", "b.arw.xmp"]);
}

#[test]
fn stops_when_the_new_name_already_has_a_sidecar() {
    let world = World::new(&["a.arw", "b.xmp"]);
    let taken = [Problem::SidecarTaken("b.xmp".into())];
    assert_eq!(world.refused(&[("a.arw", "b")]), taken);
    fs::write(world.path("a.xmp"), "a").unwrap();
    assert_eq!(world.refused(&[("a.arw", "b")]), taken);
}

#[test]
fn stops_when_a_photo_at_the_new_name_would_adopt_the_sidecar() {
    let world = World::new(&["a.arw", "a.xmp", "b.jpg"]);
    assert_eq!(
        world.refused(&[("a.arw", "b")]),
        [Problem::SidecarShared {
            sidecar: "b.xmp".into(),
            photo: "b.jpg".into()
        }]
    );
}

#[test]
fn a_changed_photo_needs_confirmation() {
    let world = World::new(&["a.arw"]);
    fs::write(world.path("a.arw"), "changed").unwrap();
    assert_eq!(
        world.refused(&[("a.arw", "b")]),
        [Problem::ChangedSinceImport("a.arw".into())]
    );
    let options = Options {
        allow_changed: true,
    };
    let requests = world.requests(&[("a.arw", "b")]);
    let outcome = rename(&world.catalog, &requests, options, &mut everything).unwrap();
    assert_eq!(outcome.renamed.len(), 1);
    assert_eq!(world.stored(), ["b.arw"]);
}

#[test]
fn an_offline_folder_is_reported_and_other_photos_are_renamed() {
    let world = World::new(&["a.arw"]);
    let drive = world.dir.path().join("photos").join("drive");
    fs::create_dir(&drive).unwrap();
    fs::write(world.path("drive/b.arw"), "b").unwrap();
    world.add("drive/b.arw", 0);
    fs::rename(&drive, world.dir.path().join("unplugged")).unwrap();
    let outcome = world.rename(&[("drive/b.arw", "x"), ("a.arw", "y")]);
    assert_eq!(outcome.renamed.len(), 1);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(
        outcome.failed[0].problem,
        Problem::Unreachable("b.arw".into())
    );
    assert_eq!(world.names(), ["y.arw"]);
}

#[test]
fn cancel_keeps_finished_photos_and_leaves_the_rest() {
    let world = World::new(&["a.arw", "b.arw", "c.arw"]);
    let requests = world.requests(&[("a.arw", "a2"), ("b.arw", "b2"), ("c.arw", "c2")]);
    assert_eq!(check(&world.catalog, &requests).unwrap(), []);
    let mut seen = Vec::new();
    let outcome = rename(&world.catalog, &requests, Options::default(), &mut |p| {
        seen.push((p.done, p.total));
        p.done < 2
    })
    .unwrap();
    assert_eq!(seen, [(0, 3), (1, 3), (2, 3)]);
    assert_eq!(outcome.renamed.len(), 2);
    assert_eq!(outcome.cancelled, [world.path("c.arw")]);
    assert_eq!(world.names(), ["a2.arw", "b2.arw", "c.arw"]);
    assert_eq!(world.stored(), ["a2.arw", "b2.arw", "c.arw"]);
}

#[test]
fn checking_changes_nothing() {
    let world = World::new(&["a.arw", "b.arw"]);
    let failed = check(&world.catalog, &world.requests(&[("a.arw", "b")])).unwrap();
    assert_eq!(failed[0].problem, Problem::NameTaken("b.arw".into()));
    assert_eq!(
        check(&world.catalog, &world.requests(&[("a.arw", "a")])),
        Ok(vec![])
    );
    assert_eq!(world.names(), ["a.arw", "b.arw"]);
    assert!(!journal_dir(world.catalog.path().unwrap()).exists());
}

#[test]
fn an_in_memory_catalog_renames_without_a_record() {
    let mut world = World::new(&[]);
    world.catalog = Catalog::open_in_memory().unwrap();
    fs::write(world.path("a.arw"), "a").unwrap();
    world.add("a.arw", 0);
    assert_eq!(world.rename(&[("a.arw", "b")]).renamed.len(), 1);
    assert_eq!(world.stored(), ["b.arw"]);
}

#[test]
fn rows_that_spell_the_path_differently_follow_the_file() {
    let world = World::new(&["a.arw"]);
    if !Path::new(&world.path("A.ARW")).exists() {
        return; // This filesystem distinguishes case.
    }
    world.add("A.arw", 1);
    let outcome = world.rename(&[("a.arw", "b")]);
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(world.stored(), ["b.arw", "b.arw"]);
}

#[cfg(windows)]
#[test]
fn a_locked_photo_or_sidecar_keeps_both_names() {
    use std::os::windows::fs::OpenOptionsExt;
    let world = World::new(&["a.arw", "a.xmp", "b.arw"]);
    for locked in ["a.arw", "a.xmp"] {
        // Exclusive, then readable by others but not renamable.
        for share in [0, 1] {
            let _lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(world.path(locked))
                .unwrap();
            let outcome = world.rename(&[("a.arw", "x")]);
            assert_eq!(outcome.failed[0].problem, Problem::InUse(locked.into()));
            assert!(outcome.pending.is_empty(), "{outcome:?}");
            assert_eq!(world.names(), ["a.arw", "a.xmp", "b.arw"]);
            assert_eq!(world.stored(), ["a.arw", "b.arw"]);
        }
    }
    assert!(world.rename(&[("a.arw", "x")]).failed.is_empty());
}

#[test]
fn private_copy_relinks_whole_verified_container_and_preserves_other_references() {
    use rpe_catalog::{import::hash_file, rename::private_copy};
    let world = World::new(&["Roll.ARW", "Roll.xmp", "Roll.ARW.XMP"]);
    world.add("Roll.ARW", 1);
    let original = world.path("Roll.ARW");
    let hash = hash_file(&original).unwrap();
    let separately_granted = world.path("Other.ARW");
    fs::copy(&original, &separately_granted).unwrap();
    world.add("Other.ARW", 0);
    let planned = private_copy::family(&original, "Beach").unwrap();
    assert_eq!(planned.len(), 3);
    assert!(private_copy::filename(&original, "../unsafe").is_err());
    let destination = world.path("Beach.ARW");
    fs::write(&destination, b"unrelated").unwrap();
    assert!(
        private_copy::relink_container(&world.catalog, &hash, &original, &destination).is_err()
    );
    fs::remove_file(&destination).unwrap();
    private_copy::check_relink(&world.catalog, &hash, &original, &destination).unwrap();
    for (from, to) in planned {
        rpe_catalog::file_ops::rename_noreplace(&from, &to).unwrap();
    }
    private_copy::relink_container(&world.catalog, &hash, &original, &destination).unwrap();
    private_copy::relink_container(&world.catalog, &hash, &original, &destination).unwrap();
    let photos = world.catalog.photo_summaries().unwrap();
    assert_eq!(
        photos.iter().filter(|p| p.filename == "Beach.ARW").count(),
        2
    );
    assert_eq!(
        photos.iter().filter(|p| p.filename == "Other.ARW").count(),
        1
    );
    assert_eq!(hash_file(&separately_granted).unwrap(), hash);
}
