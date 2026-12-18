//! The four cardinal controls share one temporary surface and an independent scope.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Side {
    Left,
    Top,
    Right,
    Bottom,
}
const SIDES: [Side; 4] = [Side::Left, Side::Top, Side::Right, Side::Bottom];

impl Side {
    fn id(self) -> Id {
        Id::new(("v2 lens", self))
    }
    fn anchor(self, outer: Rect, inner: Rect) -> Pos2 {
        let c = outer.center();
        match self {
            Self::Left => pos2((outer.left() + inner.left()) * 0.5, c.y),
            Self::Right => pos2((outer.right() + inner.right()) * 0.5, c.y),
            Self::Top => pos2(c.x, (outer.top() + inner.top()) * 0.5),
            Self::Bottom => pos2(c.x, (outer.bottom() + inner.bottom()) * 0.5),
        }
    }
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
    pinned: [bool; 4],
    hover: Option<(Side, f64)>,
    leave: Option<f64>,
    moved: Option<(Pos2, f64)>,
    blocked: Option<Side>,
    restore: Option<Side>,
    direct: bool,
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

pub(crate) fn close(ctx: &Context) {
    store(ctx, Reveal::default());
    float(ctx, false);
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
        .or_else(|| SIDES.into_iter().find(|side| s.pinned[*side as usize]))
    else {
        return false;
    };
    s.dismiss(side);
    s.restore = Some(side);
    store(ctx, s);
    ctx.request_repaint();
    true
}

impl Reveal {
    fn dismiss(&mut self, side: Side) {
        self.pinned[side as usize] = false;
        if self.active == Some(side) {
            self.active = None;
        }
        self.hover = None;
        self.leave = None;
        self.blocked = Some(side);
    }
    fn open(&self, side: Side) -> bool {
        self.active == Some(side) || self.pinned[side as usize]
    }
    fn approach(&mut self, ctx: &Context, over: Option<Side>, clicked: Option<Side>, now: f64) {
        if over != self.blocked {
            self.blocked = None;
        }
        let target = over.filter(|side| Some(*side) != self.blocked && !self.open(*side));
        if self.hover.map(|h| h.0) != target {
            self.hover = target.map(|side| (side, now));
        }
        let ready = self
            .hover
            .and_then(|(side, start)| elapsed(ctx, start + 0.115 - now).then_some(side));
        if let Some(side) = clicked.or(ready) {
            self.active = Some(side);
            self.hover = None;
            self.leave = None;
            ctx.request_repaint();
        }
    }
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
    photo: bool,
    labels: [&str; 4],
    mut contents: impl FnMut(Side, &mut Ui),
) {
    let ctx = ui.ctx().clone();
    let mut s = state(&ctx);
    let outer = ui.max_rect();
    let inner = inset(outer, photo);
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
    let last = s.moved.get_or_insert((outer.center(), now)).1;
    let awake = !elapsed(&ctx, last + 2.1 - now);
    let mut over = None;
    let mut clicked = None;
    let mut focused = false;
    let mut focus_side = None;
    for (side, label) in SIDES.into_iter().zip(labels) {
        if s.open(side) {
            continue;
        }
        let hit = Rect::from_center_size(side.anchor(outer, inner), Vec2::splat(52.));
        let r = ui
            .interact(hit, side.id(), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        if r.clicked() {
            clicked = Some(side);
        }
        if r.hovered() && !touch && !down {
            over = Some(side);
        }
        if s.restore == Some(side) {
            r.request_focus();
            s.restore = None;
        }
        if r.has_focus() {
            focused = true;
            focus_side = Some(side);
        }
    }
    let popup = ctx.any_popup_open() || egui::Popup::is_any_open(&ctx);
    if !popup {
        s.approach(&ctx, over, clicked, now);
    }
    let alpha = ctx.animate_bool_with_time(
        key().with("awake"),
        awake || focused || s.active.is_some(),
        if crate::v2::motion(&ctx) { 0.2 } else { 0. },
    );
    for (side, label) in SIDES.into_iter().zip(labels) {
        let anchor = side.anchor(outer, inner);
        let open = s.open(side);
        let linear = ctx.animate_bool_with_time(
            side.id().with("grow"),
            open,
            if crate::v2::motion(&ctx) { 0.18 } else { 0. },
        );
        let t = linear * linear * (3. - 2. * linear);
        if t < 1. && alpha > 0. {
            paint::lens(
                ui,
                anchor,
                side,
                photo,
                alpha * (1. - t),
                focus_side == Some(side),
                label,
            );
        }
        if t <= 0. && !open {
            continue;
        }
        let rect = panel::show(
            &ctx,
            panel::Surface {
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
                .is_some_and(|r| r.layer_id.id == side.id().with("panel"));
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
    if !ctx.data_mut(|d| d.remove_temp::<bool>(key().with("reset")).unwrap_or(false)) {
        store(&ctx, s);
    }
}

#[cfg(test)]
#[path = "v2_glass_tests.rs"]
mod tests;
