//! From what `rpe_touchpad` reports to what the photo does.

use super::super::tests::Develop;
use super::*;
use crate::a11y_harness::{name, settle, UIS};
use crate::ComparisonShell;
use egui::{pos2, vec2, Vec2};
use rpe_touchpad::Event as Touch;

const PHOTO: egui::Pos2 = pos2(600., 500.);

fn pan(delta: Vec2, phase: Phase) -> Touch {
    Touch::Pan {
        delta: delta.into(),
        phase,
    }
}

const TAKEN: Pointer = Pointer::OverPhoto { moves: true };
const LEFT: Pointer = Pointer::OverPhoto { moves: false };

/// What the photo noted in the frame just drawn.
fn pointer(d: &Develop) -> Pointer {
    noted(&d.h.ctx, d.h.ctx.cumulative_pass_nr() - 1)
}

fn frame_with(d: &mut Develop, touches: &[Touch], modifiers: Modifiers) {
    let scale = d.h.ctx.pixels_per_point();
    let input = d.h.input_mut();
    input.modifiers = modifiers;
    let events = touches.iter().map(|touch| event(*touch, scale, modifiers));
    input.events.extend(events);
    d.h.step();
    d.h.input_mut().modifiers = Modifiers::NONE;
}

fn frame(d: &mut Develop, touches: &[Touch]) {
    frame_with(d, touches, Modifiers::NONE);
}

/// How far the photo has moved on screen, in points.
fn travelled(d: &Develop, from: Vec2) -> Vec2 {
    let zoom = d.h.state().preview_state.zoom();
    let scale = zoom.percent().unwrap() / 100. / d.h.ctx.pixels_per_point();
    (from - d.center()) * vec2(1600., 1200.) * scale
}

#[test]
fn a_circle_of_the_fingers_is_a_circle_of_the_photo_from_the_start() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let start = d.center();
        let at = |i: i32| 40. * Vec2::angled(i as f32 * std::f32::consts::TAU / 24. + 0.4);
        for i in 1..=24 {
            let phase = if i == 1 { Phase::Start } else { Phase::Move };
            let before = d.center();
            frame(&mut d, &[pan(at(i) - at(i - 1), phase)]);
            let step = travelled(&d, before);
            assert!(step.x != 0. && step.y != 0., "{} {i} {step:?}", name(ui));
            let gap = travelled(&d, start) - (at(i) - at(0));
            assert!(gap.length() < 0.1, "{} {i} {gap:?}", name(ui));
        }
    }
}

#[test]
fn momentum_moves_the_photo_on_and_the_setting_turns_both_round() {
    let mut d = Develop::open(false);
    d.zoom_in();
    for (reversed, sign) in [(false, 1.), (true, -1.)] {
        d.reverse(false, reversed);
        let start = d.center();
        frame(&mut d, &[pan(vec2(9., 6.), Phase::Start)]);
        let still = Vec2::ZERO;
        let lift = [pan(still, Phase::End), pan(still, Phase::Start)];
        frame(&mut d, &lift);
        frame(&mut d, &[pan(vec2(6., 4.), Phase::Move)]);
        frame(&mut d, &[pan(still, Phase::End)]);
        let moved = travelled(&d, start);
        assert!((moved - vec2(15., 10.) * sign).length() < 0.1, "{moved:?}");
    }
}

#[test]
fn a_pinch_zooms_about_the_pointer() {
    let mut d = Develop::open(false);
    d.zoom_in();
    let zoom = |d: &Develop| d.h.state().preview_state.zoom().percent().unwrap();
    d.h.state_mut().preview_state.zoom_mut().zoom_by(0.75, None);
    settle(&mut d.h);
    let mut pinch_at = |at| {
        d.hover(at);
        let (before, centre) = (zoom(&d), d.center());
        frame(&mut d, &[Touch::Zoom(1.25)]);
        assert!((zoom(&d) / before - 1.25).abs() < 1e-3);
        let moved = travelled(&d, centre);
        frame(&mut d, &[Touch::Zoom(0.8)]);
        moved
    };
    // Up and left of the middle, so the photo moves down and right.
    let (near, far) = (pos2(400., 350.), pos2(300., 300.));
    let (less, more) = (pinch_at(near), pinch_at(far));
    assert!(less.x > 0. && less.y > 0., "{less:?}");
    // Growing by a quarter, a photo pinned to the pointer moves a quarter of
    // the pointer's distance from the middle. On screen, any zoom level agrees.
    let gap = (more - less) - (near - far) * 0.25;
    assert!(gap.length() < 0.1, "{less:?} {more:?}");
}

#[test]
fn a_key_pressed_during_a_pan_works_as_with_any_other_scrolling() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let ui = name(ui);
        frame(&mut d, &[pan(vec2(5., 4.), Phase::Start)]);
        let before = d.center();
        let along = [pan(vec2(30., 12.), Phase::Move)];
        frame_with(&mut d, &along, Modifiers::SHIFT);
        let moved = travelled(&d, before);
        assert!((moved - vec2(30., 0.)).length() < 0.1, "{ui} {moved:?}");
        assert_eq!(d.photo(), 1, "{ui}");

        let onward = [pan(vec2(0., -130.), Phase::Move)];
        frame_with(&mut d, &onward, Modifiers::ALT);
        assert_eq!(d.photo(), 2, "{ui}");
        // The gesture must outlast the moment without a photo on screen.
        for _ in 0..200 {
            assert_ne!(pointer(&d), Pointer::Elsewhere, "{ui}");
            if pointer(&d) == TAKEN {
                break;
            }
            d.h.step();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(pointer(&d), TAKEN, "{ui}");
        let back = [pan(vec2(0., 130.), Phase::Move)];
        frame_with(&mut d, &back, Modifiers::ALT);
        assert_eq!(d.photo(), 1, "{ui}");
    }
}

#[test]
fn distances_are_physical_pixels() {
    let Event::MouseWheel {
        unit,
        delta,
        phase,
        modifiers,
    } = event(pan(vec2(3., -6.), Phase::Move), 1.5, Modifiers::default())
    else {
        panic!("not a scroll")
    };
    assert_eq!(unit, MouseWheelUnit::Point);
    assert_eq!(delta, vec2(2., -4.));
    assert_eq!(phase, TouchPhase::Move);
    assert_eq!(modifiers, Modifiers::NONE);
}

#[test]
fn only_a_photo_that_plain_scrolling_moves_takes_the_touchpad() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        assert_eq!(pointer(&d), LEFT, "{} fits", name(ui));
        d.zoom_in();
        assert_eq!(pointer(&d), TAKEN, "{} zoomed", name(ui));
        d.gesture("Scroll");
        settle(&mut d.h);
        assert_eq!(pointer(&d), LEFT, "{} changes photos", name(ui));
        d.gesture("Alt");
        d.hover(pos2(2., 2.));
        assert_eq!(pointer(&d), Pointer::Elsewhere, "{} over a bar", name(ui));
        d.hover(PHOTO);
        assert_eq!(pointer(&d), TAKEN, "{} back", name(ui));
        d.h.state_mut().open_settings_overlay();
        settle(&mut d.h);
        d.hover(PHOTO);
        assert_eq!(
            pointer(&d),
            Pointer::Elsewhere,
            "{} under Settings",
            name(ui)
        );
    }
}

#[test]
fn comparisons_and_tools_that_move_the_photo_take_it_too() {
    let mut d = Develop::open(false);
    d.zoom_in();
    for (shell, want) in [
        (ComparisonShell::Wipe, TAKEN),
        (ComparisonShell::Split, Pointer::Unknown),
        (ComparisonShell::Single, TAKEN),
    ] {
        d.h.state_mut().set_comparison_shell(shell);
        settle(&mut d.h);
        d.drawn();
        assert_eq!(pointer(&d), want, "{shell:?}");
    }
    d.h.state_mut().enter_mask_mode();
    settle(&mut d.h);
    assert_eq!(pointer(&d), TAKEN, "masking");
}

#[test]
fn without_a_window_it_falls_back_to_wheel_messages() {
    let mut feed = Feed::default();
    let mut raw = RawInput::default();
    let ctx = Context::default();
    feed.finish(&ctx, &eframe::Frame::_new_kittest());
    assert!(matches!(feed, Feed::Off));
    feed.input(&ctx, &mut raw);
    assert!(raw.events.is_empty());
}
