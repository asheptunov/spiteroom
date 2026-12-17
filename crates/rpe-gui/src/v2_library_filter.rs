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
    ui.horizontal_wrapped(|ui| {
        let stars = match filter.rating {
            Some(RatingFilter::AtLeast(n) | RatingFilter::Exactly(n) | RatingFilter::AtMost(n)) => {
                n
            }
            _ => 0,
        };
        if ui
            .button(op.describe())
            .on_hover_text("Change rating comparison")
            .clicked()
        {
            op = op.cycle();
            if stars > 0 {
                filter.rating = Some(op.apply(stars));
            }
        }
        for n in 1..=5 {
            toggle(ui, &mut filter.rating, op.apply(n), &format!("{n}★"));
        }
        toggle(ui, &mut filter.rating, RatingFilter::Unrated, "Unrated");
    });
    ui.horizontal_wrapped(|ui| {
        for (flag, label) in [
            (Flag::Pick, "Picked"),
            (Flag::Reject, "Rejected"),
            (Flag::Unflagged, "Unflagged"),
        ] {
            toggle(ui, &mut filter.flag, flag, label);
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (label, text) in LABELS {
            toggle(ui, &mut filter.label, label, text);
        }
    });
    let tags = app.distinct_tags();
    if !tags.is_empty() {
        egui::ComboBox::from_id_salt("v2-tags")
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
    if let Some(value) = crate::v2::segment(
        ui,
        id,
        *order,
        &[
            (SortOrder::Asc, "Ascending"),
            (SortOrder::Desc, "Descending"),
        ],
    ) {
        *order = value;
    }
}

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding.x = 6.;
    ui.spacing_mut().item_spacing.x = 4.;
    egui::CollapsingHeader::new("Filter")
        .default_open(true)
        .show(ui, |ui| filters(app, ui));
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
    ui.collapsing("Sort", |ui| {
        let (mut key, mut order) = app.browse.sort();
        ui.horizontal_wrapped(|ui| {
            for k in SortKey::ALL {
                ui.selectable_value(&mut key, k, sort_key_label(k));
            }
        });
        direction(ui, &mut order);
        if app.browse.sort() != (key, order) {
            app.set_sort(key, order);
        }
    });
    if !app.review.collections || app.browse.library_filter().is_some() {
        ui.separator();
        ui.collapsing("Group", |ui| {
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
