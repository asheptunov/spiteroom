use egui::{accesskit::Role, vec2, Event, Modifiers, PointerButton, Vec2};
use egui_kittest::{kittest::Queryable, Harness};

fn click<T>(h: &mut Harness<'_, T>, label: &str, move_by: Vec2) {
    let start = h
        .get_by(|node| {
            node.label().as_deref() == Some(label)
                && matches!(node.role(), Role::Button | Role::CheckBox)
        })
        .rect()
        .center();
    let end = start + move_by;
    let primary = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(start));
    h.step();
    h.event(primary(start, true));
    h.step();
    h.event(Event::PointerMoved(end));
    h.step();
    h.event(primary(end, false));
    h.run_steps(6);
}

#[test]
fn section_and_toggle_controls_accept_small_mouse_motion_in_both_interfaces() {
    for gallery in [false, true] {
        let mut h = Harness::new_ui_state(
            |ui, checked| {
                crate::v2::enable(ui.ctx(), gallery);
                crate::v2::section(ui, "Sample section", false, |ui| {
                    ui.label("Section contents");
                });
                crate::v2::toggle(ui, checked, "Sample toggle");
            },
            false,
        );

        click(&mut h, "Sample section", vec2(8., 0.));
        assert!(
            h.query_by_label("Section contents").is_some(),
            "Gallery: {gallery}"
        );
        click(&mut h, "Sample toggle", vec2(24., 0.));
        assert!(!*h.state(), "Gallery: {gallery}");
        click(&mut h, "Sample toggle", vec2(8., 0.));
        assert!(*h.state(), "Gallery: {gallery}");
    }
}

#[test]
fn segmented_choice_and_mask_menu_accept_small_motion_without_selecting_neighbors() {
    let mut h = Harness::new_ui_state(
        |ui, selected| {
            crate::v2::enable(ui.ctx(), true);
            if let Some(choice) = crate::v2::segment(
                ui,
                ui.id().with("compare choices"),
                *selected,
                &[(0, "Before"), (1, "After")],
            ) {
                *selected = choice;
            }
            let add = crate::v2::icon(ui, "Add mask", "plus");
            super::menu(&add).show(|ui| ui.label("Mask menu contents"));
        },
        0,
    );

    click(&mut h, "After", vec2(8., 0.));
    assert_eq!(*h.state(), 1);
    let before = h.get_by_label("Before").rect();
    let after = h.get_by_label("After").rect();
    click(&mut h, "Before", after.center() - before.center());
    assert_eq!(*h.state(), 1);

    click(&mut h, "Add mask", vec2(18., 0.));
    assert!(h.query_by_label("Mask menu contents").is_none());
    click(&mut h, "Add mask", vec2(8., 0.));
    assert!(h.query_by_label("Mask menu contents").is_some());
}

#[test]
fn dragging_a_scroll_area_does_not_also_toggle_a_checkbox() {
    let mut h = Harness::new_ui_state(
        |ui, state: &mut (bool, f32)| {
            let area = egui::ScrollArea::vertical()
                .max_height(100.)
                .show(ui, |ui| {
                    ui.add_space(40.);
                    super::checkbox(ui, &mut state.0, "Scroll area checkbox".into());
                    ui.add_space(200.);
                });
            state.1 = area.state.offset.y;
        },
        (false, 0.),
    );

    click(&mut h, "Scroll area checkbox", vec2(0., -8.));
    assert!(h.state().1 >= 8., "the parent should scroll");
    assert!(!h.state().0, "the drag must not toggle the checkbox");
}
