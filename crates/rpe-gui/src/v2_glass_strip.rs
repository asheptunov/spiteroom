//! Size of the photo strip along the bottom of the editor.
use super::*;

pub(super) const MARGIN: i8 = 10;
/// Room at each end for the Previous and Next lenses.
pub(super) const ENDS: f32 = 84.;
/// Previews about 100 points tall and a line for the name.
const HEIGHT: f32 = 127.;
/// The scroll bar stands in the margin below the names.
pub(super) const BAR: f32 = 9.;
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
    let photos = Rect::from_min_max(full.min, pos2(split - 6., full.bottom() + BAR));
    let layout = egui::Layout::top_down(egui::Align::Max);
    let place = egui::UiBuilder::new().max_rect(buttons).layout(layout);
    ui.scope_builder(place, |ui| header.buttons(ui, s));
    ui.scope_builder(egui::UiBuilder::new().max_rect(photos), contents);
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
    assert_eq!(photos, full + BAR, "no title above the photos");
    const { assert!(LEAST >= 2. * 34. + 8., "both buttons fit") };
}
