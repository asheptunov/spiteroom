use super::*;

#[test]
fn matched_import_backlog_preserves_rows_and_gallery_selection() {
    use crate::a11y_harness::launch;
    const FILES: u16 = 96;
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..FILES)
        .map(|n| {
            let path = dir.path().join(format!("photo-{n:03}.dng"));
            std::fs::write(
                &path,
                rpe_core::test_support::mosaic_dng(64, 64, &[2048 + n; 4096]),
            )
            .unwrap();
            path
        })
        .collect();
    let backlog = || {
        let (importer, tx, _) = hand_driven(FILES as usize);
        let plan = ProbePlan::add(rpe_catalog::RollPolicy::Unpack);
        rpe_catalog::probe_files(&paths, &plan, &AtomicBool::new(false), &|file| {
            tx.send(file).unwrap();
        });
        importer
    };

    let baseline = Catalog::open_in_memory().unwrap();
    let mut old = backlog();
    let first = old.pump_until(&baseline, || false);
    assert_eq!(first.newly_imported.len(), MAX_PER_PUMP);
    assert!(old.pump_until(&baseline, || false).finished.is_some());

    let sliced = Catalog::open_in_memory().unwrap();
    let mut new = backlog();
    let mut total = 0;
    loop {
        // Simulate the timing deadline after eight inserts independent of
        // processor load or the test machine's SQLite cache.
        let mut checks = 0;
        let batch = new.pump_until(&sliced, || {
            checks += 1;
            checks == 8
        });
        assert!(batch.newly_imported.len() <= 8);
        total += batch.newly_imported.len();
        if batch.finished.is_some() {
            break;
        }
    }
    assert_eq!(total, FILES as usize);
    assert_eq!(baseline.count().unwrap(), sliced.count().unwrap());

    let mut app = crate::RpeApp::new(Catalog::open_in_memory().unwrap());
    app.import_flow.importer = backlog();
    app.pump_import();
    let first = app.assets.iter().next().unwrap().id;
    app.session.select_single(first);
    let mut h = launch(app, true);
    for _ in 0..FILES + 2 {
        if !h.state().import_flow.importer.is_busy() {
            break;
        }
        h.step();
    }
    let app = h.state();
    assert!(!app.import_flow.importer.is_busy());
    assert_eq!(app.assets.len(), FILES as usize);
    assert_eq!(app.visible_asset_ids().len(), FILES as usize);
    assert_eq!(app.session.selection(), [first]);
    assert_eq!(app.session.catalog.count().unwrap(), u64::from(FILES));
}
