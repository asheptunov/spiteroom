use super::*;

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn supported_defaults_can_be_applied_and_system_keys_are_unavailable() {
    let map = Bindings::default();
    let rows: Vec<_> = map
        .rows()
        .into_iter()
        .map(|row| (row.id.to_string(), row.binding.unwrap_or_default()))
        .collect();
    Bindings::from_rows(&rows).expect("all shipped defaults can be saved");
    assert!(rows
        .iter()
        .all(|(id, _)| !id.starts_with("app.delete-photos") && id != "crop.pan-drag"));
    let mark = map
        .rows()
        .into_iter()
        .find(|row| row.id == "develop.flag-pick")
        .unwrap();
    for key in [
        Key::Space,
        Key::Enter,
        Key::ArrowRight,
        Key::Escape,
        Key::Tab,
    ] {
        assert!(
            capture_binding(&mark, key, Modifiers::NONE).is_none(),
            "{key:?}"
        );
    }
    for key in [
        Key::C,
        Key::V,
        Key::X,
        Key::H,
        Key::Q,
        Key::W,
        Key::Space,
        Key::Tab,
    ] {
        assert!(
            capture_binding(&mark, key, Modifiers::COMMAND).is_none(),
            "{key:?}"
        );
    }
    assert_eq!(
        map.action(
            InputContext::Develop,
            Key::Plus,
            Modifiers::COMMAND | Modifiers::SHIFT
        ),
        Some(Action::ZoomIn)
    );
}

#[test]
fn rebind_uses_context_and_consumes_key_text_once_and_retains_widget_events() {
    let map = Bindings::from_rows(&[
        ("develop.flag-pick".into(), "Q".into()),
        ("crop.flip-ratio".into(), "Q".into()),
    ])
    .unwrap();
    let events = vec![press(Key::Q, Modifiers::NONE), Event::Text("q".into())];
    for (context, expected) in [
        (InputContext::Develop, Action::Flag(rpe_catalog::Flag::Pick)),
        (InputContext::Crop, Action::CropFlipRatio),
    ] {
        let mut received = Vec::new();
        let mut input = events.clone();
        take_actions(&mut input, &map, context, true, |action, _| {
            received.push(action);
            true
        });
        assert_eq!(received, [expected]);
        assert!(input.is_empty());
        let mut input = events.clone();
        take_actions(&mut input, &map, context, false, |_, _| {
            panic!("focused field owns the text")
        });
        assert_eq!(input, events);
    }
    assert_eq!(
        map.action(InputContext::Develop, Key::P, Modifiers::NONE),
        None
    );
}

#[test]
fn newly_supported_defaults_yield_to_saved_bindings() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("keyboard-shortcuts.json");
    std::fs::write(&path, r#"[["develop.rate-1","P"]]"#).unwrap();
    let map = Bindings::load(&path).unwrap();
    assert_eq!(
        map.action(InputContext::Develop, Key::P, Modifiers::NONE),
        Some(Action::Rate(1))
    );
    assert_eq!(
        map.action(InputContext::Develop, Key::Num1, Modifiers::NONE),
        None
    );
    let pick = map
        .rows()
        .into_iter()
        .find(|row| row.id == "develop.flag-pick")
        .unwrap();
    assert!(pick.binding.is_none());
    assert_eq!(
        map.action(InputContext::Develop, Key::ArrowRight, Modifiers::NONE),
        Some(Action::NavigateNext)
    );
}
