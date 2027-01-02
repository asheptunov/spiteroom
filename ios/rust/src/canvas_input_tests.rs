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
            TouchSample {
                id: (DEVICE, TouchId(id)),
                phase,
                position: pos2(x, y),
                force: None,
            },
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

fn direct_event(phase: TouchPhase, position: Pos2) -> egui::Event {
    egui::Event::Touch {
        device_id: DEVICE,
        id: TouchId(1),
        phase,
        pos: position,
        force: None,
    }
}

fn pointer_button(position: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

impl Canvas {
    fn frame(
        &mut self,
        ctx: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
        trackpad: Vec<TrackpadGesture>,
    ) -> Option<Direction> {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 650.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut direction = None;
        let mut trackpad = trackpad;
        let _ = ctx.run_ui(raw, |ui| {
            let response = ui.interact(
                self.area,
                ui.id().with("photo"),
                egui::Sense::click_and_drag(),
            );
            direction = self.input.navigate(
                &response,
                self.area,
                self.geometry,
                &mut self.viewport,
                std::mem::take(&mut trackpad),
                self.input.tool_active,
            );
        });
        direction
    }
}

#[test]
fn winit_touch_and_emulated_pointer_move_the_viewport_once_then_coast() {
    let mut canvas = Canvas::new();
    let ctx = egui::Context::default();
    canvas.viewport.select(Zoom::Actual);
    let initial = canvas.rect();
    canvas.frame(&ctx, 0.0, vec![], vec![]);
    let start = pos2(300.0, 250.0);
    canvas.frame(
        &ctx,
        0.01,
        vec![
            direct_event(TouchPhase::Start, start),
            egui::Event::PointerMoved(start),
            pointer_button(start, true),
        ],
        vec![],
    );
    let middle = pos2(250.0, 250.0);
    canvas.frame(
        &ctx,
        0.04,
        vec![
            direct_event(TouchPhase::Move, middle),
            egui::Event::PointerMoved(middle),
        ],
        vec![],
    );
    let end = pos2(200.0, 250.0);
    canvas.frame(
        &ctx,
        0.07,
        vec![
            direct_event(TouchPhase::Move, end),
            egui::Event::PointerMoved(end),
        ],
        vec![],
    );
    assert_eq!(canvas.rect().center() - initial.center(), vec2(-100.0, 0.0));
    assert_eq!(
        canvas.frame(
            &ctx,
            0.08,
            vec![
                direct_event(TouchPhase::End, end),
                pointer_button(end, false),
                egui::Event::PointerGone
            ],
            vec![]
        ),
        None
    );
    let released = canvas.rect();
    canvas.frame(&ctx, 0.10, vec![], vec![]);
    assert!(
        canvas.rect().center().x < released.center().x,
        "pan should coast in the release direction"
    );
}

#[test]
fn trackpad_transforms_only_the_canvas_where_they_started() {
    let mut canvas = Canvas::new();
    let ctx = egui::Context::default();
    canvas.viewport.select(Zoom::Actual);
    let before = canvas.rect();
    canvas.frame(
        &ctx,
        0.0,
        vec![],
        vec![TrackpadGesture::Pan {
            anchor: pos2(800.0, 200.0),
            delta: vec2(100.0, 10.0),
        }],
    );
    assert_eq!(canvas.rect(), before);
    canvas.frame(
        &ctx,
        0.01,
        vec![],
        vec![TrackpadGesture::Pan {
            anchor: pos2(200.0, 200.0),
            delta: vec2(100.0, 10.0),
        }],
    );
    assert_eq!(canvas.rect().center() - before.center(), vec2(100.0, 10.0));
}

#[test]
fn one_contact_in_tool_mode_reports_pressure_and_phases_without_viewport_navigation() {
    let mut canvas = Canvas::new();
    canvas.input.tool_active = true;
    let before = canvas.rect();
    for (phase, position, force) in [
        (TouchPhase::Start, pos2(340.0, 200.0), Some(0.4)),
        (TouchPhase::Move, pos2(140.0, 210.0), Some(0.7)),
        (TouchPhase::End, pos2(140.0, 210.0), None),
    ] {
        assert_eq!(
            canvas.input.touch(
                TouchSample {
                    id: (DEVICE, TouchId(1)),
                    phase,
                    position,
                    force
                },
                canvas.area,
                canvas.geometry,
                &mut canvas.viewport
            ),
            None
        );
    }
    assert_eq!(
        canvas.input.take_tool_events(),
        vec![
            ToolPointer::Start {
                position: pos2(340.0, 200.0),
                force: Some(0.4)
            },
            ToolPointer::Move {
                position: pos2(140.0, 210.0),
                force: Some(0.7)
            },
            ToolPointer::End {
                position: pos2(140.0, 210.0),
                force: None
            },
        ]
    );
    assert_eq!(canvas.rect(), before);
}

#[test]
fn second_touch_cancels_tool_and_transforms_until_all_contacts_end() {
    let mut canvas = Canvas::new();
    canvas.input.tool_active = true;
    canvas.contact(1, TouchPhase::Start, 240.0, 200.0);
    canvas.contact(1, TouchPhase::Move, 230.0, 200.0);
    canvas.contact(2, TouchPhase::Start, 400.0, 200.0);
    canvas.contact(1, TouchPhase::Move, 120.0, 200.0);
    canvas.contact(2, TouchPhase::Move, 520.0, 200.0);
    canvas.contact(1, TouchPhase::End, 120.0, 200.0);
    canvas.contact(2, TouchPhase::Move, 400.0, 200.0);
    canvas.contact(2, TouchPhase::End, 400.0, 200.0);
    assert_eq!(
        canvas.input.take_tool_events(),
        vec![
            ToolPointer::Start {
                position: pos2(240.0, 200.0),
                force: None
            },
            ToolPointer::Move {
                position: pos2(230.0, 200.0),
                force: None
            },
            ToolPointer::Cancel,
        ]
    );
    assert!(matches!(canvas.viewport.zoom, Zoom::Custom(_)));
}

#[test]
fn tool_mouse_pointer_and_synthesized_touch_pointer_each_report_one_gesture() {
    let mut canvas = Canvas::new();
    canvas.input.tool_active = true;
    let ctx = egui::Context::default();
    canvas.frame(&ctx, 0.0, vec![], vec![]);
    let start = pos2(300.0, 250.0);
    let end = pos2(290.0, 250.0);
    for touch in [false, true] {
        let mut begin = vec![
            egui::Event::PointerMoved(start),
            pointer_button(start, true),
        ];
        let mut finish = vec![egui::Event::PointerMoved(end), pointer_button(end, false)];
        if touch {
            begin.insert(0, direct_event(TouchPhase::Start, start));
            finish.insert(0, direct_event(TouchPhase::Move, end));
            finish.insert(1, direct_event(TouchPhase::End, end));
            finish.push(egui::Event::PointerGone);
        }
        canvas.frame(&ctx, if touch { 0.15 } else { 0.01 }, begin, vec![]);
        canvas.frame(&ctx, if touch { 0.20 } else { 0.05 }, finish, vec![]);
        assert_eq!(
            canvas.input.take_tool_events(),
            vec![
                ToolPointer::Start {
                    position: start,
                    force: None
                },
                ToolPointer::Move {
                    position: end,
                    force: None
                },
                ToolPointer::End {
                    position: end,
                    force: None
                },
            ]
        );
    }
}

#[test]
fn disabled_canvas_does_not_accept_trackpad_or_touch_commands() {
    let ctx = egui::Context::default();
    let mut canvas = Canvas::new();
    let start = canvas.rect();
    let area = canvas.area;
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.disable();
        let response = ui.interact(
            area,
            egui::Id::new("disabled-canvas"),
            egui::Sense::click_and_drag(),
        );
        assert_eq!(
            canvas.input.navigate(
                &response,
                area,
                canvas.geometry,
                &mut canvas.viewport,
                vec![TrackpadGesture::Pinch {
                    anchor: area.center(),
                    scale: 2.0
                }],
                false,
            ),
            None
        );
    });
    assert_eq!(canvas.rect(), start);
}
