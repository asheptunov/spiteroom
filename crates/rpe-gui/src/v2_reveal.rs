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

/// The keyboard is on a control inside this panel.
pub(super) fn focused(ctx: &Context, widget: Id) -> bool {
    ctx.memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
        .is_some_and(|r| r.layer_id.id == widget.with("panel"))
}
/// egui drops focus as Escape arrives, so ask where it was a frame ago.
pub(super) fn escaped(ctx: &Context, side: Side) {
    if ctx.data(|d| d.get_temp(side.id().with("had focus"))) == Some(true) {
        return_focus(ctx, side);
    }
}
/// A panel closed from the keyboard hands focus back to the lens it replaced.
pub(super) fn return_focus(ctx: &Context, side: Side) {
    ctx.data_mut(|d| d.insert_temp(key().with("focus lens"), side));
}
pub(super) fn take_focus(ctx: &Context, side: Side, lens: &egui::Response) {
    let wanted = key().with("focus lens");
    if ctx.data(|d| d.get_temp::<Side>(wanted)) == Some(side) {
        ctx.data_mut(|d| d.remove::<Side>(wanted));
        lens.request_focus();
    }
}

const PANELS: &[(bool, &str, Side)] = &[
    (true, "info", Side::Left),
    (true, "histogram", Side::Top),
    (true, "adjust", Side::Right),
    (true, "photos", Side::Bottom),
    (true, "versions", Side::Versions),
    (true, "detail", Side::Detail),
    (false, "browse", Side::Left),
    (false, "filter", Side::Top),
    (false, "properties", Side::Right),
    (false, "review", Side::Bottom),
];

fn named(photo: bool, name: &str) -> Option<Side> {
    PANELS
        .iter()
        .find(|&&(p, n, _)| p == photo && n == name)
        .map(|&(_, _, s)| s)
}

pub(crate) fn open_panels(ctx: &Context, photo: bool) -> Vec<String> {
    let shown = state(ctx);
    PANELS
        .iter()
        .filter(|&&(p, _, s)| p == photo && shown.open(s))
        .map(|&(_, n, _)| n.to_owned())
        .collect()
}

/// Open a panel and keep it open, or close it, for an agent.
pub(crate) fn panel(ctx: &Context, photo: bool, name: &str, open: bool) -> Result<(), String> {
    if !crate::v2::enabled(ctx) {
        return Err("Classic UI has no panels to open or close".into());
    }
    let side = named(photo, name).ok_or_else(|| {
        let place = if photo {
            "with a photo open"
        } else {
            "in the grid"
        };
        format!("There is no {name} panel {place}")
    })?;
    let mut s = state(ctx);
    if open {
        for peer in arc::panels().filter(|p| p.direction() == side.direction()) {
            s.pinned[peer as usize] = false;
        }
        s.pinned[side as usize] = true;
        s.active = None;
    } else {
        s.dismiss(side);
    }
    store(ctx, s);
    ctx.request_repaint();
    Ok(())
}

#[cfg(test)]
pub(crate) fn panel_open(ctx: &Context, photo: bool, name: &str) -> bool {
    named(photo, name).is_some_and(|side| state(ctx).open(side))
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
            self.awaited = clicked.is_some();
            self.hover = None;
            self.leave = None;
            ctx.request_repaint();
        }
    }
}
