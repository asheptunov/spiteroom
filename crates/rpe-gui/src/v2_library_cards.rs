//! The Collections overview: a card for each collection, with the gallery's
//! rules for position and selection (#628). Selecting a card selects its photos.
use super::{
    picks::{Focus, Item, Pick, Picks},
    tiles::{captions, padding, size, tile, Card, Collection},
    *,
};
use crate::keymap_grid::{self as grid, GridAction};
use egui::{vec2, Align2, Color32, FontId, Id, Rect, Response, Ui};
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct Cards {
    pub(super) picks: Picks<albums::Key, AssetId>,
    pub(super) focus: Focus<albums::Key>,
    /// Where the cursor's card was, for when that card goes away.
    index: usize,
    cols: usize,
    /// Scroll the cursor into view on the next draw.
    reveal: bool,
    /// A collection was opened from here, so Back returns to its card.
    pub(super) opened: bool,
}

fn items(groups: &[Collection]) -> Vec<Item<'_, albums::Key, AssetId>> {
    groups.iter().map(|g| (g.filter, &g.ids[..])).collect()
}

pub(super) fn pick(app: &mut RpeApp, groups: &[Collection], how: Pick, to: albums::Key) {
    let picked = app.session.selection();
    let next = app.review.cards.picks.pick(how, picked, &items(groups), to);
    // The photo position of the gallery is not in sight, so leave it alone.
    let photo = app.session.cursor();
    app.session.select(next);
    app.session.set_cursor(photo);
}

/// Show a collection with the cursor on its first photo and nothing selected.
/// Otherwise a double-click would leave every photo in it selected.
fn open(app: &mut RpeApp, group: &Collection) {
    let cards = &mut app.review.cards;
    cards.picks.set_cursor(Some(group.filter));
    cards.opened = true;
    albums::open(app, group);
    app.session.select([]);
    app.session.set_cursor(group.ids.first().copied());
    app.review.grid.want_first(group.ids.first().copied());
}

/// Keep the cursor on a card that is on screen.
fn keep_place(app: &mut RpeApp, ui: &Ui, groups: &[Collection], cols: usize) {
    let cards = &mut app.review.cards;
    if std::mem::take(&mut cards.opened) {
        cards.reveal = true;
        cards.focus.want = cards.picks.cursor();
    }
    cards.reveal |= std::mem::replace(&mut cards.cols, cols) != cols;
    let Some(cursor) = cards.picks.cursor() else {
        return;
    };
    if let Some(at) = groups.iter().position(|g| g.filter == cursor) {
        cards.index = at;
        return;
    }
    cards.index = cards.index.min(groups.len().saturating_sub(1));
    let next = groups.get(cards.index).map(|g| g.filter);
    if cards.focus.on_tile(ui.ctx()) {
        cards.focus.want = next;
    }
    cards.picks.set_cursor(next);
    cards.reveal = true;
}

fn keys(app: &mut RpeApp, ui: &Ui, groups: &[Collection], (cols, page): (usize, usize)) {
    let ctx = ui.ctx();
    if grid_keys::blocked(app, ctx) || !app.review.cards.focus.owns_keys(ctx) {
        return;
    }
    let cmd = match grid::read(ctx, &app.settings_flow.keymap) {
        // Select all has its own action, which covers every photo.
        None | Some(GridAction::All) => return,
        Some(cmd) => cmd,
    };
    grid::consume(ctx);
    let current = app.review.cards.picks.cursor();
    let current = current.and_then(|c| groups.iter().position(|g| g.filter == c));
    let mut at = current.unwrap_or(0);
    let text = match cmd {
        GridAction::Move { to, extend, keep } => {
            at = grid::step(current, groups.len(), cols, page, to);
            let id = groups[at].filter;
            match (extend, keep) {
                (false, _) => {
                    app.review.cards.picks.set_cursor(Some(id));
                    "Move"
                }
                (true, false) => {
                    pick(app, groups, Pick::Range, id);
                    "Extend selection"
                }
                (true, true) => {
                    pick(app, groups, Pick::Run, id);
                    "Add to or remove from selection"
                }
            }
        }
        GridAction::Activate => {
            open(app, &groups[at]);
            close(ctx);
            ctx.request_repaint();
            crate::cull_toast::action(ctx, || "Open collection".into());
            return;
        }
        GridAction::Toggle | GridAction::All => {
            pick(app, groups, Pick::Toggle, groups[at].filter);
            "Toggle selection"
        }
    };
    let cards = &mut app.review.cards;
    cards.index = at;
    cards.reveal = true;
    cards.focus.want = Some(groups[at].filter);
    crate::cull_toast::action(ctx, || text.into());
}

pub(super) fn overviews(app: &mut RpeApp, ui: &mut Ui, groups: &[Collection]) {
    let (cols, cell) = size(ui);
    let pad = padding(ui);
    let outer = ui.clip_rect();
    let stride = cell.y + ui.spacing().item_spacing.y;
    let rows = groups.len().div_ceil(cols);
    let page = (ui.available_height() / stride).floor().max(1.) as usize;
    keep_place(app, ui, groups, cols);
    keys(app, ui, groups, (cols, page));
    if app.browse.library_filter().is_some() {
        // Enter just opened one.
        return;
    }
    let reveal = std::mem::take(&mut app.review.cards.reveal);
    let picked: HashSet<_> = app.session.selection().iter().copied().collect();
    sweep::scroll(ui)
        .id_salt("v2-imports")
        .show_viewport(ui, |ui, viewport| {
            let height = pad * 2. + stride * rows as f32;
            ui.set_min_height(height);
            crate::agent_requests::commands::scrolled(ui, viewport, height);
            if reveal && app.review.cards.picks.cursor().is_some() {
                let row = app.review.cards.index / cols;
                let top = ui.max_rect().min + vec2(0., row as f32 * stride);
                let size = vec2(1., cell.y + 2. * pad);
                ui.scroll_to_rect(Rect::from_min_size(top, size), None);
            }
            let first = ((viewport.top() - pad) / stride).floor() as usize;
            let last = ((viewport.bottom() - pad) / stride).ceil() as usize;
            ui.add_space(pad + first as f32 * stride);
            for row in first..last.min(rows) {
                ui.horizontal(|ui| {
                    for group in groups.iter().skip(row * cols).take(cols) {
                        card(app, ui, groups, group, (cell, &picked));
                    }
                });
            }
            fade_edges(ui, outer, pad, stride * rows as f32);
        });
}

fn card(
    app: &mut RpeApp,
    ui: &mut Ui,
    groups: &[Collection],
    group: &Collection,
    (cell, picked): (egui::Vec2, &HashSet<AssetId>),
) {
    // Named by collection, so keyboard focus stays with it as rows move.
    let key = Id::new(("collection card", format!("{:?}", group.filter)));
    let cursor = app.review.cards.picks.cursor() == Some(group.filter);
    let response = if let Some(&cover) = group.ids.first() {
        let card = Card {
            name: &group.name,
            count: &format!("{} photos", group.ids.len()),
            selected: super::picks::held(&group.ids, picked),
            cursor,
        };
        tile(app, ui, cover, cell, (key, Some(card)))
    } else {
        empty(ui, &group.name, cell, (key, cursor))
    };
    if app.review.cards.focus.sync(ui, &response, group.filter) {
        app.review.cards.picks.set_cursor(Some(group.filter));
    }
    let mut opened = false;
    let item = sweep::Entry::Card(group.filter);
    if sweep::activate(app, ui, &response, item, sweep::Items::Collections(groups)) {
        let how = Pick::clicked(ui.input(|i| i.modifiers));
        pick(app, groups, how, group.filter);
        app.review.cards.focus.take(&response);
        opened = select::opens(ui, &response, response.id.value() as i64, true);
        crate::cull_toast::action(ui.ctx(), || {
            if opened {
                "Open collection"
            } else {
                "Select collection"
            }
            .into()
        });
    }
    response.context_menu(|ui| opened |= menu(app, ui, group));
    if opened {
        ui.data_mut(|d| d.insert_temp(Id::new("gallery activation rect"), response.rect));
        open(app, group);
    }
}

fn menu(app: &mut RpeApp, ui: &mut Ui, group: &Collection) -> bool {
    crate::v2::menu(ui);
    if let albums::Key::Album(id) = group.filter {
        super::shoots::card(app, ui, id);
    }
    let open = crate::mouse_click::button(ui, "Open collection");
    if open {
        ui.close();
    }
    if crate::mouse_click::button(ui, "Rename collection…") {
        let name = group.name.clone();
        app.review.add = Some(albums::Dialog::Name(Some(group.filter), name, vec![]));
        ui.close();
    }
    let Some(&cover) = group.ids.first() else {
        return open;
    };
    let targets = if app.session.is_selected(cover) {
        app.session.selection()
    } else {
        group.ids.as_slice()
    };
    let count = targets.len();
    if ui.button(format!("Review {count} photos")).clicked() {
        let ids = targets.to_vec();
        review::start(app, ids);
        ui.close();
    } else if ui.button(format!("Export {count} photos…")).clicked() {
        app.open_export_dialog_for(targets.to_vec());
        ui.close();
    }
    open
}

/// A card for a collection with no photos to show.
fn empty(ui: &mut Ui, name: &str, cell: egui::Vec2, (key, cursor): (Id, bool)) -> Response {
    let (rect, _) = ui.allocate_exact_size(cell, egui::Sense::hover());
    let response = ui.interact(rect, key, egui::Sense::click());
    let hover = f32::from(response.hovered());
    super::cursor::marks(ui, rect, 0., hover, cursor || response.has_focus());
    let paint = ui.painter_at(rect);
    let image = Rect::from_min_max(rect.min + vec2(7., 7.), rect.max - vec2(7., 57.));
    paint.rect_filled(image, 4, Color32::from_black_alpha(33));
    let ink = ui.visuals().text_color();
    let font = FontId::proportional(14.);
    paint.text(
        image.center(),
        Align2::CENTER_CENTER,
        "No photos",
        font,
        ink,
    );
    captions(ui, rect, name, "0 photos");
    crate::thumb_names::speak(&response, &format!("{name} No photos"), false);
    response.on_hover_text(name)
}

#[cfg(test)]
#[path = "v2_library_cards_tests.rs"]
mod tests;
