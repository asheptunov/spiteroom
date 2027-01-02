use super::*;
use rpe_core::{CombineOp, Mask, MaskComponent};

#[test]
fn recompute_once_per_kind_and_preserve_component_adjustments() {
    let subject = MaskGeometry::raster_from_coverage_with_source(
        2,
        1,
        &[1., 0.],
        Some(RasterSource::Subject),
    );
    let mut mask = Mask::from_geometry(subject.clone());
    mask.components
        .push(MaskComponent::with_op(subject, CombineOp::Subtract));
    mask.components[1].invert = true;
    mask.adjustments.exposure = 0.5;
    let mut destination = DevelopSettings {
        masks: vec![mask],
        ..Default::default()
    };
    let replacement = MaskGeometry::raster_from_coverage_with_source(
        2,
        1,
        &[0., 1.],
        Some(RasterSource::Subject),
    );
    let mut count = 0;
    rebuild(&mut destination, |input, kind| {
        assert!(input.masks.is_empty());
        assert_eq!(kind, AiTarget::Subject);
        count += 1;
        Ok(replacement.clone())
    })
    .unwrap();
    assert_eq!(count, 1);
    let mask = &destination.masks[0];
    assert_eq!(mask.adjustments.exposure, 0.5);
    assert_eq!(mask.components[0].geometry, replacement);
    assert_eq!(mask.components[1].geometry, replacement);
    assert_eq!(mask.components[1].op, CombineOp::Subtract);
    assert!(mask.components[1].invert);
    assert_eq!(
        mask.components[1].anchor,
        Some(destination.crop.unwrap_or_default())
    );
}

#[test]
fn stale_destination_rolls_back_the_entire_prepared_batch() {
    let (app, ids) = crate::smoke_helpers::app_with_photos(2);
    let catalog = &app.session.catalog;
    let first = catalog.develop_paste_target(ids[0]).unwrap();
    let second = catalog.develop_paste_target(ids[1]).unwrap();
    let original = first.before.clone();
    let mut changed = second.before.clone();
    changed.exposure += 1.;
    // An edit followed by an equivalent undo still invalidates the job.
    catalog
        .commit_develop(second.version, &changed, crate::DevelopAction::Auto)
        .unwrap();
    catalog
        .commit_develop(second.version, &second.before, crate::DevelopAction::Undo)
        .unwrap();

    let mut proposed = original.clone();
    proposed.exposure += 0.5;
    let mut other = second.before.clone();
    other.exposure -= 0.5;
    assert!(matches!(
        catalog.commit_prepared_develop_paste(&[(first, proposed), (second, other)]),
        Err(rpe_catalog::CatalogError::DevelopPasteChanged)
    ));
    assert_eq!(
        catalog.active_develop_version(ids[0]).unwrap().develop,
        original
    );
}

#[test]
fn prepared_single_and_multi_photo_pastes_undo_together() {
    for count in [1, 2] {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
        app.session.set_active(ids[0]);
        app.session.enter_module(crate::Module::Develop);
        app.sync_working();
        let owner = CatalogOwner::read(&app).unwrap();
        let batch = ids
            .iter()
            .take(count)
            .map(|&id| {
                let target = app.session.catalog.develop_paste_target(id).unwrap();
                let mut next = target.before.clone();
                next.exposure = 0.75;
                Destination {
                    edit: (target, next),
                    original: None,
                }
            })
            .collect();
        assert_eq!(apply(&mut app, &owner, true, batch), Ok(count));
        assert_eq!(app.develop.working().exposure, 0.75);
        app.undo();
        assert_eq!(app.develop.working().exposure, 0.);
        for id in ids.iter().take(count) {
            assert_eq!(
                app.session
                    .catalog
                    .active_develop_version(*id)
                    .unwrap()
                    .develop
                    .exposure,
                0.
            );
        }
        app.redo();
        for id in ids.iter().take(count) {
            assert_eq!(
                app.session
                    .catalog
                    .active_develop_version(*id)
                    .unwrap()
                    .develop
                    .exposure,
                0.75
            );
        }
    }
}

#[test]
fn prepared_paste_refuses_a_different_catalog() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(1);
    let (other, other_ids) = crate::smoke_helpers::app_with_photos(1);
    assert_eq!(ids[0], other_ids[0]);
    let owner = CatalogOwner::read(&other).unwrap();
    let target = app.session.catalog.develop_paste_target(ids[0]).unwrap();
    let mut next = target.before.clone();
    next.exposure = 1.;
    let batch = vec![Destination {
        edit: (target, next),
        original: None,
    }];
    assert!(apply(&mut app, &owner, false, batch).is_err());
    assert_eq!(
        app.session
            .catalog
            .active_develop_version(ids[0])
            .unwrap()
            .develop
            .exposure,
        0.
    );
}

#[test]
fn cross_photo_paste_dispatch_never_copies_the_source_raster_when_original_is_unavailable() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
    let before = app.asset(ids[1]).unwrap().develop.clone();
    let from = DevelopSettings {
        masks: vec![Mask::from_geometry(
            MaskGeometry::raster_from_coverage_with_source(
                2,
                1,
                &[1., 0.],
                Some(RasterSource::Subject),
            ),
        )],
        ..Default::default()
    };
    let ctx = Context::default();
    let origin = Source::from_asset(app.asset(ids[0]).unwrap());
    let recipe = Recipe {
        source: Arc::new(from),
        selected: 1
            << LABELS
                .iter()
                .position(|&s| s == "Masks and local edits")
                .unwrap(),
    };
    assert!(!requires_recompute(&app, &recipe, Some(&origin), &[ids[0]]));
    ctx.data_mut(|data| {
        data.insert_temp(super::super::key().with("source"), origin);
        data.insert_temp(super::super::key(), recipe);
    });
    super::super::run(&mut app, &ctx, ids[1], false);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while app.ai_paste.0.is_some() {
        let _ = ctx.run_ui(Default::default(), |_| pump(&mut app, &ctx));
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(app.asset(ids[1]).unwrap().develop, before);
    assert_eq!(
        app.session
            .catalog
            .active_develop_version(ids[1])
            .unwrap()
            .develop,
        before
    );
}

#[test]
fn cancelled_preparation_never_applies_a_ready_result() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(1);
    let target = app.session.catalog.develop_paste_target(ids[0]).unwrap();
    let before = target.before.clone();
    let mut prepared = before.clone();
    prepared.exposure += 1.;
    let (send, result) = mpsc::channel();
    send.send(Ok(vec![Destination {
        edit: (target, prepared),
        original: None,
    }]))
    .unwrap();
    app.ai_paste.0 = Some(Pending {
        owner: CatalogOwner::read(&app).unwrap(),
        from_develop: false,
        result,
        cancel: Arc::new(AtomicBool::new(true)),
    });
    let ctx = Context::default();
    let _ = ctx.run_ui(Default::default(), |_| pump(&mut app, &ctx));
    assert_eq!(
        app.session
            .catalog
            .active_develop_version(ids[0])
            .unwrap()
            .develop,
        before
    );
    assert_eq!(app.status, "AI mask paste cancelled.");
}
