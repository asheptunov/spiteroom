use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{fake_asset, fake_asset_n, subject_target};
use egui_kittest::kittest::Queryable;
use rpe_core::RangeMask;
use subject_select::{hand_driven, SubjectMsg};

const NOTICE: &str = "This AI mask may be from another frame of the burst.";

fn sky(coverage: f32) -> MaskGeometry {
    let source = Some(RasterSource::Sky);
    MaskGeometry::raster_from_coverage_with_source(1, 1, &[coverage], source)
}

/// A photo that is frame `frame` of its file, with one mask on it.
fn app_with_mask(frame: u32, geometry: MaskGeometry) -> (RpeApp, AssetId) {
    let catalog = Catalog::open_in_memory().unwrap();
    let mut asset = fake_asset();
    asset.frame_index = frame;
    let id = catalog.insert_asset(&asset).unwrap();
    let mut app = RpeApp::new(catalog);
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.enter_mask_mode();
    app.add_geometry_mask(geometry);
    app.commit_edit();
    (app, id)
}

fn component(app: &RpeApp) -> &MaskComponent {
    &app.develop.working().masks[0].components[0]
}

fn finish(app: &mut RpeApp, id: AssetId, geometry: MaskGeometry) {
    let kind = SubjectTargetKind::Replace {
        mask: 0,
        component: 0,
    };
    let mut target = subject_target(id, kind);
    target.ai = AiTarget::Semantic(rpe_ai::SemanticTarget::Sky);
    let (selector, tx) = hand_driven(target);
    app.subject = selector;
    tx.send(SubjectMsg::Done(geometry)).unwrap();
    app.pump_subject_select();
}

#[test]
fn only_masks_that_may_be_from_another_frame_are_offered_an_update() {
    let none = MaskGeometry::raster_from_coverage(1, 1, &[1.]);
    for (frame, geometry, want) in [
        (0, sky(1.), None),
        (0, sky(1.).with_frame(0), None),
        (2, sky(1.), Some("Sky")),
        (2, sky(1.).with_frame(0), Some("Sky")),
        (2, sky(1.).with_frame(2), None),
        (1, none, Some("Subject")),
        (1, default_linear_geometry(), None),
    ] {
        let found = MaskComponent::new(geometry);
        assert_eq!(outdated(&found, frame).map(AiTarget::label), want);
    }
}

#[test]
fn both_interfaces_show_the_offer_until_the_mask_is_updated() {
    for new_ui in UIS {
        let (app, id) = app_with_mask(2, sky(0.));
        let mut h = launch(app, new_ui);
        if new_ui {
            click(&mut h, "Masks");
        }
        h.get_by_label(NOTICE);
        h.get_by_label("Update mask");
        finish(h.state_mut(), id, sky(1.).with_frame(2));
        settle(&mut h);
        assert!(h.query_by_label(NOTICE).is_none(), "{}", name(new_ui));
        assert!(h.query_by_label("Update mask").is_none());
    }
}

#[test]
fn an_update_changes_the_selection_alone_and_is_one_undo_step() {
    let (mut app, id) = app_with_mask(2, sky(0.));
    let mask = &mut app.develop.working_mut().masks[0];
    mask.adjustments.exposure = 1.5;
    mask.components[0].invert = true;
    mask.components[0].range = Some(RangeMask::default());
    app.stage_working(DevelopAction::Mask);
    app.commit_edit();
    let before = app.develop.working().masks.clone();

    let new = sky(1.).with_frame(2);
    finish(&mut app, id, new.clone());
    app.commit_edit();
    let mut want = before.clone();
    want[0].components[0].geometry = new;
    want[0].components[0].anchor = Some(Crop::default());
    assert_eq!(app.develop.working().masks, want);
    app.undo();
    assert_eq!(app.develop.working().masks, before);
    app.redo();
    assert_eq!(app.develop.working().masks, want);
    // Saved with the photo, so the offer does not come back.
    let saved = app.session.catalog.get(id).unwrap().unwrap();
    assert!(outdated(&saved.develop.masks[0].components[0], 2).is_none());
}

#[test]
fn an_update_does_not_look_through_the_mask_it_replaces() {
    let (mut app, _) = app_with_mask(2, sky(0.));
    app.add_geometry_mask(default_linear_geometry());
    let edit = app.develop.working();
    let replace = |mask| SubjectTargetKind::Replace { mask, component: 0 };
    assert_eq!(seen(edit, replace(0)).masks, edit.masks[1..]);
    assert_eq!(seen(edit, replace(9)).masks, edit.masks);
    for kind in [SubjectTargetKind::NewMask, SubjectTargetKind::AddToMask(0)] {
        assert_eq!(&seen(edit, kind), edit);
    }
}

#[test]
fn a_mask_that_changed_meanwhile_is_left_alone() {
    let (mut app, id) = app_with_mask(2, default_linear_geometry());
    finish(&mut app, id, sky(1.).with_frame(2));
    assert_eq!(component(&app).geometry, default_linear_geometry());
    assert!(app.status.contains("Nothing was updated"));

    let (mut app, id) = app_with_mask(2, sky(0.));
    app.delete_active_mask();
    finish(&mut app, id, sky(1.).with_frame(2));
    assert!(app.develop.working().masks.is_empty());

    // Another photo is open when it finishes.
    let (mut app, id) = app_with_mask(2, sky(0.));
    let other = app.session.catalog.insert_asset(&fake_asset_n(9)).unwrap();
    app.reload_assets();
    app.session.set_active(other);
    app.sync_working();
    finish(&mut app, id, sky(1.).with_frame(2));
    assert!(app.develop.working().masks.is_empty());
    assert!(app.status.contains("discarded"));
}
