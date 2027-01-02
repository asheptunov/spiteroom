//! Keys for the Classic UI Library grid: arrows move the selection (#535) and
//! the rating, flag and label keys mark it (#556).
//!
//! The moves are the grid gestures New UI uses ([`crate::keymap_grid`]).
//! Classic UI draws no cursor apart from the selection, so a move selects.
use crate::keymap_grid::{self as grid, GridAction, Step};
use crate::{v2_library::grid_keys, InputContext, RpeApp};
use egui::{Context, EventFilter, Id, Response, Ui};
use rpe_catalog::AssetId;
use std::{collections::HashSet, sync::Arc};

/// The photos on screen as last drawn, each with the row it sits in.
#[derive(Default)]
pub(crate) struct Layout {
    ids: Vec<AssetId>,
    rows: Vec<usize>,
    row: usize,
    top: Option<f32>,
    /// Rows that fit in the viewport, for Page Up and Page Down.
    page: usize,
    /// The photo to scroll to and focus as it is drawn.
    pub(crate) want: Option<AssetId>,
}

fn layout_id() -> Id {
    Id::new("classic grid layout")
}
fn want_id() -> Id {
    Id::new("classic grid want")
}
fn focus_id() -> Id {
    Id::new("classic grid focus")
}

impl Layout {
    pub(crate) fn begin(ui: &Ui) -> Self {
        Self {
            page: (ui.available_height() / crate::offscreen_cells::GRID_CELL.y).max(1.) as usize,
            want: ui.data_mut(|d| d.remove_temp(want_id())),
            ..Default::default()
        }
    }

    /// Each group starts a row of its own.
    pub(crate) fn section(&mut self) {
        self.top = None;
    }

    /// Note the cell just laid out, drawn or skipped.
    pub(crate) fn cell(&mut self, ui: &Ui, id: AssetId) {
        let top = ui.cursor().top();
        if self.top.is_none_or(|last| top > last + 1.) {
            self.row += 1;
        }
        self.top = Some(top);
        self.ids.push(id);
        self.rows.push(self.row);
    }

    /// Each photo once, where it first appears: grouping by tag can show one
    /// twice. Done on a key press, to keep hashing out of every frame.
    fn once(&self) -> (Vec<AssetId>, Vec<usize>) {
        let mut seen = HashSet::new();
        let cells = self.ids.iter().copied().zip(self.rows.iter().copied());
        cells.filter(|&(id, _)| seen.insert(id)).unzip()
    }

    pub(crate) fn save(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(layout_id(), Arc::new(self)));
    }
}

/// Called for each drawn thumbnail: give it the focus a move asked for, and
/// keep arrows on a focused thumbnail from moving focus instead.
pub(crate) fn tile(ui: &Ui, response: &Response, id: AssetId) {
    let ctx = ui.ctx();
    if ctx.data(|d| d.get_temp::<AssetId>(focus_id())) == Some(id) {
        ctx.data_mut(|d| d.remove_temp::<AssetId>(focus_id()));
        response.request_focus();
        // The name and stars under the picture come into view with it.
        let bottom = response.rect.top() + crate::offscreen_cells::GRID_CELL.y;
        ui.scroll_to_rect(response.rect.with_max_y(bottom), None);
    }
    if response.has_focus() {
        ctx.data_mut(|d| d.insert_temp(Id::new("classic grid tile"), (response.id, id)));
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
}

pub(crate) fn keys(app: &mut RpeApp, ctx: &Context) {
    let focused = ctx.memory(|m| m.focused());
    // A focused slider or number field takes digits and arrows itself.
    let dragged =
        focused.is_some_and(|id| ctx.read_response(id).is_some_and(|r| r.sense.senses_drag()));
    if dragged || egui::Popup::is_any_open(ctx) || ctx.any_popup_open() {
        return;
    }
    arrows(app, ctx, focused);
    grid_keys::marks(app, ctx);
}

/// A key the user has bound to something that fires here keeps that meaning.
fn bound(app: &RpeApp, ctx: &Context) -> bool {
    let map = &app.settings_flow.keymap;
    !grid::unowned(map, InputContext::App, ctx).is_empty()
        || grid::unowned(map, InputContext::Develop, ctx)
            .into_iter()
            .any(grid_keys::is_mark)
}

fn arrows(app: &mut RpeApp, ctx: &Context, focused: Option<Id>) {
    let Some(GridAction::Move { to, extend, keep }) = grid::read(ctx, &app.settings_flow.keymap)
    else {
        return;
    };
    // Moving without selecting would be invisible here.
    if (keep && !extend) || bound(app, ctx) {
        return;
    }
    let on_tile = ctx
        .data(|d| d.get_temp::<(Id, AssetId)>(Id::new("classic grid tile")))
        .filter(|&(widget, _)| Some(widget) == focused)
        .map(|(_, photo)| photo);
    // Any other focused control keeps egui's arrow-key focus movement.
    if focused.is_some() && on_tile.is_none() {
        return;
    }
    let Some(layout) = ctx.data(|d| d.get_temp::<Arc<Layout>>(layout_id())) else {
        return;
    };
    let (ids, rows) = layout.once();
    if ids.is_empty() {
        return;
    }
    let session = &app.session;
    let from = on_tile
        .or_else(|| session.cursor().filter(|&id| session.is_selected(id)))
        .or_else(|| session.active_id());
    let current = from.and_then(|id| ids.iter().position(|&x| x == id));
    let target = match (current, to) {
        (Some(i), Step::By { dy, .. }) if dy != 0 => grid_keys::vertical(&rows, i, dy),
        (Some(i), Step::Page(d)) => grid_keys::vertical(&rows, i, d * layout.page as isize),
        _ => grid::step(current, ids.len(), 1, 1, to),
    };
    let target = ids[target];
    if extend {
        // With nothing selected, the range starts where the move did.
        if app.session.selection_len() == 0 {
            app.session.set_cursor(from);
        }
        // Shift-click's order, so a collapsed group inside a range is included.
        let order = app.selection_order();
        if keep {
            app.session.extend_range(&order, target);
        } else {
            app.session.select_range(&order, target);
        }
    } else {
        app.session.select_single(target);
    }
    ctx.data_mut(|d| {
        d.insert_temp(want_id(), target);
        d.insert_temp(focus_id(), target);
    });
}

#[cfg(test)]
#[path = "classic_grid_tests.rs"]
mod tests;
