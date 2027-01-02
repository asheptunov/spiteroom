use super::*;
use eframe::egui::{pos2, vec2};

const DEVICE: TouchDeviceId = TouchDeviceId(0);

struct Canvas {
    input: CanvasInput,
    viewport: Viewport,
    area: Rect,
    geometry: Geometry,
}

impl Canvas {
    fn new() -> Self {
        let area = Rect::from_min_size(pos2(30.0, 50.0), vec2(600.0, 500.0));
        Self {
            input: CanvasInput::default(),
            viewport: Viewport::default(),
            area,
            geometry: Geometry::new(area, [6000, 4000], 2.0),
        }
    }

    fn contact(&mut self, id: u64, phase: TouchPhase, x: f32, y: f32) -> Option<Direction> {
        self.input.touch(
            (DEVICE, TouchId(id)),
            phase,
            pos2(x, y),
            self.area,
            self.geometry,
            &mut self.viewport,
        )
    }

    fn rect(&mut self) -> Rect {
        self.viewport.image_rect(self.geometry)
    }
}

#[test]
fn fit_swipe_steps_once_on_release_and_only_when_horizontal() {
    let mut canvas = Canvas::new();
    for (x, y, expected) in [
        (200.0, 200.0, Some(Direction::Next)),
        (450.0, 205.0, Some(Direction::Previous)),
        (300.0, 450.0, None),
        (260.0, 200.0, None),
    ] {
        assert_eq!(canvas.contact(1, TouchPhase::Start, 320.0, 200.0), None);
        assert_eq!(canvas.contact(1, TouchPhase::Move, x, y), None);
        assert_eq!(canvas.contact(1, TouchPhase::End, x, y), expected);
        assert!(canvas.viewport.zoom == Zoom::Fit);
    }
}

#[test]
fn zoom_drag_pans_without_stepping() {
    let mut canvas = Canvas::new();
    canvas.viewport.select(Zoom::Actual);
    let before = canvas.rect();
    canvas.contact(1, TouchPhase::Start, 320.0, 200.0);
    canvas.contact(1, TouchPhase::Move, 200.0, 270.0);
    assert_eq!(canvas.contact(1, TouchPhase::End, 200.0, 270.0), None);
    assert_eq!(canvas.rect().center() - before.center(), vec2(-120.0, 70.0));
}

#[test]
fn pinch_from_fit_cannot_step_or_pan_with_the_remaining_touch() {
    let mut canvas = Canvas::new();
    canvas.contact(1, TouchPhase::Start, 240.0, 200.0);
    canvas.contact(2, TouchPhase::Start, 400.0, 200.0);
    canvas.contact(1, TouchPhase::Move, 120.0, 200.0);
    canvas.contact(2, TouchPhase::Move, 520.0, 200.0);
    assert!(matches!(canvas.viewport.zoom, Zoom::Custom(_)));
    let zoomed = canvas.rect();
    assert_eq!(canvas.contact(1, TouchPhase::End, 120.0, 200.0), None);
    assert_eq!(canvas.contact(2, TouchPhase::Move, 250.0, 200.0), None);
    assert_eq!(canvas.contact(2, TouchPhase::End, 250.0, 200.0), None);
    assert_eq!(canvas.rect(), zoomed);
}

#[test]
fn contacts_beginning_in_controls_never_move_canvas() {
    let mut canvas = Canvas::new();
    canvas.viewport.select(Zoom::Actual);
    let before = canvas.rect();
    canvas.contact(1, TouchPhase::Start, 800.0, 200.0);
    canvas.contact(1, TouchPhase::Move, 200.0, 200.0);
    canvas.contact(2, TouchPhase::Start, 400.0, 200.0);
    canvas.contact(2, TouchPhase::Move, 500.0, 200.0);
    canvas.contact(1, TouchPhase::End, 200.0, 200.0);
    canvas.contact(2, TouchPhase::End, 500.0, 200.0);
    assert_eq!(canvas.rect(), before);
}

#[test]
fn cancel_never_steps_and_next_sequence_works() {
    let mut canvas = Canvas::new();
    canvas.contact(1, TouchPhase::Start, 320.0, 200.0);
    canvas.contact(1, TouchPhase::Move, 200.0, 200.0);
    assert_eq!(canvas.contact(1, TouchPhase::Cancel, 200.0, 200.0), None);
    canvas.contact(1, TouchPhase::Start, 320.0, 200.0);
    assert_eq!(
        canvas.contact(1, TouchPhase::End, 200.0, 200.0),
        Some(Direction::Next)
    );
}
