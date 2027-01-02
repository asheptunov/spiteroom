use super::*;
use egui::{epaint::Shape, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect};
use std::rc::Rc;

struct Harness {
    ctx: Context,
    process: ProcessUi,
    edits: EditHistory,
    catalog: Rc<rpe_catalog::Catalog>,
    photo: rpe_catalog::AssetId,
    size: egui::Vec2,
    _dir: tempfile::TempDir,
}

impl Harness {
    fn new(width: f32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("photo.dng");
        std::fs::write(
            &original,
            rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
        )
        .unwrap();
        let catalog =
            Rc::new(rpe_catalog::Catalog::open(dir.path().join("catalog.rpedb")).unwrap());
        let imported = rpe_catalog::import::import_files(
            &catalog,
            &[original],
            rpe_catalog::RollPolicy::First,
        )
        .unwrap();
        let photo = imported.imported[0];
        let asset = catalog.get(photo).unwrap().unwrap();
        let edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
        let ctx = Context::default();
        super::super::tablet::style(&ctx);
        Self {
            ctx,
            process: ProcessUi::default(),
            edits,
            catalog,
            photo,
            size: egui::vec2(width, 680.0),
            _dir: dir,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                ui.add_enabled_ui(!self.process.is_open(), |ui| {
                    self.process.controls(ui, &mut self.edits);
                });
            });
            self.edits.commit();
            self.process.show(&ctx, &mut self.edits);
        })
    }

    fn click(&mut self, label: &str) {
        self.frame(vec![]);
        let output = self.frame(vec![]);
        let point = output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| text_point(&shape.shape, shape.clip_rect, label))
            .unwrap_or_else(|| panic!("No visible {label}"));
        self.click_at(point);
    }

    fn click_at(&mut self, point: Pos2) -> FullOutput {
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(point), event(true)]);
        let clicked = self.frame(vec![event(false)]);
        self.frame(vec![]);
        clicked
    }

    fn close_dialog(&mut self) {
        self.frame(vec![]);
        let output = self.frame(vec![]);
        let point = output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| close_circle(&shape.shape, shape.clip_rect))
            .expect("circular Close button");
        let output = self.click_at(point);
        assert!(output.platform_output.events.iter().any(|event| matches!(
            event,
            egui::output::OutputEvent::Clicked(info) if info.label.as_deref() == Some("Close")
        )));
    }

    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.frame(vec![]);
    }
}

fn text_point(shape: &Shape, clip: Rect, label: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(text) if text.galley.text() == label => {
            let point = text.visual_bounding_rect().center();
            clip.contains(point).then_some(point)
        }
        Shape::Vec(shapes) => shapes
            .iter()
            .find_map(|shape| text_point(shape, clip, label)),
        _ => None,
    }
}

fn close_circle(shape: &Shape, clip: Rect) -> Option<Pos2> {
    match shape {
        Shape::Circle(circle) if circle.radius == 20.0 => {
            clip.contains(circle.center).then_some(circle.center)
        }
        Shape::Vec(shapes) => shapes.iter().find_map(|shape| close_circle(shape, clip)),
        _ => None,
    }
}

#[test]
fn process_prompt_escape_returns_focus_and_profile_menu_commits() {
    for width in [310.0, 768.0] {
        let mut harness = Harness::new(width);
        harness.click("Upgrade to V2…");
        assert!(harness.process.is_open());
        harness.key(egui::Key::Escape);
        assert!(!harness.process.is_open());
        assert_eq!(harness.edits.working().process_version, ProcessVersion::V1);
        assert!(rpe_catalog::compatibility::needs_process_upgrade(&harness.catalog).unwrap());
        // Escape returns focus to the button. Keyboard activation opens it.
        harness.key(egui::Key::Enter);
        assert!(harness.process.is_open());
        harness.click("Cancel");
        assert!(!harness.process.is_open());
        assert!(rpe_catalog::compatibility::needs_process_upgrade(&harness.catalog).unwrap());
        harness.key(egui::Key::Enter);
        assert!(harness.process.is_open());
        harness.close_dialog();
        assert!(!harness.process.is_open());
        assert_eq!(harness.edits.working().process_version, ProcessVersion::V1);
        assert!(rpe_catalog::compatibility::needs_process_upgrade(&harness.catalog).unwrap());
        harness.click("Camera default");
        harness.click("Monochrome (B&W)");
        assert_eq!(harness.edits.working().profile, Profile::Monochrome);
        assert_eq!(
            harness
                .catalog
                .get(harness.photo)
                .unwrap()
                .unwrap()
                .develop
                .profile,
            Profile::Monochrome
        );
        harness.click("Upgrade to V2…");
        harness.click("Upgrade this photo");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while harness.process.is_open() {
            assert!(
                std::time::Instant::now() < deadline,
                "Upgrade did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            harness.frame(vec![]);
        }
        assert_eq!(harness.edits.working().process_version, ProcessVersion::V2);
        assert_eq!(harness.edits.working().profile, Profile::Monochrome);
        assert_eq!(
            harness
                .catalog
                .get(harness.photo)
                .unwrap()
                .unwrap()
                .versions
                .version_count,
            2
        );
    }
}

#[test]
fn profile_change_settles_prior_gesture_and_respects_failed_save() {
    let mut harness = Harness::new(390.);
    let db = rusqlite::Connection::open(harness.catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    harness.edits.working_mut().exposure = 1.25;
    assert!(!apply_profile(&mut harness.edits, Profile::Monochrome));
    assert!(harness.edits.save_failed());
    assert_eq!(harness.edits.working().exposure, 1.25);
    assert_eq!(harness.edits.working().profile, Profile::Camera);
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    assert!(harness.edits.retry_failed());
    assert!(apply_profile(&mut harness.edits, Profile::Monochrome));
    assert!(harness.edits.undo());
    assert_eq!(harness.edits.working().profile, Profile::Camera);
    assert_eq!(harness.edits.working().exposure, 1.25);
    assert!(harness.edits.undo());
    assert_eq!(harness.edits.working().exposure, 0.0);
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    assert!(!apply_profile(&mut harness.edits, Profile::Linear));
    assert!(harness.edits.save_failed());
    assert_eq!(harness.edits.working().profile, Profile::Linear);
    assert_eq!(
        harness
            .catalog
            .get(harness.photo)
            .unwrap()
            .unwrap()
            .develop
            .profile,
        Profile::Camera
    );
    harness.edits.discard_failed().unwrap();
    assert_eq!(harness.edits.working().profile, Profile::Camera);
}
