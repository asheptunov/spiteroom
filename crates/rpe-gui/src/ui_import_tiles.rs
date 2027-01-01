//! Import highlights describe the next action. Checks alone drive the importer.
use super::*;
use crate::v2_library::picks::{Focus, Item, Pick, Picks};
use egui::{vec2, Color32, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui};

#[derive(Clone, Default)]
struct Highlights {
    ids: Vec<usize>,
    picks: Picks<usize, usize>,
    focus: Focus<usize>,
    drag: Option<Drag>,
    check_press: Option<CheckPress>,
    /// Columns, the first photo in the topmost whole row, and how far the row
    /// stands below the scroll position.
    top: (usize, usize, f32),
}
#[derive(Clone)]
struct CheckPress {
    photo: usize,
    origin: egui::Pos2,
    time: f64,
}

#[derive(Clone)]
struct Drag {
    how: Pick,
    end: usize,
}
impl Highlights {
    fn pick(&mut self, how: Pick, order: &[usize], i: usize) {
        let items: Vec<Item<'_, usize, usize>> = order
            .iter()
            .map(|n| (*n, std::slice::from_ref(n)))
            .collect();
        self.ids = self.picks.pick(how, &self.ids, &items, i);
    }
    fn begin(&mut self, order: &[usize], i: usize, m: egui::Modifiers) {
        let how = Pick::clicked(m);
        self.pick(how, order, i);
        self.drag = Some(Drag {
            how: how.dragged(),
            end: i,
        });
    }
    fn extend(&mut self, order: &[usize], i: usize) {
        let Some(drag) = &mut self.drag else { return };
        if drag.end == i {
            return;
        }
        drag.end = i;
        let how = drag.how;
        self.pick(how, order, i);
    }
    /// Drop the highlight and keep the position.
    fn release(&mut self) -> bool {
        self.drag = None;
        self.picks.set_cursor(self.picks.cursor());
        !std::mem::take(&mut self.ids).is_empty()
    }
    fn toggle(&self, ov: &mut ImportOverlay, i: usize) {
        let value = !ov.rows[i].1;
        if self.ids.contains(&i) {
            for &n in &self.ids {
                if let Some((c, checked)) = ov.rows.get_mut(n) {
                    *checked = value && !c.already_imported;
                }
            }
        } else if !ov.rows[i].0.already_imported {
            ov.rows[i].1 = value;
        }
    }
}
#[path = "ui_import_keys.rs"]
mod keys;
use keys::keyboard;
fn key() -> Id {
    Id::new("import highlights")
}
/// Forget everything, for a new list of files.
pub(super) fn clear(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Highlights>(key()));
}
/// Escape. False when nothing was highlighted.
pub(super) fn release(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Highlights>(key()).release())
}
/// Whether the keyboard is free for the grid.
pub(super) fn owns_keys(ctx: &egui::Context) -> bool {
    let h = ctx.data(|d| d.get_temp::<Highlights>(key()));
    h.unwrap_or_default().focus.owns_keys(ctx)
}

pub(super) fn grid(
    ui: &mut Ui,
    ov: &mut ImportOverlay,
    thumbs: &mut ThumbStore,
    pad: f32,
    cmd: Option<crate::keymap::grid::GridAction>,
) {
    let ctx = ui.ctx().clone();
    let mut h = ctx
        .data_mut(|d| d.remove_temp::<Highlights>(key()))
        .unwrap_or_default();
    let (press, down, release, touch, mods, pointer, time) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.any_touches(),
            i.modifiers,
            i.pointer.interact_pos(),
            i.time,
        )
    });
    if !down && !release || press {
        h.drag = None;
        h.check_press = None;
    }
    // Keep a small mouse movement within a checkbox from cancelling its click.
    // Once a drag exceeds the tolerance, returning to the checkbox won't toggle it.
    const CHECK_CLICK_TRAVEL: f32 = 10.;
    if touch
        || h.check_press.as_ref().is_some_and(|check| {
            time - check.time > ctx.options(|o| o.input_options.max_click_duration)
                || pointer.is_none_or(|p| p.distance(check.origin) > CHECK_CLICK_TRAVEL)
        })
    {
        h.check_press = None;
    }
    let bounds = ui.max_rect();
    let gap = 10.;
    ui.spacing_mut().item_spacing = vec2(gap, gap);
    let width = (bounds.width() - 17.).max(1.);
    let size = crate::v2_library::grid_keys::size(&ctx, true);
    let cols = ((width / size) as usize).max(1);
    let cell = vec2(
        ((width + gap) / cols as f32 - gap).floor().max(1.),
        153. * size / 175.,
    );
    let page = (bounds.height() / (cell.y + gap)).floor().max(1.) as usize;
    let stride = cell.y + gap;
    let layout = groups::layout(ui, ov, cols, stride);
    let order: Vec<_> = layout
        .order
        .iter()
        .copied()
        .filter(|&i| !ov.rows[i].0.already_imported)
        .collect();
    let visible: std::collections::HashSet<_> = order.iter().copied().collect();
    h.ids.retain(|i| visible.contains(i));
    let mut hovered = None;
    let target = cmd.and_then(|cmd| {
        crate::keymap::grid::consume(&ctx);
        keyboard(&mut h, ov, &layout, (cols, page), cmd)
    });
    if target.is_some() {
        h.focus.want = target;
    }
    let jump = ov.gallery.jump.take().or(target);
    let mut hit = false;

    let mut scroll = egui::ScrollArea::vertical();
    if h.top.0 != cols && h.top.0 > 0 {
        // Stay at the same photos when a panel kept open narrows the grid.
        if let Some(row) = layout.row_of(h.top.1) {
            scroll = scroll.vertical_scroll_offset((layout.offsets[row] - h.top.2).max(0.));
        }
    }
    let scroll = scroll
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: touch,
            ..Default::default()
        })
        .show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            ui.set_min_height(2. * pad + layout.height);
            if let Some((id, y)) = layout.first_from(viewport.top() - pad) {
                h.top = (cols, id, y - viewport.top());
            }
            if let Some(row) = jump.and_then(|id| layout.row_of(id)) {
                ui.scroll_to_rect(
                    Rect::from_min_size(
                        origin + vec2(0., layout.offsets[row]),
                        vec2(1., stride + 2. * pad),
                    ),
                    None,
                );
            }
            let first = layout
                .offsets
                .partition_point(|&at| at + pad <= viewport.top())
                .saturating_sub(1);
            let end = layout
                .offsets
                .partition_point(|&at| at + pad < viewport.bottom())
                .min(layout.rows.len());
            let pinned = layout.pinned(viewport.top());
            let mut headers = vec![];
            if let Some((row, y)) = pinned {
                headers.push((row, y));
            }
            for row in first..end {
                let y = layout.offsets[row];
                let rect = Rect::from_min_size(
                    origin + vec2(0., pad + y),
                    vec2(width, layout.offsets[row + 1] - y - gap),
                );
                let ids = match &layout.rows[row] {
                    groups::Row::Header(_) => {
                        if pinned.is_none_or(|(r, _)| r != row) {
                            headers.push((row, y));
                        }
                        continue;
                    }
                    groups::Row::Photos(ids) => ids,
                };
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(row)
                        .max_rect(rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        let covered = pinned.map(|(r, start)| {
                            origin.y + pad + start + layout.offsets[r + 1] - layout.offsets[r]
                        });
                        for &i in ids {
                            let (c, checked) = &ov.rows[i];
                            let dup = c.already_imported;
                            let marks = (h.ids.contains(&i), h.picks.cursor() == Some(i));
                            let (tile, check) = paint(ui, thumbs, (i, c), *checked, marks, cell);
                            if h.focus.sync(ui, &tile, i) {
                                h.picks.set_cursor(Some(i));
                                ctx.request_repaint();
                            }
                            if covered.is_some_and(|bottom| {
                                ui.ctx().pointer_hover_pos().is_some_and(|p| p.y < bottom)
                            }) {
                                continue;
                            }
                            // Bridge the visual gutters only for scrubbing. Checkboxes and
                            // selection keep their original hit targets.
                            if ui.rect_contains_pointer(tile.rect.expand(gap * 0.5)) {
                                hovered = Some(i);
                            }
                            if ov.gallery.split_tile(ui, i, &tile) {
                                continue;
                            }
                            let over = ui.rect_contains_pointer(tile.rect);
                            hit |= over;
                            if !dup && press && !touch && check.is_pointer_button_down_on() {
                                h.check_press = pointer.map(|origin| CheckPress {
                                    photo: i,
                                    origin,
                                    time,
                                });
                            }
                            let check_released = release
                                && h.check_press.as_ref().is_some_and(|p| p.photo == i)
                                && ui.rect_contains_pointer(check.interact_rect);
                            if !dup && (check.clicked() || check_released) {
                                h.check_press = None;
                                h.toggle(ov, i);
                                ctx.request_repaint();
                            } else if !dup
                                && (press
                                    && !touch
                                    && tile.is_pointer_button_down_on()
                                    && !ui.rect_contains_pointer(check.rect)
                                    || tile.clicked() && h.drag.is_none())
                            {
                                h.begin(&order, i, mods);
                                ctx.request_repaint();
                            }
                            if over && (down || release) && h.drag.is_some() {
                                h.extend(&order, i);
                                // Focus follows the click, as it does the keys.
                                if release && h.picks.cursor() == Some(i) {
                                    h.focus.take(&tile);
                                }
                            }
                        }
                    },
                );
            }
            for (row, y) in headers {
                let groups::Row::Header(n) = layout.rows[row] else {
                    continue;
                };
                let rect = Rect::from_min_size(
                    origin + vec2(0., pad + y),
                    vec2(width, layout.offsets[row + 1] - layout.offsets[row] - gap),
                );
                if pinned.is_some_and(|(r, _)| r == row) {
                    let glass = rect.expand2(vec2(0., gap * 0.5));
                    ui.interact(
                        glass,
                        ui.id().with("sticky shield"),
                        crate::v2_focus::SURFACE,
                    );
                    ui.painter()
                        .rect_filled(glass, 10., v2::glass_color(ui.ctx(), 255));
                }
                hit |= groups::header(ui, rect, &mut ov.gallery, &layout.sections[n]);
            }
            crate::v2_library::fade_edges(ui, bounds, pad, layout.height);
        });
    if ov.gallery.hovered != hovered {
        ov.gallery.hovered = hovered;
        ctx.request_repaint();
    }
    v2::settle_scroll(&ctx, scroll);
    if release {
        h.drag = None;
    }
    if press && !hit && ui.rect_contains_pointer(bounds.shrink2(vec2(12., 0.))) {
        h.release();
    }
    ctx.data_mut(|d| d.insert_temp(key(), h));
}
#[path = "ui_import_tile.rs"]
mod tile;
use tile::paint;
#[cfg(test)]
#[path = "ui_import_tiles_tests.rs"]
mod tests;
