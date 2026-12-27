use super::*;
use Phase::{End, Move, Start};

const STILL: [f32; 2] = [0.0; 2];

fn sheet(scale: f32, x: f32, y: f32) -> Sheet {
    Sheet {
        scale,
        offset: [x, y],
    }
}

fn pan(x: f32, y: f32, phase: Phase) -> Event {
    Event::Pan {
        delta: [x, y],
        phase,
    }
}

/// Fingers down on a contact that was taken over.
fn touched() -> Gesture {
    let mut gesture = Gesture::default();
    gesture.contact();
    assert!(!gesture.status(Status::Fingers));
    gesture
}

#[test]
fn a_circle_moves_both_ways_from_its_first_event() {
    let mut gesture = touched();
    let steps = 60;
    let at = |i: i32| {
        let turn = (i as f32 + 0.3) / steps as f32 * std::f32::consts::TAU;
        [100.0 * turn.cos() - 100.0, 100.0 * turn.sin()]
    };
    for i in 0..steps {
        let [x, y] = at(i);
        gesture.moved(sheet(1.0, x, y));
    }
    let events = gesture.take_events();
    assert_eq!(events.len(), steps as usize);
    let mut place = STILL;
    for (i, event) in events.into_iter().enumerate() {
        let Event::Pan { delta, phase } = event else {
            panic!("{event:?} at {i}")
        };
        assert_eq!(phase, if i == 0 { Start } else { Move });
        assert!(delta[0] != 0.0 && delta[1] != 0.0, "{delta:?} at {i}");
        place = [place[0] + delta[0], place[1] + delta[1]];
        let want = at(i as i32);
        assert!((place[0] - want[0]).abs() < 0.01, "{place:?} {want:?}");
        assert!((place[1] - want[1]).abs() < 0.01, "{place:?} {want:?}");
    }
}

#[test]
fn momentum_is_a_second_pan_right_after_the_fingers() {
    let mut gesture = touched();
    gesture.moved(sheet(1.0, 4.0, 3.0));
    assert!(!gesture.status(Status::Momentum));
    gesture.moved(sheet(1.0, 6.0, 4.5));
    assert!(gesture.is_live());
    assert!(gesture.status(Status::Nothing), "the sheet has moved");
    assert_eq!(
        gesture.take_events(),
        [
            pan(4.0, 3.0, Start),
            pan(0.0, 0.0, End),
            pan(0.0, 0.0, Start),
            pan(2.0, 1.5, Move),
            pan(0.0, 0.0, End),
        ]
    );
    assert!(!gesture.is_live());
}

#[test]
fn a_touch_ends_momentum_and_pans_on_from_there() {
    let mut gesture = touched();
    gesture.moved(sheet(1.0, 10.0, 0.0));
    gesture.status(Status::Momentum);
    gesture.moved(sheet(1.0, 15.0, 0.0));
    gesture.take_events();
    gesture.contact();
    gesture.status(Status::Fingers);
    assert_eq!(gesture.take_events(), [pan(0.0, 0.0, End)]);
    gesture.moved(sheet(1.0, 14.0, 2.0));
    assert_eq!(gesture.take_events(), [pan(-1.0, 2.0, Start)]);
}

#[test]
fn going_home_between_gestures_is_not_motion() {
    let mut gesture = touched();
    gesture.moved(sheet(1.0, 50.0, 40.0));
    assert!(gesture.status(Status::Nothing));
    gesture.take_events();
    // Direct Manipulation reports its own trip home like any other motion.
    gesture.status(Status::Fingers);
    gesture.moved(Sheet::HOME);
    assert!(!gesture.status(Status::Nothing), "it is home already");
    assert_eq!(gesture.take_events(), []);
    gesture.contact();
    gesture.status(Status::Fingers);
    gesture.moved(sheet(1.0, 1.0, 2.0));
    assert_eq!(gesture.take_events(), [pan(1.0, 2.0, Start)]);
}

#[test]
fn a_pinch_zooms_by_the_change_in_size_and_never_pans() {
    let mut gesture = touched();
    gesture.moved(sheet(1.0, 2.0, 0.0));
    gesture.moved(sheet(2.0, -300.0, -200.0));
    gesture.moved(sheet(2.0, -310.0, -210.0));
    gesture.moved(sheet(3.0, -600.0, -400.0));
    gesture.status(Status::Momentum);
    gesture.moved(sheet(3.0, -620.0, -400.0));
    assert!(gesture.status(Status::Nothing));
    assert_eq!(
        gesture.take_events(),
        [
            pan(2.0, 0.0, Start),
            pan(0.0, 0.0, End),
            Event::Zoom(2.0),
            Event::Zoom(1.5),
        ]
    );
}

#[test]
fn a_cancelled_gesture_stays_silent_until_the_next_contact() {
    let mut gesture = touched();
    gesture.moved(sheet(1.0, 5.0, 5.0));
    gesture.cancel();
    assert_eq!(
        gesture.take_events(),
        [pan(5.0, 5.0, Start), pan(0.0, 0.0, End)]
    );
    gesture.moved(sheet(1.0, 9.0, 9.0));
    gesture.status(Status::Momentum);
    gesture.moved(sheet(2.0, 12.0, 9.0));
    assert_eq!(gesture.take_events(), []);
    gesture.status(Status::Nothing);
    gesture.contact();
    gesture.status(Status::Fingers);
    gesture.moved(sheet(1.0, 1.0, 1.0));
    assert_eq!(gesture.take_events(), [pan(1.0, 1.0, Start)]);
}

#[test]
fn the_end_of_a_cancelled_pan_is_still_collected() {
    let mut gesture = touched();
    gesture.moved(sheet(1.0, 5.0, 5.0));
    gesture.take_events();
    gesture.cancel();
    gesture.status(Status::Nothing);
    assert!(gesture.is_live());
    assert_eq!(gesture.take_events(), [pan(0.0, 0.0, End)]);
    assert!(!gesture.is_live());
}

#[test]
fn resting_fingers_and_impossible_sizes_do_nothing() {
    let mut gesture = touched();
    gesture.moved(Sheet::HOME);
    gesture.moved(sheet(0.0, 5.0, 5.0));
    gesture.moved(sheet(f32::NAN, 5.0, 5.0));
    assert_eq!(gesture.take_events(), []);
    gesture.moved(sheet(1.0, 1.0, 0.0));
    assert_eq!(gesture.take_events(), [pan(1.0, 0.0, Start)]);
}

#[test]
fn only_a_wanted_touchpad_contact_without_modifiers_is_taken() {
    assert!(takes(true, true, false));
    assert!(!takes(false, true, false), "a touch screen or a pen");
    assert!(!takes(true, false, false), "not over a photo that moves");
    assert!(!takes(true, true, true), "Ctrl+scroll and the like");
}
