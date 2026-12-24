//! Import highlights describe the next action. Checks alone drive the importer.
use super::*;
use egui::{vec2, Color32, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui};
use std::collections::BTreeSet;

#[derive(Clone, Default)]
struct Highlights {
    ids: BTreeSet<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    drag: Option<Drag>,
}
#[derive(Clone)]
struct Drag {
    start: usize,
    initial: BTreeSet<usize>,
    remove: bool,
    end: Option<usize>,
}
impl Highlights {
    fn begin(&mut self, i: usize, m: egui::Modifiers) {
        let start = if m.shift { self.anchor.unwrap_or(i) } else { i };
        self.anchor = Some(start);
        self.drag = Some(Drag {
            start,
            initial: if m.command {
                self.ids.clone()
            } else {
                BTreeSet::new()
            },
            remove: m.command && self.ids.contains(&i),
            end: None,
        });
        self.extend(i);
    }
    fn extend(&mut self, i: usize) {
        let Some(drag) = &mut self.drag else { return };
        if drag.end == Some(i) {
            return;
        }
        self.cursor = Some(i);
        drag.end = Some(i);
        self.ids.clone_from(&drag.initial);
        for n in drag.start.min(i)..=drag.start.max(i) {
            if drag.remove {
                self.ids.remove(&n);
            } else {
                self.ids.insert(n);
            }
        }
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
pub(super) fn clear(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| {
        d.remove_temp::<Highlights>(key())
            .is_some_and(|h| !h.ids.is_empty())
    })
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
                        let (tile, check) = ui
                            .push_id(i, |ui| {
                                let marks = (h.ids.contains(&i), h.cursor == Some(i));
                                paint(ui, thumbs, c, *checked, marks, cell)
                            })
                            .inner;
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
                            h.begin(i, mods);
                            ctx.request_repaint();
                        }
                        if over && (down || release) && h.drag.is_some() {
                            h.extend(i);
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
        h = Highlights::default();
    }
    ctx.data_mut(|d| d.insert_temp(key(), h));
}
fn paint(
    ui: &mut Ui,
    thumbs: &mut ThumbStore,
    c: &rpe_catalog::ScanCandidate,
    checked: bool,
    (selected, cursor): (bool, bool),
    size: egui::Vec2,
) -> (Response, Response) {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let name = c.path.file_name().unwrap_or_default().to_string_lossy();
    let enabled = !c.already_imported;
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

#[test]
fn import_navigation_keeps_checks_independent() {
    use crate::keymap::grid::{GridAction, Step};
    let mut flow = crate::import_flow::ImportFlow::new();
    flow.open();
    let ov = flow.overlay.as_mut().unwrap();
    ov.rows = (0..6)
        .map(|i| {
            (
                rpe_catalog::ScanCandidate {
                    path: format!("{i}.ARW").into(),
                    file_size: 1,
                    already_imported: i == 3,
                },
                false,
            )
        })
        .collect();
    let mut h = Highlights::default();
    for extend in [false, true] {
        keyboard(
            &mut h,
            ov,
            (3, 2),
            GridAction::Move {
                to: Step::By { dx: 1, dy: 0 },
                extend,
                keep: false,
            },
        );
    }
    assert_eq!(h.ids.len(), 2);
    assert!(!ov.rows.iter().any(|r| r.1));
    keyboard(&mut h, ov, (3, 2), GridAction::Activate);
    assert_eq!(ov.rows.iter().filter(|r| r.1).count(), 2);
    // Ctrl moves the cursor alone, and Ctrl+Shift adds to the highlight.
    let keys = |to, extend| GridAction::Move {
        to,
        extend,
        keep: true,
    };
    keyboard(&mut h, ov, (3, 2), keys(Step::End, false));
    assert_eq!((h.cursor, h.ids.len()), (Some(5), 2));
    keyboard(&mut h, ov, (3, 2), GridAction::Toggle);
    keyboard(&mut h, ov, (3, 2), keys(Step::Home, false));
    assert_eq!((h.cursor, h.ids.len()), (Some(0), 3));
    keyboard(&mut h, ov, (3, 2), keys(Step::By { dx: 1, dy: 0 }, true));
    assert!(h.ids.contains(&5) && h.ids.contains(&1));
    keyboard(&mut h, ov, (3, 2), GridAction::All);
    assert_eq!(h.ids.len(), 5);
    keyboard(&mut h, ov, (3, 2), GridAction::Activate);
    assert!(!ov.rows.iter().any(|r| r.1));
}
