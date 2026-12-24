use super::*;

/// Back, Forward, File and the title share the lenses' fade.
pub(crate) fn hold_header(ctx: &Context, layer: egui::LayerId, header: Rect) {
    let held = ctx
        .memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
        .is_some_and(|r| r.layer_id == layer && header.contains(r.rect.center()));
    ctx.data_mut(|d| d.insert_temp(key().with("header"), held));
}
pub(super) fn header_focused(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(key().with("header")).unwrap_or(false))
}

impl Reveal {
    pub(super) fn dismiss(&mut self, side: Side) {
        if let Some(pin) = self.pinned.get_mut(side as usize) {
            *pin = false;
        }
        if self.active == Some(side) {
            self.active = None;
        }
        self.hover = None;
        self.leave = None;
        self.blocked = Some(side);
    }
    /// A key press restarts the idle fade as pointer movement does, and keeps
    /// a panel open that the pointer is nowhere near.
    pub(super) fn keyboard(&mut self, ctx: &Context, center: Pos2, now: f64) {
        if ctx.input(crate::v2_focus::typed) {
            let at = self.moved.map_or(center, |m| m.0);
            self.moved = Some((at, now));
            self.direct = true;
        }
    }
    pub(super) fn open(&self, side: Side) -> bool {
        self.active == Some(side) || self.pinned.get(side as usize) == Some(&true)
    }
    pub(super) fn approach(
        &mut self,
        ctx: &Context,
        over: Option<Side>,
        clicked: Option<Side>,
        now: f64,
    ) {
        if over != self.blocked {
            self.blocked = None;
        }
        let target = over
            .filter(|s| {
                !arc::panels().any(|p| p.direction() == s.direction() && self.pinned[p as usize])
            })
            .filter(|side| Some(*side) != self.blocked && !self.open(*side));
        if self.hover.map(|h| h.0) != target {
            self.hover = target.map(|side| (side, now));
        }
        let ready = self
            .hover
            .and_then(|(side, start)| elapsed(ctx, start + 0.115 - now).then_some(side));
        if let Some(side) = clicked.or(ready) {
            for peer in arc::panels().filter(|p| p.direction() == side.direction()) {
                self.pinned[peer as usize] = false;
            }
            self.active = Some(side);
            self.hover = None;
            self.leave = None;
            ctx.request_repaint();
        }
    }
}
