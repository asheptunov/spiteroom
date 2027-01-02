//! How a connected agent, its buttons and the setup code look.
use super::*;

/// The agent and its state on the left, and what you can do on the right.
pub(super) fn row(ui: &mut Ui, agent: Agent, state: State, value: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        crate::ui_settings_overlay::jump_target("Connect an agent", ui.label(agent.name()));
        match state {
            State::On => connected(ui),
            State::Missing => drop(ui.weak("Not installed")),
            State::Off => {}
        }
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, value);
    });
}

/// Red, because it ends something that works.
pub(super) fn disconnect(ui: &mut Ui, agent: Agent, enabled: bool) -> bool {
    // Pure red is hard to read on a dark background.
    let red = if ui.visuals().dark_mode {
        egui::Color32::from_rgb(255, 132, 129)
    } else {
        ui.visuals().error_fg_color
    };
    let id = Id::new("disconnect agent").with(agent.name());
    let mut button = egui::Button::new(egui::RichText::new("Disconnect").color(red));
    // A fixed outline would hide the one that shows keyboard focus.
    if ui.data(|d| d.get_temp(id)) != Some(true) {
        button = button.stroke((1., red));
    }
    let button = ui.add_enabled(enabled, button);
    let focused = button.has_focus();
    ui.data_mut(|d| d.insert_temp(id, focused));
    name(&button, &format!("Disconnect {}", agent.name()));
    button.clicked()
}

fn connected(ui: &mut Ui) {
    let green = crate::update_notice::accent(ui.visuals());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16., 16.), egui::Sense::hover());
    let points = [(-6., 0.), (-2., 4.), (6., -5.)].map(|(x, y)| rect.center() + egui::vec2(x, y));
    let stroke = egui::epaint::PathStroke::new(2., green);
    ui.painter().add(egui::Shape::line(points.into(), stroke));
    ui.colored_label(green, "Connected");
}

/// The settings for any other agent, shown so people see what they copy.
pub(super) fn setup(ui: &mut Ui, server: &Path) {
    let text = format!(
        "{:#}",
        serde_json::json!({"mcpServers": {NAME: {"command": server}}})
    );
    ui.label("Another agent");
    v2::note(ui, "Add this to the agent's MCP settings.");
    let copied = Id::new("agent setup copied");
    egui::Frame::group(ui.style())
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(v2::rounding(ui.ctx(), 10))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let now = ui.input(|i| i.time);
                let at: Option<f64> = ui.data(|d| d.get_temp(copied));
                let recent = at.is_some_and(|at| now - at < 2.);
                let (label, glyph) = if recent {
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                    ("Copied", "check")
                } else {
                    ("Copy setup", "copy")
                };
                if v2::icon(ui, label, glyph).clicked() {
                    ui.ctx().copy_text(text.clone());
                    ui.data_mut(|d| d.insert_temp(copied, now));
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let code = egui::RichText::new(&text).monospace();
                    ui.add(egui::Label::new(code).wrap().selectable(true));
                });
            });
        });
}

/// Three buttons with the same word need different names for a screen reader.
pub(super) fn name(button: &egui::Response, label: &str) {
    let enabled = button.enabled();
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
}
