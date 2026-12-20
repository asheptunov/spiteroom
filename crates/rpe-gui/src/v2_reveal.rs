use super::*;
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
