//! Where side panels sit, and the room that open panels leave for the photos.
use super::*;

/// Between a panel and the window's edge.
const EDGE: f32 = 8.;
/// Between a panel and the photos beside it.
const GAP: f32 = 12.;
/// Back, the title and File stay in reach above a tall side panel.
const HEADER: f32 = 62.;
/// A side panel shorter than this is no use, so its neighbors move elsewhere.
const SHORT: f32 = 260.;
/// Photos keep this much of the window. Below it, panels cover them instead:
/// a sliver of a photo is worse than a covered one.
const KEEP: Vec2 = vec2(0.35, 0.2);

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

/// Width inside a side panel's margins. In a window of the default size, one
/// of these fits beside a landscape photo without making the photo smaller.
pub(super) fn width(side: Side, photo: bool) -> f32 {
    match side {
        Side::Crop => 320.,
        Side::Left if !photo => 305.,
        Side::Left => 340. - crate::v2::SCROLL_INSET,
        _ => 340.,
    }
}

/// A side panel takes its lens's place at the edge of the window.
pub(super) fn offset(side: Side, outer: Rect, anchor: Pos2) -> Vec2 {
    let x = if side.direction() == Side::Left {
        outer.left() + EDGE
    } else {
        outer.right() - EDGE
    };
    pos2(x, outer.center().y) - anchor
}

/// Where a panel may extend, and whether its neighbors fit above and below.
pub(super) fn bounds(
    ctx: &Context,
    outer: Rect,
    side: Side,
    photo: bool,
    s: &Reveal,
) -> (Rect, bool) {
    let mut area = outer.shrink(EDGE);
    if !side.beside() {
        return (area, true);
    }
    area.min.y = outer.top() + HEADER;
    if !photo {
        return (area, true);
    }
    if s.open(Side::Bottom) {
        // End above the photo strip instead of covering it.
        area.max.y -= strip::height(ctx, outer) + EDGE;
    }
    let slot = f32::from(crate::v2::lenses::options(ctx).size) + 16.;
    // Neighbors stay on their own side, so an end lens leaves one end free.
    let mut apart = area;
    if side.rank() > 0 {
        apart.min.y += slot;
    }
    if side.rank() < 2 {
        apart.max.y -= slot;
    }
    if apart.height() < SHORT {
        (area, false)
    } else {
        (apart, true)
    }
}

/// The panel's outline when last drawn.
fn outline(ctx: &Context, mode: Mode, side: Side) -> Option<Rect> {
    let id = mode.widget(side).with("panel").with("bounds");
    ctx.data(|d| d.get_temp(id))
}

fn duration(ctx: &Context) -> f32 {
    if crate::v2::motion(ctx) {
        0.18
    } else {
        0.
    }
}

/// A panel's edge is being dragged, so what it moves must follow exactly.
pub(super) fn resizing(ctx: &Context, side: Side) {
    ctx.data_mut(|d| d.insert_temp(key().with("resizing"), side.direction()));
}
fn dragged_edge(ctx: &Context) -> Option<Side> {
    let id = key().with("resizing");
    if ctx.input(|i| i.pointer.any_down()) {
        return ctx.data(|d| d.get_temp(id));
    }
    ctx.data_mut(|d| d.remove::<Side>(id));
    None
}

enum Move {
    Glide(f32),
    Jump(f32),
    Hold,
}

/// A value on its way somewhere. egui's own `animate_value_with_time` answers
/// with its previous target when the time is zero, so holding a value halfway
/// with it flips between two places on every frame.
#[derive(Clone, Copy)]
struct Travel {
    from: f32,
    to: f32,
    start: f64,
    shown: f32,
}
fn travel(ctx: &Context, id: Id, step: Move) -> f32 {
    let (now, frame) = ctx.input(|i| (i.time, i.predicted_dt));
    let fixed = |at| Travel {
        from: at,
        to: at,
        start: now,
        shown: at,
    };
    let last = ctx.data(|d| d.get_temp::<Travel>(id));
    let next = match (step, last) {
        (Move::Jump(to), _) | (Move::Glide(to), None) => fixed(to),
        (Move::Hold, last) => fixed(last.map_or(0., |v| v.shown)),
        (Move::Glide(to), Some(mut v)) => {
            if v.to != to {
                v = Travel {
                    to,
                    ..fixed(v.shown)
                };
            }
            let passed = (now - v.start) as f32 + frame * 0.5;
            let t = passed / duration(ctx).max(f32::EPSILON);
            v.shown = egui::lerp(v.from..=v.to, t.min(1.));
            v
        }
    };
    ctx.data_mut(|d| d.insert_temp(id, next));
    if next.shown != next.to {
        ctx.request_repaint();
    }
    next.shown
}

impl Side {
    /// Its panel opens at the left or right of the photos.
    pub(super) fn beside(self) -> bool {
        self.action().is_none() && matches!(self.direction(), Self::Left | Self::Right)
    }
    fn rank(self) -> usize {
        match self {
            Self::Masks | Self::Crop => 0,
            Self::Versions | Self::Detail => 2,
            _ => 1,
        }
    }
}

impl Reveal {
    /// The lenses next to an open side panel move to the ends of it, each to
    /// the end it was nearest. Two at the same end stand in a row.
    pub(super) fn make_way(
        &self,
        ctx: &Context,
        side: Side,
        outer: Rect,
        photo: bool,
        at: Pos2,
    ) -> Pos2 {
        if !side.beside() {
            return at;
        }
        let peer = PHOTO[..8].iter().copied().find(|p| {
            *p != side && p.direction() == side.direction() && self.open(*p) && !self.open(side)
        });
        let mut shift = Vec2::ZERO;
        if let Some((peer, panel)) = peer
            .filter(|_| photo)
            .and_then(|p| outline(ctx, Mode::Photo, p).map(|r| (p, r)))
        {
            let gap = f32::from(crate::v2::lenses::options(ctx).size) * 0.5 + 10.;
            if !bounds(ctx, outer, peer, true, self).1 {
                shift.x = if side.direction() == Side::Left {
                    panel.right() + gap - at.x
                } else {
                    panel.left() - gap - at.x
                };
            } else {
                let above = side.rank() < peer.rank();
                shift.y = if above {
                    panel.top() - gap - at.y
                } else {
                    panel.bottom() + gap - at.y
                };
                if peer.rank() != 1 {
                    // The lens at the window's edge keeps to its column.
                    let column = side.direction().anchor(outer, inset(outer, true)).x;
                    let first = side.rank() == usize::from(!above);
                    let inward = match side.direction() {
                        Side::Left if !first => 2. * gap,
                        Side::Right if first => -2. * gap,
                        _ => 0.,
                    };
                    shift.x = column + inward - at.x;
                }
            }
        }
        let step = |v| {
            if dragged_edge(ctx).is_some() {
                Move::Jump(v)
            } else {
                Move::Glide(v)
            }
        };
        let id = side.id().with("make way");
        at + vec2(
            travel(ctx, id.with("x"), step(shift.x)),
            travel(ctx, id.with("y"), step(shift.y)),
        )
    }
}

/// The room for photos. In the editor every open panel moves the photo clear.
/// The grids make room only for panels kept open, so that a quick look at a
/// panel never rearranges them.
pub(crate) fn canvas_inset(ctx: &Context, outer: Rect, mode: impl Into<Mode>) -> Rect {
    let mode = mode.into();
    let photo = mode == Mode::Photo;
    let inner = inset(outer, photo || mode == Mode::Import);
    let s = layout::upcoming(ctx, mode);
    let panel = |dir: Side| {
        PHOTO[..8]
            .iter()
            .copied()
            .filter(|p| p.direction() == dir)
            .filter(|p| photo || p.beside())
            .find(|p| s.pinned[*p as usize] || photo && s.open(*p))
            .and_then(|p| outline(ctx, mode, p))
    };
    let mut left = panel(Side::Left).map_or(0., |r| r.right() + GAP - inner.left());
    let mut right = panel(Side::Right).map_or(0., |r| inner.right() - r.left() + GAP);
    let mut top = panel(Side::Top).map_or(0., |r| r.bottom() + GAP - inner.top());
    let mut bottom = panel(Side::Bottom).map_or(0., |r| inner.bottom() - r.top() + GAP);
    for value in [&mut left, &mut right, &mut top, &mut bottom] {
        *value = value.max(0.);
    }
    let spare = inner.size() - outer.size() * KEEP;
    if left + right > spare.x {
        // Adjust and Properties change the photo, so they win over the left.
        if right > spare.x {
            right = 0.;
        }
        if left + right > spare.x {
            left = 0.;
        }
    }
    bottom = bottom.min(spare.y.max(0.));
    top = top.min((spare.y - bottom).max(0.));

    // A press can close or open a panel. Hold the photo still until it ends,
    // or a brush stroke, a crop edge or the wipe line would slide with it.
    let held = ctx.input(|i| i.pointer.any_down());
    let edge = dragged_edge(ctx);
    let [left, right, top, bottom] = [
        (Side::Left, left),
        (Side::Right, right),
        (Side::Top, top),
        (Side::Bottom, bottom),
    ]
    .map(|(dir, target)| {
        let step = if edge == Some(dir) {
            Move::Jump(target)
        } else if held {
            Move::Hold
        } else {
            Move::Glide(target)
        };
        travel(ctx, mode.widget(dir).with(("room", photo)), step)
    });
    // With a panel on one side, the other margin only has to clear its lenses.
    let lens = f32::from(crate::v2::lenses::options(ctx).size) * 0.5 + 8.;
    let loose = ((inner.left() - outer.left()) * 0.5 - lens).max(0.);
    let toward = |here: f32, there: f32| (loose - here).clamp(0., there.max(0.));
    Rect::from_min_max(
        pos2(inner.left() + left - toward(left, right), inner.top() + top),
        pos2(
            inner.right() - right + toward(right, left),
            inner.bottom() - bottom,
        ),
    )
}

/// Where a notice goes from the window's top right corner. An open panel there
/// needs its header and the lens above it, so the notice stands to its left.
pub(crate) fn notice_corner(ctx: &Context, top: f32) -> [f32; 2] {
    let photo = ctx.data(|d| d.get_temp::<bool>(key().with("mode"))) == Some(true);
    let s = layout::upcoming(ctx, Mode::Photo);
    let window = ctx.content_rect();
    PHOTO[..8]
        .iter()
        .filter(|p| photo && p.direction() == Side::Right && s.open(**p))
        .find_map(|p| outline(ctx, Mode::Photo, *p))
        .filter(|panel| panel.left() > window.width() * 0.5)
        .map_or([-20., top], |panel| {
            [panel.left() - GAP - window.right(), top.max(104.)]
        })
}

#[cfg(test)]
#[path = "v2_glass_room_tests.rs"]
mod tests;
