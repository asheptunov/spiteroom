//! The scroll gesture that changes photos (#755). Unlike the drag gestures it
//! may have no modifier at all, written "Scroll", and matches modifiers
//! exactly, so plain scrolling stays free to move around the photo.

use super::*;

pub(super) const PLAIN: &str = "Scroll";

/// Whether scrolling with `modifiers` held changes photos, and if so whether
/// that takes a held key. `None` when it doesn't, or the gesture is off.
pub(crate) fn turns_photos(keymap: &Keymap, modifiers: Modifiers) -> Option<bool> {
    let binding = DEFAULT_GESTURE_BINDINGS
        .iter()
        .zip(&keymap.gesture_modifiers)
        .find(|(def, _)| def.gesture == MouseGesture::ScrollPhotos)
        .and_then(|(_, binding)| *binding)?;
    let wanted = binding.modifiers;
    ((wanted.shift, wanted.alt) == (modifiers.shift, modifiers.alt))
        .then(|| has_any_modifier(wanted))
}

/// Refuse bindings `gesture` could never perform.
pub(super) fn check(gesture: MouseGesture, binding: ModifierBinding) -> Result<(), String> {
    match gesture {
        MouseGesture::ScrollPhotos if binding.modifiers.command => {
            Err(format!("{}+scroll zooms the photo", command_label()))
        }
        MouseGesture::ScrollPhotos => Ok(()),
        _ if !has_any_modifier(binding.modifiers) => Err("this drag needs a modifier".into()),
        _ => Ok(()),
    }
}
