//! Real wheel events through the whole app, in both interfaces.

use super::*;
use crate::a11y_harness::{launch, name, settle, App, UIS};
use crate::smoke_helpers::fake_asset_n;
use egui::{vec2, Event, Modifiers, MouseWheelUnit, Pos2, TouchPhase, Vec2};
use egui_kittest::kittest::Queryable as _;
use rpe_catalog::AssetId;

const NONE: Modifiers = Modifiers::NONE;
const ALT: Modifiers = Modifiers::ALT;
const SHIFT: Modifiers = Modifiers::SHIFT;

/// The middle of the photo in either interface.
const PHOTO: Pos2 = egui::pos2(600., 500.);

pub(super) struct Develop {
    pub(super) h: App,
    ids: Vec<AssetId>,
    _dir: tempfile::TempDir,
}

impl Develop {
    /// Three editable photos, the middle one open and drawn.
    pub(super) fn open(gallery: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let samples: Vec<u16> = (0..1600 * 1200).map(|n| (n % 4000) as u16).collect();
        let dng = rpe_core::test_support::mosaic_dng(1600, 1200, &samples);
        let catalog = Catalog::open_in_memory().unwrap();
        let ids: Vec<_> = (0..3)
            .map(|i| {
                let mut asset = fake_asset_n(i);
                asset.path = dir.path().join(format!("{i}.dng"));
                asset.metadata.width = 1600;
                asset.metadata.height = 1200;
                std::fs::write(&asset.path, &dng).unwrap();
                catalog.insert_asset(&asset).unwrap()
            })
            .collect();
        let mut app = RpeApp::new(catalog);
        app.session.select_single(ids[1]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        let mut h = launch(app, gallery);
        if h.query_by_label("Not now").is_some() {
            crate::a11y_harness::click(&mut h, "Not now");
        }
        let mut develop = Develop { h, ids, _dir: dir };
        develop.drawn();
        develop.hover(PHOTO);
        develop
    }

    pub(super) fn drawn(&mut self) {
        for _ in 0..600 {
            self.h.step();
            let preview = self.h.state().preview_state.preview();
            if !preview.is_rendering() && self.h.state().preview_state.zoom().percent().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(self.h.state().preview_state.preview().error(), None);
        settle(&mut self.h);
    }

    pub(super) fn hover(&mut self, pos: Pos2) {
        self.h.event(Event::PointerMoved(pos));
        settle(&mut self.h);
    }

    /// Far enough in that the photo overflows on both axes.
    pub(super) fn zoom_in(&mut self) {
        let zoom = self.h.state_mut().preview_state.zoom_mut();
        zoom.zoom_by(10., None);
        settle(&mut self.h);
        assert!(self.h.state().preview_state.zoom().overflows());
    }

    /// A trackpad event with Alt held.
    fn wheel(delta: Vec2, phase: TouchPhase) -> Event {
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta,
            phase,
            modifiers: ALT,
        }
    }

    fn phase(&mut self, delta: Vec2, phase: TouchPhase) {
        self.h.event(Self::wheel(delta, phase));
        self.h.step();
    }

    /// Several phase changes arriving in one frame.
    fn queue(&mut self, phases: &[TouchPhase]) {
        let events = phases.iter().map(|p| Self::wheel(Vec2::ZERO, *p));
        self.h.input_mut().events.extend(events);
        self.h.step();
    }

    /// One event of a gesture still under way.
    fn send(&mut self, unit: MouseWheelUnit, delta: Vec2, modifiers: Modifiers) {
        self.h.input_mut().modifiers = modifiers;
        self.h.event(Event::MouseWheel {
            unit,
            delta,
            phase: TouchPhase::Move,
            modifiers,
        });
        self.h.step();
        self.h.input_mut().modifiers = NONE;
    }

    /// A whole gesture: one event, then the fingers rest.
    fn swipe(&mut self, delta: Vec2, modifiers: Modifiers) {
        self.send(MouseWheelUnit::Point, delta, modifiers);
        settle(&mut self.h);
    }

    fn notch(&mut self, delta: Vec2, modifiers: Modifiers) {
        self.send(MouseWheelUnit::Line, delta, modifiers);
        settle(&mut self.h);
    }

    /// Which of the three photos is open.
    pub(super) fn photo(&self) -> usize {
        let active = self.h.state().session.active_id().unwrap();
        self.ids.iter().position(|id| *id == active).unwrap()
    }

    pub(super) fn center(&self) -> Vec2 {
        self.h.state().preview_state.zoom().center()
    }

    /// Where the view's centre moved to, as a sign per axis. A photo moving
    /// right puts a point further left at the centre.
    fn moved(&mut self, act: impl FnOnce(&mut Self)) -> (i8, i8) {
        let before = self.center();
        act(self);
        let d = self.center() - before;
        let sign = |v: f32| {
            if v.abs() < 1e-4 {
                0
            } else {
                v.signum() as i8
            }
        };
        (sign(d.x), sign(d.y))
    }

    pub(super) fn reverse(&mut self, photos: bool, moving: bool) {
        self.h.state_mut().settings_flow.settings.scroll_reverse =
            settings::ScrollReverse { photos, moving };
    }

    pub(super) fn gesture(&mut self, binding: &str) {
        let keymap =
            Keymap::from_entries(&[("develop.scroll-photos".into(), binding.into())]).unwrap();
        self.h.state_mut().settings_flow.keymap = keymap;
    }
}

#[test]
fn plain_scrolling_moves_a_zoomed_photo_with_the_fingers() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let ui = name(ui);
        for (delta, centre) in [
            (vec2(40., 0.), (-1, 0)),
            (vec2(-40., 0.), (1, 0)),
            (vec2(0., 40.), (0, -1)),
            (vec2(0., -40.), (0, 1)),
            (vec2(30., -30.), (-1, 1)),
        ] {
            assert_eq!(d.moved(|d| d.swipe(delta, NONE)), centre, "{ui} {delta:?}");
        }
        assert_eq!(d.moved(|d| d.notch(vec2(0., -1.), NONE)), (0, 1), "{ui}");
        assert_eq!(d.moved(|d| d.notch(vec2(0., 1.), NONE)), (0, -1), "{ui}");
        d.reverse(false, true);
        assert_eq!(d.moved(|d| d.swipe(vec2(40., 40.), NONE)), (1, 1), "{ui}");
        assert_eq!(d.photo(), 1, "{ui}");
    }
}

#[test]
fn scrolling_a_photo_that_fits_does_nothing() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        for delta in [vec2(0., -400.), vec2(400., 0.)] {
            assert_eq!(d.moved(|d| d.swipe(delta, NONE)), (0, 0));
        }
        d.notch(vec2(0., -1.), NONE);
        assert!(d.h.state().preview_state.zoom().is_fit(), "{}", name(ui));
        assert_eq!(d.photo(), 1, "{}", name(ui));
    }
}

#[test]
fn alt_scrolling_changes_photos_on_either_axis() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let ui = name(ui);
        // Either axis counts while the key is held.
        for (delta, next) in [
            (vec2(0., -1.), 2),
            (vec2(0., 1.), 1),
            (vec2(-1., 0.), 2),
            (vec2(1., 0.), 1),
        ] {
            let centre = d.center();
            d.notch(delta, ALT);
            d.drawn();
            assert_eq!(d.photo(), next, "{ui} {delta:?}");
            assert_eq!(d.center(), centre, "{ui} {delta:?}");
        }
        // Points add up to one photo, on whichever axis moved furthest.
        d.swipe(vec2(0., -15.), ALT);
        assert_eq!(d.photo(), 1, "{ui}");
        d.swipe(vec2(-15., 5.), ALT);
        assert_eq!(d.photo(), 2, "{ui}");
        d.swipe(vec2(30., 0.), ALT);
        assert_eq!(d.photo(), 1, "{ui}");
        if cfg!(target_os = "macos") {
            // A conventional wheel can send less than one line per notch.
            d.send(MouseWheelUnit::Line, vec2(0., -0.25), ALT);
            assert_eq!(d.photo(), 2, "{ui}");
        } else {
            // Precision touchpads can report fractional lines elsewhere.
            for _ in 0..3 {
                d.send(MouseWheelUnit::Line, vec2(0., -0.25), ALT);
            }
            assert_eq!(d.photo(), 1, "{ui}");
            d.send(MouseWheelUnit::Line, vec2(0., -0.25), ALT);
            assert_eq!(d.photo(), 2, "{ui}");
        }
        settle(&mut d.h);
        d.reverse(true, false);
        d.notch(vec2(0., -1.), ALT);
        assert_eq!(d.photo(), 1, "{ui}");
        d.notch(vec2(1., 0.), ALT);
        assert_eq!(d.photo(), 2, "{ui}");
    }
}

/// The usual way to scroll sideways with a mouse wheel.
#[test]
fn shift_scrolling_moves_a_zoomed_photo_sideways() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let ui = name(ui);
        // Windows and Linux report Shift+wheel upright, macOS sideways.
        for (delta, centre) in [
            (vec2(0., -1.), (1, 0)),
            (vec2(0., 1.), (-1, 0)),
            (vec2(-1., 0.), (1, 0)),
            (vec2(1., 0.), (-1, 0)),
        ] {
            assert_eq!(d.moved(|d| d.notch(delta, SHIFT)), centre, "{ui} {delta:?}");
        }
        assert_eq!(d.moved(|d| d.swipe(vec2(5., 40.), SHIFT)), (-1, 0), "{ui}");
        d.reverse(false, true);
        assert_eq!(d.moved(|d| d.notch(vec2(0., -1.), SHIFT)), (-1, 0), "{ui}");
        assert_eq!(d.photo(), 1, "{ui}");
        // Someone who keeps Shift for photos gives this up.
        d.gesture("Shift");
        assert_eq!(d.moved(|d| d.notch(vec2(0., -1.), SHIFT)), (0, 0), "{ui}");
        assert_eq!(d.photo(), 2, "{ui}");
    }
}

#[test]
fn the_zoom_help_names_the_current_keys() {
    let hint = |binding: &str| {
        let entry = ("develop.scroll-photos".into(), binding.into());
        super::hint(&Keymap::from_entries(&[entry]).unwrap())
    };
    let default = super::hint(&Keymap::default());
    assert!(default.contains("Alt+scroll changes photo"), "{default}");
    for (binding, sideways) in [
        ("Alt", true),
        ("None", true),
        ("Shift", false),
        ("Scroll", false),
    ] {
        let text = hint(binding);
        assert_eq!(
            text.contains("Shift+scroll moves it sideways"),
            sideways,
            "{text}"
        );
    }
}

#[test]
fn the_photo_changing_gesture_can_be_plain_scrolling_or_off() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let ui = name(ui);
        d.gesture("Scroll");
        let centre = d.center();
        d.notch(vec2(0., -1.), NONE);
        d.drawn();
        assert_eq!(d.photo(), 2, "{ui}");
        // As before: sideways and held keys do nothing.
        d.swipe(vec2(300., 0.), NONE);
        d.notch(vec2(0., 1.), ALT);
        assert_eq!(d.photo(), 2, "{ui}");
        assert_eq!(d.center(), centre, "{ui}");
        d.gesture("None");
        d.notch(vec2(0., 1.), ALT);
        assert_eq!(d.center(), centre, "{ui}");
        assert_eq!(d.moved(|d| d.notch(vec2(0., 1.), NONE)), (0, -1), "{ui}");
        assert_eq!(d.photo(), 2, "{ui}");
    }
}

#[test]
fn momentum_after_the_key_is_released_neither_moves_nor_skips() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        let ui = name(ui);
        d.send(MouseWheelUnit::Point, vec2(0., -30.), ALT);
        assert_eq!(d.photo(), 2, "{ui}");
        let centre = d.center();
        for _ in 0..6 {
            d.send(MouseWheelUnit::Point, vec2(20., 90.), NONE);
        }
        assert_eq!(d.photo(), 2, "{ui}");
        assert_eq!(d.center(), centre, "{ui}");
        settle(&mut d.h);
        assert_ne!(d.moved(|d| d.swipe(vec2(0., 40.), NONE)), (0, 0), "{ui}");
    }
}

/// macOS marks where the fingers lift and momentum takes over.
#[test]
fn momentum_marked_by_the_system_skips_nothing_even_with_the_key_held() {
    use TouchPhase::{End, Move, Start};
    let mut d = Develop::open(false);
    d.phase(vec2(0., 0.), Start);
    d.phase(vec2(0., 30.), Move);
    assert_eq!(d.photo(), 0);
    // The lift and the start of momentum arrive together.
    d.queue(&[End, Start]);
    for _ in 0..5 {
        d.phase(vec2(0., -130.), Move);
    }
    d.phase(vec2(0., 0.), End);
    assert_eq!(d.photo(), 0);
    // The next swipe is the user again.
    d.phase(vec2(0., 0.), Start);
    d.phase(vec2(0., -30.), Move);
    assert_eq!(d.photo(), 1);
}

#[test]
fn scrolling_over_a_panel_leaves_the_photo_alone() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        if ui {
            crate::a11y_harness::click(&mut d.h, "Adjust");
        }
        let panel =
            d.h.get_all_by_label_contains("Exposure")
                .next()
                .unwrap()
                .rect()
                .center();
        d.hover(panel);
        let centre = d.center();
        d.swipe(vec2(40., -40.), NONE);
        d.notch(vec2(0., -1.), ALT);
        assert_eq!(d.center(), centre, "{}", name(ui));
        assert_eq!(d.photo(), 1, "{}", name(ui));

        // The same over Settings, where it covers the photo.
        d.h.state_mut().open_settings_overlay();
        settle(&mut d.h);
        d.hover(PHOTO);
        d.swipe(vec2(40., -40.), NONE);
        d.notch(vec2(0., -1.), ALT);
        assert_eq!(d.center(), centre, "{} Settings", name(ui));
        assert_eq!(d.photo(), 1, "{} Settings", name(ui));
    }
}

#[test]
fn crop_and_mask_modes_move_the_photo_and_keep_it_open() {
    for ui in UIS {
        for crop in [true, false] {
            let mut d = Develop::open(ui);
            if crop {
                d.h.state_mut().enter_crop_mode();
            } else {
                d.h.state_mut().enter_mask_mode();
            }
            settle(&mut d.h);
            d.drawn();
            d.zoom_in();
            let mode = if crop { "crop" } else { "mask" };
            if crop && ui {
                // New UI's crop view moves the framed photo itself.
                let before = crate::ui_preview::photo_rect(&d.h.ctx).unwrap();
                d.swipe(vec2(60., 40.), NONE);
                let after = crate::ui_preview::photo_rect(&d.h.ctx).unwrap();
                let moved = after.min - before.min;
                assert!(moved.x > 1. && moved.y > 1., "{mode} {moved:?}");
            } else {
                let moved = d.moved(|d| d.swipe(vec2(40., 40.), NONE));
                assert_eq!(moved, (-1, -1), "{} {mode}", name(ui));
            }
            d.notch(vec2(0., -1.), ALT);
            assert_eq!(d.photo(), 1, "{} {mode}", name(ui));
        }
    }
}

#[test]
fn comparisons_that_zoom_can_be_moved() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        d.zoom_in();
        d.h.state_mut().set_comparison_shell(ComparisonShell::Wipe);
        settle(&mut d.h);
        d.drawn();
        let moved = d.moved(|d| d.swipe(vec2(40., 40.), NONE));
        assert_eq!(moved, (-1, -1), "{}", name(ui));
    }
}

#[test]
fn old_settings_files_get_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, r#"{"clip_overlay_flash":true}"#).unwrap();
    let settings = Settings::load_from(&path);
    assert!(settings.clip_overlay_flash);
    assert_eq!(settings.scroll_reverse, Default::default());

    let keymap = Keymap::from_config("develop.fine-adjust = Shift\n").unwrap();
    let label = |k: &Keymap| k.gesture_label(MouseGesture::ScrollPhotos);
    assert_eq!(label(&keymap).as_deref(), Some("Alt"));
    for (binding, shown) in [
        ("Scroll", Some("Scroll")),
        ("None", None),
        ("Shift", Some("Shift")),
    ] {
        let text = format!("develop.scroll-photos = {binding}\n");
        let keymap = Keymap::from_config(&text).unwrap();
        let saved = Keymap::from_config(&keymap.to_config()).unwrap();
        assert_eq!(label(&saved).as_deref(), shown);
    }
    for refused in [
        "develop.scroll-photos = Ctrl\n",
        "develop.fine-adjust = Scroll\n",
    ] {
        assert!(Keymap::from_config(refused).is_err(), "{refused}");
    }
}

#[test]
fn settings_in_both_interfaces_change_and_save_the_scrolling_choices() {
    for ui in UIS {
        let mut d = Develop::open(ui);
        let keymap_path = d._dir.path().join("keybindings.txt");
        d.h.state_mut().settings_flow.keymap_path = Some(keymap_path);
        d.h.state_mut().open_settings_overlay();
        d.h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
        settle(&mut d.h);
        for label in [
            "Reverse direction for changing photos",
            "Reverse direction for moving around a photo",
            "Change photos with",
        ] {
            // The list carries its label's name too.
            let node = d.h.get_all_by_label(label).last().unwrap();
            node.scroll_to_me();
            settle(&mut d.h);
            d.h.get_all_by_label(label).last().unwrap().click();
            settle(&mut d.h);
        }
        d.h.get_by_label("Off").click();
        settle(&mut d.h);
        d.h.get_by_label("Done").click();
        settle(&mut d.h);
        let app = d.h.state();
        let ui = name(ui);
        let reverse = app.settings_flow.settings.scroll_reverse;
        assert!(reverse.photos && reverse.moving, "{ui}");
        let gesture = app
            .settings_flow
            .keymap
            .gesture_label(MouseGesture::ScrollPhotos);
        assert_eq!(gesture, None, "{ui}");
        let saved = Settings::load_from(app.settings_flow.settings_path.as_ref().unwrap());
        assert_eq!(saved.scroll_reverse, reverse, "{ui}");
    }
}
