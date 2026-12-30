//! #603: what a screen reader hears, and whether the focused control and every
//! dialog button can be seen.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use egui::accesskit::Role;
use egui::{vec2, Key};
use egui_kittest::kittest::{NodeT, Queryable};

#[test]
fn sliders_are_read_with_the_number_and_sign_on_screen() {
    for preview in UIS {
        for (exposure, spoken) in [(-0.65, "-0.65"), (0.15, "+0.15"), (0., "0")] {
            let mut h = launch(app_in_develop().0, preview);
            open_adjust(&mut h, preview);
            h.state_mut().develop.working_mut().exposure = exposure;
            settle(&mut h);
            let slider = h.get_by_role_and_label(Role::Slider, "Exposure");
            let value = slider.accesskit_node().value().unwrap_or_default();
            let value = value.replace('\u{2212}', "-");
            let value = if exposure == 0. {
                value.trim_end_matches('0').trim_end_matches('.').len()
            } else {
                assert_eq!(value, spoken, "{}", name(preview));
                0
            };
            assert!(value <= 1, "{}", name(preview));
        }
    }
}

#[test]
fn every_slider_has_a_spoken_value() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        h.state_mut().open_settings_overlay();
        settle(&mut h);
        for slider in h.query_all_by_role(Role::Slider) {
            let node = slider.accesskit_node();
            assert!(node.value().is_some(), "{:?}", node.label());
        }
    }
}

#[test]
fn photos_are_items_with_a_selected_state_and_no_symbols() {
    for preview in UIS {
        let (mut app, ids) = app_with_photos(2);
        app.set_rating(ids[0], 3);
        app.set_flag(ids[0], Flag::Pick);
        app.set_flag(ids[1], Flag::Reject);
        app.session.enter_module(Module::Library);
        app.session.select([ids[0]]);
        let h = launch(app, preview);
        let photo = |words: &str| {
            let tile = h
                .query_all_by_role(Role::ListBoxOption)
                .find(|n| {
                    n.accesskit_node()
                        .label()
                        .unwrap_or_default()
                        .contains(words)
                })
                .unwrap_or_else(|| panic!("{}: no photo {words}", name(preview)));
            let node = tile.accesskit_node();
            assert!(node.toggled().is_none());
            let label = node.label().unwrap_or_default();
            assert!(!label.contains(['✔', '✖', '★', '☆', '·']), "{label}");
            node.is_selected()
        };
        assert_eq!(photo("3 stars, picked"), Some(true), "{}", name(preview));
        assert_eq!(photo("rejected"), Some(false), "{}", name(preview));
    }
}

/// Tab through the whole Develop screen at a small size.
#[test]
fn tab_scrolls_to_the_control_it_focuses() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        h.set_size(vec2(1000., 600.));
        settle(&mut h);
        open_adjust(&mut h, preview);
        focus(&mut h, Role::Slider, "Exposure");
        let mut below = 0;
        for _ in 0..40 {
            press(&mut h, Key::Tab);
            let Some(id) = h.ctx.memory(|m| m.focused()) else {
                continue;
            };
            let Some(control) = h.ctx.read_response(id) else {
                continue;
            };
            let seen = control.interact_rect.intersect(h.ctx.content_rect());
            assert!(
                seen.height() >= control.rect.height().min(24.) * 0.8,
                "{}: {:?} shows only {seen:?}",
                name(preview),
                control.rect
            );
            below += 1;
        }
        assert!(below > 20, "{}: {below} controls", name(preview));
    }
}

#[test]
fn clicking_a_partly_hidden_slider_does_not_scroll_it_away() {
    let mut h = launch(app_in_develop().0, false);
    focus(&mut h, Role::Slider, "Exposure");
    let id = h.ctx.memory(|m| m.focused()).unwrap();
    h.ctx.memory_mut(|m| m.surrender_focus(id));
    let slider = |h: &App| h.ctx.read_response(id).unwrap();
    let cut = (500..1400).step_by(4).rev().any(|height| {
        h.set_size(vec2(1000., height as f32));
        settle(&mut h);
        let shown = slider(&h).interact_rect.height();
        shown > 4. && shown < slider(&h).rect.height() - 4.
    });
    assert!(cut, "no window height cuts the slider");
    let before = slider(&h).rect;
    let at = slider(&h).interact_rect.center();
    click_at(&mut h, at);
    assert_eq!(slider(&h).rect, before);
}

#[test]
fn header_tabs_show_keyboard_focus() {
    let (app, _) = app_with_photos(1);
    let mut h = launch(app, false);
    for label in ["Library", "Develop"] {
        let rect = h.get_by_role_and_label(Role::Button, label).rect();
        focus(&mut h, Role::Button, label);
        let outlined = h.output().shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r)
                if r.rect.distance_to_pos(rect.center()) == 0.
                    && (r.rect.size() - rect.size()).length() < 4.
                    && r.stroke.width >= 2.)
        });
        assert!(outlined, "{label}");
    }
}

#[test]
fn settings_and_export_fit_the_smallest_window() {
    for preview in UIS {
        for tab in [
            SettingsTab::Interface,
            SettingsTab::Performance,
            SettingsTab::Catalog,
            SettingsTab::Keybindings,
            SettingsTab::Updates,
            SettingsTab::Support,
            SettingsTab::Agents,
        ] {
            let mut h = launch(app_in_develop().0, preview);
            h.set_size(crate::MIN_WINDOW.into());
            h.state_mut().open_settings_overlay();
            h.state_mut().overlays.settings.as_mut().unwrap().tab = tab;
            settle(&mut h);
            for label in ["Done", "Cancel"] {
                visible(
                    &h,
                    label,
                    &format!("{} settings {}", name(preview), tab as u8),
                );
            }
        }
        let (app, id) = app_in_develop();
        let mut h = launch(app, preview);
        h.set_size(crate::MIN_WINDOW.into());
        h.state_mut().open_export_dialog_for(vec![id]);
        settle(&mut h);
        for label in ["Export…", "Cancel", "Close export"] {
            visible(&h, label, &format!("{} export", name(preview)));
        }
    }
}

fn visible(h: &App, label: &str, place: &str) {
    let window = h.ctx.content_rect();
    let shown = h
        .query_all_by_role_and_label(Role::Button, label)
        .any(|n| window.contains_rect(n.rect()));
    assert!(shown, "{place}: {label} is outside the window");
}
