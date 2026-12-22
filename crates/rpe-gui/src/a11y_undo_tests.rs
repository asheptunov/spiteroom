//! #527: undo boundaries in both interfaces, compared on actual develop state.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos, brush_strokes};
use egui::{pos2, Key, Modifiers};
use rpe_core::DevelopSettings;

fn state(h: &App) -> DevelopSettings {
    h.state().develop.working().clone()
}

fn saved(h: &App, id: AssetId) -> DevelopSettings {
    h.state().session.catalog.get(id).unwrap().unwrap().develop
}

/// Assert one edit is exactly one undo step, by state, then leave it applied.
fn one_step(h: &mut App, before: &DevelopSettings, what: &str) -> DevelopSettings {
    let after = state(h);
    assert_ne!(&after, before, "{what}: the gesture changed nothing");
    undo(h);
    assert_eq!(&state(h), before, "{what}: one undo must restore it");
    redo(h);
    assert_eq!(state(h), after, "{what}: redo must reapply it");
    after
}

#[test]
fn a_settled_slider_drag_is_one_step_and_a_new_edit_drops_redo() {
    for preview in UIS {
        let (app, id) = app_in_develop();
        let mut h = launch(app, preview);
        open_adjust(&mut h, preview);
        let start = state(&h);
        drag_named_slider(&mut h, "Exposure");
        let exposed = one_step(&mut h, &start, name(preview));
        assert_eq!(saved(&h, id), exposed, "{}", name(preview));
        drag_named_slider(&mut h, "Contrast");
        let both = one_step(&mut h, &exposed, name(preview));
        undo(&mut h);
        undo(&mut h);
        assert_eq!(state(&h), start, "{}", name(preview));
        redo(&mut h);
        redo(&mut h);
        assert_eq!(state(&h), both, "{}", name(preview));
        undo(&mut h);
        drag_named_slider(&mut h, "Shadows");
        let branched = state(&h);
        redo(&mut h);
        assert_eq!(state(&h), branched, "{}: redo survived", name(preview));
        undo(&mut h);
        assert_eq!(state(&h), exposed, "{}", name(preview));
    }
}

#[test]
fn rotation_is_one_step() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        let start = state(&h);
        press_with(&mut h, Key::CloseBracket, Modifiers::COMMAND);
        one_step(&mut h, &start, name(preview));
    }
}

#[test]
fn a_crop_drag_is_one_step_while_the_mode_is_open_and_after_it_closes() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        let start = state(&h);
        press(&mut h, Key::R);
        assert!(h.state().crop_edit().is_some(), "{}", name(preview));
        // The synthetic photo has no preview to hit-test, so drive the same
        // settled change the overlay writes.
        h.state_mut().develop.working_mut().crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.7,
            height: 0.7,
            ..Crop::default()
        });
        h.state_mut().commit_edit();
        let cropped = one_step(&mut h, &start, name(preview));
        assert!(
            h.state().crop_edit().is_some(),
            "{}: undo closed crop",
            name(preview)
        );
        press(&mut h, Key::Enter);
        assert!(h.state().crop_edit().is_none(), "{}", name(preview));
        assert_eq!(state(&h), cropped, "{}", name(preview));
        undo(&mut h);
        assert_eq!(state(&h), start, "{}", name(preview));
    }
}

#[test]
fn a_brush_stroke_and_each_mask_component_are_one_step_each() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        let start = state(&h);
        press(&mut h, Key::M);
        h.state_mut().add_brush_mask();
        h.state_mut().commit_edit();
        let masked = one_step(&mut h, &start, name(preview));

        let photo = egui::Rect::from_min_size(pos2(0., 0.), egui::vec2(100., 100.));
        h.state_mut().brush_begin(photo, pos2(30., 50.));
        h.state_mut().brush_extend(photo, pos2(40., 50.));
        h.state_mut().brush_extend(photo, pos2(50., 50.));
        h.state_mut().commit_edit();
        let painted = one_step(&mut h, &masked, name(preview));
        assert_eq!(brush_strokes(h.state(), 0).len(), 1, "{}", name(preview));

        h.state_mut()
            .add_component(
                MaskGeometry::Linear {
                    start: [0.2, 0.2],
                    end: [0.8, 0.8],
                },
                CombineOp::Subtract,
            );
        h.state_mut().commit_edit();
        let composed = one_step(&mut h, &painted, name(preview));
        assert_eq!(composed.masks[0].components.len(), 2, "{}", name(preview));
        undo(&mut h);
        undo(&mut h);
        assert_eq!(state(&h), masked, "{}", name(preview));
    }
}

#[test]
fn undo_never_crosses_a_photo_switch() {
    for preview in UIS {
        let (app, ids) = app_with_photos(2);
        let mut h = launch(app, preview);
        open_adjust(&mut h, preview);
        drag_named_slider(&mut h, "Exposure");
        let first = state(&h);
        press(&mut h, Key::ArrowRight);
        assert_eq!(h.state().session.active_id(), Some(ids[1]));
        undo(&mut h);
        assert_eq!(state(&h), DevelopSettings::default(), "{}", name(preview));
        assert_eq!(saved(&h, ids[0]), first, "{}", name(preview));
        press(&mut h, Key::ArrowLeft);
        assert_eq!(state(&h), first, "{}", name(preview));
        undo(&mut h);
        assert_eq!(state(&h), first, "{}: history is per visit", name(preview));
    }
}

#[test]
fn undo_never_crosses_a_version_switch() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        drag_named_slider(&mut h, "Exposure");
        let primary = h.state().develop.working_version.unwrap();
        let first = state(&h);
        h.state_mut().create_version();
        settle(&mut h);
        let second = h.state().develop.working_version.unwrap();
        assert_ne!(primary, second);
        undo(&mut h);
        assert_eq!(state(&h), first, "{}", name(preview));
        drag_named_slider(&mut h, "Contrast");
        let alternative = state(&h);
        h.state_mut().select_version(primary);
        settle(&mut h);
        undo(&mut h);
        assert_eq!(state(&h), first, "{}", name(preview));
        h.state_mut().select_version(second);
        settle(&mut h);
        assert_eq!(state(&h), alternative, "{}", name(preview));
    }
}

#[test]
fn a_wandering_slider_drag_is_still_one_step() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        let start = state(&h);
        let rail = slider_rect(&h, "Exposure");
        let y = rail.center().y;
        let at = |t: f32| pos2(rail.left() + rail.width() * t, y);
        drag(&mut h, &[at(0.5), at(0.8), at(0.2), at(0.7)]);
        one_step(&mut h, &start, name(preview));
    }
}
