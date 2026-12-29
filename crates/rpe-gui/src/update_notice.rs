//! Presentation helpers for the "update available" notice — the passive
//! top-right toast (#181) and the Updates tab's status line.
//!
//! Rendering lives in `ui_update_notice.rs`; this file holds the pure parts so
//! they can be tested without a UI: the colors, which are theme-dependent.
//!
//! Colors are resolved from `egui::Visuals` rather than hard-coded. The app
//! sets no visuals of its own, so eframe follows the OS theme and a constant
//! tuned for one theme is illegible in the other: `Color32::LIGHT_GREEN` on
//! the light theme's near-white background is the defect this helper fixes.

use eframe::egui;

/// The accent color for "an update is available" text, readable on `visuals`'
/// own background.
///
/// Dark themes want a light green; light themes want one dark enough to hold
/// contrast against near-white. egui has no semantic "success" color (only
/// `warn_fg_color` / `error_fg_color`), so the pair is spelled out here — the
/// single place either value is chosen.
pub fn accent(visuals: &egui::Visuals) -> egui::Color32 {
    if visuals.dark_mode {
        egui::Color32::from_rgb(0x7f, 0xd8, 0x7f)
    } else {
        egui::Color32::from_rgb(0x1b, 0x6b, 0x2f)
    }
}

/// Elevated translucent surface fill for the New UI Settings update card so it
/// separates cleanly from the frosted Settings backdrop in both themes.
pub fn callout_fill(visuals: &egui::Visuals) -> egui::Color32 {
    if visuals.dark_mode {
        egui::Color32::from_rgba_unmultiplied(46, 46, 50, 224)
    } else {
        egui::Color32::from_rgba_unmultiplied(248, 248, 250, 224)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Relative luminance per WCAG 2.x, on the 0.0–1.0 scale.
    fn luminance(c: egui::Color32) -> f64 {
        let channel = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    /// WCAG contrast ratio between two opaque colors.
    fn contrast(a: egui::Color32, b: egui::Color32) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        let (hi, lo) = if x > y { (x, y) } else { (y, x) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// The defect this helper exists for: the accent must stay legible against
    /// the theme's own panel background in *both* themes. A single constant
    /// cannot — `Color32::LIGHT_GREEN`, the previous value, scores about 1.4
    /// on the light theme, well under the 4.5 WCAG asks for body text.
    #[test]
    fn accent_has_readable_contrast_in_both_themes() {
        for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
            let background = visuals.panel_fill;
            let ratio = contrast(accent(&visuals), background);
            assert!(
                ratio >= 4.5,
                "accent contrast {ratio:.2} is too low (dark_mode = {})",
                visuals.dark_mode
            );
            let card = callout_fill(&visuals);
            let card_ratio = contrast(accent(&visuals), card);
            assert!(
                card_ratio >= 4.5,
                "callout accent contrast {card_ratio:.2} is too low (dark_mode = {})",
                visuals.dark_mode
            );
        }
    }

    /// The default egui font ships a narrow glyph set, so a decorative
    /// character renders as a blank box ("tofu") rather than failing loudly.
    /// This has now been hit twice — the tag chips in `ui_update_settings`
    /// carry the same note — so the notice's own literals are pinned here.
    ///
    /// egui's font data is not reachable from a unit test, so this asserts the
    /// rule the renderer relies on: the notice uses ASCII only. Loading a font
    /// with wider coverage is the way to lift it.
    #[test]
    fn the_notice_uses_only_glyphs_the_default_font_has() {
        let source = include_str!("ui_update_notice.rs");
        for literal in ["✕", "⬆", "✖", "→", "⚠"] {
            assert!(
                !source.contains(literal),
                "{literal:?} has no glyph in egui's default font and renders as                  a blank box; use an ASCII equivalent"
            );
        }
    }

    /// The two themes must not share one value — that is exactly the bug.
    #[test]
    fn accent_differs_between_themes() {
        assert_ne!(
            accent(&egui::Visuals::light()),
            accent(&egui::Visuals::dark())
        );
    }

    /// Pins the regression directly: the old hard-coded constant fails the
    /// same bar the helper is held to, on the light theme the app actually
    /// showed it on.
    #[test]
    fn the_previous_hard_coded_green_was_illegible_on_light() {
        let light = egui::Visuals::light();
        assert!(contrast(egui::Color32::LIGHT_GREEN, light.panel_fill) < 4.5);
    }
}
