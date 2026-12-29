use crate::offscreen_cells::OffscreenCells;
use crate::smoke_helpers::app_with_photos;
use crate::RpeApp;

type View = fn(&mut RpeApp, &mut egui::Ui);

fn grid(app: &mut RpeApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    app.library_view(ui, &ctx);
}

fn strip(app: &mut RpeApp, ui: &mut egui::Ui) {
    app.filmstrip(ui);
}

struct Screen {
    app: RpeApp,
    ctx: egui::Context,
    time: f64,
    view: View,
    name: &'static str,
    slot: egui::Vec2,
}

impl Screen {
    fn new(photos: usize, view: View, name: &'static str) -> Self {
        let app = app_with_photos(photos).0;
        let height = app.filmstrip_thumb_height();
        let slot = match name {
            "grid" => crate::offscreen_cells::GRID_CELL,
            _ => egui::vec2(height * 1.4, height),
        };
        let ctx = egui::Context::default();
        Self {
            app,
            ctx,
            time: 0.0,
            view,
            name,
            slot,
        }
    }

    fn draw_all(self) -> Self {
        OffscreenCells::begin(&self.ctx, self.name, self.slot)
            .lock()
            .unwrap()
            .draw_all = true;
        self
    }

    /// One frame. Returns the cells drawn and every on-screen text and position.
    fn frame(&mut self, events: Vec<egui::Event>) -> (usize, Vec<(String, [i32; 2])>) {
        self.time += 1.0;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (app, view) = (&mut self.app, self.view);
        let output = self.ctx.run_ui(input, |ui| view(app, ui));
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                // Placeholders inside a cell change when background loading ends.
                if matches!(text.galley.text(), "…" | "(no preview)") {
                    continue;
                }
                let at = text.visual_bounding_rect();
                if clipped.clip_rect.intersects(at) && screen.intersects(at) {
                    let at = [at.min.x.round() as i32, at.min.y.round() as i32];
                    texts.push((text.galley.text().to_owned(), at));
                }
            }
        }
        let cells = OffscreenCells::begin_for_test(&self.ctx, self.name);
        let drawn = cells.lock().unwrap().drawn;
        (drawn, texts)
    }

    fn wheel(&mut self, delta: egui::Vec2) {
        let y = if self.name == "grid" { 400.0 } else { 40.0 };
        self.frame(vec![
            egui::Event::PointerMoved(egui::pos2(500.0, y)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta,
                modifiers: Default::default(),
            },
        ]);
        for _ in 0..12 {
            self.frame(Vec::new());
        }
    }
}

#[test]
fn a_large_library_draws_only_the_cells_near_the_view() {
    for (view, name) in [(grid as View, "grid"), (strip, "filmstrip")] {
        let mut screen = Screen::new(600, view, name);
        screen.frame(Vec::new());
        let (drawn, _) = screen.frame(Vec::new());
        assert!((1..100).contains(&drawn), "{name} drew {drawn} of 600");
    }
}

/// The reserved space must match the drawn cells exactly, or the scrollbar and
/// every later row would shift.
#[test]
fn skipping_cells_does_not_move_the_others() {
    let far = egui::vec2(0.0, -1_000_000.0);
    let part = egui::vec2(0.0, 9_000.0);
    for (view, name) in [(grid as View, "grid"), (strip, "filmstrip")] {
        let mut skipping = Screen::new(600, view, name);
        let mut full = Screen::new(600, view, name).draw_all();
        for screen in [&mut skipping, &mut full] {
            screen.frame(Vec::new());
            screen.frame(Vec::new());
        }
        let mut last = skipping.frame(Vec::new()).1;
        full.frame(Vec::new());
        for delta in [far, part, part, egui::vec2(0.0, -4_321.0)] {
            // The filmstrip scrolls sideways with the same wheel.
            skipping.wheel(delta);
            full.wheel(delta);
            let (few, seen) = skipping.frame(Vec::new());
            let (all, expected) = full.frame(Vec::new());
            assert_eq!(all, 600, "{name}");
            assert!(few < 150, "{name} drew {few}");
            assert_eq!(seen, expected, "{name} after {delta:?}");
            assert_ne!(seen, last, "{name} scrolled by {delta:?}");
            last = seen;
        }
    }
}

#[test]
fn the_filmstrip_still_reaches_a_distant_active_photo() {
    let mut screen = Screen::new(600, strip, "filmstrip");
    screen.frame(Vec::new());
    let id = screen.app.visible_asset_ids()[500];
    screen.app.session.select_single(id);
    for _ in 0..20 {
        screen.frame(Vec::new());
    }
    let strip = screen.app.preview_state.filmstrip();
    assert!(strip.active_settled());
    assert_eq!(strip.scrolled(), Some(id));
}

#[test]
fn a_focused_cell_keeps_focus_when_scrolled_away() {
    let mut screen = Screen::new(600, grid, "grid");
    screen.frame(Vec::new());
    let focused = |s: &Screen| s.ctx.memory(|m| m.focused());
    let busy = |s: &Screen| {
        let cells = OffscreenCells::begin_for_test(&s.ctx, "grid");
        let busy = cells.lock().unwrap().busy;
        busy
    };
    for _ in 0..200 {
        let key = egui::Key::Tab;
        screen.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]);
        screen.frame(Vec::new());
        if busy(&screen).is_some() {
            break;
        }
    }
    let (photo, widget) = (busy(&screen), focused(&screen));
    assert!(photo.is_some() && widget.is_some(), "Tab reached a photo");
    screen.wheel(egui::vec2(0.0, -20_000.0));
    assert_eq!((busy(&screen), focused(&screen)), (photo, widget));
}
