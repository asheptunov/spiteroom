//! Session controls and a single finishing pass for egui widgets and transient layers.
use crate::v2_glass::{frost, rounded_rim};
use egui::{Color32, Context, Id, LayerId, Order, Shape, Theme, ThemePreference, Ui};
use std::sync::Arc;

pub(crate) fn light(ctx: &Context) -> bool {
    ctx.theme() == Theme::Light
}
pub(crate) fn glass_color(ctx: &Context, alpha: u8) -> Color32 {
    if !super::enabled(ctx) {
        ctx.global_style().visuals.window_fill
    } else if light(ctx) {
        Color32::from_rgba_unmultiplied(248, 248, 250, alpha)
    } else {
        Color32::from_rgba_unmultiplied(36, 36, 39, alpha)
    }
}
pub(crate) fn motion(ctx: &Context) -> bool {
    !ctx.data(|d| d.get_temp(Id::new("low motion")).unwrap_or(false))
}
pub(crate) fn instant(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(Id::new("quick collapse")).unwrap_or(false))
}
pub(crate) fn appearance(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let theme = ctx.options(|o| o.theme_preference);
    let width = ui.available_width();
    let select = |ui: &mut Ui| {
        if let Some(next) = super::segment(
            ui,
            Id::new("scheme"),
            theme,
            &[
                (ThemePreference::Dark, "Dark"),
                (ThemePreference::Light, "Light"),
                (ThemePreference::System, "Match system"),
            ],
        ) {
            crate::settings::appearance::set_theme(&ctx, next);
            ctx.data_mut(|d| d.insert_temp(Id::new("scheme preference"), next));
        }
    };
    if width < 410. {
        crate::ui_settings_overlay::jump_target("Appearance", ui.label("Appearance"));
        select(ui);
    } else {
        ui.horizontal(|ui| {
            crate::ui_settings_overlay::jump_target("Appearance", ui.label("Appearance"));
            ui.add_space((ui.available_width() - 296.).max(0.));
            select(ui);
        });
    }
    crate::v2_glass::option(ui);
}

pub(super) fn motion_setting(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let mut low = !motion(&ctx);
    if crate::ui_settings_overlay::jump_target(
        "Reduce motion",
        super::toggle(ui, &mut low, "Reduce motion"),
    )
    .changed()
    {
        ctx.data_mut(|d| d.insert_temp(Id::new("low motion"), low));
        for t in [Theme::Dark, Theme::Light] {
            ctx.style_mut_of(t, |s| s.animation_time = if low { 0. } else { 0.21 });
        }
    }
}

pub(super) fn collapse_setting(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let mut quick = instant(&ctx);
    let label = "Collapse unpinned panels immediately on exit";
    if crate::ui_settings_overlay::jump_target(label, super::toggle(ui, &mut quick, label))
        .changed()
    {
        ctx.data_mut(|d| d.insert_temp(Id::new("quick collapse"), quick));
    }
}

pub(super) fn install(ctx: &Context) {
    let key = Id::new("glass finishing pass");
    let previous = ctx.style_of(Theme::Light);
    ctx.data_mut(|d| d.insert_temp(key.with("light"), previous));
    let mut style = (*ctx.style_of(Theme::Dark)).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.window_corner_radius = 22.into();
    style.visuals.menu_corner_radius = 18.into();
    for state in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        state.corner_radius = 18.into();
        state.bg_stroke.width = 1.;
    }
    let w = &mut style.visuals.widgets;
    w.inactive.bg_stroke = egui::Stroke::new(1., Color32::from_black_alpha(46));
    w.inactive.weak_bg_fill = Color32::from_black_alpha(24);
    w.hovered.weak_bg_fill = Color32::from_black_alpha(39);
    // Slider rails use bg_fill, distinct from buttons' weak_bg_fill.
    w.inactive.bg_fill = Color32::from_gray(130);
    w.hovered.bg_fill = Color32::from_gray(84);
    w.active.bg_fill = Color32::from_gray(44);
    ctx.set_style_of(Theme::Light, style);
    if let Some(theme) = ctx.data(|d| d.get_temp::<ThemePreference>(Id::new("scheme preference"))) {
        ctx.set_theme(theme);
    }
    if !motion(ctx) {
        for t in [Theme::Dark, Theme::Light] {
            ctx.style_mut_of(t, |s| s.animation_time = 0.);
        }
    }
    if ctx.data_mut(|d| {
        let old = d.get_temp::<bool>(key);
        d.insert_temp(key, true);
        old.is_none()
    }) {
        ctx.on_end_pass(
            "glass controls",
            Arc::new(|ui| {
                if super::enabled(ui.ctx()) {
                    finish(ui.ctx());
                }
            }),
        );
    }
}
pub(super) fn restore(ctx: &Context) {
    if let Some(style) = ctx.data_mut(|d| {
        d.remove_temp::<Arc<egui::Style>>(Id::new("glass finishing pass").with("light"))
    }) {
        ctx.set_style_of(Theme::Light, style);
    }
    ctx.data_mut(|d| d.remove_by_type::<Layers>());
}

#[derive(Clone)]
struct Transient {
    layer: LayerId,
    started: f64,
    closed: Option<f64>,
    shapes: Vec<egui::epaint::ClippedShape>,
}
type Layers = Vec<Transient>;

fn finish(ctx: &Context) {
    let pointer = ctx.pointer_hover_pos();
    let layers = ctx.memory(|m| m.layer_ids().collect::<Vec<_>>());
    let now = ctx.input(|i| i.time);
    let key = Id::new("popup ghosts");
    let mut old = ctx
        .data_mut(|d| d.remove_temp::<Layers>(key))
        .unwrap_or_default();
    let ctx_file_anchor = ctx.data(|d| d.get_temp::<egui::Pos2>(Id::new("file center")));
    let mut next = Vec::new();
    let animate = motion(ctx);
    let blur = frost::enabled(ctx);
    for &layer in &layers {
        let transient = matches!(layer.order, Order::Foreground | Order::Tooltip);
        let area = ctx.memory(|m| m.area_rect(layer.id));
        let mut items = ctx
            .graphics(|g| {
                g.get(layer).map(|l| {
                    l.all_entries()
                        .enumerate()
                        .filter_map(|(idx, e)| {
                            let (r, shadow) = surface::parts(&e.shape)?;
                            let rect = r.rect;
                            if r.brush.is_some()
                                || r.blur_width > 0.
                                || r.fill.a() == 0
                                || rect.height() < 19.
                                || rect.width() < 20.
                                || !rect.intersects(e.clip_rect)
                            {
                                return None;
                            }
                            let panel = r.corner_radius.nw > 0
                                && surface::outer(rect, area, shadow.is_some())
                                // A shadow marks a panel that floats over the page,
                                // even one painted in the page's own layer.
                                && (shadow.is_some()
                                    || (transient && rect.width() > 48.)
                                    || (layer.order == Order::Middle
                                        && rect.height() > 55.
                                        && rect.width() > 105.));
                            let button = rect.height() <= 55.
                                && r.corner_radius.nw >= 3
                                && pointer.is_some_and(|p| rect.expand(9.).contains(p));
                            (panel || button).then_some((idx, r.clone(), panel, shadow.cloned()))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .unwrap_or_default();
        // Only the outer frame gets a backdrop. Preserve the colors of nested controls.
        let frame = items
            .iter()
            .filter(|(_, _, p, _)| *p)
            .max_by(|a, b| a.1.rect.area().total_cmp(&b.1.rect.area()))
            .map(|i| i.0);
        for (idx, mut rect, _, shadow) in items.drain(..) {
            let panel = frame == Some(idx);
            if !panel && !pointer.is_some_and(|p| rect.rect.expand(9.).contains(p)) {
                continue;
            }
            let mut shapes: Vec<_> = shadow.into_iter().collect();
            let bounds = rect.rect;
            if panel && blur {
                shapes.extend(frost::backdrop(ctx, bounds, rect.corner_radius.nw, 1.));
                if transient {
                    shapes.extend(diffuse(ctx, &layers, layer, bounds));
                }
                rect.fill = glass_color(ctx, 215);
            }
            let corners = rect.corner_radius;
            shapes.push(Shape::Rect(rect));
            if let Some(pos) = pointer.filter(|_| animate) {
                if corners.nw == corners.sw && corners.se == corners.ne {
                    rounded_rim(
                        &mut shapes,
                        bounds,
                        pos,
                        if panel { 0.85 } else { 0.65 },
                        corners.nw as f32,
                    );
                }
            }
            ctx.graphics_mut(|g| {
                g.entry(layer)
                    .mutate_shape(egui::layers::ShapeIdx(idx), |e| {
                        e.shape = Shape::Vec(shapes)
                    })
            });
        }
        if !animate || !transient {
            continue;
        }
        let count = ctx.graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
        if count == 0 || count > 500 {
            continue;
        }
        let start = old
            .iter()
            .position(|s| s.layer == layer)
            .map(|i| old.swap_remove(i).started)
            .unwrap_or(now);
        let alpha = ((now - start) / 0.115).clamp(0.08, 1.) as f32;
        let shapes = ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let saved = list
                .all_entries()
                .filter_map(|e| {
                    let mut copy = e.clone();
                    if let Shape::Vec(v) = &mut copy.shape {
                        v.retain(safe);
                    }
                    safe(&copy.shape).then_some(copy)
                })
                .collect();
            if alpha < 1. {
                for i in 0..count {
                    list.mutate_shape(egui::layers::ShapeIdx(i), |s| fade(&mut s.shape, alpha));
                }
            }
            if layer.id == Id::new("gallery file") {
                morph(ctx_file_anchor, alpha, list);
            }
            saved
        });
        if alpha < 1. {
            ctx.request_repaint();
        }
        next.push(Transient {
            layer,
            started: start,
            closed: None,
            shapes,
        });
    }
    if animate {
        for mut s in old {
            let alpha = (1. - (now - *s.closed.get_or_insert(now)) / 0.105) as f32;
            if alpha <= 0. {
                continue;
            }
            ctx.graphics_mut(|g| {
                let list = g.entry(LayerId::new(Order::Tooltip, key));
                let first = list.next_idx();
                for e in &s.shapes {
                    let mut shape = e.shape.clone();
                    fade(&mut shape, alpha);
                    list.add(e.clip_rect, shape);
                }
                if s.layer.id == Id::new("gallery file") {
                    if let Some(anchor) = ctx_file_anchor {
                        list.transform_range(first, list.next_idx(), scale(anchor, alpha));
                    }
                }
            });
            ctx.request_repaint();
            next.push(s);
        }
    }
    ctx.data_mut(|d| d.insert_temp(key, next));
}
// Never retain a reference to an image texture after its owner drops it.
// A bounded approximation of UI behind menus. Diffuse text and controls
// into broad color patches without GPU readback or capturing the desktop.
fn diffuse(ctx: &Context, layers: &[LayerId], target: LayerId, bounds: egui::Rect) -> Vec<Shape> {
    let inner = bounds.shrink(9.);
    if !inner.is_positive() {
        return vec![];
    }
    ctx.graphics(|g| {
        let mut patches = Vec::new();
        for &id in layers.iter().take_while(|id| **id != target) {
            let Some(list) = g.get(id) else { continue };
            for entry in list.all_entries() {
                if !entry.clip_rect.intersects(inner) {
                    continue;
                }
                let (rect, ink) = match &entry.shape {
                    Shape::Text(t) => (
                        t.visual_bounding_rect(),
                        t.override_text_color
                            .unwrap_or(t.fallback_color)
                            .gamma_multiply(0.56),
                    ),
                    Shape::Rect(r) if r.brush.is_none() && r.rect.height() < 55. => {
                        (r.rect, r.fill)
                    }
                    Shape::Circle(c) => (
                        egui::Rect::from_center_size(c.center, egui::Vec2::splat(c.radius * 2.)),
                        c.fill,
                    ),
                    _ => continue,
                };
                let area = inner.intersect(rect).intersect(entry.clip_rect);
                if area.is_positive() && ink.a() > 12 {
                    patches.push(
                        egui::epaint::RectShape::filled(area, 8, ink)
                            .with_blur_width(16.)
                            .into(),
                    );
                    if patches.len() >= 48 {
                        return patches;
                    }
                }
            }
        }
        patches
    })
}

fn safe(s: &Shape) -> bool {
    match s {
        Shape::Vec(v) => v.iter().all(safe),
        Shape::Rect(r) => r.brush.is_none(),
        Shape::Mesh(_) | Shape::Callback(_) => false,
        _ => true,
    }
}
fn scale(anchor: egui::Pos2, a: f32) -> egui::emath::TSTransform {
    let t = 1. - (1. - a).powi(3) * 0.86;
    egui::emath::TSTransform::new(anchor.to_vec2() * (1. - t), t)
}
fn morph(anchor: Option<egui::Pos2>, a: f32, list: &mut egui::layers::PaintList) {
    if let Some(anchor) = anchor {
        if a < 1. {
            list.transform(scale(anchor, a));
        }
    }
}
#[test]
fn fade_keeps_the_text_color_sentinel() {
    let mut shape = Shape::rect_filled(egui::Rect::EVERYTHING, 0, Color32::PLACEHOLDER);
    fade(&mut shape, 0.25);
    assert!(matches!(shape,Shape::Rect(r) if r.fill==Color32::PLACEHOLDER));
}
fn fade(s: &mut Shape, a: f32) {
    egui::epaint::shape_transform::adjust_colors(s, move |c| {
        if *c != Color32::PLACEHOLDER {
            *c = c.gamma_multiply(a)
        }
    });
}

#[path = "v2_surface.rs"]
mod surface;
