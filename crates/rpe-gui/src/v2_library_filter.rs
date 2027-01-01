use super::*;

pub(super) fn subtitle(app: &RpeApp) -> String {
    use std::fmt::Write;
    let counts =
        crate::library_browse::photo_counts(&app.browse, &app.assets, app.session.selection());
    let unit = if counts.total == 1 { "photo" } else { "photos" };
    let mut text = if app.browse.cull_filter().is_active() {
        format!("{} of {} {unit}", counts.matching, counts.total)
    } else {
        format!("{} {unit}", counts.total)
    };
    if counts.selected > 0 {
        let _ = write!(text, " · {} selected", counts.selected);
    }
    text
}

fn toggle<T: PartialEq>(ui: &mut egui::Ui, value: &mut Option<T>, option: T, text: &str) {
    let on = value.as_ref() == Some(&option);
    if ui.selectable_label(on, text).clicked() {
        *value = (!on).then_some(option);
    }
}

fn filters(app: &mut RpeApp, ui: &mut egui::Ui) {
    let mut filter = app.browse.cull_filter().clone();
    let mut op = app.browse.rating_op();
    review::filter_controls(ui, &mut filter, &mut op);
    let tags = app.distinct_tags();
    if !tags.is_empty() {
        crate::v2::dropdown("v2-tags")
            .selected_text(filter.tag.as_deref().unwrap_or("All tags"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.tag, None, "All tags");
                for tag in tags {
                    toggle(ui, &mut filter.tag, tag.clone(), &tag);
                }
            });
    }
    app.browse.set_rating_op(op);
    if filter != *app.browse.cull_filter() {
        app.set_cull_filter(filter);
        keep_visible(app);
        app.review.pair = None;
    }
}

fn direction(ui: &mut egui::Ui, order: &mut SortOrder) {
    let id = ui.id().with("direction");
    if let Some(value) = crate::v2::segment_icons(
        ui,
        id,
        *order,
        &[
            (SortOrder::Asc, "Ascending"),
            (SortOrder::Desc, "Descending"),
        ],
        Some(crate::v2::actions::arrow),
    ) {
        *order = value;
    }
}

fn reset_id() -> egui::Id {
    egui::Id::new("gallery filter reset")
}

fn dirty(app: &RpeApp) -> [bool; 3] {
    let defaults = crate::library_browse::LibraryBrowse::default();
    [
        app.browse.cull_filter().is_active() || app.browse.rating_op() != defaults.rating_op(),
        app.browse.sort() != defaults.sort(),
        app.browse.grouping() != defaults.grouping(),
    ]
}

pub(crate) fn prepare(app: &RpeApp, ctx: &egui::Context) {
    let enabled = dirty(app).contains(&true);
    ctx.data_mut(|d| d.insert_temp(reset_id(), enabled));
}

pub(crate) fn header(ui: &mut egui::Ui) {
    let enabled = ui.data(|d| d.get_temp::<bool>(reset_id()).unwrap_or(false));
    let reset = ui
        .add_enabled(
            enabled,
            egui::Button::new(crate::v2::destructive(ui, "Reset")),
        )
        .on_hover_text("Reset filters, sort order and grouping");
    if crate::mouse_click::clicked(&reset) {
        ui.data_mut(|d| d.insert_temp(reset_id().with("all"), true));
    }
}

fn section(
    ui: &mut egui::Ui,
    title: &str,
    enabled: bool,
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut reset = false;
    let mut separate_row = false;
    let button = |ui: &mut egui::Ui| {
        let reset = ui
            .add_enabled(
                enabled,
                egui::Button::new(crate::v2::destructive(ui, "Reset")),
            )
            .on_hover_text(match title {
                "Sort" => "Sort by capture time, earliest first",
                "Group" => "Remove grouping",
                _ => "Show all photos in this view",
            });
        crate::mouse_click::clicked(&reset)
    };
    crate::v2::section_action(
        ui,
        title,
        title == "Filter",
        |ui| {
            const CARET_ROOM: f32 = 32.;
            let caption = ui.painter().layout_no_wrap(
                "Reset".into(),
                egui::TextStyle::Button.resolve(ui.style()),
                ui.visuals().text_color(),
            );
            let button_width = caption.size().x + 2. * ui.spacing().button_padding.x;
            separate_row = ui.available_width() < button_width + CARET_ROOM;
            if !separate_row {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(CARET_ROOM);
                    reset = button(ui);
                });
            }
        },
        body,
    );
    if separate_row {
        reset = button(ui);
    }
    reset
}

fn restore(app: &mut RpeApp, reset: [bool; 3]) {
    let defaults = crate::library_browse::LibraryBrowse::default();
    if reset[0] {
        app.browse.set_rating_op(defaults.rating_op());
        app.set_cull_filter(CullFilter::default());
        app.review.pair = None;
    }
    if reset[1] {
        let (key, order) = defaults.sort();
        app.set_sort(key, order);
    }
    if reset[2] {
        let (key, order) = defaults.grouping();
        app.set_group_by(key);
        app.set_group_order(order);
    }
    if reset.contains(&true) {
        keep_visible(app);
    }
}

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding.x = 6.;
    ui.spacing_mut().item_spacing.x = 4.;
    super::grid_keys::slider(ui, false);
    let enabled = dirty(app);
    let all = ui
        .data_mut(|d| d.remove_temp::<bool>(reset_id().with("all")))
        .unwrap_or(false);
    let mut reset = [false; 3];
    reset[0] = section(ui, "Filter", enabled[0], |ui| filters(app, ui));
    reset[1] = section(ui, "Sort", enabled[1], |ui| {
        let (mut key, mut order) = app.browse.sort();
        ui.horizontal_wrapped(|ui| {
            for k in SortKey::ALL {
                if crate::v2::actions::sort(ui, k, key == k, sort_key_label(k)).clicked() {
                    key = k;
                }
            }
        });
        direction(ui, &mut order);
        if app.browse.sort() != (key, order) {
            app.set_sort(key, order);
        }
    });
    if !app.review.collections || app.browse.library_filter().is_some() {
        reset[2] = section(ui, "Group", enabled[2], |ui| {
            let (mut key, mut order) = app.browse.grouping();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut key, None, "None");
                for k in GroupBy::ALL {
                    ui.selectable_value(&mut key, Some(k), group_by_label(Some(k)));
                }
            });
            if key.is_some() {
                direction(ui, &mut order);
            }
            if app.browse.grouping().0 != key {
                app.set_group_by(key);
            }
            if app.browse.grouping().1 != order {
                app.set_group_order(order);
            }
        });
    }
    restore(app, if all { enabled } else { reset });
}

#[test]
fn narrow_filter_reset_remains_visible_and_separate_from_the_disclosure() {
    use egui_kittest::{kittest::Queryable, Harness};

    for (width, separate) in [(110., true), (220., false)] {
        let mut h = Harness::new_ui_state(
            move |ui, resets| {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("gallery"), true));
                ui.set_width(width);
                *resets += usize::from(section(ui, "Group", true, |ui| {
                    ui.label("Grouping options");
                }));
            },
            0,
        );
        let group = h.get_by_label("Group").rect();
        let reset = h.get_by_label("Reset");
        let rect = reset.rect();
        assert!(rect.right() <= group.left() + width + 0.5, "{rect:?}");
        if separate {
            assert!(rect.top() >= group.bottom(), "{rect:?}, {group:?}");
        } else {
            assert!(rect.left() >= group.right() && rect.top() < group.bottom());
        }
        reset.click();
        h.run();
        assert_eq!(*h.state(), 1);
        assert!(h.query_by_label("Grouping options").is_none());
    }
}

#[test]
fn slight_mouse_motion_clears_gallery_filters_in_both_interfaces() {
    use egui_kittest::{kittest::Queryable, Harness};
    for gallery in [false, true] {
        let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
        app.set_cull_filter(crate::library_filter::CullFilter {
            flag: Some(rpe_catalog::Flag::Pick),
            ..Default::default()
        });
        let label = if gallery { "Reset" } else { "Clear" };
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut crate::RpeApp| {
                crate::v2::enable(ui.ctx(), gallery);
                if gallery {
                    crate::v2_library::filter::prepare(app, ui.ctx());
                    crate::v2_library::filter::header(ui);
                    crate::v2_library::filter::show(app, ui);
                } else {
                    app.filter_bar(ui);
                }
            },
            app,
        );
        h.set_size(egui::vec2(1800., 600.));
        h.run_steps(4);
        let reset = h.get_all_by_label(label).next().unwrap().rect();
        let start = reset.center();
        let end = start + egui::vec2(8., 0.);
        assert!(reset.contains(end));
        crate::a11y_harness::drag(&mut h, &[start, end]);
        assert!(
            !h.state().browse.cull_filter().is_active(),
            "gallery={gallery}"
        );
    }
}
