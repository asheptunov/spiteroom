use super::{tiles::Row, *};
use crate::keymap::grid::{self, GridAction};
use egui::{Context, Id, Ui};
fn key(import: bool) -> Id {
    Id::new(("thumbnail size", import))
}
pub(crate) fn size(ctx: &Context, import: bool) -> f32 {
    ctx.data(|d| d.get_temp(key(import)))
        .unwrap_or(if import { 175. } else { 194. })
}
pub(crate) fn slider(ui: &mut Ui, import: bool) {
    let mut value = size(ui.ctx(), import);
    ui.label("Thumbnail size");
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = ui.available_width();
        if ui
            .add(egui::Slider::new(&mut value, 104.0..=440.).show_value(false))
            .changed()
        {
            ui.data_mut(|d| d.insert_temp(key(import), value));
        }
    });
}
pub(super) fn gallery(app: &mut RpeApp, ui: &Ui, rows: &[Row<'_>], cols: usize) -> Option<usize> {
    if crate::input_owner::dialog_open(app, ui.ctx())
        || app.import_flow.overlay.is_some()
        || app.overlays.settings.is_some()
        || app.overlays.delete_prompt.is_some()
        || app.overlays.asking_about_originals()
        || app.review.add.is_some()
        || crate::transfer::open(ui.ctx())
        || ui.ctx().memory(|m| m.focused().is_some())
    {
        return None;
    }
    let cmd = grid::read(ui.ctx(), &app.settings_flow.keymap)?;
    let mut seen = std::collections::HashSet::new();
    let mut order = vec![];
    let mut locations = vec![];
    for (row, items) in rows.iter().enumerate() {
        if let Row::Tiles(ids) = items {
            for &id in *ids {
                if seen.insert(id) {
                    order.push(id);
                    locations.push(row);
                }
            }
        }
    }
    if order.is_empty() {
        return None;
    }
    let current = app
        .session
        .active_id()
        .and_then(|id| order.iter().position(|&x| x == id));
    let mut at = current.unwrap_or(0);
    let text = match cmd {
        GridAction::All => {
            app.session.select_all(&order);
            return None;
        }
        GridAction::Move { dx, dy, extend } => {
            at = grid::step(current, order.len(), cols, dx, dy);
            if dy != 0 && current.is_some() {
                let row = locations[current?];
                let col = current? - locations.partition_point(|&r| r < row);
                let boundary = if dy > 0 {
                    locations.partition_point(|&r| r <= row)
                } else {
                    locations.partition_point(|&r| r < row).saturating_sub(1)
                };
                if let Some(&target) = locations.get(boundary) {
                    at = (locations.partition_point(|&r| r < target) + col)
                        .min(locations.partition_point(|&r| r <= target) - 1);
                }
            }
            if extend {
                app.session.select_range(&order, order[at]);
                "Extend selection"
            } else {
                app.session.select_single(order[at]);
                "Select photo"
            }
        }
        GridAction::Toggle => {
            app.session.toggle_selected(order[at]);
            "Toggle selection"
        }
        GridAction::Activate => {
            app.session.select_single(order[at]);
            app.session.enter_module(Module::Develop);
            close(ui.ctx());
            "Open photo"
        }
    };
    crate::cull_toast::action(ui.ctx(), || text.into());
    Some(locations[at])
}
