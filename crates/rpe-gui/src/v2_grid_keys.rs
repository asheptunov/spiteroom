use super::{tiles::Row, *};
use crate::keymap_grid::{self as grid, GridAction, Step};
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
    let slider = egui::Slider::new(&mut value, 104.0..=440.).fixed_decimals(0);
    if crate::v2_develop::adjustment_row(ui, "Thumbnail size", slider).changed() {
        ui.data_mut(|d| d.insert_temp(key(import), value));
    }
}

/// The two resizable grids can grow beyond the embedded preview resolution.
pub(crate) fn image_size(tex: egui::Vec2, bounds: egui::Vec2) -> egui::Vec2 {
    if tex.x <= 0. || tex.y <= 0. {
        return bounds;
    }
    tex * crate::zoom::fit_scale(tex, bounds)
}
#[test]
fn import_size_grows_beyond_the_cached_preview() {
    let tex = egui::vec2(192., 128.);
    assert_eq!(
        image_size(tex, egui::vec2(384., 300.)),
        egui::vec2(384., 256.)
    );
    assert_eq!(
        image_size(tex, egui::vec2(440., 280.)),
        egui::vec2(420., 280.)
    );
}
/// The photos on screen, each once, with the row each sits in.
fn flatten(rows: &[Row<'_>]) -> (Vec<AssetId>, Vec<usize>) {
    let mut seen = std::collections::HashSet::new();
    let (mut order, mut locations) = (vec![], vec![]);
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
    (order, locations)
}

fn row_of(rows: &[Row<'_>], id: AssetId, hint: usize) -> Option<usize> {
    let holds = |row: &usize| matches!(rows.get(*row), Some(Row::Tiles(ids)) if ids.contains(&id));
    Some(hint)
        .filter(holds)
        .or_else(|| (0..rows.len()).find(holds))
}

/// Up and down keep the column, stopping at the last photo of a short row.
pub(crate) fn vertical(locations: &[usize], at: usize, rows: isize) -> usize {
    let starts: Vec<_> = (0..locations.len())
        .filter(|&i| i == 0 || locations[i] != locations[i - 1])
        .collect();
    let row = starts.partition_point(|&s| s <= at) - 1;
    let to = row.saturating_add_signed(rows).min(starts.len() - 1);
    if to == row {
        return at;
    }
    let end = starts.get(to + 1).copied().unwrap_or(locations.len());
    (starts[to] + at - starts[row]).min(end - 1)
}

/// Keep the cursor on a photo that is on screen.
fn settle(app: &mut RpeApp, ctx: &Context, rows: &[Row<'_>]) {
    let Some(cursor) = app.session.cursor() else {
        return;
    };
    if let Some(row) = row_of(rows, cursor, app.review.grid.row) {
        app.review.grid.row = row;
        return;
    }
    let (order, _) = flatten(rows);
    let present = order.iter().copied().collect();
    let next = cursor::nearest(&app.review.grid.shown, cursor, &present)
        .or_else(|| order.first().copied());
    // The old tile is gone, so take keyboard focus along if it had it.
    if app.review.grid.focus.on_tile(ctx) {
        app.review.grid.focus.want = next;
    }
    app.session.set_cursor(next);
    app.review.grid.reveal = true;
}

/// Something in front of the grid has the keyboard.
pub(super) fn blocked(app: &RpeApp, ctx: &Context) -> bool {
    crate::input_owner::dialog_open(app, ctx)
        || app.overlays.asking_about_originals()
        || app.review.add.is_some()
        || crate::transfer::open(ctx)
}

pub(super) fn gallery(app: &mut RpeApp, ui: &Ui, rows: &[Row<'_>], cols: usize) -> Option<usize> {
    settle(app, ui.ctx(), rows);
    if std::mem::take(&mut app.review.grid.in_photo) {
        app.review.grid.reveal = true;
        app.review.grid.focus.want = app.session.cursor();
    }
    if std::mem::replace(&mut app.review.grid.cols, cols) != cols {
        app.review.grid.reveal = true;
    }
    if !blocked(app, ui.ctx()) && app.review.grid.focus.owns_keys(ui.ctx()) {
        keys(app, ui.ctx(), rows, cols);
    }
    let cursor = app.session.cursor()?;
    let row = row_of(rows, cursor, app.review.grid.row)?;
    app.review.grid.row = row;
    std::mem::take(&mut app.review.grid.reveal).then_some(row)
}

fn keys(app: &mut RpeApp, ctx: &Context, rows: &[Row<'_>], cols: usize) {
    let Some(cmd) = grid::read(ctx, &app.settings_flow.keymap) else {
        return;
    };
    let (order, locations) = flatten(rows);
    if order.is_empty() {
        return;
    }
    grid::consume(ctx);
    let current = app
        .session
        .cursor()
        .and_then(|id| order.iter().position(|&x| x == id));
    let mut at = current.unwrap_or(0);
    let text = match cmd {
        GridAction::All => {
            app.session.select_all(&order);
            // The next range starts at the cursor.
            app.session.set_cursor(app.session.cursor());
            return;
        }
        GridAction::Move { to, extend, keep } => {
            let page = app.review.grid.page.max(1) as isize;
            at = match (current, to) {
                (Some(i), Step::By { dy, .. }) if dy != 0 => vertical(&locations, i, dy),
                (Some(i), Step::Page(d)) => vertical(&locations, i, d * page),
                _ => grid::step(current, order.len(), cols, 1, to),
            };
            travel(app, &order, order[at], extend, keep)
        }
        GridAction::Toggle => {
            app.session.toggle_selected(order[at]);
            "Toggle selection"
        }
        GridAction::Activate => {
            open(app, order[at]);
            close(ctx);
            "Open photo"
        }
    };
    app.review.grid.reveal = true;
    app.review.grid.focus.want = Some(order[at]);
    crate::cull_toast::action(ctx, || text.into());
}

/// Moving never selects by itself. Shift selects from where the cursor was,
/// and with Ctrl or Cmd it adds or removes that run instead.
fn travel(
    app: &mut RpeApp,
    order: &[AssetId],
    id: AssetId,
    extend: bool,
    keep: bool,
) -> &'static str {
    match (extend, keep) {
        (true, false) => {
            app.session.select_range(order, id);
            "Extend selection"
        }
        (true, true) => {
            app.session.extend_range(order, id);
            if app.session.is_selected(id) {
                "Add to selection"
            } else {
                "Remove from selection"
            }
        }
        (false, _) => {
            app.session.set_cursor(Some(id));
            "Move"
        }
    }
}

/// Show `id`. The selection is still there on the way back.
fn open(app: &mut RpeApp, id: AssetId) {
    cursor::show(app, id);
    app.session.enter_module(Module::Develop);
}

/// The Photos lens follows the gallery's rules in a single row, where Up and
/// Down also move by one photo. Runs ahead of
/// the keymap and takes the keys it uses. Selecting never changes the open
/// photo. Left and Right alone always step it, and Space keeps its photo
/// meaning until the keyboard is in the lens or Ctrl or Shift is held.
pub(crate) fn strip(app: &mut RpeApp, ctx: &Context) {
    if !app.review.grid.strip_shown(ctx) {
        // Without the lens there is no position apart from the photo shown.
        app.session.set_cursor(app.session.active_id());
        return;
    }
    if app.crop_edit().is_some() {
        // Space drags the crop view, so a tile must not also take it.
        if app.review.grid.focus.on_tile(ctx) {
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        return;
    }
    if !app.review.grid.focus.owns_keys(ctx) {
        return;
    }
    let Some(cmd) = grid::read(ctx, &app.settings_flow.keymap) else {
        return;
    };
    let on_tile = app.review.grid.focus.on_tile(ctx);
    let held = ctx.input(|i| i.modifiers.command || i.modifiers.shift);
    let order = app.review.order(app);
    let shown = app.session.active_id();
    let current = app
        .session
        .cursor()
        .or(shown)
        .and_then(|id| order.iter().position(|&x| x == id));
    let Some(mut at) = current.or((!order.is_empty()).then_some(0)) else {
        return;
    };
    let mut focus = true;
    let text = match cmd {
        GridAction::All => return,
        GridAction::Toggle if !held && !on_tile => return,
        GridAction::Activate if !on_tile => return,
        GridAction::Move {
            to: Step::By { dx, dy: 0 },
            extend: false,
            keep: false,
        } => {
            focus = on_tile;
            app.navigate(dx);
            let shown = app.session.active_id();
            app.session.set_cursor(shown);
            at = order.iter().position(|&x| Some(x) == shown).unwrap_or(at);
            "Switch photo"
        }
        GridAction::Move { to, extend, keep } => {
            focus = on_tile || held || !matches!(to, Step::By { dy: 0, .. });
            let page = app.review.grid.page.max(1);
            at = grid::step(current, order.len(), 1, page, to);
            let text = travel(app, &order, order[at], extend, keep);
            app.session.set_primary(shown);
            text
        }
        GridAction::Toggle => {
            app.session.toggle_selected(order[at]);
            app.session.set_primary(shown);
            "Toggle selection"
        }
        GridAction::Activate => {
            cursor::switch(app, order[at]);
            "Switch photo"
        }
    };
    grid::consume(ctx);
    if focus {
        app.review.grid.focus.want = Some(order[at]);
    }
    crate::cull_toast::action(ctx, || text.into());
}

/// Escape drops a selection in the Photos lens before closing it. The open
/// photo selected by itself does not count as one.
pub(crate) fn strip_escape(app: &mut RpeApp, ctx: &Context) -> bool {
    let shown = app.session.active_id();
    let only = shown.is_some_and(|id| app.session.is_selected(id));
    let many = app.session.selection_len() > usize::from(only);
    if app.session.module() != Module::Develop
        || !many
        || !app.review.grid.strip_shown(ctx)
        || app.crop_edit().is_some()
        || app.mask_edit().is_some()
    {
        return false;
    }
    app.session.select([]);
    app.session.set_primary(shown);
    true
}

/// Tell agents which photos these rows show.
pub(super) fn seen(ui: &Ui, rows: &[super::tiles::Row]) {
    let photos = rows.iter().filter_map(|row| match row {
        super::tiles::Row::Tiles(ids) => Some(ids.iter().copied()),
        super::tiles::Row::Header(..) => None,
    });
    crate::agent_requests::commands::drawn(ui, photos.flatten());
}

pub(crate) fn is_mark(action: Action) -> bool {
    matches!(action, Action::Rate(_) | Action::Flag(_) | Action::Label(_))
}

/// The gallery takes rating, flag and label keys too. They are bound under
/// Develop, which is where the rest of that context stays.
pub(crate) fn marks(app: &mut RpeApp, ctx: &Context) {
    if crate::input_owner::dialog_open(app, ctx)
        || egui::Popup::is_any_open(ctx)
        || ctx.any_popup_open()
    {
        return;
    }
    let context = InputContext::Develop;
    for action in crate::keymap_grid::unowned(&app.settings_flow.keymap, context, ctx) {
        if !is_mark(action) || super::marks_blocked(app) {
            continue;
        }
        if let Some(id) = app.mark_anchor().map(|a| a.id) {
            let marked = (id, app.cull_targets().len());
            super::apply_mark(app, action);
            crate::cull_toast::rating(app, ctx, context, action, marked);
        }
    }
}
