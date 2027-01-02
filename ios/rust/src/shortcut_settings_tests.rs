use super::*;
use crate::app::keyboard::{Action, InputContext};
use egui::{Modifiers, Pos2, Rect};

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}
fn find(draft: &Draft, id: &str) -> usize {
    draft.rows.iter().position(|row| row.id == id).unwrap()
}

#[test]
fn rebind_conflict_save_reopen_and_reset_default_in_the_editor() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("keyboard-shortcuts.json");
    let mut settings = Shortcuts::new(Some(path.clone()));
    let context = InputContext::Develop;
    let action = Action::NavigateNext;
    assert_eq!(
        settings
            .bindings
            .action(context, Key::ArrowRight, Modifiers::NONE),
        Some(action)
    );
    settings.begin();
    let index = find(settings.draft.as_ref().unwrap(), "develop.next-photo");
    settings.draft.as_mut().unwrap().capture = Some(index);
    let mut raw = RawInput {
        events: vec![press(Key::P, Modifiers::NONE), Event::Text("p".into())],
        ..Default::default()
    };
    settings.capture(&mut raw);
    assert!(raw.events.is_empty());
    settings.apply();
    assert!(settings.editing());
    assert!(settings
        .draft
        .as_ref()
        .unwrap()
        .error
        .as_ref()
        .unwrap()
        .contains("Next photo"));
    assert!(!path.exists());
    assert_eq!(
        settings
            .bindings
            .action(context, Key::ArrowRight, Modifiers::NONE),
        Some(action)
    );

    settings.draft.as_mut().unwrap().capture = Some(index);
    let mut raw = RawInput {
        events: vec![press(Key::Q, Modifiers::NONE)],
        ..Default::default()
    };
    settings.capture(&mut raw);
    settings.apply();
    assert!(!settings.editing());
    assert!(path.is_file());
    assert_eq!(
        settings.bindings.action(context, Key::Q, Modifiers::NONE),
        Some(action)
    );
    assert_eq!(
        settings
            .bindings
            .action(context, Key::ArrowRight, Modifiers::NONE),
        None
    );

    let mut reopened = Shortcuts::new(Some(path));
    assert_eq!(
        reopened.bindings.action(context, Key::Q, Modifiers::NONE),
        Some(action)
    );
    reopened.begin();
    reopened.draft.as_mut().unwrap().rows = Bindings::default().rows();
    reopened.apply();
    assert_eq!(
        reopened.bindings.action(context, Key::Q, Modifiers::NONE),
        None
    );
    assert_eq!(
        reopened
            .bindings
            .action(context, Key::ArrowRight, Modifiers::NONE),
        Some(action)
    );
}

#[test]
fn escape_only_cancels_capture_and_unavailable_shortcut_can_be_retried() {
    let mut settings = Shortcuts::new(None);
    settings.begin();
    let index = find(settings.draft.as_ref().unwrap(), "develop.next-photo");
    settings.draft.as_mut().unwrap().capture = Some(index);
    let mut raw = RawInput {
        events: vec![press(Key::V, Modifiers::COMMAND)],
        ..Default::default()
    };
    settings.capture(&mut raw);
    assert!(raw.events.is_empty());
    assert_eq!(settings.draft.as_ref().unwrap().capture, Some(index));
    raw.events.push(press(Key::Escape, Modifiers::NONE));
    settings.capture(&mut raw);
    assert!(raw.events.is_empty());
    assert!(settings.editing());
    assert_eq!(settings.draft.as_ref().unwrap().capture, None);
    assert_eq!(
        settings.draft.as_ref().unwrap().rows[index]
            .binding
            .as_deref(),
        Some("Right")
    );
    settings.cancel();
    assert!(!settings.editing());
}

#[test]
fn shortcut_editor_renders_at_supported_viewport_sizes() {
    let mut settings = Shortcuts::new(None);
    settings.begin();
    for (width, height, zoom) in [(320., 640., 1.), (768., 1024., 1.1), (1194., 834., 1.2)] {
        let ctx = egui::Context::default();
        super::super::tablet::style(&ctx);
        ctx.set_zoom_factor(zoom);
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, height))),
                ..Default::default()
            },
            |_| settings.show(&ctx),
        );
        assert!(!output.shapes.is_empty());
        assert!(settings.editing());
    }
}

#[test]
fn capture_and_apply_are_reachable_with_pointer_and_keyboard() {
    use egui::PointerButton;
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("keyboard-shortcuts.json");
    let mut settings = Shortcuts::new(Some(path));
    settings.begin();
    let ctx = egui::Context::default();
    super::super::tablet::style(&ctx);
    let frame = |settings: &mut Shortcuts, events| {
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(768., 1024.))),
            events,
            ..Default::default()
        };
        settings.capture(&mut raw);
        let _ = ctx.run_ui(raw, |_| settings.show(&ctx));
    };
    let click = |settings: &mut Shortcuts, id: &str| {
        frame(settings, vec![]);
        frame(settings, vec![]);
        let rect = ctx
            .data(|data| data.get_temp::<Rect>(egui::Id::new(id)))
            .unwrap_or_else(|| panic!("missing {id}"));
        let pos = rect.center();
        assert!(ctx.content_rect().contains_rect(rect), "{id}: {rect:?}");
        frame(
            settings,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        frame(
            settings,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
    };
    frame(&mut settings, vec![]);
    frame(&mut settings, vec![]);
    click(&mut settings, "app.undo");
    assert!(settings.draft.as_ref().unwrap().capture.is_some());
    click(&mut settings, "shortcut-secondary-app.undo");
    assert!(settings.draft.as_ref().unwrap().capture.is_none());
    click(&mut settings, "app.undo");
    frame(&mut settings, vec![press(Key::E, Modifiers::COMMAND)]);
    assert!(settings.draft.as_ref().unwrap().capture.is_none());
    click(&mut settings, "shortcut-apply");
    assert!(!settings.editing());
    assert_eq!(
        settings
            .bindings
            .action(InputContext::Develop, Key::E, Modifiers::COMMAND),
        Some(Action::Undo)
    );
    settings.begin();
    frame(&mut settings, vec![]);
    frame(&mut settings, vec![]);
    click(&mut settings, "shortcut-reset");
    assert!(matches!(
        settings.draft.as_ref().unwrap().confirm,
        Some(Confirm::Reset)
    ));
    click(&mut settings, "shortcut-confirm");
    click(&mut settings, "shortcut-apply");
    assert!(!settings.editing());
    assert_eq!(
        settings
            .bindings
            .action(InputContext::Develop, Key::Z, Modifiers::COMMAND),
        Some(Action::Undo)
    );
}

#[test]
fn command_sections_name_only_the_supported_surfaces() {
    let rows = Bindings::default().rows();
    let heading = |id| section(rows.iter().find(|row| row.id == id).unwrap());
    for id in [
        "develop.rate-1",
        "develop.flag-pick",
        "develop.label-red",
        "develop.previous-photo",
        "develop.next-photo",
    ] {
        assert_eq!(heading(id), "Develop and Review");
    }
    for id in [
        "develop.enter-crop",
        "develop.zoom-in",
        "develop.brush-smaller",
    ] {
        assert_eq!(heading(id), "Develop");
    }
    assert_eq!(heading("crop.cancel"), "Crop");
}
