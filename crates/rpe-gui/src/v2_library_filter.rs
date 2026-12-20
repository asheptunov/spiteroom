use super::*;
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

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding.x = 6.;
    ui.spacing_mut().item_spacing.x = 4.;
    crate::v2::section(ui, "Filter", true, |ui| filters(app, ui));
    if ui
        .add_enabled(
            app.browse.cull_filter().is_active(),
            egui::Button::new("Clear filters"),
        )
        .clicked()
    {
        app.set_cull_filter(CullFilter::default());
    }
    ui.separator();
    crate::v2::section(ui, "Sort", false, |ui| {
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
        ui.separator();
        crate::v2::section(ui, "Group", false, |ui| {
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
}
