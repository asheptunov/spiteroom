//! Interrupt renames at every step, then check files and catalog agree.
//!
//! A stop skips all cleanup and swaps in a copy of the catalog taken at that
//! moment, including its write-ahead log, so it behaves like a killed process.
use super::{
    group::{Fault, Step},
    *,
};
use crate::{file_ops::same_file, AssetId, NewAsset};
use std::{collections::BTreeMap, fs};

struct World {
    dir: tempfile::TempDir,
    catalog: Option<Catalog>,
    names: Vec<&'static str>,
    /// Asset and contents for each row.
    assets: Vec<(AssetId, String)>,
}

/// Filename and contents.
type Files = BTreeMap<String, String>;

/// Photos contain their original name and sidecars contain "xmp" and theirs.
fn contents(name: &str) -> String {
    if name.to_lowercase().ends_with(".xmp") {
        format!("xmp {name}")
    } else {
        name.into()
    }
}

fn metadata() -> rpe_core::ImageMetadata {
    rpe_core::ImageMetadata {
        make: "Test".into(),
        model: "Test".into(),
        lens: None,
        iso: None,
        shutter_speed: None,
        aperture: None,
        focal_length: None,
        captured_at: None,
        orientation: rpe_core::Orientation::Normal,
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
    /// A name listed twice becomes two frames of one file.
    fn new(names: &[&'static str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("photos")).unwrap();
        let mut world = Self {
            dir,
            catalog: None,
            names: names.to_vec(),
            assets: Vec::new(),
        };
        world.write_photos();
        let catalog = Catalog::open(world.catalog_path()).unwrap();
        for name in names.iter().filter(|n| !contents(n).starts_with("xmp")) {
            let path = world.photo(name);
            let frame = world.assets.iter().filter(|(_, c)| c == name).count();
            let id = catalog
                .insert_asset(&NewAsset {
                    path: path.clone(),
                    filename: name.to_string(),
                    content_hash: crate::import::hash_file(&path).unwrap(),
                    file_size: name.len() as u64,
                    captured_at: None,
                    metadata: metadata(),
                    develop: Default::default(),
                    frame_index: frame as u32,
                    import_id: None,
                    roll_origin: None,
                })
                .unwrap();
            catalog.set_rating(id, 4).unwrap();
            catalog.add_tag(id, "kept").unwrap();
            world.assets.push((id, name.to_string()));
        }
        // Closing the last connection folds the log into the file.
        drop(catalog);
        copy_catalog(&world.catalog_path(), &world.dir.path().join("pristine"));
        world.connect();
        world
    }

    fn write_photos(&self) {
        for name in &self.names {
            fs::write(self.photo(name), contents(name)).unwrap();
        }
    }

    /// Back to the start. Much faster than a new world.
    fn reset(&mut self) {
        let pristine = self.dir.path().join("pristine");
        self.restore_image(&pristine);
        let _ = fs::remove_dir_all(journal_dir(&self.catalog_path()));
        for name in self.files().keys() {
            fs::remove_file(self.photo(name)).unwrap();
        }
        self.write_photos();
        self.connect();
    }
    fn catalog(&self) -> &Catalog {
        self.catalog.as_ref().unwrap()
    }
    fn catalog_path(&self) -> PathBuf {
        self.dir.path().join("t.rpedb")
    }
    fn photo(&self, name: &str) -> PathBuf {
        self.dir.path().join("photos").join(name)
    }
    fn requests(&self, renames: &[(&str, &str)]) -> Vec<Request> {
        renames
            .iter()
            .map(|(from, stem)| Request::with_stem(&self.photo(from), stem).unwrap())
            .collect()
    }

    fn run(
        &self,
        renames: &[(&str, &str)],
        observe: &mut Observer<'_>,
    ) -> Result<Outcome, Problem> {
        let requests = self.requests(renames);
        rename_observed(
            self.catalog(),
            &requests,
            Options::default(),
            &mut |_| true,
            observe,
        )
    }

    /// Run until step `stop` and die there. Returns the step.
    fn kill_at(&mut self, renames: &[(&str, &str)], stop: usize) -> Step {
        let mut seen = 0;
        let mut at = None;
        let image = self.dir.path().join("image");
        let path = self.catalog_path();
        let result = self.run(renames, &mut |step| {
            seen += 1;
            if seen <= stop {
                return Ok(());
            }
            at = Some(step);
            copy_catalog(&path, &image);
            Err(Fault::Stop)
        });
        assert!(result.is_err());
        self.restore_image(&image);
        at.unwrap()
    }

    fn restore_image(&mut self, image: &Path) {
        self.catalog = None;
        for suffix in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(with_suffix(&self.catalog_path(), suffix));
        }
        copy_catalog(image, &self.catalog_path());
    }

    fn reopen(&mut self) -> Recovery {
        self.catalog = None;
        let (catalog, report) = Catalog::open_with_report(self.catalog_path()).unwrap();
        self.catalog = Some(catalog);
        report.renames
    }

    /// Connect without the recovery that opening does.
    fn connect(&mut self) {
        self.catalog = Some(crate::management::connect(&self.catalog_path()).unwrap());
    }

    fn files(&self) -> Files {
        fs::read_dir(self.dir.path().join("photos"))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read_to_string(entry.path()).unwrap())
            })
            .collect()
    }

    /// Every row points at its own photo, spelled as the folder lists it, and
    /// keeps its rating and tags.
    fn assert_rows_resolve(&self, context: &str) {
        let files = self.files();
        for (id, contents) in &self.assets {
            let asset = self.catalog().get(*id).unwrap().unwrap();
            let name = asset.path.file_name().unwrap().to_str().unwrap();
            assert_eq!(files.get(name), Some(contents), "{context}: {files:?}");
            assert_eq!(asset.filename, name, "{context}");
            assert_eq!(asset.cull.rating, 4, "{context}");
            assert_eq!(asset.cull.tags, ["kept"], "{context}");
        }
    }

    fn records(&self) -> usize {
        fs::read_dir(journal_dir(&self.catalog_path())).map_or(0, Iterator::count)
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

fn copy_catalog(from: &Path, to: &Path) {
    fs::copy(from, to).unwrap();
    let (log, copy) = (with_suffix(from, "-wal"), with_suffix(to, "-wal"));
    if log.exists() {
        fs::copy(log, copy).unwrap();
    } else {
        let _ = fs::remove_file(copy);
    }
}

struct Scenario {
    files: &'static [&'static str],
    renames: &'static [(&'static str, &'static str)],
    /// The state after each group, starting with the first.
    after: &'static [&'static [(&'static str, &'static str)]],
}

const SCENARIOS: &[Scenario] = &[
    // A photo without a sidecar, beside an unrelated file.
    Scenario {
        files: &["a.arw", "other.arw"],
        renames: &[("a.arw", "new")],
        after: &[&[("new.arw", "a.arw"), ("other.arw", "other.arw")]],
    },
    // Sidecars in both naming conventions.
    Scenario {
        files: &["a.arw", "a.xmp", "b.arw", "b.arw.XMP"],
        renames: &[("a.arw", "new"), ("b.arw", "other")],
        after: &[
            &[
                ("new.arw", "a.arw"),
                ("new.xmp", "xmp a.xmp"),
                ("b.arw", "b.arw"),
                ("b.arw.XMP", "xmp b.arw.XMP"),
            ],
            &[
                ("new.arw", "a.arw"),
                ("new.xmp", "xmp a.xmp"),
                ("other.arw", "b.arw"),
                ("other.arw.XMP", "xmp b.arw.XMP"),
            ],
        ],
    },
    // A swap, with sidecars.
    Scenario {
        files: &["a.arw", "a.xmp", "b.arw", "b.xmp"],
        renames: &[("a.arw", "b"), ("b.arw", "a")],
        after: &[&[
            ("b.arw", "a.arw"),
            ("b.xmp", "xmp a.xmp"),
            ("a.arw", "b.arw"),
            ("a.xmp", "xmp b.xmp"),
        ]],
    },
    // A cycle of three.
    Scenario {
        files: &["a.arw", "b.arw", "c.arw"],
        renames: &[("a.arw", "b"), ("b.arw", "c"), ("c.arw", "a")],
        after: &[&[("b.arw", "a.arw"), ("c.arw", "b.arw"), ("a.arw", "c.arw")]],
    },
    // A chain, which must run last to first.
    Scenario {
        files: &["a.arw", "b.arw"],
        renames: &[("a.arw", "b"), ("b.arw", "c")],
        after: &[
            &[("a.arw", "a.arw"), ("c.arw", "b.arw")],
            &[("b.arw", "a.arw"), ("c.arw", "b.arw")],
        ],
    },
    // Case only, with a sidecar.
    Scenario {
        files: &["img.arw", "img.xmp"],
        renames: &[("img.arw", "IMG")],
        after: &[&[("IMG.arw", "img.arw"), ("IMG.xmp", "xmp img.xmp")]],
    },
    // Unicode form only: one precomposed letter becomes a letter and an accent.
    Scenario {
        files: &["caf\u{e9}.arw", "caf\u{e9}.xmp"],
        renames: &[("caf\u{e9}.arw", "cafe\u{301}")],
        after: &[&[
            ("cafe\u{301}.arw", "caf\u{e9}.arw"),
            ("cafe\u{301}.xmp", "xmp caf\u{e9}.xmp"),
        ]],
    },
    // Three frames of one burst file.
    Scenario {
        files: &["roll.cr3", "roll.cr3", "roll.cr3"],
        renames: &[("roll.cr3", "new")],
        after: &[&[("new.cr3", "roll.cr3")]],
    },
    // A RAW and a JPEG that share a sidecar and keep a common name.
    Scenario {
        files: &["a.arw", "a.jpg", "a.xmp"],
        renames: &[("a.arw", "new"), ("a.jpg", "new")],
        after: &[&[
            ("new.arw", "a.arw"),
            ("new.jpg", "a.jpg"),
            ("new.xmp", "xmp a.xmp"),
        ]],
    },
];

impl Scenario {
    /// Every step, from a run that is not interrupted.
    fn steps(&self, world: &World) -> Vec<Step> {
        let mut steps = Vec::new();
        let outcome = world
            .run(self.renames, &mut |step| {
                steps.push(step);
                Ok(())
            })
            .unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        assert!(outcome.pending.is_empty());
        assert_eq!(outcome.renamed.len(), self.renames.len());
        assert_eq!(world.files(), self.state(self.after.len()));
        world.assert_rows_resolve("complete");
        assert_eq!(world.records(), 0);
        steps
    }

    /// Files after this many groups finished.
    fn state(&self, groups: usize) -> Files {
        match groups.checked_sub(1) {
            Some(i) => self.after[i]
                .iter()
                .map(|(n, c)| (n.to_string(), c.to_string()))
                .collect(),
            None => self
                .files
                .iter()
                .map(|n| (n.to_string(), contents(n)))
                .collect(),
        }
    }
}

#[test]
fn a_kill_at_any_step_is_finished_or_undone_on_open() {
    for scenario in SCENARIOS {
        let mut world = World::new(scenario.files);
        let steps = scenario.steps(&world);
        assert!(steps.len() >= 8, "{steps:?}");
        for stop in 0..steps.len() {
            world.reset();
            let step = world.kill_at(scenario.renames, stop);
            assert_eq!(step, steps[stop]);
            let context = format!("{:?} at {step:?} ({stop})", scenario.renames);
            let recorded = world.records();
            assert_eq!(
                recorded == 1,
                !matches!(step, Step::BeforeRecord | Step::AfterClear),
                "{context}"
            );

            let recovery = world.reopen();
            assert_eq!(recovery.finished.is_empty(), recorded == 0, "{context}");
            assert!(recovery.undone.is_empty(), "{context}");
            assert!(recovery.pending.is_empty(), "{context}: {recovery:?}");
            assert!(recovery.lost.is_empty(), "{context}: {recovery:?}");
            let started = |s: &&Step| **s == Step::AfterRecord;
            let groups = steps[..=stop].iter().filter(started).count();
            assert_eq!(world.files(), scenario.state(groups), "{context}");
            world.assert_rows_resolve(&context);
            assert_eq!(world.records(), 0, "{context}");

            assert!(world.reopen().is_empty(), "{context}");
            assert_eq!(world.files(), scenario.state(groups), "{context}");
            world.assert_rows_resolve(&context);
        }
    }
}

#[test]
fn a_kill_during_recovery_is_recovered_too() {
    // Sidecars, a swap and a change of case cover every kind of move.
    for scenario in [&SCENARIOS[1], &SCENARIOS[2], &SCENARIOS[5]] {
        let mut world = World::new(scenario.files);
        let steps = scenario.steps(&world);
        for stop in 0..steps.len() {
            for again in 0.. {
                world.reset();
                world.kill_at(scenario.renames, stop);
                world.connect();
                let image = world.dir.path().join("image2");
                let path = world.catalog_path();
                let mut seen = 0;
                let mut died = false;
                recover_observed(world.catalog(), &mut |_| {
                    seen += 1;
                    if seen <= again {
                        return Ok(());
                    }
                    if !died {
                        copy_catalog(&path, &image);
                        died = true;
                    }
                    Err(Fault::Stop)
                });
                if !died {
                    break;
                }
                world.restore_image(&image);
                let context = format!("{:?} {stop} then {again}", scenario.renames);
                let recovery = world.reopen();
                assert!(recovery.pending.is_empty(), "{context}: {recovery:?}");
                let started = |s: &&Step| **s == Step::AfterRecord;
                let groups = steps[..=stop].iter().filter(started).count();
                assert_eq!(world.files(), scenario.state(groups), "{context}");
                world.assert_rows_resolve(&context);
                assert!(world.reopen().is_empty(), "{context}");
            }
        }
    }
}

#[test]
fn an_error_at_any_step_leaves_files_and_catalog_in_agreement() {
    for scenario in SCENARIOS {
        let mut world = World::new(scenario.files);
        let steps = scenario.steps(&world);
        for (failing, step) in steps.into_iter().enumerate() {
            world.reset();
            let mut seen = 0;
            let outcome = world
                .run(scenario.renames, &mut |_| {
                    seen += 1;
                    if seen == failing + 1 {
                        return Err(Problem::Failed("injected".into()).into());
                    }
                    Ok(())
                })
                .unwrap();
            let context = format!("{:?} at {step:?} ({failing})", scenario.renames);
            assert!(outcome.pending.is_empty(), "{context}: {outcome:?}");
            let done = matches!(step, Step::AfterCommit | Step::AfterClear);
            assert_eq!(outcome.failed.is_empty(), done, "{context}: {outcome:?}");
            world.assert_rows_resolve(&context);
            assert_eq!(world.records(), 0, "{context}");
            for renamed in &outcome.renamed {
                assert!(renamed.to.exists(), "{context}");
            }
            let files = world.files();
            assert!(world.reopen().is_empty(), "{context}");
            assert_eq!(world.files(), files, "{context}");
        }
    }
}

#[test]
fn errors_that_persist_leave_a_record_for_the_next_open() {
    for scenario in SCENARIOS {
        let mut world = World::new(scenario.files);
        let steps = scenario.steps(&world);
        for (failing, step) in steps.into_iter().enumerate() {
            world.reset();
            let mut seen = 0;
            let outcome = world
                .run(scenario.renames, &mut |_| {
                    seen += 1;
                    if seen > failing {
                        return Err(Problem::Failed("injected".into()).into());
                    }
                    Ok(())
                })
                .unwrap();
            let context = format!("{:?} from {step:?} ({failing})", scenario.renames);
            assert_eq!(world.records(), outcome.pending.len(), "{context}");
            for pending in &outcome.pending {
                assert!(!pending.files.is_empty(), "{context}");
                assert_eq!(pending.problem, Problem::Failed("injected".into()));
            }
            assert!(world.reopen().pending.is_empty(), "{context}");
            world.assert_rows_resolve(&context);
            assert_eq!(world.records(), 0, "{context}");
            assert!(world.reopen().is_empty(), "{context}");
        }
    }
}

/// Stop right after the photo moved and before its sidecar does.
fn half_renamed() -> World {
    let mut world = World::new(&["a.arw", "a.xmp"]);
    let step = world.kill_at(&[("a.arw", "new")], 4);
    assert_eq!(step, Step::AfterMove);
    assert_eq!(names(&world), ["a.xmp", "new.arw"]);
    world
}

fn names(world: &World) -> Vec<String> {
    world.files().into_keys().collect()
}

#[test]
fn recovery_never_touches_a_new_photo_under_the_old_name() {
    let mut world = half_renamed();
    fs::write(world.photo("a.arw"), "stranger").unwrap();
    let recovery = world.reopen();
    assert!(recovery.pending.is_empty(), "{recovery:?}");
    assert_eq!(names(&world), ["a.arw", "new.arw", "new.xmp"]);
    assert_eq!(world.files()["a.arw"], "stranger");
    world.assert_rows_resolve("stranger at the old name");
}

#[test]
fn recovery_goes_back_when_the_new_sidecar_name_is_taken() {
    let mut world = half_renamed();
    fs::write(world.photo("new.xmp"), "stranger").unwrap();
    let recovery = world.reopen();
    assert_eq!(recovery.undone.len(), 2, "{recovery:?}");
    assert_eq!(names(&world), ["a.arw", "a.xmp", "new.xmp"]);
    assert_eq!(world.files()["new.xmp"], "stranger");
    world.assert_rows_resolve("sidecar name taken");
}

#[test]
fn recovery_blocked_both_ways_reports_the_file_and_can_be_retried() {
    let mut world = half_renamed();
    fs::write(world.photo("new.xmp"), "stranger").unwrap();
    fs::write(world.photo("a.arw"), "stranger too").unwrap();
    for _ in 0..2 {
        let recovery = world.reopen();
        let [pending] = &recovery.pending[..] else {
            panic!("{recovery:?}")
        };
        assert_eq!(pending.problem, Problem::NameTaken("new.xmp".into()));
        assert_eq!(pending.files.len(), 2);
        // The catalog follows the photo and never adopts the stranger.
        world.assert_rows_resolve("blocked both ways");
        assert_eq!(names(&world), ["a.arw", "a.xmp", "new.arw", "new.xmp"]);
    }
    let blocked = world.run(&[("new.arw", "third")], &mut |_| Ok(())).unwrap();
    assert_eq!(
        blocked.failed[0].problem,
        Problem::Unfinished("new.arw".into())
    );
    fs::remove_file(world.photo("new.xmp")).unwrap();
    assert_eq!(recover(world.catalog()).finished.len(), 2);
    assert_eq!(names(&world), ["a.arw", "new.arw", "new.xmp"]);
    world.assert_rows_resolve("retried");
}

#[test]
fn a_pending_rename_can_be_dismissed_without_touching_files() {
    let mut world = half_renamed();
    fs::write(world.photo("new.xmp"), "stranger").unwrap();
    fs::write(world.photo("a.arw"), "stranger too").unwrap();
    let id = world.reopen().pending.remove(0).id;
    let files = world.files();
    assert!(dismiss(world.catalog(), "../t.rpedb").is_err());
    dismiss(world.catalog(), &id).unwrap();
    assert!(world.reopen().is_empty());
    assert_eq!(world.files(), files);
    world.assert_rows_resolve("dismissed");
}

#[test]
fn recovery_waits_for_an_offline_folder() {
    let mut world = half_renamed();
    let (photos, away) = (world.photo(""), world.dir.path().join("unplugged"));
    fs::rename(&photos, &away).unwrap();
    for _ in 0..2 {
        let recovery = world.reopen();
        assert!(
            matches!(&recovery.pending[0].problem, Problem::Unreachable(name) if name == "a.arw"),
            "{recovery:?}"
        );
        assert_eq!(world.records(), 1);
    }
    // An empty mount folder must not look like deleted photos.
    fs::create_dir(&photos).unwrap();
    let recovery = world.reopen();
    assert!(
        matches!(recovery.pending[0].problem, Problem::Missing(_)),
        "{recovery:?}"
    );
    fs::remove_dir(&photos).unwrap();
    fs::rename(&away, &photos).unwrap();
    assert_eq!(world.reopen().finished.len(), 2);
    assert_eq!(names(&world), ["new.arw", "new.xmp"]);
    world.assert_rows_resolve("reconnected");
}

// Linux file ids are not trusted, so there an edited file cannot be recognized.
#[cfg(not(target_os = "linux"))]
#[test]
fn recovery_keeps_an_edit_made_to_the_sidecar_in_place() {
    let mut world = half_renamed();
    fs::write(world.photo("a.xmp"), "edited since").unwrap();
    let recovery = world.reopen();
    assert!(recovery.pending.is_empty(), "{recovery:?}");
    assert!(recovery.lost.is_empty(), "{recovery:?}");
    assert_eq!(world.files()["new.xmp"], "edited since");
    world.assert_rows_resolve("edited in place");
}

#[test]
fn recovery_returns_the_photo_to_a_sidecar_that_was_replaced() {
    let mut world = half_renamed();
    fs::write(world.photo("temporary"), "saved by an editor").unwrap();
    fs::remove_file(world.photo("a.xmp")).unwrap();
    fs::rename(world.photo("temporary"), world.photo("a.xmp")).unwrap();
    let recovery = world.reopen();
    assert_eq!(recovery.lost, [world.photo("a.xmp")]);
    assert_eq!(names(&world), ["a.arw", "a.xmp"]);
    assert_eq!(world.files()["a.xmp"], "saved by an editor");
    world.assert_rows_resolve("replaced sidecar");
}

#[test]
fn an_unreadable_record_is_reported_and_kept() {
    let mut world = World::new(&["a.arw"]);
    let dir = journal_dir(&world.catalog_path());
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("1.json"), "{").unwrap();
    fs::write(dir.join("2.json"), r#"{"version":2,"files":[]}"#).unwrap();
    let recovery = world.reopen();
    assert_eq!(recovery.pending.len(), 2);
    for pending in &recovery.pending {
        assert!(matches!(pending.problem, Problem::UnreadableRecord(_)));
    }
    assert_eq!(world.records(), 2);
}

#[test]
fn a_file_that_takes_the_new_name_after_validation_is_kept() {
    for taken in ["new.arw", "new.xmp"] {
        let world = World::new(&["a.arw", "a.xmp"]);
        let path = world.photo(taken);
        let outcome = world
            .run(&[("a.arw", "new")], &mut |step| {
                if step == Step::Locked {
                    fs::write(&path, "stranger").unwrap();
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(outcome.failed[0].problem, Problem::NameTaken(taken.into()));
        assert_eq!(names(&world), ["a.arw", "a.xmp", taken]);
        assert_eq!(world.files()[taken], "stranger");
        world.assert_rows_resolve(taken);
        assert_eq!(world.records(), 0);
    }
}

#[test]
fn a_photo_replaced_after_validation_is_not_renamed() {
    let world = World::new(&["a.arw"]);
    let (path, other) = (world.photo("a.arw"), world.photo("other"));
    fs::write(&other, "stranger").unwrap();
    let outcome = world
        .run(&[("a.arw", "new")], &mut |step| {
            if step == Step::Locked {
                fs::remove_file(&path).unwrap();
                fs::rename(&other, &path).unwrap();
            }
            Ok(())
        })
        .unwrap();
    assert!(outcome.renamed.is_empty());
    assert_eq!(names(&world), ["a.arw"]);
    assert_eq!(world.files()["a.arw"], "stranger");
}

#[test]
fn another_window_can_settle_a_rename_that_has_not_started() {
    let world = World::new(&["a.arw", "a.xmp"]);
    let path = world.catalog_path();
    let outcome = world
        .run(&[("a.arw", "new")], &mut |step| {
            if step == Step::AfterRecord {
                let (_, report) = Catalog::open_with_report(&path).unwrap();
                assert_eq!(report.renames.finished.len(), 2);
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(outcome.renamed.len(), 1, "{outcome:?}");
    assert_eq!(names(&world), ["new.arw", "new.xmp"]);
    world.assert_rows_resolve("settled elsewhere");
}

#[test]
fn a_row_changed_by_another_window_stops_the_rename() {
    let world = World::new(&["a.arw"]);
    let elsewhere = world.dir.path().join("elsewhere.arw");
    fs::write(&elsewhere, "a.arw").unwrap();
    let other = Catalog::open(world.catalog_path()).unwrap();
    let id = world.assets[0].0;
    let outcome = world
        .run(&[("a.arw", "new")], &mut |step| {
            if step == Step::BeforeRecord {
                other.relink_path(id, &elsewhere).unwrap();
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        outcome.failed[0].problem,
        Problem::ChangedMeanwhile("a.arw".into())
    );
    assert_eq!(names(&world), ["a.arw"]);
    let asset = world.catalog().get(id).unwrap().unwrap();
    assert!(same_file(&asset.path, &elsewhere).unwrap());
}

/// The record is deleted right after the commit, so the commit must already be on
/// disk. In WAL mode only FULL (2) or higher syncs the log on every commit. With
/// NORMAL, a power failure could lose the new paths after the record is gone.
fn assert_synced(catalog: &Catalog, context: &str) {
    let mode: String = catalog
        .conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    let level: i64 = catalog
        .conn
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal", "{context}");
    assert!(level >= 2, "{context}: synchronous is {level}, below FULL");
}

#[test]
fn every_connection_that_renames_syncs_its_commits() {
    type Connect = fn(&Path) -> Catalog;
    let connections: [(&str, Connect); 3] = [
        ("connect", |p| crate::management::connect(p).unwrap()),
        ("open", |p| Catalog::open(p).unwrap()),
        ("open_existing", |p| {
            crate::management::open_existing(p).unwrap().0
        }),
    ];
    let renames = [("a.arw", "b")];
    let mut world = World::new(&["a.arw", "a.xmp"]);
    for (context, connect) in connections {
        world.reset();
        world.catalog = Some(connect(&world.catalog_path()));
        let mut commits = 0;
        let outcome = world.run(&renames, &mut |step| {
            if step == Step::BeforeCommit {
                commits += 1;
                assert_synced(world.catalog(), context);
            }
            Ok(())
        });
        assert_eq!((outcome.unwrap().renamed.len(), commits), (1, 1));

        // Opening recovers by itself. A second connection does it on request.
        world.reset();
        assert_eq!(world.kill_at(&renames, 4), Step::AfterMove);
        world.catalog = Some(connect(&world.catalog_path()));
        recover_observed(world.catalog(), &mut |step| {
            if step == Step::BeforeCommit {
                assert_synced(world.catalog(), context);
            }
            Ok(())
        });
        assert_eq!(world.records(), 0, "{context}");
        assert_synced(world.catalog(), context);
    }
}

/// exFAT on Windows reports success for a change of letter case and keeps the
/// old spelling. Undoing the first move of each file has the same result.
#[test]
fn a_drive_that_ignores_a_change_of_case_still_gets_the_new_spelling() {
    let scenario = &SCENARIOS[5];
    let world = World::new(scenario.files);
    let photos = world.dir.path().join("photos");
    let ignore = |world: &World, renames: &[(&str, &str)]| {
        let mut ignored = std::collections::BTreeSet::new();
        let before = world.files();
        world
            .run(renames, &mut |step| {
                if step == Step::AfterMove {
                    for old in before.keys() {
                        let now = world.files();
                        let new = now
                            .keys()
                            .find(|n| *n != old && n.eq_ignore_ascii_case(old));
                        if let Some(new) = new.filter(|_| ignored.insert(old.clone())) {
                            fs::rename(photos.join(new), photos.join(old)).unwrap();
                        }
                    }
                }
                Ok(())
            })
            .unwrap()
    };
    let outcome = ignore(&world, scenario.renames);
    assert!(
        outcome.failed.is_empty() && outcome.pending.is_empty(),
        "{outcome:?}"
    );
    assert_eq!(world.files(), scenario.state(1));
    world.assert_rows_resolve("renamed");
    assert_eq!(world.records(), 0);

    let outcome = ignore(&world, &[("IMG.arw", "img")]);
    assert!(
        outcome.failed.is_empty() && outcome.pending.is_empty(),
        "{outcome:?}"
    );
    assert_eq!(world.files(), scenario.state(0));
    world.assert_rows_resolve("renamed back");
    assert_eq!(world.records(), 0);
}

fn configure_moves(w: &World) -> PathBuf {
    let root = w.dir.path().to_owned();
    crate::organization::Organization {
        managed: true,
        group: true,
        root: root.clone(),
    }
    .save(w.catalog())
    .unwrap();
    root
}
#[test]
fn adoption_refuses_content_changed_in_place_after_journaling() {
    let w = World::new(&["A.arw"]);
    let root = configure_moves(&w);
    let path = w.photo("A.arw");
    let id = w.assets[0].0;
    let out = organize::run(
        w.catalog(),
        &root,
        &[(id, path.clone())],
        &mut |_| true,
        &mut |step| {
            if matches!(step, Step::BeforeMove) {
                fs::write(&path, "B.arw").unwrap();
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(out.renamed.is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"B.arw");
    assert_eq!(w.catalog().get(id).unwrap().unwrap().path, path);
}
#[test]
fn adopting_a_burst_preserves_both_frames_and_their_edits() {
    use crate::portable::{identity, Entity};
    let mut w = World::new(&["A.arw", "A.arw", "A.xmp"]);
    let root = configure_moves(&w);
    let ids = [w.assets[0].0, w.assets[1].0];
    let keys = |c: &Catalog| ids.map(|id| identity(c, Entity::Photo(id)).unwrap().unwrap());
    let before = keys(w.catalog());
    assert_ne!(before[0], before[1]);
    let group = crate::collections::create(w.catalog(), "Show", &ids).unwrap();
    w.catalog().set_rating(ids[1], 5).unwrap();
    w.catalog().add_tag(ids[0], "stage").unwrap();
    let mut edit = w.catalog().get(ids[1]).unwrap().unwrap().develop;
    edit.exposure = 0.7;
    w.catalog().update_develop(ids[1], &edit).unwrap();
    let path = w.photo("A.arw");
    let result =
        organize::move_into(w.catalog(), &root, &[(ids[0], path.clone())], &mut |_| true).unwrap();
    assert_eq!(result.renamed.len(), 1);
    assert!(w.reopen().is_empty());
    assert_eq!(keys(w.catalog()), before);
    assert_eq!(
        crate::collections::list(w.catalog()).unwrap().groups[&group].1,
        ids.into()
    );
    let [a, b] = ids.map(|id| w.catalog().get(id).unwrap().unwrap());
    assert_eq!(a.path, b.path);
    assert_ne!(a.path, path);
    assert_eq!(b.cull.rating, 5);
    assert_eq!(b.develop.exposure, 0.7);
    assert_eq!(a.cull.tags, ["kept", "stage"]);
}

#[test]
fn adoption_recovers_raw_and_sidecar_at_every_step() {
    for stop in 0..10 {
        let mut w = World::new(&["A.arw", "A.xmp"]);
        let root = configure_moves(&w);
        let id = w.assets[0].0;
        let old = w.photo("A.arw");
        let image = root.join("image");
        let mut seen = 0;
        let result = organize::run(
            w.catalog(),
            &root,
            &[(id, old.clone())],
            &mut |_| true,
            &mut |_| {
                seen += 1;
                if seen == stop + 1 {
                    copy_catalog(&w.catalog_path(), &image);
                    return Err(Fault::Stop);
                }
                Ok(())
            },
        );
        assert!(result.is_err(), "{stop}: {result:?}");
        w.restore_image(&image);
        let report = w.reopen();
        assert!(
            report.pending.is_empty() && report.lost.is_empty(),
            "{stop}: {report:?}"
        );
        let a = w.catalog().get(id).unwrap().unwrap();
        assert_eq!(fs::read_to_string(&a.path).unwrap(), "A.arw");
        assert_eq!(
            fs::read_to_string(a.path.with_extension("xmp")).unwrap(),
            "xmp A.xmp"
        );
        assert_eq!(old.exists(), stop == 0);
        assert_eq!(old.with_extension("xmp").exists(), old.exists());
        let managed = crate::organization::resolve_at(w.catalog(), id, &root).unwrap();
        assert_eq!(managed, (stop != 0).then_some(a.path));
        assert!(w.reopen().is_empty());
    }
}
#[test]
fn adoption_skips_changed_shared_cancelled_and_occupied_names() {
    let w = World::new(&["A.arw", "A.xmp", "B.arw", "C.arw", "D.arw"]);
    let root = configure_moves(&w);
    let input: Vec<_> = w.assets.iter().map(|(id, n)| (*id, w.photo(n))).collect();
    fs::write(w.photo("A.jpg"), "jpg").unwrap();
    fs::write(w.photo("B.arw"), "changed").unwrap();
    let date = crate::import::dated_subdir(None, &w.photo("C.arw"));
    let dir = root.join("Spiteroom/Originals").join(date);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("C.arw"), "other").unwrap();
    let out = organize::move_into(w.catalog(), &root, &input, &mut |p| p.done < 3).unwrap();
    assert_eq!(out.failed.len(), 2, "{out:?}");
    assert_eq!(out.cancelled.len(), 1);
    assert_eq!(out.renamed.len(), 1);
    assert_eq!(fs::read_to_string(dir.join("C.arw")).unwrap(), "other");
    assert_eq!(fs::read_to_string(&out.renamed[0].to).unwrap(), "C.arw");
    assert!(w.photo("A.arw").exists() && w.photo("A.xmp").exists() && w.photo("D.arw").exists());
    assert_eq!(fs::read_to_string(w.photo("B.arw")).unwrap(), "changed");
}

#[test]
fn adoption_recovery_stops_if_moved_raw_is_replaced() {
    let mut w = World::new(&["A.arw", "A.xmp"]);
    let root = configure_moves(&w);
    let old = w.photo("A.arw");
    let to = root
        .join("Spiteroom/Originals")
        .join(crate::import::dated_subdir(None, &old))
        .join("A.arw");
    assert!(organize::run(
        w.catalog(),
        &root,
        &[(w.assets[0].0, old)],
        &mut |_| true,
        &mut |s| {
            if s == Step::AfterMove {
                return Err(Fault::Stop);
            }
            Ok(())
        }
    )
    .is_err());
    fs::rename(&to, root.join("saved")).unwrap();
    fs::write(&to, "another RAW").unwrap();
    assert_eq!(w.reopen().pending.len(), 1);
    assert_eq!(fs::read_to_string(&to).unwrap(), "another RAW");
    assert!(w.photo("A.xmp").exists());
    assert!(!to.with_extension("xmp").exists());
}
