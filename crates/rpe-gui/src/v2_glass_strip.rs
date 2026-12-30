//! Size of the photo strip along the bottom of the editor, and the room that
//! pinned panels leave for the photo.
use super::*;

pub(super) const MARGIN: i8 = 10;
/// Room at each end for the Previous and Next lenses.
pub(super) const ENDS: f32 = 84.;
/// Previews about 100 points tall, a line for the name and the scroll bar.
const HEIGHT: f32 = 136.;
/// Room for the two buttons, one above the other.
pub(super) const LEAST: f32 = 84.;
const BUTTONS: f32 = 40.;

pub(super) fn dimensions() -> Id {
    Side::Bottom.id().with(("panel dimensions", true))
}

/// The strip always spans the window, so only its height is adjustable.
pub(super) fn width(outer: Rect) -> f32 {
    outer.width() - 2. * ENDS - 2. * f32::from(MARGIN)
}

/// Leave at least half of the window to the photo.
pub(super) fn limit(outer: Rect) -> f32 {
    (outer.height() * 0.5 - 2. * f32::from(MARGIN)).max(1.)
}

/// Height inside the panel's margins.
pub(super) fn inner(ctx: &Context, outer: Rect) -> f32 {
    ctx.data(|d| d.get_temp::<Vec2>(dimensions()))
        .map_or(HEIGHT, |v| v.y)
        .min(limit(outer))
}

/// Height of the whole panel.
pub(super) fn height(ctx: &Context, outer: Rect) -> f32 {
    inner(ctx, outer) + 2. * f32::from(MARGIN)
}

/// The strip has no title. Its buttons stand at the right end, so the photos
/// have its full height.
pub(super) fn show(
    ui: &mut Ui,
    header: &header::Header<'_>,
    s: &mut Reveal,
    contents: impl FnOnce(&mut Ui),
) {
    let full = ui.available_rect_before_wrap();
    let split = full.right() - BUTTONS;
    let buttons = Rect::from_min_max(pos2(split, full.top()), full.max);
    let photos = Rect::from_min_max(full.min, pos2(split - 6., full.bottom()));
    let layout = egui::Layout::top_down(egui::Align::Max);
    let place = egui::UiBuilder::new().max_rect(buttons).layout(layout);
    ui.scope_builder(place, |ui| header.buttons(ui, s));
    ui.scope_builder(egui::UiBuilder::new().max_rect(photos), contents);
}

/// Info and Photos kept open sit beside the open photo, not on top of it.
pub(crate) fn canvas_inset(ctx: &Context, outer: Rect, photo: bool) -> Rect {
    let mut inner = inset(outer, photo);
    if !photo {
        return inner;
    }
    let [info, photos] = PanelLayout::current(ctx).info_and_photos_pinned();
    if photos {
        let top = outer.bottom() - height(ctx, outer) - 20.;
        inner.max.y = inner.max.y.min(top).max(inner.min.y + 1.);
    }
    let panel = Side::Left.id().with("panel").with("bounds");
    if let Some(panel) = ctx.data(|d| d.get_temp::<Rect>(panel)).filter(|_| info) {
        // On a narrow window a sliver of a photo is worse than a covered one.
        let left = panel.right() + 12.;
        if inner.right() - left >= outer.width() * 0.4 {
            inner.min.x = inner.min.x.max(left);
        }
    }
    inner
}

#[test]
fn pinned_info_and_photos_leave_the_photo_uncovered() {
    let ctx = Context::default();
    let outer = Rect::from_min_size(Pos2::ZERO, vec2(1280., 820.));
    let plain = canvas_inset(&ctx, outer, true);
    assert_eq!(plain, inset(outer, true));
    let info = Rect::from_min_max(pos2(98., 8.), pos2(510., 740.));
    let bounds = Side::Left.id().with("panel").with("bounds");
    ctx.data_mut(|d| d.insert_temp(bounds, info));
    let mut pins = [false; 9];
    pins[Side::Left as usize] = true;
    pins[Side::Bottom as usize] = true;
    layout::record(&ctx, true, pins);
    let room = canvas_inset(&ctx, outer, true);
    assert!(room.left() > info.right());
    assert!(room.bottom() < outer.bottom() - 8. - height(&ctx, outer));
    // Too narrow to share, so Info covers part of the photo.
    let narrow = Rect::from_min_size(Pos2::ZERO, vec2(800., 820.));
    assert_eq!(
        canvas_inset(&ctx, narrow, true).left(),
        inset(narrow, true).left()
    );
}

#[test]
fn the_strip_gives_its_height_to_the_photos() {
    let ctx = Context::default();
    let outer = Rect::from_min_size(Pos2::ZERO, vec2(1280., 820.));
    assert!(height(&ctx, outer) < outer.height() * 0.2);
    let (mut photos, mut full) = (0., 0.);
    let _ = ctx.run_ui(Default::default(), |ui| {
        ui.set_max_height(HEIGHT);
        full = ui.available_height();
        let header = header::Header {
            side: Side::Bottom,
            photo: true,
            label: "Photos",
            open: true,
            filter: false,
        };
        show(ui, &header, &mut Reveal::default(), |ui| {
            photos = ui.available_height();
        });
    });
    assert_eq!(photos, full, "no title above the photos");
    assert!(
        LEAST >= 2. * 34. + 8.,
        "both buttons fit in the lowest strip"
    );
}
