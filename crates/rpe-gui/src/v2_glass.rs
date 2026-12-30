//! Gallery anchors and photo arcs share hover, focus and pin state.
use egui::{pos2, vec2, Context, Id, Pos2, Rect, Ui, Vec2};
use std::time::Duration;

#[path = "v2_glass_paint.rs"]
mod paint;
pub(crate) use paint::{rim, rounded_rim};
#[path = "v2_frost.rs"]
pub(crate) mod frost;
#[path = "v2_glass_panel.rs"]
mod panel;
pub(crate) use frost::{option, outgoing, prepare, tile, tiny, Tile};

pub(crate) fn canvas_inset(ctx: &Context, outer: Rect, photo: bool) -> Rect {
    let _ = ctx;
    inset(outer, photo)
}

#[path = "v2_arc.rs"]
mod arc;
pub(crate) use arc::Side;
use arc::PHOTO;
pub(crate) fn activated(ctx: &Context, side: Side) -> bool {
    ctx.data(|d| d.get_temp::<Side>(key().with("activation")) == Some(side))
}

pub(crate) fn inset(rect: Rect, photo: bool) -> Rect {
    let size = rect.size();
    let pad = if photo { 0.087 } else { 0.059 };
    rect.shrink2(
        vec2(
            (size.x * pad).clamp(68., 148.),
            (size.y * pad).clamp(if photo { 142. } else { 78. }, 148.),
        )
        .min(size * 0.35),
    )
}

#[derive(Clone, Default)]
struct Reveal {
    active: Option<Side>,
    pinned: [bool; 9],
    hover: Option<(Side, f64)>,
    leave: Option<f64>,
    moved: Option<(Pos2, f64)>,
    blocked: Option<Side>,

    direct: bool,
}

#[path = "v2_layout.rs"]
mod layout;
pub(crate) use layout::Layout as PanelLayout;
pub(crate) fn visibility(ctx: &Context) -> f32 {
    ctx.data(|d| d.get_temp(key().with("visibility")).unwrap_or(1.))
}
fn key() -> Id {
    Id::new("v2 reveal")
}
fn state(ctx: &Context) -> Reveal {
    ctx.data_mut(|d| d.get_temp::<Reveal>(key()).unwrap_or_default())
}
fn store(ctx: &Context, s: Reveal) {
    ctx.data_mut(|d| d.insert_temp(key(), s));
}

pub(crate) fn float(ctx: &Context, active: bool) {
    ctx.data_mut(|d| d.insert_temp(key().with("float"), active));
}

pub(crate) fn dismiss(ctx: &Context, side: Side) {
    ctx.data_mut(|d| d.insert_temp(key().with("dismiss"), side));
    ctx.request_repaint();
}
fn arc_progress(ctx: &Context, photo: bool) -> f32 {
    ctx.animate_bool_with_time(
        key().with("arcs"),
        photo,
        if crate::v2::motion(ctx) { 0.21 } else { 0. },
    )
}
/// Close every panel that is not kept open.
pub(crate) fn close(ctx: &Context) {
    store(ctx, Reveal::default());
    float(ctx, false);
    layout::reload(ctx);
    ctx.data_mut(|d| d.insert_temp(key().with("reset"), true));
    ctx.request_repaint();
}

pub(crate) fn escape(ctx: &Context) -> bool {
    if egui::Popup::is_any_open(ctx) || ctx.any_popup_open() {
        return false;
    }
    let mut s = state(ctx);
    let Some(side) = s
        .active
        .or_else(|| arc::panels().find(|side| s.pinned[*side as usize]))
    else {
        return false;
    };
    s.dismiss(side);

    store(ctx, s);
    ctx.request_repaint();
    true
}

#[path = "v2_reveal.rs"]
mod reveal;
pub(crate) use arc::Mode;
pub(crate) use reveal::hold_header;
pub(crate) fn reset_import(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Reveal>(key().with("import")));
}

fn elapsed(ctx: &Context, remaining: f64) -> bool {
    if remaining > 0. {
        ctx.request_repaint_after(Duration::from_secs_f64(remaining));
        false
    } else {
        true
    }
}

pub(crate) fn show(
    ui: &mut Ui,
    mode: impl Into<Mode>,
    labels: [&str; 4],
    masking: bool,
    cropping: bool,
    actions: [bool; 4],
    mut contents: impl FnMut(Side, &mut Ui),
) -> Option<Side> {
    let mode = mode.into();
    let photo = mode == Mode::Photo;
    let import = mode == Mode::Import;
    let sides = mode.sides();
    let enabled = |side: Side| side.action().is_none_or(|n| actions[n]);
    let ctx = ui.ctx().clone();
    let mut s = if import {
        ctx.data(|d| d.get_temp::<Reveal>(key().with("import")))
            .unwrap_or_default()
    } else {
        state(&ctx)
    };
    if !import {
        layout::enter(&ctx, photo, &mut s);
    }
    if photo && !cropping && s.open(Side::Crop) {
        s.dismiss(Side::Crop);
    }
    let outer = ui.max_rect();
    let inner = inset(outer, true);
    let opts = crate::v2::lenses::options(&ctx);
    let (now, pointer, pressed, down, touch) = ctx.input(|i| {
        (
            i.time,
            i.pointer.interact_pos(),
            i.pointer.any_pressed(),
            i.pointer.any_down(),
            i.any_touches(),
        )
    });
    if let Some(p) = pointer {
        if pressed || s.moved.is_none_or(|(old, _)| old.distance(p) > 2.) {
            s.moved = Some((p, now));
        }
    }
    if touch {
        s.direct = true;
    } else if ctx.input(|i| i.pointer.delta() != Vec2::ZERO && i.pointer.hover_pos().is_some()) {
        s.direct = false;
    }
    s.keyboard(&ctx, outer.center(), now);
    let last = s.moved.get_or_insert((outer.center(), now)).1;
    let awake = !elapsed(&ctx, last + 2.1 - now);
    let reveal = arc_progress(&ctx, photo);
    let mut over = None;
    let mut clicked = None;
    let mut focus_side = None;
    for &side in sides {
        let label = side.label(labels, masking);
        if s.open(side) && matches!(side, Side::Top | Side::Bottom | Side::Add) {
            continue;
        }
        let hit = Rect::from_center_size(
            s.location(&ctx, side, outer, inner, photo || import),
            Vec2::splat(52.),
        );
        if !enabled(side) {
            // A disabled lens should still shield the image from click-to-zoom.
            let r = ui.interact(hit, mode.widget(side), crate::v2_focus::SURFACE);
            if r.hovered() {
                focus_side = Some(side);
            }
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, false, label));
            continue;
        }
        let r = ui
            .interact(hit, mode.widget(side), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        if r.clicked() {
            clicked = Some(side);
            // Opened from the keyboard or a screen reader: there is no pointer
            // to hold the panel open while Tab reaches its controls (#527).
            if !ctx.input(|i| i.pointer.any_click()) {
                s.direct = true;
                // This lens button makes way for its panel. Follow with focus.
                if matches!(side, Side::Top | Side::Bottom | Side::Add) {
                    ctx.data_mut(|d| d.insert_temp(key().with("focus panel"), side));
                }
            }
        }
        if r.hovered() && !touch && !down {
            if side.tooltip_only(opts.hover_open, cropping, masking) {
                focus_side = Some(side);
            } else {
                over = Some(side);
            }
        }
        if r.has_focus() {
            if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed()) {
                r.surrender_focus();
            } else if focus_side.is_none() {
                focus_side = Some(side);
            }
        }
    }
    let popup = ctx.any_popup_open() || egui::Popup::is_any_open(&ctx);
    if !popup {
        if let Some(side) = clicked
            .filter(|p| p.action().is_none() && s.open(*p) && !p.switches_tool(cropping, masking))
        {
            s.close_by_click(&ctx, side);
            clicked = None;
        } else {
            s.approach(&ctx, over, clicked.filter(|s| s.action().is_none()), now);
        }
        if opts.auto_pin {
            if let Some(side) = clicked.filter(|s| s.action().is_none()) {
                // On compact windows two full strips would obscure one another.
                if outer.width() < 1040. && matches!(side.direction(), Side::Left | Side::Right) {
                    for other in PHOTO[..8]
                        .iter()
                        .copied()
                        .filter(|p| matches!(p.direction(), Side::Left | Side::Right))
                    {
                        s.pinned[other as usize] = false;
                    }
                }
                s.pinned[side as usize] = true;
                s.active = None;
            }
        }
    } else {
        clicked = None;
    }
    ctx.data_mut(|d| {
        let k = key().with("activation");
        d.remove::<Side>(k);
        if let Some(side) = clicked {
            d.insert_temp(k, side);
        }
    });
    let alpha = ctx.animate_bool_with_time(
        key().with("awake"),
        import
            || crate::v2::rename::open(&ctx)
            || awake
            || popup
            || reveal::header_focused(&ctx)
            || focus_side.is_some()
            || s.active.is_some()
            || s.pinned.contains(&true),
        if crate::v2::motion(&ctx) { 0.2 } else { 0. },
    );
    ctx.data_mut(|d| d.insert_temp(key().with("visibility"), alpha));
    for &side in sides {
        let label = side.label(labels, masking);
        let alpha = if matches!(
            side,
            Side::Crop | Side::Detail | Side::Masks | Side::Versions
        ) {
            alpha * reveal
        } else {
            alpha
        };
        let anchor = s.location(&ctx, side, outer, inner, photo || import);
        let open = side.action().is_none() && s.open(side);
        let stays = matches!(side.direction(), Side::Left | Side::Right);
        let linear = ctx.animate_bool_with_time(
            if import {
                side.id().with("import grow")
            } else {
                side.id().with("grow")
            },
            open,
            if crate::v2::motion(&ctx) { 0.18 } else { 0. },
        );
        let t = linear * linear * (3. - 2. * linear);
        if (stays || t < 1.) && alpha > 0. {
            paint::lens(
                ui,
                anchor,
                side,
                mode,
                alpha
                    * if !enabled(side) {
                        0.38
                    } else if stays {
                        1. - 0.35 * t
                    } else {
                        1. - t
                    },
                focus_side == Some(side),
                label,
            );
        }
        if (t <= 0. && !open) || side.action().is_some() {
            continue;
        }
        let rect = panel::show(
            &ctx,
            panel::Surface {
                parent: import.then(|| ui.layer_id()),
                widget: mode.widget(side),
                outer,
                anchor,
                side,
                photo,
                label,
                t,
                open,
            },
            &mut s,
            &mut contents,
        );
        if s.active == Some(side) {
            let inside =
                pointer.is_some_and(|p| rect.expand(16.).contains(p) || anchor.distance(p) < 34.);
            let panel_focus = ctx
                .memory(|m| m.focused())
                .and_then(|id| ctx.read_response(id))
                .is_some_and(|r| r.layer_id.id == mode.widget(side).with("panel"));
            if !inside
                && !popup
                && !ctx.any_popup_open()
                && (pressed
                    || (!down
                        && !s.direct
                        && !panel_focus
                        && (crate::v2::instant(&ctx)
                            || elapsed(&ctx, *s.leave.get_or_insert(now) + 0.32 - now))))
            {
                s.dismiss(side);
                ctx.request_repaint();
            } else if inside || down || panel_focus || ctx.any_popup_open() {
                s.leave = None;
            }
        }
    }
    if let Some(side) = ctx.data_mut(|d| {
        let k = key().with("dismiss");
        let v = d.get_temp::<Side>(k);
        d.remove::<Side>(k);
        v
    }) {
        s.dismiss(side);
    }
    if ctx.data_mut(|d| d.remove_temp::<bool>(key().with("reset")).unwrap_or(false)) {
        layout::reload(&ctx);
    } else {
        if import {
            ctx.data_mut(|d| d.insert_temp(key().with("import"), s));
            return clicked;
        }
        layout::record(&ctx, photo, s.pinned);
        store(&ctx, s.clone());
    }
    if !import && !photo && reveal > 0. {
        for side in [Side::Masks, Side::Versions, Side::Crop, Side::Detail] {
            paint::lens(
                ui,
                s.location(&ctx, side, outer, inner, false),
                side,
                Mode::Photo,
                alpha * reveal,
                false,
                "",
            );
        }
    }
    clicked
}

#[cfg(test)]
#[path = "v2_glass_tests.rs"]
mod tests;
