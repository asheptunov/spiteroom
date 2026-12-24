//! Selection is a property of the tile surface. A mouse press can travel
//! anywhere inside its tile. Only crossing onto another item starts a sweep.
//! Finger drags remain native scroll gestures and taps retain direct opening.
use super::*;
use egui::{scroll_area::ScrollSource, Response, ScrollArea, Ui};
use std::collections::HashSet;
use tiles::Collection;

pub(super) struct Sweep {
    first: AssetId,
    last: AssetId,
    module: Module,
    collection: bool,
    shift: bool,
    append: bool,
    remove: bool,
    crossed: bool,
    /// The selection before a sweep over collections.
    initial: Vec<AssetId>,
    /// The photo that was open at the press.
    shown: Option<AssetId>,
}

pub(super) enum Items<'a> {
    Collections(&'a [Collection]),
    Gallery(&'a [(String, Vec<AssetId>)]),
    Strip(&'a [AssetId]),
}

pub(super) fn scroll(ui: &Ui) -> ScrollArea {
    ScrollArea::vertical().scroll_source(ScrollSource {
        drag: ui.input(|i| i.any_touches()),
        ..Default::default()
    })
}

pub(crate) fn deselect(app: &mut RpeApp) {
    app.review.sweep = None;
    app.review.anchor = None;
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
    id: AssetId,
    items: Items<'_>,
) -> bool {
    let collection = matches!(items, Items::Collections(_));
    let module = app.session.module();
    if response.is_pointer_button_down_on()
        && ui.input(|i| i.pointer.primary_pressed() && !i.any_touches())
    {
        let mods = ui.input(|i| i.modifiers);
        app.review.sweep = Some(Sweep {
            first: id,
            last: id,
            module,
            collection,
            // With Ctrl or Cmd the run that starts here is added or removed.
            shift: mods.shift && !mods.command,
            append: mods.command,
            remove: app.session.is_selected(id)
                && (mods.command || app.session.selection_len() > 1),
            crossed: false,
            initial: Vec::new(),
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
    if s.collection != collection || s.module != module {
        return false;
    }
    let release = ui.input(|i| i.pointer.primary_released());
    if id != s.last {
        if !s.crossed {
            clear_activation(ui);
            s.crossed = true;
            if !collection {
                start(app, &s);
            } else if s.remove || s.append {
                s.initial = app.session.selection().to_vec();
            }
        }
        s.last = id;
        apply(app, &s, items);
        ui.ctx().request_repaint();
    }
    if release {
        // Keyboard focus goes where the cursor went, as it does for a click.
        if s.crossed && !collection && module == Module::Library {
            app.review.grid.want_focus = Some(s.last);
        }
        return !s.crossed && id == s.first;
    }
    app.review.sweep = Some(s);
    false
}

/// The photo pressed first anchors the run, so Shift and an arrow continue it.
fn start(app: &mut RpeApp, s: &Sweep) {
    if s.shift {
        return;
    }
    if s.remove || s.append {
        app.session.toggle_selected(s.first);
    } else {
        app.session.select_single(s.first);
    }
}

fn apply(app: &mut RpeApp, s: &Sweep, items: Items<'_>) {
    let range = match items {
        Items::Collections(groups) => {
            let Some(a) = groups
                .iter()
                .position(|g| g.ids.first().copied() == Some(s.first))
            else {
                return;
            };
            let Some(b) = groups
                .iter()
                .position(|g| g.ids.first().copied() == Some(s.last))
            else {
                return;
            };
            if s.shift {
                app.review.anchor.get_or_insert(groups[a].filter);
                select::select_groups(app, groups, &groups[b], true, false);
                return;
            }
            app.review.anchor = Some(groups[a].filter);
            groups[a.min(b)..=a.max(b)]
                .iter()
                .flat_map(|g| g.ids.iter().copied())
                .collect::<Vec<_>>()
        }
        Items::Gallery(_) | Items::Strip(_) => {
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
                Items::Collections(_) => unreachable!(),
            };
            if s.shift {
                app.session.select_range(order, s.last);
                return;
            }
            if ![s.first, s.last].iter().all(|id| order.contains(id)) {
                return;
            }
            if s.remove || s.append {
                app.session.extend_range(order, s.last);
            } else {
                app.session.select_range(order, s.last);
            }
            if !s.remove {
                app.session.set_primary(Some(s.first));
            } else if s.module == Module::Develop {
                app.session.set_primary(s.shown);
            }
            return;
        }
    };
    if s.remove {
        let removed: HashSet<_> = range.into_iter().collect();
        app.session
            .select(s.initial.iter().copied().filter(|id| !removed.contains(id)));
    } else {
        let mut seen = HashSet::new();
        app.session.select(
            s.initial
                .iter()
                .copied()
                .chain(range)
                .filter(|id| seen.insert(*id)),
        );
        app.session.set_active(s.first);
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
            first: ids[2],
            last: ids[5],
            module: Module::Library,
            collection: false,
            shift: false,
            append: true,
            remove: false,
            crossed: true,
            initial: vec![],
            shown: Some(ids[0]),
        };
        start(&mut app, &s);
        apply(&mut app, &s, Items::Strip(&ids));
        assert_eq!(
            app.session.selection(),
            &[ids[0], ids[2], ids[3], ids[4], ids[5]]
        );
        s.last = ids[3];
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
