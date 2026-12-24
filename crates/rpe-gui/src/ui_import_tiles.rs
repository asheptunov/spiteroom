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
}
#[derive(Clone)]
struct Drag {
    how: Pick,
    end: usize,
}
/// The photos that can still be imported. The rest cannot be highlighted.
fn eligible(ov: &ImportOverlay) -> Vec<usize> {
    let rows = ov.rows.iter().enumerate();
    rows.filter_map(|(i, (c, _))| (!c.already_imported).then_some(i))
        .collect()
}
impl Highlights {
    fn pick(&mut self, how: Pick, order: &[usize], i: usize) {
        let items: Vec<Item<'_, usize, usize>> = order
            .iter()
            .map(|n| (*n, std::slice::from_ref(n)))
            .collect();
        self.ids = self.picks.pick(how, &self.ids, &items, i);
    }
    fn begin(&mut self, ov: &ImportOverlay, i: usize, m: egui::Modifiers) {
        let how = Pick::clicked(m);
        self.pick(how, &eligible(ov), i);
        self.drag = Some(Drag {
            how: how.dragged(),
            end: i,
        });
    }
    fn extend(&mut self, ov: &ImportOverlay, i: usize) {
        let Some(drag) = &mut self.drag else { return };
        if drag.end == i {
            return;
        }
        drag.end = i;
        let how = drag.how;
        self.pick(how, &eligible(ov), i);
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
    let (press, down, release, touch, mods) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.any_touches(),
            i.modifiers,
        )
    });
    if !down && !release || press {
        h.drag = None;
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
    let target = cmd.and_then(|cmd| {
        crate::keymap::grid::consume(&ctx);
        keyboard(&mut h, ov, (cols, page), cmd)
    });
    if target.is_some() {
        h.focus.want = target;
    }
    let mut hit = false;
    let stride = cell.y + gap;
    let rows = ov.rows.len().div_ceil(cols);
    let scroll = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: touch,
            ..Default::default()
        })
        .show_viewport(ui, |ui, viewport| {
            ui.set_min_height(2. * pad + stride * rows as f32);
            if let Some(i) = target {
                ui.scroll_to_rect(
                    Rect::from_min_size(
                        ui.max_rect().min + vec2(0., (i / cols) as f32 * stride),
                        vec2(1., stride + 2. * pad),
                    ),
                    None,
                );
            }
            let first = ((viewport.top() - pad) / stride).floor() as usize;
            let last = ((viewport.bottom() - pad) / stride).ceil() as usize;
            ui.add_space(pad + first as f32 * stride);
            for row in first..last.min(rows) {
                ui.horizontal(|ui| {
                    for i in (row * cols)..((row + 1) * cols).min(ov.rows.len()) {
                        let (c, checked) = &ov.rows[i];
                        let dup = c.already_imported;
                        let marks = (h.ids.contains(&i), h.picks.cursor() == Some(i));
                        let (tile, check) = paint(ui, thumbs, (i, c), *checked, marks, cell);
                        if h.focus.sync(ui, &tile, i) {
                            h.picks.set_cursor(Some(i));
                            ctx.request_repaint();
                        }
                        let over = ui.rect_contains_pointer(tile.rect);
                        hit |= over;
                        if check.clicked() && !dup {
                            h.toggle(ov, i);
                            ctx.request_repaint();
                        } else if !dup
                            && (press
                                && !touch
                                && tile.is_pointer_button_down_on()
                                && !ui.rect_contains_pointer(check.rect)
                                || tile.clicked() && h.drag.is_none())
                        {
                            h.begin(ov, i, mods);
                            ctx.request_repaint();
                        }
                        if over && (down || release) && h.drag.is_some() {
                            h.extend(ov, i);
                            // Focus follows the click, as it does the keys.
                            if release && h.picks.cursor() == Some(i) {
                                h.focus.take(&tile);
                            }
                        }
                    }
                });
            }
            crate::v2_library::fade_edges(ui, bounds, pad, stride * rows as f32);
        });
    v2::settle_scroll(&ctx, scroll);
    if release {
        h.drag = None;
    }
    if press && !hit && ui.rect_contains_pointer(bounds.shrink2(vec2(12., 0.))) {
        h.release();
    }
    ctx.data_mut(|d| d.insert_temp(key(), h));
}
fn paint(
    ui: &mut Ui,
    thumbs: &mut ThumbStore,
    (i, c): (usize, &rpe_catalog::ScanCandidate),
    checked: bool,
    (selected, cursor): (bool, bool),
    size: egui::Vec2,
) -> (Response, Response) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let name = c.path.file_name().unwrap_or_default().to_string_lossy();
    let enabled = !c.already_imported;
    // Named by file, so keyboard focus stays with it as rows scroll. Photos
    // already in the catalog are passed over.
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let r = ui.interact(rect, Id::new(("import tile", i)), sense);
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            enabled,
            selected,
            format!("Highlight {name}"),
        )
    });
    let ink = ui.visuals().strong_text_color();
    let p = ui.painter_at(rect);
    let image = Rect::from_min_max(rect.min + vec2(7., 7.), rect.max - vec2(7., 33.));
    let (tex, pending) = thumbs.lookup(ThumbKey::Path(c.path.clone()), ui.is_rect_visible(rect));
    let fitted = Rect::from_center_size(
        image.center(),
        tex.as_ref()
            .map_or(image.size(), |t| fit_size(t.size_vec2(), image.size())),
    );
    let center = fitted.right_top() + vec2(-13., 13.);
    let check = ui.interact(
        Rect::from_center_size(center, vec2(34., 34.)),
        r.id.with("check"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    check.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, name.as_ref())
    });
    let duration = if v2::motion(ui.ctx()) { 0.14 } else { 0. };
    let blend = |salt, on| {
        ui.ctx()
            .animate_bool_with_time(r.id.with(salt), on, duration)
    };
    let hover = blend("hover", r.hovered() || check.hovered());
    // Virtualized cells may return after many frames. Don't resume an
    // offscreen selection animation with its stale starting value.
    let frame = ui.ctx().cumulative_pass_nr();
    let last = ui.data_mut(|d| {
        let id = r.id.with("last drawn");
        let old = d.get_temp::<u64>(id);
        d.insert_temp(id, frame);
        old
    });
    let edge = ui.ctx().animate_bool_with_time(
        r.id.with("edge"),
        selected,
        if last == frame.checked_sub(1) {
            duration
        } else {
            0.
        },
    );
    // As in the gallery: highlighted is filled, the cursor is an outline.
    let ringed = cursor || r.has_focus();
    crate::v2_library::cursor::marks(ui, rect, edge, hover, ringed);
    let bright = blend("checked", checked);
    if let Some(tex) = tex {
        let dest = Rect::from_center_size(
            fitted.center(),
            fitted.size() * (1. + hover * 0.025 - edge * 0.016),
        );
        p.image(
            tex.id(),
            dest,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE.gamma_multiply(0.33 + 0.67 * bright),
        );
    } else {
        p.text(
            image.center(),
            egui::Align2::CENTER_CENTER,
            if pending { "…" } else { "No preview" },
            egui::FontId::proportional(13.),
            ink,
        );
    }
    let label = if enabled {
        name.as_ref()
    } else {
        "Already in catalog"
    };
    let galley = p.layout_job(egui::text::LayoutJob::simple_singleline(
        truncate(label, 20),
        egui::FontId::proportional(13.),
        ink,
    ));
    p.galley(
        rect.center_bottom() - vec2(galley.size().x / 2., 25.),
        galley,
        ink,
    );
    let box_rect = Rect::from_center_size(center, vec2(21., 21.));
    p.rect_filled(box_rect, 5, Color32::from_black_alpha(180));
    p.rect_stroke(
        box_rect,
        5,
        Stroke::new(
            if check.has_focus() || check.hovered() {
                2.5
            } else {
                1.3
            },
            Color32::WHITE,
        ),
        StrokeKind::Inside,
    );
    if checked {
        p.add(egui::Shape::line(
            vec![
                center + vec2(-5., 0.),
                center + vec2(-1., 4.),
                center + vec2(6., -4.),
            ],
            (2., Color32::WHITE),
        ));
    }
    (
        r.on_hover_text(name.as_ref()),
        check.on_hover_text(if enabled {
            "Include this photo or the highlighted group"
        } else {
            "Already in catalog"
        }),
    )
}

#[cfg(test)]
#[path = "ui_import_tiles_tests.rs"]
mod tests;
