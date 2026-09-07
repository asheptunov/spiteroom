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
    toast.show("★★★ (3)", now);

    assert_eq!(toast.visible_at(now), Some("★★★ (3)"));
    assert_eq!(
        toast.visible_at(now + TOAST_DWELL - Duration::from_millis(1)),
        Some("★★★ (3)"),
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
    toast.show("★★★ (3)", now);

    // A second keystroke midway through the first toast's life.
    let later = now + TOAST_DWELL / 2;
    toast.show("Red", later);

    assert_eq!(toast.visible_at(later), Some("Red"), "latest value wins");
    assert_eq!(
        toast.visible_at(now + TOAST_DWELL),
        Some("Red"),
        "the dwell restarts from the second keystroke, not the first"
    );
    assert_eq!(toast.visible_at(later + TOAST_DWELL), None);
}

#[test]
fn remaining_counts_down_and_stops_at_expiry() {
    let now = origin();
    let mut toast = CullToast::default();
    toast.show("Blue", now);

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
fn rating_messages_spell_out_the_star_count() {
    assert_eq!(rating_message(0), "No rating");
    assert_eq!(rating_message(1), "★ (1)");
    assert_eq!(rating_message(3), "★★★ (3)");
    assert_eq!(rating_message(5), "★★★★★ (5)");
}

#[test]
fn label_messages_are_capitalized_names() {
    assert_eq!(label_message(ColorLabel::None), "No label");
    for (label, expected) in [
        (ColorLabel::Red, "Red"),
        (ColorLabel::Yellow, "Yellow"),
        (ColorLabel::Green, "Green"),
        (ColorLabel::Blue, "Blue"),
        (ColorLabel::Purple, "Purple"),
    ] {
        assert_eq!(label_message(label), expected);
    }
}
