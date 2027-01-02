use eframe::egui::{self, vec2, Color32, Rect, Sense, Stroke, StrokeKind, Ui};

use super::{CONTROL, INK, SECONDARY};

pub(in crate::app) fn toggle(ui: &mut Ui, value: &mut bool, label: &str, help: &str) -> bool {
    toggle_enabled(ui, value, label, help, true)
}

pub(super) fn toggle_enabled(
    ui: &mut Ui,
    value: &mut bool,
    label: &str,
    help: &str,
    enabled: bool,
) -> bool {
    ui.horizontal(|ui| {
        let label_width = ui
            .painter()
            .layout_no_wrap(
                label.to_owned(),
                egui::TextStyle::Body.resolve(ui.style()),
                INK,
            )
            .size()
            .x;
        let available = (ui.available_width() - 96.0 - 2.0 * ui.spacing().item_spacing.x).max(0.0);
        ui.add_sized(
            [label_width.min(available), CONTROL],
            egui::Label::new(label).wrap().halign(egui::Align::Min),
        )
        .on_hover_text(help);
        let help_id = ui.id().with((label, "help"));
        let info = ui
            .add_sized([44.0, CONTROL], egui::Button::new("i"))
            .on_hover_text(help);
        info.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label} help"))
        });
        if info.clicked() {
            let open = ui.data(|d| d.get_temp::<bool>(help_id).unwrap_or(false));
            ui.data_mut(|d| d.insert_temp(help_id, !open));
        }
        if info.has_focus() {
            info.show_tooltip_text(help);
        }
        if ui.data(|d| d.get_temp::<bool>(help_id).unwrap_or(false)) {
            let mut open = true;
            egui::Window::new(label)
                .id(help_id)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ui.ctx(), |ui| {
                    ui.label(help);
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
            ui.data_mut(|d| d.insert_temp(help_id, open));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (hit, response) = ui
                .add_enabled_ui(enabled, |ui| {
                    ui.allocate_exact_size(vec2(52.0, CONTROL), Sense::click())
                })
                .inner;
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    enabled && ui.is_enabled(),
                    *value,
                    label,
                )
            });
            let rail = Rect::from_center_size(hit.center(), vec2(46.0, 26.0));
            let fill = if *value {
                Color32::from_gray(110)
            } else {
                Color32::from_gray(55)
            };
            let rim = if response.has_focus() || response.hovered() {
                INK
            } else {
                SECONDARY
            };
            let painter = ui.painter();
            let ink = if enabled { INK } else { SECONDARY };
            painter.rect(rail, 13, fill, Stroke::new(1.0, rim), StrokeKind::Inside);
            let x = if *value {
                rail.right() - 13.0
            } else {
                rail.left() + 13.0
            };
            painter.circle_filled(egui::pos2(x, rail.center().y), 9.0, ink);
            if response.has_focus() {
                response.show_tooltip_text(help);
            }
            let response = response.on_hover_text(help).on_disabled_hover_text(help);
            if response.clicked() {
                response.request_focus();
                *value = !*value;
                true
            } else {
                false
            }
        })
        .inner
    })
    .inner
}
