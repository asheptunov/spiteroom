use super::*;
use eframe::egui::{
    CentralPanel, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, Vec2,
};

fn panel(
    ctx: &Context,
    state: &mut Masking,
    history: &mut EditHistory,
    width: f32,
    events: Vec<Event>,
) -> egui::FullOutput {
    ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 900.))),
            events,
            ..Default::default()
        },
        |ui| {
            CentralPanel::default().show_inside(ui, |ui| {
                state.shape_creation(ui, history.working());
                state.component_controls(ui, history, 0);
            });
        },
    )
}

fn text_center(output: &egui::FullOutput, label: &str) -> Pos2 {
    output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label => {
                Some(Rect::from_min_size(t.pos, t.galley.size()).center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing label {label}"))
}

fn click(ctx: &Context, state: &mut Masking, history: &mut EditHistory, width: f32, label: &str) {
    let rendered = panel(ctx, state, history, width, vec![]);
    let position = text_center(&rendered, label);
    let event = |pressed| Event::PointerButton {
        pos: position,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    panel(
        ctx,
        state,
        history,
        width,
        vec![Event::PointerMoved(position), event(true)],
    );
    panel(ctx, state, history, width, vec![event(false)]);
}

#[test]
fn component_and_mask_actions_undo_independently_at_tablet_panel_widths() {
    for width in [270., 620.] {
        let ctx = Context::default();
        let mut state = Masking::default();
        let mut history = EditHistory::default();
        let mut mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0., 0.],
            end: [1., 1.],
        });
        mask.components
            .push(rpe_core::MaskComponent::new(MaskGeometry::Rect {
                min: [0.2, 0.2],
                max: [0.8, 0.8],
                feather: 0.,
            }));
        history.working_mut().masks.push(mask.clone());
        assert!(history.commit());
        state.select_component(history.working(), 0, 0);
        let output = panel(&ctx, &mut state, &mut history, width, vec![]);
        for label in [
            "Linear",
            "Radial",
            "Rectangle",
            "Invert mask",
            "Invert component",
            "Add · Rectangle",
        ] {
            let position = text_center(&output, label);
            assert!(
                position.x > 0. && position.x < width,
                "{label} at {position:?} for {width}"
            );
        }
        click(&ctx, &mut state, &mut history, width, "Add · Rectangle");
        assert_eq!(state.selected_component, 1);
        click(&ctx, &mut state, &mut history, width, "Invert component");
        assert!(history.working().masks[0].components[1].invert);
        click(&ctx, &mut state, &mut history, width, "Invert mask");
        assert!(history.working().masks[0].invert);
        click(&ctx, &mut state, &mut history, width, "Up");
        assert!(matches!(
            history.working().masks[0].components[0].geometry,
            MaskGeometry::Rect { .. }
        ));
        assert!(history.undo());
        assert!(matches!(
            history.working().masks[0].components[1].geometry,
            MaskGeometry::Rect { .. }
        ));
        assert!(history.undo());
        assert!(!history.working().masks[0].invert);
        assert!(history.undo());
        assert_eq!(history.working().masks[0], mask);
    }
}
