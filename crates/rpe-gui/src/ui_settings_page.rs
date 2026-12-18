//! Full-window surfaces for Import and Settings. Separate areas keep
//! returning to the workspace independent of the current document and zoom.
use super::*;
use egui::{vec2, Color32, Id, Rect, Ui, UiBuilder};

pub(crate) fn page(ctx: &egui::Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let bounds = ctx.content_rect();
    let mut back = false;
    let popup = egui::Popup::is_any_open(ctx);
    egui::Area::new(Id::new(("gallery page", title)))
        .order(egui::Order::Middle)
        .fixed_pos(bounds.min)
        .constrain(false)
        .fade_in(false)
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            ui.set_min_size(bounds.size());
            ui.set_max_size(bounds.size());
            let light = v2::light(ctx);
            ui.painter().rect_filled(
                bounds,
                0,
                if light {
                    Color32::from_rgb(230, 230, 228)
                } else {
                    Color32::from_rgb(33, 33, 35)
                },
            );
            let margin = if bounds.width() < 620. { 12. } else { 24. };
            let mut page =
                ui.new_child(UiBuilder::new().max_rect(bounds.shrink2(vec2(margin, 14.))));
            page.horizontal(|ui| {
                back = v2::icon(ui, "Back", "prev").clicked();
                ui.heading(title);
            });
            page.add_space(14.);
            body(&mut page);
        });
    // Escape belongs to the innermost dialog, then the current page.
    back || (!popup
        && !ctx.any_popup_open()
        && ctx.memory(|m| m.top_modal_layer().is_none())
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
}

pub(super) fn sections(ui: &mut Ui, tab: &mut SettingsTab) -> Ui {
    let rows = [
        (SettingsTab::Interface, "Interface"),
        (SettingsTab::Catalog, "Catalog"),
        (SettingsTab::Keybindings, "Keyboard"),
        (SettingsTab::Updates, "Updates"),
        (SettingsTab::Developer, "Developer"),
    ];
    let rect = ui.available_rect_before_wrap();
    let mut body = rect;
    if rect.width() < 600. {
        ui.horizontal_wrapped(|ui| {
            for (id, name) in rows {
                ui.selectable_value(tab, id, name);
            }
        });
        body.min.y = ui.cursor().top() + 10.;
    } else {
        let width = (rect.width() * 0.2).clamp(145., 220.);
        let mut rail = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_size(rect.min, vec2(width, rect.height()))),
        );
        rail.spacing_mut().interact_size = vec2(width - 16., 40.);
        egui::ScrollArea::vertical()
            .id_salt("settings sections")
            .show(&mut rail, |ui| {
                for (id, name) in rows {
                    ui.selectable_value(tab, id, name);
                }
            });
        body.min.x += width + 24.;
    }
    let mut view = ui.new_child(UiBuilder::new().max_rect(body));
    view.set_clip_rect(body.intersect(ui.clip_rect()));
    view
}

pub(super) fn about(ui: &mut Ui) {
    ui.add_space(18.);
    ui.heading(branding::APP_NAME);
    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
    ui.add_space(10.);
    let art = branding::texture(ui.ctx(), "brand_about", branding::ABOUT_PNG);
    let w = ui.available_width().min(190.);
    let h = w * art.size()[1] as f32 / art.size()[0] as f32;
    branding::art_on_plate(ui, &art, vec2(w, h));
    ui.small(branding::ARTWORK_CREDIT);
}

pub(super) fn keyboard(ui: &mut Ui, overlay: &mut SettingsOverlay, binding_width: f32) {
    let scroll_height = if v2::enabled(ui.ctx()) {
        ui.available_height()
    } else {
        (ui.available_height() - 78.0).max(180.0)
    };
    egui::ScrollArea::both()
        .max_height(scroll_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for context in overlay.contexts() {
                ui.add_space(4.0);
                ui.heading(context);
                ui.separator();
                egui::Grid::new(format!("settings_keybindings_{context}"))
                    .num_columns(5)
                    .striped(true)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong("Action");
                        ui.strong("Binding");
                        ui.strong("Alternate");
                        ui.strong("Default");
                        ui.strong("Id");
                        ui.end_row();

                        let mut i = 0;
                        while i < overlay.rows.len() {
                            if overlay.rows[i].context != context || overlay.rows[i].is_alternate {
                                i += 1;
                                continue;
                            }

                            let alt_idx = overlay.rows.iter().enumerate().skip(i + 1).find_map(
                                |(idx, row)| {
                                    (row.context == context
                                        && row.action == overlay.rows[i].action
                                        && row.is_alternate)
                                        .then_some(idx)
                                },
                            );

                            if let Some(alt_idx) = alt_idx {
                                let (left, right) = overlay.rows.split_at_mut(alt_idx);
                                let primary = &mut left[i];
                                let alternate = &mut right[0];
                                ui.label(&primary.action);
                                settings_binding_cell(ui, primary, binding_width);
                                settings_binding_cell(ui, alternate, binding_width);
                                ui.monospace(&primary.default_chord);
                                ui.monospace(&primary.id);
                                ui.end_row();
                            } else {
                                let row = &mut overlay.rows[i];
                                ui.label(&row.action);
                                settings_binding_cell(ui, row, binding_width);
                                ui.label("");
                                ui.monospace(&row.default_chord);
                                ui.monospace(&row.id);
                                ui.end_row();
                            }

                            i += 1;
                        }
                    });
            }
        });
}
