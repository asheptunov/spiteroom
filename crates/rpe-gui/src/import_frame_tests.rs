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

/// Exercise the real Gallery with input, a file-backed catalog and one new
/// result per frame. The clock stops at tessellation, before GPU submission.
#[test]
fn gallery_scroll_during_disk_import() {
    use egui::{pos2, vec2, Event, Id, MouseWheelUnit, TouchPhase};
    const SEED: u16 = 96;
    const FILES: u16 = 64;
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("test.rpedb")).unwrap();
    let batch = catalog.begin_import(Some(dir.path())).unwrap();
    let paths: Vec<_> = (0..SEED + FILES)
        .map(|i| {
            let path = dir.path().join(format!("frame-{i:04}.dng"));
            std::fs::write(
                &path,
                rpe_core::test_support::mosaic_dng(64, 64, &[1000 + i; 4096]),
            )
            .unwrap();
            path
        })
        .collect();
    let (send, stream) = mpsc::channel();
    for group in [&paths[..SEED as usize], &paths[SEED as usize..]] {
        rpe_catalog::probe_files(
            group,
            &ProbePlan::add(rpe_catalog::RollPolicy::Unpack),
            &AtomicBool::new(false),
            &|file| send.send(file).unwrap(),
        );
    }
    drop(send);
    let mut report = ImportReport::default();
    for file in stream.try_iter().take(SEED as usize) {
        rpe_catalog::insert_probed(&catalog, file, Some(batch), &mut report).unwrap();
    }
    let mut app = crate::RpeApp::new(catalog);
    app.settings_flow.settings.auto_check_updates = false;
    app.review.collections = false;
    let tile = Id::new(("photo tile", 0usize, app.assets.iter().nth(18).unwrap().id));
    let mut window = eframe::Frame::_new_kittest();
    let ctx = Context::default();
    crate::configure_egui(&ctx);
    crate::v2::enable(&ctx, true);
    let mut n = 0;
    let mut draw = |app: &mut crate::RpeApp, dy: f32| {
        n += 1;
        let mut events = vec![Event::PointerMoved(pos2(460., 400.))];
        if dy != 0. {
            events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                phase: TouchPhase::Move,
                delta: vec2(0., dy),
                modifiers: Default::default(),
            });
        }
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(1350., 920.))),
            time: Some(n as f64 / 60.),
            ..Default::default()
        };
        let start = Instant::now();
        let out = ctx.run_ui(input, |ui| app.ui(ui, &mut window));
        let ui_done = start.elapsed();
        let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
        assert!(!primitives.is_empty());
        (ui_done, start.elapsed())
    };
    for _ in 0..8 {
        draw(&mut app, 0.);
    }
    let top = || ctx.read_response(tile).unwrap().rect.top();
    let y = top();
    let (job, tx, _) = hand_driven_with_import(FILES as usize, Some(batch));
    app.import_flow.importer = job;
    app.import_flow
        .importer
        .offload(rpe_catalog::management::connect(app.session.catalog.path().unwrap()).unwrap());

    let mut times = vec![];
    for (i, file) in stream.into_iter().enumerate() {
        tx.send(file).unwrap();
        let (_, frame) = draw(&mut app, if i % 40 < 20 { -8. } else { 8. });
        if i == 12 {
            assert!(top() < y - 15., "Gallery did not scroll");
        }
        times.push(frame);
    }
    drop(tx);
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.import_flow.importer.is_busy() {
        assert!(Instant::now() < deadline, "Writer did not finish");
        draw(&mut app, 0.);
        std::thread::yield_now();
    }
    times.sort();
    eprintln!(
        "wheel through tessellation: median={:?} p95={:?} max={:?}",
        times[times.len() / 2],
        times[times.len() * 95 / 100],
        times.last().unwrap()
    );
    assert_eq!(app.assets.len(), (SEED + FILES) as usize);
    assert_eq!(
        app.session.catalog.count().unwrap(),
        u64::from(SEED + FILES)
    );
    assert!(app.session.catalog.check_deep().unwrap().is_clean());
}

#[test]
fn disk_import_commits_without_ui_and_reconciles_a_reload_before_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let card = dir.path().join("card");
    std::fs::create_dir(&card).unwrap();
    for n in 0..3 {
        std::fs::write(
            card.join(format!("{n}.dng")),
            rpe_core::test_support::mosaic_dng(64, 64, &[1250 + n; 4096]),
        )
        .unwrap();
    }
    let catalog = Catalog::open(dir.path().join("test.rpedb")).unwrap();
    let mut app = crate::RpeApp::new(catalog);
    let ov = crate::smoke_helpers::scanned_overlay(&mut app, &card);
    app.import_checked(&Context::default(), &ov);
    assert!(app.import_flow.importer.is_busy(), "{}", app.status);
    // The UI isn't pumping at all. Committed rows must already be visible
    // from its connection, and a reload before delivery must be idempotent.
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.session.catalog.count().unwrap() != 3 {
        assert!(Instant::now() < deadline, "No independent progress");
        thread::sleep(Duration::from_millis(2));
    }
    app.reload_assets();
    let first = app.assets.iter().next().unwrap().id;
    app.session.select_single(first);
    crate::smoke_helpers::pump_import_until_done(&mut app);
    assert_eq!(app.assets.len(), 3);
    assert_eq!(app.session.selection(), [first]);
    assert_eq!(app.imports[0].asset_count, 3);
}

#[test]
fn cancellation_keeps_committed_rows_and_invalid_import_fails_once() {
    for invalid in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dng");
        std::fs::write(
            &path,
            rpe_core::test_support::mosaic_dng(64, 64, &[1100; 4096]),
        )
        .unwrap();
        let catalog = Catalog::open(dir.path().join("test.rpedb")).unwrap();
        let id = if invalid {
            -1
        } else {
            catalog.begin_import(None).unwrap()
        };
        let (mut importer, tx, cancel) = hand_driven_with_import(2, Some(id));
        importer.offload(rpe_catalog::management::connect(catalog.path().unwrap()).unwrap());
        rpe_catalog::probe_files(
            &[path],
            &ProbePlan::add(rpe_catalog::RollPolicy::Unpack),
            &cancel,
            &|file| tx.send(file).unwrap(),
        );
        importer.cancel();
        assert!(cancel.load(Ordering::Relaxed));
        drop(tx);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline);
            if let Some(outcome) = importer.pump(&catalog).finished {
                match outcome {
                    ImportOutcome::Done { report, cancelled } => {
                        assert!(!invalid && cancelled);
                        assert_eq!(report.imported.len(), 1);
                        assert_eq!(report.not_started, 1);
                    }
                    ImportOutcome::Failed { report, .. } => {
                        assert!(invalid);
                        assert_eq!(report.failed.len(), 1);
                    }
                }
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(catalog.count().unwrap(), u64::from(!invalid));
        assert!(!importer.is_busy());
        assert!(importer.pump(&catalog).finished.is_none());
    }
}
