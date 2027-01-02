use super::super::EditHistory;
use super::*;
use egui::{epaint::Shape, pos2, Event, Modifiers, PointerButton, Pos2};

struct Harness {
    ctx: egui::Context,
    history: EditHistory,
    output: egui::FullOutput,
    fine: bool,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        super::super::style(&ctx);
        let mut harness = Self {
            ctx,
            history: EditHistory::default(),
            output: egui::FullOutput::default(),
            fine: false,
            time: 0.0,
        };
        harness.frame(vec![]);
        harness
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        self.output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(650.0, 800.0))),
                events,
                time: Some(self.time),
                ..Default::default()
            },
            |ui| {
                if !show(
                    ui,
                    &mut self.history.working_mut().color_grade,
                    self.fine,
                    true,
                ) {
                    self.history.commit();
                }
            },
        );
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }

    fn click(&mut self, pos: Pos2) {
        self.button(pos, true);
        self.button(pos, false);
    }

    fn text_positions(&self, text: &str) -> Vec<Pos2> {
        self.output
            .shapes
            .iter()
            .filter_map(|clipped| {
                let Shape::Text(shape) = &clipped.shape else {
                    return None;
                };
                (shape.galley.text() == text).then(|| shape.pos + shape.galley.size() * 0.5)
            })
            .collect()
    }

    fn select(&mut self, text: &str) {
        let pos = self.text_positions(text)[0];
        self.click(pos);
    }

    fn wheel(&self) -> (Pos2, f32) {
        self.output
            .shapes
            .iter()
            .find_map(|clipped| {
                let Shape::Mesh(mesh) = &clipped.shape else {
                    return None;
                };
                if mesh.vertices.len() != 74 {
                    return None;
                }
                let center = mesh.vertices[0].pos;
                Some((center, center.distance(mesh.vertices[1].pos)))
            })
            .expect("color wheel mesh")
    }
}

#[test]
fn wheel_band_selection_drag_and_fine_steps_share_history() {
    let mut harness = Harness::new();
    assert!(!harness.history.can_undo());
    harness.select("Highlights");
    assert!(!harness.history.can_undo(), "band selection is view state");
    let (center, radius) = harness.wheel();
    harness.button(center, true);
    harness.frame(vec![Event::PointerMoved(center + vec2(radius * 0.3, 0.0))]);
    harness.frame(vec![Event::PointerMoved(center - vec2(0.0, radius * 0.8))]);
    harness.button(center - vec2(0.0, radius * 0.8), false);
    let grade = harness.history.working().color_grade;
    assert!((grade.highlights.hue - 90.0).abs() < 0.1);
    assert!((grade.highlights.sat - 80.0).abs() < 0.1);
    assert_eq!(grade.shadows, GradeWheel::default());
    assert!(harness.history.undo());
    assert_eq!(harness.history.working().color_grade, ColorGrade::default());
    assert!(!harness.history.can_undo());
    assert!(harness.history.redo());
    harness.fine = true;
    harness.frame(vec![]);
    // Desktop Fine slows slider edits; the wheel retains direct positioning.
    let (center, radius) = harness.wheel();
    harness.click(center + vec2(radius * 0.5, 0.0));
    let selected = harness.history.working().color_grade.highlights;
    assert!(selected.hue.abs() < 0.1);
    assert!((selected.sat - 50.0).abs() < 0.1);
    assert!(harness.history.undo());
    assert_eq!(harness.history.working().color_grade, grade);
    harness.frame(vec![]);
    let increments = harness.text_positions("+");
    assert_eq!(increments.len(), 5);
    harness.click(increments[2]);
    assert_eq!(harness.history.working().color_grade.highlights.luma, 1.0);
    assert!(harness.history.undo());
    assert_eq!(harness.history.working().color_grade, grade);
    // Direct numeric entry uses the same tablet field as other adjustments.
    let balance = harness.text_positions("+0").last().copied().unwrap();
    harness.click(balance);
    harness.frame(vec![
        Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        },
        Event::Text("-23".into()),
    ]);
    harness.frame(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert_eq!(harness.history.working().color_grade.balance, -23.0);
    assert!(harness.history.undo());
    assert_eq!(harness.history.working().color_grade, grade);
    harness.select("Reset Color Grading");
    assert_eq!(harness.history.working().color_grade, ColorGrade::default());
    assert!(harness.history.undo());
    assert_eq!(harness.history.working().color_grade, grade);
}

#[test]
fn grading_lens_and_reset_are_reachable_at_tablet_sizes() {
    use super::super::{Lens, LightPanel, TabletLayout};
    for size in [vec2(1194.0, 834.0), vec2(834.0, 1194.0), vec2(360.0, 600.0)] {
        let ctx = egui::Context::default();
        super::super::style(&ctx);
        let content = Rect::from_min_size(pos2(0.0, 0.0), size);
        let panel: LightPanel = TabletLayout::new(content, true, false).panel.unwrap();
        let mut history = EditHistory::new(rpe_core::DevelopSettings::default());
        let mut active = None;
        let mut lens = Lens::Light;
        let mut before = false;
        let mut process = super::super::ProcessUi::default();
        let mut frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(content),
                    events,
                    ..Default::default()
                },
                |ui| {
                    panel.show(
                        ui,
                        &mut history,
                        &mut active,
                        &mut lens,
                        &mut before,
                        (5500.0, 10.0),
                        true,
                        &mut process,
                    );
                },
            )
        };
        let visible_text = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|clipped| {
                let Shape::Text(shape) = &clipped.shape else {
                    return None;
                };
                let center = shape.pos + shape.galley.size() * 0.5;
                (shape.galley.text() == label && clipped.clip_rect.contains(center))
                    .then_some(center)
            })
        };
        let output = frame(vec![]);
        let grading = visible_text(&output, "Grading").expect("visible grading lens");
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(grading),
                Event::PointerButton {
                    pos: grading,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        let mut output = frame(vec![]);
        let scroll = panel.rect.center_bottom() - vec2(0.0, 20.0);
        let mut seen_band = false;
        let mut seen_wheel = false;
        let mut seen_reset = false;
        for _ in 0..24 {
            seen_band |= visible_text(&output, "Highlights").is_some();
            seen_wheel |= output.shapes.iter().any(|clipped| match &clipped.shape {
                Shape::Mesh(mesh) if mesh.vertices.len() == 74 => {
                    clipped.clip_rect.contains(mesh.vertices[0].pos)
                }
                _ => false,
            });
            seen_reset |= visible_text(&output, "Reset Color Grading").is_some();
            if seen_band && seen_wheel && seen_reset {
                break;
            }
            output = frame(vec![
                Event::PointerMoved(scroll),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,

                    delta: vec2(0.0, -65.0),
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert!(seen_band && seen_wheel && seen_reset, "unreachable grading controls at {size:?}: band {seen_band}, wheel {seen_wheel}, reset {seen_reset}");
        let color = visible_text(&output, "Color").expect("visible Color lens");
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(color),
                Event::PointerButton {
                    pos: color,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        let mut output = frame(vec![]);
        let mut seen_process = false;
        let mut seen_profile = false;
        for _ in 0..16 {
            seen_process |= visible_text(&output, "Upgrade to V2…").is_some();
            seen_profile |= visible_text(&output, "Camera default").is_some();
            if seen_process && seen_profile {
                break;
            }
            output = frame(vec![
                Event::PointerMoved(scroll),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    delta: vec2(0.0, -30.0),
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert!(seen_process && seen_profile, "unreachable Color controls at {size:?}: process {seen_process}, profile {seen_profile}");
        assert!(lens == Lens::Color);
        assert!(!history.can_undo());
    }
}
