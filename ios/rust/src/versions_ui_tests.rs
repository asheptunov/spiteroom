use super::*;
use egui::{
    emath::Rect, epaint::Shape, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput,
};
use std::rc::Rc;

struct Harness {
    context: Context,
    edits: EditHistory,
    versions: VersionsUi,
    before: bool,
    size: egui::Vec2,
}

impl Harness {
    fn new(size: egui::Vec2) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("fixture.dng");
        std::fs::write(
            &original,
            rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
        )
        .unwrap();
        let catalog = Rc::new(rpe_catalog::Catalog::open_in_memory().unwrap());
        let imported = rpe_catalog::import::import_files(
            &catalog,
            &[original],
            rpe_catalog::RollPolicy::First,
        )
        .unwrap();
        let asset = catalog.get(imported.imported[0]).unwrap().unwrap();
        let mut edits = EditHistory::from_catalog(catalog, &asset).unwrap();
        edits.working_mut().exposure = 1.0;
        assert!(edits.commit());
        let mut versions = VersionsUi::default();
        versions.open(&edits);
        let context = Context::default();
        super::super::tablet::style(&context);
        Self {
            context,
            edits,
            versions,
            before: false,
            size,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        let context = self.context.clone();
        context.run_ui(input, |ui| {
            egui::CentralPanel::default().show_inside(ui, |_| {});
            self.versions
                .show(&context, &mut self.edits, &mut self.before, None);
        })
    }

    fn click(&mut self, label: &str) {
        let _ = self.frame(Vec::new());
        let output = self.frame(Vec::new());
        let point = output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| text_point(&shape.shape, shape.clip_rect, label))
            .unwrap_or_else(|| panic!("no visible {label}"));
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        self.frame(vec![Event::PointerMoved(point), event(true)]);
        self.frame(vec![event(false)]);
        self.frame(Vec::new());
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

#[test]
fn visible_versions_and_copy_controls_accept_pointer_and_modal_dismissal() {
    for width in [820.0, 390.0] {
        let mut app = Harness::new(egui::vec2(width, 760.0));
        app.click("Copy edits…");
        app.click("Copy edits");
        assert!(edit_clipboard::ready(&app.context));
        assert!(app.versions.open);
        app.click("Snapshots");
        app.click("Save current snapshot");
        assert!(app.versions.naming.is_some());
        app.click("Cancel");
        assert!(app.versions.naming.is_none());
        app.click("History");
        app.click("Compare");
        assert!(app.before);
        assert!(!app.versions.open);
        assert_eq!(app.edits.working().exposure, 1.0);
    }
}
