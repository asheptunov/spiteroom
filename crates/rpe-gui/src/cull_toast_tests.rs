use std::time::Duration;

use super::*;

/// A fixed origin instant. Every case derives its times from this, so none of
/// them sleep or depend on how long the test took to run.
fn origin() -> Instant {
    Instant::now()
}

#[test]
fn nothing_is_visible_before_the_first_keystroke() {
    let toast = CullToast::default();
    assert_eq!(toast.visible_at(origin()), None);
    assert_eq!(toast.remaining_at(origin()), None);
}

#[test]
fn a_shown_toast_is_visible_until_the_dwell_elapses() {
    let now = origin();
    let mut toast = CullToast::default();
    toast.show(rating_message(3), now);

    assert_eq!(toast.visible_at(now), Some(&rating_message(3)));
    assert_eq!(
        toast.visible_at(now + TOAST_DWELL - Duration::from_millis(1)),
        Some(&rating_message(3)),
        "still up a millisecond before expiry"
    );
    assert_eq!(
        toast.visible_at(now + TOAST_DWELL),
        None,
        "the dwell is exclusive at its end"
    );
    assert_eq!(toast.visible_at(now + TOAST_DWELL * 2), None);
}

#[test]
fn showing_again_replaces_the_message_and_extends_the_dwell() {
    let now = origin();
    let mut toast = CullToast::default();
    toast.show(rating_message(3), now);

    // A second keystroke midway through the first toast's life.
    let later = now + TOAST_DWELL / 2;
    toast.show(label_message(ColorLabel::Red), later);

    assert_eq!(
        toast.visible_at(later),
        Some(&label_message(ColorLabel::Red)),
        "latest value wins"
    );
    assert_eq!(
        toast.visible_at(now + TOAST_DWELL),
        Some(&label_message(ColorLabel::Red)),
        "the dwell restarts from the second keystroke, not the first"
    );
    assert_eq!(toast.visible_at(later + TOAST_DWELL), None);
}

#[test]
fn remaining_counts_down_and_stops_at_expiry() {
    let now = origin();
    let mut toast = CullToast::default();
    toast.show(label_message(ColorLabel::Blue), now);

    assert_eq!(toast.remaining_at(now), Some(TOAST_DWELL));
    assert_eq!(
        toast.remaining_at(now + TOAST_DWELL / 2),
        Some(TOAST_DWELL / 2)
    );
    assert_eq!(
        toast.remaining_at(now + TOAST_DWELL),
        None,
        "no repaint is requested once it has expired"
    );
    assert_eq!(
        toast.remaining_at(now + TOAST_DWELL * 3),
        None,
        "saturating, not a panic, well past expiry"
    );
}

#[test]
fn a_rating_draws_its_stars_over_the_spelled_out_count() {
    // The glyph line is the stars themselves; the count reads underneath.
    for (stars, glyph, text) in [
        (1, "★", "1 star"),
        (3, "★★★", "3 stars"),
        (5, "★★★★★", "5 stars"),
    ] {
        let message = rating_message(stars);
        assert_eq!(message.glyph, glyph);
        assert_eq!(message.text, text);
        assert_eq!(message.swatch, None, "a rating never draws a color square");
    }
}

#[test]
fn a_cleared_rating_has_no_stars_to_draw() {
    let message = rating_message(0);
    assert!(message.glyph.is_empty(), "zero stars is prose alone");
    assert_eq!(message.text, "No rating");
    assert_eq!(message.swatch, None);
}

#[test]
fn a_label_draws_a_swatch_in_its_own_color_over_its_name() {
    for (label, expected) in [
        (ColorLabel::Red, "Red"),
        (ColorLabel::Yellow, "Yellow"),
        (ColorLabel::Green, "Green"),
        (ColorLabel::Blue, "Blue"),
        (ColorLabel::Purple, "Purple"),
    ] {
        let message = label_message(label);
        assert_eq!(
            message.swatch,
            Some(label),
            "the square carries the label's own color"
        );
        assert_eq!(message.text, expected);
        assert!(
            message.glyph.is_empty(),
            "a label's mark is the square, not a character"
        );
    }
}

#[test]
fn a_cleared_label_has_no_color_to_draw() {
    let message = label_message(ColorLabel::None);
    assert_eq!(
        message.swatch, None,
        "clearing draws prose, not an empty or gray square"
    );
    assert!(message.glyph.is_empty());
    assert_eq!(message.text, "No label");
}

#[test]
fn swatch_toast_shrinks_again_after_five_stars() {
    let (app, _) = crate::smoke_helpers::app_with_photos(1);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.cull_toast_ui(ui.ctx(), ui.max_rect()),
        app,
    );
    let mut width = |message| {
        harness.state_mut().cull_toast.show(message, Instant::now());
        harness.run_steps(3);
        harness
            .ctx
            .memory(|m| m.area_rect(egui::Id::new("cull_toast")).unwrap().width())
    };
    let red = width(label_message(ColorLabel::Red));
    let stars = width(rating_message(5));
    let again = width(label_message(ColorLabel::Red));
    assert!(stars > red, "{stars} vs {red}");
    assert!((again - red).abs() < 1., "{again} vs {red}");
}

#[test]
fn pointer_feedback_ignores_typing_and_focus() {
    use egui::{output::OutputEvent, WidgetInfo, WidgetType};
    let button = WidgetInfo::labeled(WidgetType::Button, true, "Undo");
    let input = WidgetInfo::labeled(WidgetType::TextEdit, true, "Private");
    assert_eq!(activation(&OutputEvent::FocusGained(button.clone())), None);
    assert_eq!(activation(&OutputEvent::Clicked(button)), Some("Undo"));
    assert_eq!(activation(&OutputEvent::ValueChanged(input)), None);
}
