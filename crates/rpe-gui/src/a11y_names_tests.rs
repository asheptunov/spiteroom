//! #527: AccessKit names and states, asserted on the tree a screen reader sees.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};

fn unnamed(h: &App) -> Vec<String> {
    h.query_all(egui_kittest::kittest::By::new().predicate(|n| {
        matches!(
            n.role(),
            Role::Button | Role::Slider | Role::CheckBox | Role::ComboBox | Role::Switch
        ) && n.label().is_none_or(|l| l.trim().is_empty())
            && n.value().is_none_or(|v| v.trim().is_empty())
    }))
    .map(|n| {
        let node = n.accesskit_node();
        format!("{:?} at {:?}", node.role(), node.bounding_box())
    })
    .collect()
}

#[test]
fn every_control_in_the_library_and_editor_has_a_name() {
    let mut missing = Vec::new();
    for preview in UIS {
        let (mut app, _) = app_with_photos(2);
        app.session.enter_module(Module::Library);
        let h = launch(app, preview);
        missing.extend(
            unnamed(&h)
                .into_iter()
                .map(|n| format!("{} library: {n}", name(preview))),
        );
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        missing.extend(
            unnamed(&h)
                .into_iter()
                .map(|n| format!("{} editor: {n}", name(preview))),
        );
    }
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn thumbnails_name_their_color_label_rating_and_flag() {
    for preview in UIS {
        let (mut app, ids) = app_with_photos(2);
        app.set_label(ids[0], ColorLabel::Red);
        app.set_rating(ids[0], 3);
        app.set_flag(ids[0], Flag::Reject);
        app.session.enter_module(Module::Library);
        let h = launch(app, preview);
        assert!(
            h.query_all_by_label_contains("Red label, 3 stars, rejected")
                .next()
                .is_some(),
            "{}",
            name(preview)
        );
    }
}

#[test]
fn unavailable_actions_are_exposed_as_disabled() {
    let (mut app, _) = app_with_photos(2);
    app.session.enter_module(Module::Library);
    let h = launch(app, true);
    for label in ["Undo", "Redo"] {
        let node = h.get_by_role_and_label(Role::Button, label);
        assert!(node.accesskit_node().is_disabled(), "{label}");
    }
}
