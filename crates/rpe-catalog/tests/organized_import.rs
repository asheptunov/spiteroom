use rpe_catalog::{
    collections, insert_probed, organization::Organization, probe_files, shoots, Catalog,
    ImportOptions, ImportReport, NewAsset,
};
use std::{
    fs,
    sync::{atomic::AtomicBool, Mutex},
};

fn photo(c: &Catalog, n: i64, time: &str) -> i64 {
    let name = format!("card/{n}.ARW");
    c.insert_asset(&NewAsset {
        path: name.clone().into(),
        filename: name,
        content_hash: n.to_string(),
        file_size: 1,
        captured_at: Some(time.into()),
        metadata: serde_json::from_str(crate::common::V0_METADATA_JSON).unwrap(),
        develop: Default::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    })
    .unwrap()
}

#[test]
fn only_explicit_opt_in_changes_catalog_format_and_requires_backup() {
    for version in [8, 9, 10] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("catalog.rpedb");
        let c = Catalog::open(&path).unwrap();
        drop(c);
        rusqlite::Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", version)
            .unwrap();
        let c = Catalog::open(&path).unwrap();
        let mut settings = Organization::load(&c).unwrap();
        settings.save(&c).unwrap();
        assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, version);
        let backups = rpe_catalog::backup::backups_dir(&path);
        if backups.exists() {
            fs::rename(&backups, tmp.path().join("scheduled")).unwrap();
        }
        fs::write(&backups, "blocked").unwrap();
        settings.group = true;
        assert!(settings.save(&c).is_err());
        assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, version);
        fs::remove_file(&backups).unwrap();
        settings.save(&c).unwrap();
        assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, 11);
        let old = rpe_catalog::list_backups(&path).unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!(
            rpe_catalog::peek(&old[0].path).unwrap().schema_version,
            version
        );
        drop(c);
        let c = Catalog::open(&path).unwrap();
        assert_eq!(Organization::load(&c).unwrap(), settings);
        assert!(!rpe_catalog::compatibility::needs_process_upgrade(&c).unwrap());
    }
}

#[test]
fn upgrade_an_organized_trial_once_and_keep_decisions_and_identities() {
    use rpe_catalog::{
        compatibility,
        portable::{collection, identity, Entity::*},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trial.rpedb");
    let c = Catalog::open(&path).unwrap();
    let a = photo(&c, 1, "2026-12-01T22:00:00");
    let b = photo(&c, 2, "2026-12-01T22:10:00");
    assert_eq!(identity(&c, Photo(a)).unwrap(), None);
    c.set_rating(a, 5).unwrap();
    let group = collections::create(&c, "Rehearsal", &[a, b]).unwrap();
    drop(c);
    // Trial format 10 stored the grouping tables alongside the ordinary
    // catalog. Recreate its first shape, before the gap planner was added.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE library_roots(token TEXT PRIMARY KEY,binding TEXT UNIQUE NOT NULL);
        CREATE TABLE import_defaults(singleton INTEGER PRIMARY KEY,managed INTEGER,grouping INTEGER,token TEXT REFERENCES library_roots(token));
        INSERT INTO import_defaults VALUES(1,0,1,NULL);
        CREATE TABLE shoot_ranges(boundary TEXT PRIMARY KEY,collection_id INTEGER REFERENCES collections(id) ON DELETE CASCADE);
        PRAGMA user_version=10;
        UPDATE catalog_compatibility SET schema_version=10,minimum_version=NULL;").unwrap();
    db.execute("INSERT INTO shoot_ranges VALUES('day',?)", [group])
        .unwrap();
    drop(db);
    let c = Catalog::open(&path).unwrap();
    assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, 10);
    assert_eq!(c.get(a).unwrap().unwrap().cull.rating, 5);
    Organization {
        group: true,
        ..Default::default()
    }
    .save(&c)
    .unwrap();
    assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, 11);
    assert!(Organization::load(&c).unwrap().group);
    assert!(!compatibility::has_stored_v2(&c).unwrap());
    let backup = rpe_catalog::list_backups(&path)
        .unwrap()
        .into_iter()
        .find(|x| x.reason == rpe_catalog::BackupReason::PreMigration)
        .unwrap();
    assert_eq!(rpe_catalog::peek(&backup.path).unwrap().schema_version, 10);
    let version = c.get(a).unwrap().unwrap().versions.active_version_id;
    let keys = |cat: &Catalog| {
        [
            Library,
            Photo(a),
            Photo(b),
            Version(version),
            Collection(group),
        ]
        .map(|e| identity(cat, e).unwrap().unwrap())
    };
    let ids = keys(&c);
    assert_eq!(
        ids.iter().collect::<std::collections::HashSet<_>>().len(),
        5
    );
    let second = shoots::split(&c, group, b).unwrap();
    let prior = identity(&c, Collection(second)).unwrap().unwrap();
    shoots::merge(&c, second, group).unwrap();
    let next = photo(&c, 3, "2026-12-02T22:00:00");
    shoots::group(&c, &[next]).unwrap();
    let mut edit = c.get(a).unwrap().unwrap().develop;
    edit.upgrade_process();
    c.update_develop(a, &edit).unwrap();
    assert!(compatibility::has_stored_v2(&c).unwrap());
    drop(c);
    let c = Catalog::open(&path).unwrap();
    assert_eq!(keys(&c), ids);
    assert_eq!(collection(&c, &prior).unwrap(), Some(group));
    assert_eq!(
        collections::list(&c).unwrap().groups[&group].1,
        [a, b].into()
    );
    assert_eq!(c.get(a).unwrap().unwrap().cull.rating, 5);
    assert_eq!(rpe_catalog::peek(&path).unwrap().schema_version, 11);
    assert_eq!(
        rpe_catalog::list_backups(&path)
            .unwrap()
            .iter()
            .filter(|x| x.reason == rpe_catalog::BackupReason::PreMigration)
            .count(),
        1
    );
    let other = Catalog::open_in_memory().unwrap();
    let id = photo(&other, 1, "2026-12-01T22:00:00");
    shoots::group(&other, &[id]).unwrap();
    assert_eq!(id, a);
    assert_ne!(identity(&other, Photo(id)).unwrap().unwrap(), ids[1]);
}

#[test]
fn day_ranges_survive_renames_reopen_and_later_cards() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let c = Catalog::open(&db).unwrap();
    let a = photo(&c, 1, "2026-10-07T09:00:00");
    let b = photo(&c, 2, "2026-10-07T10:00:00");
    let bad = photo(&c, 3, "2026-02-31T10:00:00");
    let other = collections::create(&c, "Shoot · 2026-10-07", &[]).unwrap();
    assert_eq!(shoots::group(&c, &[b, b, bad, a]).unwrap(), 2);
    let morning = *collections::list(&c).unwrap().shoots.first().unwrap();
    assert_ne!(other, morning);
    assert!(shoots::split(&c, morning, a).is_err());
    let evening = shoots::split(&c, morning, b).unwrap();
    collections::rename(&c, evening, "Reception").unwrap();
    drop(c);
    let c = Catalog::open(&db).unwrap();
    let d = photo(&c, 4, "2026-10-07T10:00:01");
    let e = photo(&c, 5, "2026-10-07T09:20:00");
    let f = photo(&c, 6, "2026-10-08T00:00:01");
    assert_eq!(shoots::group(&c, &[a, b, d, e, f]).unwrap(), 3);
    let list = collections::list(&c).unwrap();
    assert_eq!(list.groups[&evening].1, [b, d].into());
    assert_eq!(list.groups[&morning].1, [a, e].into());
    assert_eq!(list.shoots.len(), 3);
    assert!(shoots::merge(&c, other, evening).is_err());
    let preview = shoots::Preview::load(&c).unwrap();
    assert_eq!(preview.existing("2026-10-07T10:00:00"), Some("Reception"));
    assert_eq!(preview.existing("2026-10-09T17:00:00"), None);
    shoots::merge(&c, morning, evening).unwrap();
    let resplit = shoots::split(&c, evening, b).unwrap();
    assert_eq!(
        collections::list(&c).unwrap().groups[&resplit].1,
        [b, d].into()
    );
    shoots::merge(&c, resplit, evening).unwrap();
    let g = photo(&c, 7, "2026-10-07T09:40:00");
    shoots::group(&c, &[g]).unwrap();
    assert_eq!(
        collections::list(&c).unwrap().groups[&evening].1,
        [a, b, d, e, g].into()
    );
}

#[test]
fn missing_or_substituted_library_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let c = Catalog::open_in_memory().unwrap();
    let mut prefs = Organization {
        managed: true,
        group: false,
        root: tmp.path().into(),
    };
    assert_eq!(Organization::load(&c).unwrap(), Organization::default());
    assert!(prefs
        .plan(&c, ImportOptions::default(), &[tmp.path().into()])
        .is_err());
    for managed in [true, false] {
        for group in [true, false] {
            prefs.managed = managed;
            prefs.group = group;
            prefs.save(&c).unwrap();
            assert_eq!(Organization::load(&c).unwrap(), prefs);
        }
    }
    prefs.managed = true;
    let home = tmp.path().join("Spiteroom");
    fs::rename(&home, tmp.path().join("disconnected")).unwrap();
    assert!(prefs.save(&c).is_err());
    assert!(!home.exists());
    fs::create_dir(&home).unwrap();
    fs::write(home.join(".library-id"), "another drive").unwrap();
    assert!(prefs.save(&c).is_err());
    assert!(!prefs.destination().exists());
}

#[test]
fn card_discovery_is_independent_of_camera_layout() {
    let card = tempfile::tempdir().unwrap();
    let c = Catalog::open_in_memory().unwrap();
    let originals = [
        "DCIM/100MSDCF/DSC00001.ARW",
        "DCIM/10160613/DSC00001.ARW",
        "DCIM/102BIRDS/renamed.NeF",
        "different camera/stills/day/001/DSC00001.aRw",
        "root.dng",
    ];
    for name in originals {
        let path = card.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"discovery only").unwrap();
    }
    fs::write(card.path().join("DCIM/100MSDCF/DSC00001.XMP"), b"sidecar").unwrap();
    let scan = |recursive| {
        rpe_catalog::scan_dir(&c, card.path(), recursive)
            .unwrap()
            .into_iter()
            .map(|entry| entry.path)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        scan(true),
        originals.map(|name| card.path().join(name)).into()
    );
    assert_eq!(scan(false), [card.path().join("root.dng")].into());
}

#[test]
fn referenced_original_can_be_verified_through_a_different_local_provider() {
    use rpe_catalog::organization::locations::{resolve, Location, Locator};
    struct Substitute(std::path::PathBuf);
    impl Locator for Substitute {
        fn locate(&self, location: &Location) -> std::io::Result<Option<std::path::PathBuf>> {
            assert!(matches!(location, Location::Referenced(_)));
            Ok(Some(self.0.clone()))
        }
    }
    let c = Catalog::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("under_another_name.ARW");
    let id = c
        .insert_asset(&NewAsset {
            path: "card/a.ARW".into(),
            filename: "a.ARW".into(),
            content_hash: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            file_size: 3,
            captured_at: None,
            metadata: serde_json::from_str(crate::common::V0_METADATA_JSON).unwrap(),
            develop: Default::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    let source = Substitute(file.clone());
    fs::write(&file, b"abc").unwrap();
    assert_eq!(resolve(&c, id, &source).unwrap(), Some(file.clone()));
    fs::write(&file, b"xyz").unwrap();
    assert!(resolve(&c, id, &source).is_err());
    assert_eq!(
        c.get(id).unwrap().unwrap().path,
        std::path::Path::new("card/a.ARW")
    );
}

#[test]
fn verified_copy_deduplicates_cards_and_preserves_source() {
    let Some(samples) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    let library = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let c = Catalog::open(library.path().join("test.rpedb")).unwrap();
    let prefs = Organization {
        managed: true,
        group: true,
        root: library.path().into(),
    };
    for n in 1..=2 {
        let root = card.path().join(format!("card{n}"));
        let source = root.join(if n == 1 {
            "DCIM/100MSDCF/DSC00001.ARW"
        } else {
            "Stills/new naming/2020-01-01/other.aRw"
        });
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::copy(&samples[0], &source).unwrap();
        fs::write(source.with_extension("XMP"), b"camera edits").unwrap();
        let scan = rpe_catalog::scan_dir(&c, &root, true).unwrap();
        assert_eq!(scan.len(), 1);
        let paths = [scan[0].path.clone()];
        let plan = prefs.plan(&c, ImportOptions::default(), &[root]).unwrap();
        let queue = Mutex::new(Vec::new());
        probe_files(&paths, &plan, &AtomicBool::new(false), &|p| {
            queue.lock().unwrap().push(p)
        });
        let mut report = ImportReport::default();
        for p in queue.into_inner().unwrap() {
            insert_probed(&c, p, None, &mut report).unwrap();
        }
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.copied, usize::from(n == 1));
        let all = c.all_assets().unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].path.starts_with(prefs.destination()));
        assert_eq!(
            fs::read(all[0].path.with_extension("XMP")).unwrap(),
            b"camera edits"
        );
        assert_eq!(
            fs::read(source.with_extension("XMP")).unwrap(),
            b"camera edits"
        );
        let moved = library.path().join("mounted_elsewhere");
        fs::create_dir_all(&moved).unwrap();
        let home = library.path().join("Spiteroom");
        fs::rename(&home, moved.join("Spiteroom")).unwrap();
        let found = rpe_catalog::organization::resolve_at(&c, all[0].id, &moved)
            .unwrap()
            .unwrap();
        assert!(found.is_file());
        if n == 1 {
            fs::write(&found, b"another photo").unwrap();
            assert!(rpe_catalog::organization::resolve_at(&c, all[0].id, &moved).is_err());
            fs::copy(&source, &found).unwrap();
            let report = rpe_catalog::relink::relink(&c, &moved).unwrap();
            assert_eq!(report.relinked.len(), 1);
            assert_eq!(Organization::load(&c).unwrap().root, moved);
            assert_eq!(
                rpe_catalog::organization::resolve_at(&c, all[0].id, &moved)
                    .unwrap()
                    .unwrap(),
                found
            );
        }
        assert!(rpe_catalog::organization::resolve_at(&c, all[0].id, card.path()).is_err());
        fs::rename(moved.join("Spiteroom"), &home).unwrap();
        if n == 1 {
            assert_eq!(
                rpe_catalog::relink::relink(&c, library.path())
                    .unwrap()
                    .relinked
                    .len(),
                1
            );
            assert_eq!(Organization::load(&c).unwrap(), prefs);
        }
        assert_eq!(fs::read(&source).unwrap(), fs::read(&all[0].path).unwrap());
        assert_eq!(collections::list(&c).unwrap().shoots.len(), 1);
        if n == 2 {
            let req = rpe_catalog::rename::Request::with_stem(&all[0].path, "renamed").unwrap();
            let outcome =
                rpe_catalog::rename::rename(&c, &[req], Default::default(), &mut |_| true).unwrap();
            assert_eq!(outcome.renamed.len(), 1);
            let resolved = rpe_catalog::organization::resolve_at(&c, all[0].id, library.path())
                .unwrap()
                .unwrap();
            assert_eq!(resolved, all[0].path.with_file_name("renamed.ARW"));
            assert!(resolved.exists());
        }
    }
}

#[test]
fn gap_clustering_handles_unordered_cards_midnight_and_offsets() {
    let c = Catalog::open_in_memory().unwrap();
    let a = photo(&c, 1, "2026-07-11T23:40:00-07:00");
    let b = photo(&c, 2, "2026-07-12T05:00:00-04:00");
    let bridge = photo(&c, 3, "2026-07-12T00:40:00-07:00");
    let d = photo(&c, 4, "2026-07-12T12:00:00-04:00");
    let e = photo(&c, 5, "2026-07-12T12:30:00+03:00");
    shoots::group(&c, &[b, d, a, e]).unwrap();
    assert_eq!(collections::list(&c).unwrap().shoots.len(), 3);
    shoots::group(&c, &[bridge]).unwrap();
    let sets = collections::list(&c).unwrap();
    assert_eq!(sets.shoots.len(), 2);
    assert!(sets
        .groups
        .values()
        .any(|(_, s)| *s == [a, b, bridge, e].into()));
    let x = photo(&c, 6, "2026-11-01T23:55:00");
    let y = photo(&c, 7, "2026-11-02T00:02:00");
    shoots::group(&c, &[y, x]).unwrap();
    let shoot = collections::list(&c)
        .unwrap()
        .groups
        .into_iter()
        .find(|(_, (_, s))| s.contains(&x))
        .unwrap();
    assert!(shoot.1 .1.contains(&y));
    shoots::split(&c, shoot.0, y).unwrap();
}

#[test]
fn preview_gap_override_and_late_frames_respect_explicit_split() {
    let c = Catalog::open_in_memory().unwrap();
    let a = photo(&c, 1, "2026-05-01T12:00:00");
    let b = photo(&c, 2, "2026-05-01T13:00:00");
    shoots::group(&c, &[a]).unwrap();
    let preview = shoots::Preview::load(&c).unwrap();
    assert!(preview.nearest("2026-05-01T13:00:00", 45).is_none());
    assert!(preview.nearest("2026-05-01T13:00:00", 60).is_some());
    shoots::group(&c, &[b]).unwrap();
    let id = *collections::list(&c).unwrap().shoots.first().unwrap();
    shoots::split(&c, id, b).unwrap();
    let before = "2026-05-01T12:59:59";
    let x = photo(&c, 3, before);
    let sets = collections::list(&c).unwrap();
    assert_eq!(
        shoots::Preview::load(&c).unwrap().existing(before),
        Some(sets.groups[&id].0.as_str())
    );
    shoots::group(&c, &[x]).unwrap();
    assert!(collections::list(&c).unwrap().groups[&id].1.contains(&x));
}

#[test]
fn imported_titles_require_matching_final_membership() {
    let c = Catalog::open_in_memory().unwrap();
    let a = photo(&c, 1, "2026-05-01T12:00:00");
    let b = photo(&c, 2, "2026-05-01T13:00:00");
    shoots::group(&c, &[a, b]).unwrap();
    assert!(shoots::name_imported(&c, &[("Wrong".into(), None, vec![a])]).is_err());
    shoots::name_imported(&c, &[("Birds".into(), None, vec![a, b])]).unwrap();
    assert_eq!(
        shoots::Preview::load(&c)
            .unwrap()
            .existing("2026-05-01T12:01:00"),
        Some("Birds")
    );
    let x = photo(&c, 3, "2026-05-01T12:03:00");
    shoots::group(&c, &[x]).unwrap();
    assert!(shoots::name_imported(&c, &[("New".into(), Some("Old".into()), vec![x])]).is_err());
    shoots::name_imported(&c, &[("Birding".into(), Some("Birds".into()), vec![x])]).unwrap();
    assert_eq!(
        shoots::Preview::load(&c)
            .unwrap()
            .existing("2026-05-01T12:01:00"),
        Some("Birding")
    );
}

#[test]
fn automatic_titles_only_add_times_for_shared_days() {
    let c = Catalog::open_in_memory().unwrap();
    let a = photo(&c, 1, "2026-07-11T19:31:00");
    let b = photo(&c, 2, "2026-07-11T08:00:00");
    let d = photo(&c, 3, "2026-07-12T08:00:00");
    shoots::group(&c, &[a]).unwrap();
    let groups = collections::list(&c).unwrap();
    let id = *groups.shoots.first().unwrap();
    assert_eq!(groups.groups[&id].0, "Jul 11, 2026");
    shoots::group(&c, &[b, d]).unwrap();
    let groups = collections::list(&c).unwrap();
    assert_eq!(groups.groups[&id].0, "Jul 11, 2026 · 7:31 PM");
    assert!(groups.groups.values().any(|(n, _)| n == "Jul 12, 2026"));
    collections::rename(&c, id, "Evening walk").unwrap();
    let e = photo(&c, 4, "2026-07-11T18:50:00");
    shoots::group(&c, &[e]).unwrap();
    assert_eq!(collections::list(&c).unwrap().groups[&id].0, "Evening walk");
}

#[test]
fn manual_shoot_import_survives_reopen_and_reversed_file_order() {
    let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW", "DSC08132.ARW"])
    else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("manual.rpedb");
    let c = Catalog::open(&db).unwrap();
    let prefs = Organization {
        group: true,
        ..Default::default()
    };
    prefs.save_defaults(&c, 185).unwrap();
    let mut plan = prefs.plan(&c, ImportOptions::default(), &[]).unwrap();
    let run = c.begin_import(None).unwrap();
    for path in &paths {
        plan.set_manual_shoot(
            path.clone(),
            shoots::Manual {
                first: 4,
                cut: Some(10),
                existing: None,
                title: "Studio".into(),
            },
        );
    }
    let queue = Mutex::new(Vec::new());
    probe_files(&paths, &plan, &AtomicBool::new(false), &|p| {
        queue.lock().unwrap().push(p)
    });
    let mut files = queue.into_inner().unwrap();
    files.sort_by(|a, b| b.path.cmp(&a.path));
    let mut report = ImportReport::default();
    for (n, p) in files.into_iter().enumerate() {
        insert_probed(&c, p, Some(run), &mut report).unwrap();
        let groups = collections::list(&c).unwrap();
        assert_eq!(groups.shoots.len(), 1);
        let (title, members) = groups.groups.values().next().unwrap();
        assert_eq!(title, "Studio");
        assert_eq!(members.len(), n + 1);
    }
    drop(c);
    let c = Catalog::open(&db).unwrap();
    assert_eq!(Organization::load_gap(&c).unwrap(), 185);
    assert_eq!(
        collections::list(&c)
            .unwrap()
            .groups
            .values()
            .next()
            .unwrap()
            .1
            .len(),
        2
    );
}
