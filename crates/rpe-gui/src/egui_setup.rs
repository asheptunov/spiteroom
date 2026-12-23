//! Toolkit options and plugins shared by both interfaces, and by the tests.

/// Settings and Export stay usable at this size, and it fits a small laptop
/// screen at 200% scaling.
pub(crate) const MIN_WINDOW: [f32; 2] = [720.0, 480.0];

pub(crate) fn configure_egui(ctx: &egui::Context) {
    // Let the app keymap handle image and interface zoom independently.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.add_plugin(crate::focus_guard::FocusGuard::default());
    ctx.add_plugin(crate::focus_reveal::FocusReveal::default());
    ctx.add_plugin(crate::menu_keys::MenuKeys::default());
    ctx.add_plugin(crate::spoken_values::SpokenValues);
    // egui paints unclipped red boxes when different IDs occupy the same
    // rectangle on consecutive passes. Animated panels and reflowing lists
    // do this by design. Keep same-frame ID clash checks enabled.
    #[cfg(debug_assertions)]
    ctx.all_styles_mut(|s| s.debug.warn_if_rect_changes_id = false);
}
