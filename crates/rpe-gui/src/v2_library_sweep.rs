//! Selection is a property of the tile surface. A mouse press can travel
//! anywhere inside its tile. Only crossing onto another item starts a sweep.
//! Finger drags remain native scroll gestures and taps retain direct opening.
use super::*;
use egui::{scroll_area::ScrollSource, Response, ScrollArea, Ui};
use picks::Pick;
use std::collections::HashSet;
use tiles::Collection;

pub(super) struct Sweep {
    first: Entry,
    last: Entry,
    module: Module,
    shift: bool,
    append: bool,
    remove: bool,
    crossed: bool,
    /// The photo that was open at the press.
    shown: Option<AssetId>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Entry {
    Photo(AssetId),
    Card(albums::Key),
}

#[derive(Clone, Copy)]
pub(super) enum Items<'a> {
    Collections(&'a [Collection]),
    Gallery(&'a [(String, Vec<AssetId>)]),
    Strip(&'a [AssetId]),
}

pub(super) fn scroll(ui: &Ui) -> ScrollArea {
    touch(ui, ScrollArea::vertical())
}

/// The photo strip scrolls sideways, also with an ordinary mouse wheel.
pub(super) fn scroll_across(ui: &mut Ui) -> ScrollArea {
    ui.style_mut().always_scroll_the_only_direction = true;
    touch(ui, ScrollArea::horizontal())
}

fn touch(ui: &Ui, area: ScrollArea) -> ScrollArea {
    area.scroll_source(ScrollSource {
        drag: ui.input(|i| i.any_touches()),
        ..Default::default()
    })
}

pub(crate) fn deselect(app: &mut RpeApp) {
    app.review.sweep = None;
    let cards = &mut app.review.cards.picks;
    cards.set_cursor(cards.cursor());
    app.session.select([]);
}

pub(super) fn background(app: &mut RpeApp, ui: &Ui) {
    let clicked = ui.interact(
        ui.clip_rect(),
        ui.id().with("empty gallery"),
        // A Tab stop here had no outline and let the lenses fade.
        crate::v2_focus::SURFACE,
    );
    clicked.context_menu(|ui| albums::background_menu(app, ui));
    if clicked.clicked() {
        deselect(app);
        clear_activation(ui);
        ui.ctx().request_repaint();
    }
}

fn clear_activation(ui: &Ui) {
    ui.data_mut(|d| d.remove::<((AssetId, bool), f64)>(egui::Id::new("gallery activation")));
}

pub(super) fn begin(app: &mut RpeApp, ui: &Ui) {
    // A pointer released over chrome, outside the window, or while the
    // filmstrip was closed must never continue its old sweep on reentry.
    if ui.input(|i| {
        i.pointer.primary_pressed() || !(i.pointer.primary_down() || i.pointer.primary_released())
    }) {
        app.review.sweep = None;
    }
}

pub(super) fn activate(
    app: &mut RpeApp,
    ui: &Ui,
    response: &Response,
    id: Entry,
    items: Items<'_>,
) -> bool {
    let module = app.session.module();
    if response.is_pointer_button_down_on()
        && ui.input(|i| i.pointer.primary_pressed() && !i.any_touches())
    {
        let mods = ui.input(|i| i.modifiers);
        app.review.sweep = Some(Sweep {
            first: id,
            last: id,
            module,
            // With Ctrl or Cmd the run that starts here is added or removed.
            shift: mods.shift && !mods.command,
            append: mods.command,
            remove: selected(app, id, items) && (mods.command || several(app, id, items)),
            crossed: false,
            shown: app.session.active_id(),
        });
    }
    if response.clicked() && !app.review.sweep.as_ref().is_some_and(|s| s.crossed) {
        app.review.sweep = None;
        return true;
    }
    if app.review.sweep.is_none() || !ui.rect_contains_pointer(response.interact_rect) {
        return false;
    }
    let Some(mut s) = app.review.sweep.take() else {
        return false;
    };
    if s.module != module || matches!(s.first, Entry::Card(_)) != matches!(id, Entry::Card(_)) {
        return false;
    }
    let release = ui.input(|i| i.pointer.primary_released());
    if id != s.last {
        if !s.crossed {
            clear_activation(ui);
            s.crossed = true;
            start(app, &s, items);
        }
        s.last = id;
        apply(app, &s, items);
        ui.ctx().request_repaint();
    }
    if release {
        // Keyboard focus goes where the cursor went, as it does for a click.
        if s.crossed && module == Module::Library {
            match s.last {
                Entry::Photo(id) => app.review.grid.focus.want = Some(id),
                Entry::Card(key) => app.review.cards.focus.want = Some(key),
            }
        }
        return !s.crossed && id == s.first;
    }
    app.review.sweep = Some(s);
    false
}

fn photos<'a>(id: Entry, items: Items<'a>) -> &'a [AssetId] {
    match (id, items) {
        (Entry::Card(key), Items::Collections(groups)) => groups
            .iter()
            .find(|g| g.filter == key)
            .map_or(&[], |g| &g.ids),
        _ => &[],
    }
}

fn selected(app: &RpeApp, id: Entry, items: Items<'_>) -> bool {
    if let Entry::Photo(id) = id {
        return app.session.is_selected(id);
    }
    let picked = app.session.selection().iter().copied().collect();
    picks::held(photos(id, items), &picked)
}

/// Whether more than the pressed item is selected.
fn several(app: &RpeApp, id: Entry, items: Items<'_>) -> bool {
    app.session.selection_len() > photos(id, items).len().max(1)
}

/// The item pressed first anchors the run, so Shift and an arrow continue it.
fn start(app: &mut RpeApp, s: &Sweep, items: Items<'_>) {
    if s.shift {
        return;
    }
    let toggle = s.remove || s.append;
    match (s.first, items) {
        (Entry::Card(key), Items::Collections(groups)) => {
            let how = if toggle { Pick::Toggle } else { Pick::Only };
            cards::pick(app, groups, how, key);
        }
        (Entry::Photo(id), _) if toggle => app.session.toggle_selected(id),
        (Entry::Photo(id), _) => app.session.select_single(id),
        _ => {}
    }
}

fn apply(app: &mut RpeApp, s: &Sweep, items: Items<'_>) {
    let run = !s.shift && (s.remove || s.append);
    let (first, last) = match (s.first, s.last, items) {
        (_, Entry::Card(key), Items::Collections(groups)) => {
            let how = if run { Pick::Run } else { Pick::Range };
            cards::pick(app, groups, how, key);
            return;
        }
        (Entry::Photo(first), Entry::Photo(last), _) => (first, last),
        _ => return,
    };
    let flat;
    let order = match items {
        Items::Gallery(sections) => {
            let mut seen = HashSet::new();
            flat = sections
                .iter()
                .filter(|(key, _)| !app.browse.is_collapsed(key))
                .flat_map(|(_, ids)| ids)
                .copied()
                .filter(|id| seen.insert(*id))
                .collect::<Vec<_>>();
            flat.as_slice()
        }
        Items::Strip(ids) => ids,
        Items::Collections(_) => return,
    };
    if s.shift {
        app.session.select_range(order, last);
        return;
    }
    if ![first, last].iter().all(|id| order.contains(id)) {
        return;
    }
    if run {
        app.session.extend_range(order, last);
    } else {
        app.session.select_range(order, last);
    }
    if !s.remove {
        app.session.set_primary(Some(first));
    } else if s.module == Module::Develop {
        app.session.set_primary(s.shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modifiers_and_reversal_use_the_original_selection() {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(6);
        app.session.enter_module(Module::Library);
        app.session.select_single(ids[0]);
        let mut s = Sweep {
            first: Entry::Photo(ids[2]),
            last: Entry::Photo(ids[5]),
            module: Module::Library,
            shift: false,
            append: true,
            remove: false,
            crossed: true,
            shown: Some(ids[0]),
        };
        start(&mut app, &s, Items::Strip(&ids));
        apply(&mut app, &s, Items::Strip(&ids));
        assert_eq!(
            app.session.selection(),
            &[ids[0], ids[2], ids[3], ids[4], ids[5]]
        );
        s.last = Entry::Photo(ids[3]);
        apply(&mut app, &s, Items::Strip(&ids));
        assert_eq!(app.session.selection(), &[ids[0], ids[2], ids[3]]);
        // The pressed photo anchors what comes next.
        app.session.select_range(&ids, ids[4]);
        assert_eq!(app.session.selection(), &ids[2..5]);
        // Shift sweeps from the anchor instead of the photo pressed.
        app.session.select_single(ids[0]);
        s.shift = true;
        s.append = false;
        apply(&mut app, &s, Items::Strip(&ids));
        assert_eq!(app.session.selection(), &ids[..4]);
    }
}
