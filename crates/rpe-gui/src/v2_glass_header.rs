//! The title and buttons of an open panel.
use super::*;
use egui::{Align, Layout};

pub(super) struct Header<'a> {
    pub side: Side,
    pub photo: bool,
    pub label: &'a str,
    pub open: bool,
    /// The Gallery's own Filter panel, not a panel that shares its place.
    pub filter: bool,
}

impl Header<'_> {
    pub(super) fn show(&self, ui: &mut Ui, s: &mut Reveal) {
        let &Self { side, photo, .. } = self;
        let ctx = &ui.ctx().clone();
        if side.direction() == Side::Right
            && ctx.input(|i| i.pointer.primary_down())
            && ctx.data_mut(|d| d.get_temp::<bool>(key().with("float")).unwrap_or(false))
        {
            ui.set_opacity(0.);
        }
        let title = ui
            .add(
                egui::Label::new(egui::RichText::new(self.label).heading().strong())
                    .sense(crate::v2_focus::SURFACE),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Collapse panel");
        if crate::mouse_click::clicked(&title) {
            s.close_by_click(ctx, side);
            ctx.request_repaint();
        }
        if photo
            && side == Side::Versions
            && crate::mouse_click::clicked(&crate::v2::icon(ui, "Create version", "plus"))
        {
            ctx.data_mut(|d| d.insert_temp(Id::new("new version"), true));
        }
        if photo && side == Side::Masks {
            let add = crate::v2::icon(ui, "Add mask", "plus");
            ctx.data_mut(|d| d.insert_temp(Id::new("mask-add-anchor"), add.id));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            self.buttons(ui, s);
            if photo {
                crate::v2_develop::resets::header(ui, side);
            } else if self.filter {
                crate::v2_library::filter::header(ui);
            }
        });
    }

    /// Close, then Keep open, in the direction of the layout.
    pub(super) fn buttons(&self, ui: &mut Ui, s: &mut Reveal) {
        let side = self.side;
        let ctx = &ui.ctx().clone();
        let close = crate::v2::icon(ui, "Close", "close");
        let wanted = key().with("focus panel");
        if self.open && ctx.data(|d| d.get_temp::<Side>(wanted)) == Some(side) {
            close.request_focus();
            ctx.data_mut(|d| d.remove::<Side>(wanted));
        }
        let mouse = crate::mouse_click::recover(&close);
        if close.clicked() || mouse {
            if !mouse && !ctx.input(|i| i.pointer.any_click()) {
                reveal::return_focus(ctx, side);
            }
            s.close_by_click(ctx, side);
            ctx.request_repaint();
        }
        let pinned = s.pinned[side as usize];
        let (label, icon) = if pinned {
            ("Unpin", "unpin")
        } else {
            ("Keep open", "pin")
        };
        if crate::mouse_click::clicked(&crate::v2::icon(ui, label, icon)) {
            s.pinned[side as usize] = !pinned;
            s.active = if pinned { Some(side) } else { None };
            s.leave = None;
        }
    }
}
