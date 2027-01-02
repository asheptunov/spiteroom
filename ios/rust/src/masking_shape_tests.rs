use super::*;
use eframe::egui::{pos2, vec2};

fn image() -> Rect {
    Rect::from_min_size(pos2(100., 200.), vec2(400., 200.))
}

fn start(position: Pos2) -> ToolPointer {
    ToolPointer::Start {
        position,
        force: None,
    }
}

fn end(position: Pos2) -> ToolPointer {
    ToolPointer::End {
        position,
        force: None,
    }
}

fn drag(state: &mut Masking, history: &mut EditHistory, a: Pos2, b: Pos2) -> bool {
    state.shape_events(history, image(), (400, 200), vec![start(a), end(b)])
}

#[test]
fn each_shape_commits_once_and_existing_handles_edit_in_place() {
    for (kind, _) in ShapeKind::ALL {
        let mut history = EditHistory::default();
        let mut state = Masking {
            shape_target: Some(ShapeTarget::New(kind)),
            ..Default::default()
        };
        let a = image().left_top() + vec2(80., 40.);
        let b = image().right_bottom() - vec2(80., 40.);
        assert!(drag(&mut state, &mut history, a, b));
        let original = history.working().masks[0].clone();
        let p = screen(image(), handles(&original.components[0].geometry)[2]);
        assert!(drag(&mut state, &mut history, p, p + vec2(40., 12.)));
        assert_ne!(history.working().masks[0], original);
        assert_eq!(history.working().masks.len(), 1);
        assert!(history.undo());
        assert_eq!(history.working().masks[0], original);
        assert!(history.undo());
        assert!(history.working().masks.is_empty());
        assert!(!history.undo());
    }
}

#[test]
fn placement_cancel_and_geometry_change_do_not_create_history() {
    let mut history = EditHistory::default();
    let mut state = Masking {
        shape_target: Some(ShapeTarget::New(ShapeKind::Linear)),
        ..Default::default()
    };
    let a = image().center();
    let b = a + vec2(70., 15.);
    assert!(!state.shape_events(
        &mut history,
        image(),
        (400, 200),
        vec![
            start(a),
            ToolPointer::Move {
                position: b,
                force: None
            }
        ]
    ));
    assert!(state.shape_draft.is_some());
    assert!(history.working().masks.is_empty());
    assert!(!state.shape_events(
        &mut history,
        image(),
        (400, 200),
        vec![ToolPointer::Cancel, end(b)]
    ));
    assert!(!state.shape_events(&mut history, image(), (400, 200), vec![start(a)]));
    assert!(!state.shape_events(
        &mut history,
        image().translate(vec2(1., 0.)),
        (400, 200),
        vec![end(b)]
    ));
    assert!(history.working().masks.is_empty());
    assert!(!history.can_undo());
}

#[test]
fn composite_operations_preserve_anchor_and_undo_after_rotated_crop() {
    let mut history = EditHistory::default();
    let mut state = Masking {
        shape_target: Some(ShapeTarget::New(ShapeKind::Radial)),
        ..Default::default()
    };
    let a = image().left_top() + vec2(80., 40.);
    let b = image().right_bottom() - vec2(80., 40.);
    assert!(drag(&mut state, &mut history, a, b));
    let original = history.working().masks[0].components[0].clone();
    let crop = Crop {
        angle: 15.,
        ..Default::default()
    };
    history.working_mut().crop = Some(crop);
    assert!(history.commit());
    state.shape_target = Some(ShapeTarget::Add(
        0,
        ShapeKind::Rectangle,
        CombineOp::Intersect,
    ));
    assert!(drag(&mut state, &mut history, a, b));
    let mask = &history.working().masks[0];
    assert_eq!(mask.components[0], original);
    assert_eq!(mask.components[1].anchor, Some(crop));
    assert_eq!(mask.components[1].op, CombineOp::Intersect);
    assert!(history.undo());
    assert_eq!(
        history.working().masks[0].components,
        vec![original.clone()]
    );
    state.shape_target = Some(ShapeTarget::Existing(0, 0));
    let old = original.anchor.unwrap();
    let p = screen(
        image(),
        old.remap_uv(&crop, handles(&original.geometry)[2], 400., 200.),
    );
    let q = p + vec2(40., 12.);
    assert!(drag(&mut state, &mut history, p, q));
    let c = &history.working().masks[0].components[0];
    assert_eq!(c.anchor, Some(old));
    let MaskGeometry::Radial { center, .. } = c.geometry else {
        panic!()
    };
    let expected = crop.remap_uv(&old, uv(image(), q), 400., 200.);
    assert!((center[0] - expected[0]).abs() < 1e-5);
    assert!((center[1] - expected[1]).abs() < 1e-5);
}
