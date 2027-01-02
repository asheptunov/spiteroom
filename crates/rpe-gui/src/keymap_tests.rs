use super::*;

#[path = "keymap_mcp_tests.rs"]
mod mcp_tests;

#[test]
fn action_strings_round_trip() {
    for action in [
        Action::Undo,
        Action::Redo,
        Action::CropCommit,
        Action::CropCancel,
        Action::CropFlipRatio,
        Action::EnterCropMode,
        Action::ToggleMaskMode,
        Action::FinishMask,
        Action::NavigatePrevious,
        Action::NavigateNext,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::ToggleZoom,
        Action::ToggleBeforeAfter,
        Action::HoldBefore,
        Action::Rate(0),
        Action::Rate(5),
        Action::Flag(Flag::Pick),
        Action::Flag(Flag::Reject),
        Action::Flag(Flag::Unflagged),
        Action::Label(ColorLabel::None),
        Action::Label(ColorLabel::Red),
        Action::Label(ColorLabel::Yellow),
        Action::Label(ColorLabel::Green),
        Action::Label(ColorLabel::Blue),
        Action::Label(ColorLabel::Purple),
        Action::ToggleDebugOverlay,
        Action::OpenImport,
        Action::CheckForUpdates,
        Action::ToggleFullscreen,
        Action::SelectAll,
        Action::DeletePhotos,
        Action::RotateLeft,
        Action::RotateRight,
        Action::MirrorHorizontal,
        Action::MirrorVertical,
        Action::FocusTagField,
        Action::PanDrag,
    ] {
        let s = action.to_string();
        assert_eq!(s.parse::<Action>().unwrap(), action, "round-trip {s:?}");
    }
}

#[test]
fn rotate_and_mirror_bindings_have_defaults_and_parse() {
    let command = command_label();
    for (id, action, expected) in [
        (
            "app.rotate-left",
            Action::RotateLeft,
            format!("{command}+["),
        ),
        (
            "app.rotate-right",
            Action::RotateRight,
            format!("{command}+]"),
        ),
        (
            "app.mirror-horizontal",
            Action::MirrorHorizontal,
            format!("{command}+Shift+H"),
        ),
        (
            "app.mirror-vertical",
            Action::MirrorVertical,
            format!("{command}+Shift+U"),
        ),
    ] {
        let def = DEFAULT_KEY_BINDINGS
            .iter()
            .find(|d| d.id == id)
            .unwrap_or_else(|| panic!("{id} must be registered"));
        assert_eq!(def.action, action);
        assert_eq!(def.context, InputContext::App);
        let chord = def.default.expect("must have a default chord");
        assert_eq!(chord.to_string(), expected);
        assert_eq!(chord.to_string().parse::<Chord>().unwrap(), chord);

        let collisions: Vec<_> = DEFAULT_KEY_BINDINGS
            .iter()
            .filter(|other| other.id != def.id)
            .filter(|other| other.default == Some(chord))
            .map(|other| other.id)
            .collect();
        assert!(
            collisions.is_empty(),
            "{chord} already bound to {collisions:?}"
        );
    }
}

#[test]
fn color_label_bindings_default_to_six_through_nine() {
    for (id, label, expected) in [
        ("develop.label-red", ColorLabel::Red, "6"),
        ("develop.label-yellow", ColorLabel::Yellow, "7"),
        ("develop.label-green", ColorLabel::Green, "8"),
        ("develop.label-blue", ColorLabel::Blue, "9"),
    ] {
        let def = DEFAULT_KEY_BINDINGS
            .iter()
            .find(|d| d.id == id)
            .unwrap_or_else(|| panic!("{id} must be registered"));
        assert_eq!(def.action, Action::Label(label));
        assert_eq!(def.context, InputContext::Develop);
        let chord = def.default.expect("must have a default chord");
        assert_eq!(chord.to_string(), expected);
        assert_eq!(chord.to_string().parse::<Chord>().unwrap(), chord);

        let collisions: Vec<_> = DEFAULT_KEY_BINDINGS
            .iter()
            .filter(|other| other.id != def.id)
            .filter(|other| other.default == Some(chord))
            .map(|other| other.id)
            .collect();
        assert!(
            collisions.is_empty(),
            "{chord} already bound to {collisions:?}"
        );
    }
}

#[test]
fn purple_and_clear_label_are_listed_but_unbound() {
    // Lightroom ships Purple unbound, and 0 is already Rate 0 — but both are
    // registered so they appear in the Keybindings settings and can be bound.
    for (id, label) in [
        ("develop.label-purple", ColorLabel::Purple),
        ("develop.label-none", ColorLabel::None),
    ] {
        let def = DEFAULT_KEY_BINDINGS
            .iter()
            .find(|d| d.id == id)
            .unwrap_or_else(|| panic!("{id} must be registered"));
        assert_eq!(def.action, Action::Label(label));
        assert_eq!(def.context, InputContext::Develop);
        assert!(def.default.is_none(), "{id} must ship unbound");
    }
}

#[test]
fn label_ids_reject_malformed_spellings() {
    assert!("label-".parse::<Action>().is_err());
    assert!("label-mauve".parse::<Action>().is_err());
    // The clear-label action is spelled "label-none", not a bare prefix.
    assert_eq!(
        "label-none".parse::<Action>().unwrap(),
        Action::Label(ColorLabel::None)
    );
}

#[test]
fn chord_strings_round_trip() {
    let command = command_label();
    for s in [
        "P".to_string(),
        "0".to_string(),
        format!("{command}+Z"),
        format!("{command}+Shift+Z"),
        "Alt+Shift+Delete".to_string(),
    ] {
        let chord: Chord = s.parse().unwrap();
        assert_eq!(chord.to_string(), s, "round-trip {s:?}");
    }
}

#[test]
fn modifier_strings_round_trip() {
    let command = command_label();
    for s in [
        "Shift".to_string(),
        command.to_string(),
        format!("{command}+Shift"),
    ] {
        let binding: ModifierBinding = s.parse().unwrap();
        assert_eq!(binding.to_string(), s, "round-trip {s:?}");
    }
    assert!("Q".parse::<ModifierBinding>().is_err());
}

#[test]
fn default_before_after_bindings_match_issue_contract() {
    let km = Keymap::default();
    assert!(km
        .entries()
        .into_iter()
        .find(|entry| entry.id == "develop.toggle-before-after")
        .unwrap()
        .binding
        .is_none());
    assert_eq!(
        km.entries()
            .into_iter()
            .find(|entry| entry.id == "develop.hold-before")
            .unwrap()
            .binding
            .as_deref(),
        Some("\\")
    );
}

#[test]
fn config_overrides_defaults_and_keeps_new_defaults() {
    let km = Keymap::from_config("# rebind pick\ndevelop.flag-pick = Q\n").unwrap();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Q),
        [Action::Flag(Flag::Pick)]
    );
    assert!(km
        .actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::P)
        .is_empty());
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Num2),
        [Action::Rate(2)]
    );
}

#[test]
fn config_can_clear_a_binding() {
    let km = Keymap::from_config("develop.flag-pick = None\n").unwrap();
    assert!(km
        .actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::P)
        .is_empty());
    assert!(km
        .entries()
        .into_iter()
        .find(|entry| entry.id == "develop.flag-pick")
        .unwrap()
        .binding
        .is_none());
}

#[test]
fn config_overrides_mouse_modifier_gestures() {
    let km = Keymap::from_config("develop.fine-adjust = Alt\n").unwrap();
    assert!(km.gesture_active(MouseGesture::FineAdjust, Modifiers::ALT));
    assert!(!km.gesture_active(MouseGesture::FineAdjust, Modifiers::SHIFT));
}

#[test]
fn config_can_clear_mouse_modifier_gestures() {
    let km = Keymap::from_config("develop.fine-adjust = None\n").unwrap();
    assert!(!km.gesture_active(MouseGesture::FineAdjust, Modifiers::SHIFT));
}

#[test]
fn constrain_aspect_defaults_to_shift_and_is_rebindable() {
    let km = Keymap::default();
    assert!(km.gesture_active(MouseGesture::ConstrainAspect, Modifiers::SHIFT));
    assert!(!km.gesture_active(MouseGesture::ConstrainAspect, Modifiers::ALT));
    // The crop hint names the live binding, so it has to resolve.
    assert_eq!(
        km.gesture_label(MouseGesture::ConstrainAspect).as_deref(),
        Some("Shift")
    );

    let km = Keymap::from_config("crop.constrain-aspect = Alt\n").unwrap();
    assert!(km.gesture_active(MouseGesture::ConstrainAspect, Modifiers::ALT));
    assert!(!km.gesture_active(MouseGesture::ConstrainAspect, Modifiers::SHIFT));

    // Cleared: no modifier constrains, and the hint drops the mention.
    let km = Keymap::from_config("crop.constrain-aspect = None\n").unwrap();
    assert!(!km.gesture_active(MouseGesture::ConstrainAspect, Modifiers::SHIFT));
    assert!(km.gesture_label(MouseGesture::ConstrainAspect).is_none());
}

#[test]
fn sharpen_mask_preview_defaults_to_alt_and_is_rebindable() {
    let km = Keymap::default();
    assert!(km.gesture_active(MouseGesture::SharpenMaskPreview, Modifiers::ALT));
    assert!(!km.gesture_active(MouseGesture::SharpenMaskPreview, Modifiers::SHIFT));

    let km = Keymap::from_config("develop.sharpen-mask-preview = Shift\n").unwrap();
    assert!(km.gesture_active(MouseGesture::SharpenMaskPreview, Modifiers::SHIFT));
}

#[test]
fn clipping_preview_defaults_to_alt_and_is_rebindable() {
    let km = Keymap::default();
    assert!(km.gesture_active(MouseGesture::ClippingPreview, Modifiers::ALT));
    assert!(!km.gesture_active(MouseGesture::ClippingPreview, Modifiers::SHIFT));

    let km = Keymap::from_config("develop.clipping-preview = Shift\n").unwrap();
    assert!(km.gesture_active(MouseGesture::ClippingPreview, Modifiers::SHIFT));
}

#[test]
fn clipping_preview_alt_gesture_is_also_satisfied_by_alt_plus_shift() {
    // ModifierBinding::active is a subset check: an Alt-only binding is
    // already satisfied when Alt+Shift are held together (Shift is simply
    // not required, not excluded). This pins that behavior specifically for
    // the new ClippingPreview gesture, so Alt+Shift-dragging a slider both
    // fine-adjusts (Shift) and previews clipping (Alt) at once.
    let km = Keymap::default();
    assert!(km.gesture_active(
        MouseGesture::ClippingPreview,
        Modifiers::ALT | Modifiers::SHIFT
    ));
}

#[test]
fn clip_hold_defaults_to_j_and_is_rebindable() {
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::J),
        [Action::ClipHold]
    );

    let km = Keymap::from_config("develop.clip-hold = K\n").unwrap();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::K),
        [Action::ClipHold]
    );
    assert!(km
        .actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::J)
        .is_empty());
}

#[test]
fn clip_toggle_has_no_default_binding() {
    let km = Keymap::default();
    assert!(km
        .entries()
        .into_iter()
        .find(|entry| entry.id == "develop.clip-toggle")
        .unwrap()
        .binding
        .is_none());

    let km = Keymap::from_config("develop.clip-toggle = L\n").unwrap();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::L),
        [Action::ClipToggle]
    );
}

#[test]
fn old_action_config_is_still_accepted() {
    let km = Keymap::from_config("flag-pick = Q\n").unwrap();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Q),
        [Action::Flag(Flag::Pick)]
    );
}

/// A config saved before #417 binds crop's toggle-zoom to Space and says
/// nothing about the pan-drag hold. Without a migration the two collide on
/// Space and the user loses the whole file to "using defaults".
#[test]
fn pre_pan_drag_config_migrates_crop_space_instead_of_colliding() {
    let km = Keymap::from_config(
        "crop.toggle-zoom = Space\ndevelop.toggle-zoom = Space\ndevelop.flag-pick = Q\n",
    )
    .expect("a pre-#417 config must still load");
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Space),
        [Action::PanDrag]
    );
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Z),
        [Action::ToggleZoom]
    );
    // Unrelated customizations in the same file survive.
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Q),
        [Action::Flag(Flag::Pick)]
    );
}

/// The migration is keyed to the legacy default only: a file that already
/// knows about `crop.pan-drag`, or that put toggle-zoom somewhere else, is
/// left exactly as written.
#[test]
fn crop_space_migration_leaves_deliberate_bindings_alone() {
    let km = Keymap::from_config("crop.toggle-zoom = Space\ncrop.pan-drag = B\n")
        .expect("an explicit pan-drag binding must load as written");
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Space),
        [Action::ToggleZoom]
    );
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::B),
        [Action::PanDrag]
    );

    let km = Keymap::from_config("crop.toggle-zoom = Q\n")
        .expect("a non-default toggle-zoom must load as written");
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Q),
        [Action::ToggleZoom]
    );
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Space),
        [Action::PanDrag]
    );
}

#[test]
fn context_allows_same_key_when_modes_do_not_overlap() {
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::X),
        [Action::Flag(Flag::Reject)]
    );
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::X),
        [Action::CropFlipRatio]
    );
}

#[test]
fn crop_context_has_zoom_bindings() {
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::COMMAND, |k| k == Key::Equals),
        [Action::ZoomIn]
    );
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::COMMAND, |k| k == Key::Minus),
        [Action::ZoomOut]
    );
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Z),
        [Action::ToggleZoom]
    );
}

/// Space is the pan-drag hold in crop mode and toggle-zoom everywhere else in
/// Develop (#417) — the two must not bleed into each other's context.
#[test]
fn space_pans_in_crop_and_toggles_zoom_in_develop() {
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Space),
        [Action::PanDrag]
    );
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Space),
        [Action::ToggleZoom]
    );
    // Crop's toggle-zoom does not leak into Develop, where Z is unbound.
    assert!(km
        .actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Z)
        .is_empty());
}

#[test]
fn default_keymap_validates() {
    Keymap::default()
        .validate()
        .expect("default keybindings must not collide within a context");
}

#[test]
fn rejects_overlapping_duplicate_chords() {
    let err = Keymap::from_config("develop.flag-pick = U\n")
        .expect_err("U already clears flags in the same context");
    assert!(err.contains("both use U"), "{err}");
}

#[test]
fn reports_corrupt_config_and_recovers_from_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("keybindings.txt");
    let backup = backup_path(&path);
    std::fs::write(&path, "not valid").unwrap();
    std::fs::write(&backup, "develop.flag-pick = Q\n").unwrap();

    let primary = load_from_path(&path).unwrap_err();
    assert!(primary.contains("expected"));
    let recovered = load_from_path(&backup).unwrap().unwrap();
    assert_eq!(
        recovered.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Q),
        [Action::Flag(Flag::Pick)]
    );
}

#[test]
fn debug_overlay_binding_has_a_default_and_does_not_collide() {
    let def = DEFAULT_KEY_BINDINGS
        .iter()
        .find(|d| d.id == "app.toggle-debug-overlay")
        .expect("app.toggle-debug-overlay must be registered");
    assert_eq!(def.action, Action::ToggleDebugOverlay);
    let chord = def.default.expect("must have a default chord");

    let collisions: Vec<_> = DEFAULT_KEY_BINDINGS
        .iter()
        .filter(|other| other.id != def.id)
        .filter(|other| other.default == Some(chord))
        .map(|other| other.id)
        .collect();
    assert!(
        collisions.is_empty(),
        "{chord} already bound to {collisions:?}"
    );
}

#[test]
fn open_import_binding_has_a_default_and_does_not_collide() {
    let def = DEFAULT_KEY_BINDINGS
        .iter()
        .find(|d| d.id == "app.open-import")
        .expect("app.open-import must be registered");
    assert_eq!(def.action, Action::OpenImport);
    let chord = def.default.expect("must have a default chord");

    let collisions: Vec<_> = DEFAULT_KEY_BINDINGS
        .iter()
        .filter(|other| other.id != def.id)
        .filter(|other| other.default == Some(chord))
        .map(|other| other.id)
        .collect();
    assert!(
        collisions.is_empty(),
        "{chord} already bound to {collisions:?}"
    );
}

#[test]
fn check_for_updates_binding_has_a_default_and_does_not_collide() {
    let def = DEFAULT_KEY_BINDINGS
        .iter()
        .find(|d| d.id == "app.check-for-updates")
        .expect("app.check-for-updates must be registered");
    assert_eq!(def.action, Action::CheckForUpdates);
    assert_eq!(def.context, InputContext::App);
    let chord = def.default.expect("must have a default chord");

    let collisions: Vec<_> = DEFAULT_KEY_BINDINGS
        .iter()
        .filter(|other| other.id != def.id)
        .filter(|other| other.default == Some(chord))
        .map(|other| other.id)
        .collect();
    assert!(
        collisions.is_empty(),
        "{chord} already bound to {collisions:?}"
    );
}

#[test]
fn fullscreen_binding_defaults_to_f_in_develop() {
    let def = DEFAULT_KEY_BINDINGS
        .iter()
        .find(|d| d.id == "develop.toggle-fullscreen")
        .expect("develop.toggle-fullscreen must be registered");
    assert_eq!(def.action, Action::ToggleFullscreen);
    assert_eq!(def.context, InputContext::Develop);
    assert_eq!(def.default, Some(Chord::key(Key::F)));

    // Pressing F (no modifiers) in Develop resolves to the toggle.
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::F),
        [Action::ToggleFullscreen]
    );
}

#[test]
fn select_all_binding_defaults_to_command_a() {
    let def = DEFAULT_KEY_BINDINGS
        .iter()
        .find(|d| d.id == "app.select-all")
        .expect("app.select-all must be registered");
    assert_eq!(def.action, Action::SelectAll);
    assert_eq!(def.context, InputContext::App);
    assert_eq!(def.default, Some(Chord::command(Key::A)));

    // Cmd/Ctrl+A resolves to select-all app-wide (App overlaps every module).
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::App, Modifiers::COMMAND, |k| k == Key::A),
        [Action::SelectAll]
    );
}

#[test]
fn delete_photos_binds_to_delete_and_backspace() {
    let bindings: Vec<_> = DEFAULT_KEY_BINDINGS
        .iter()
        .filter(|d| d.action == Action::DeletePhotos)
        .collect();
    assert_eq!(bindings.len(), 2, "both Delete and Backspace are bound");
    assert!(bindings.iter().all(|d| d.context == InputContext::App));
    assert!(bindings
        .iter()
        .any(|d| d.default == Some(Chord::key(Key::Delete))));
    assert!(bindings
        .iter()
        .any(|d| d.default == Some(Chord::key(Key::Backspace))));

    // Either key resolves to the delete action app-wide.
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::App, Modifiers::NONE, |k| k == Key::Delete),
        [Action::DeletePhotos]
    );
    assert_eq!(
        km.actions_for(InputContext::App, Modifiers::NONE, |k| k == Key::Backspace),
        [Action::DeletePhotos]
    );
}

#[test]
fn focus_tag_field_binding_defaults_to_t_and_does_not_collide() {
    let def = DEFAULT_KEY_BINDINGS
        .iter()
        .find(|d| d.id == "app.focus-tag-field")
        .expect("app.focus-tag-field must be registered");
    assert_eq!(def.action, Action::FocusTagField);
    assert_eq!(def.context, InputContext::App);
    let chord = def.default.expect("must have a default chord");
    assert_eq!(chord, Chord::key(Key::T));

    let collisions: Vec<_> = DEFAULT_KEY_BINDINGS
        .iter()
        .filter(|other| other.id != def.id)
        .filter(|other| other.default == Some(chord))
        .map(|other| other.id)
        .collect();
    assert!(
        collisions.is_empty(),
        "{chord} already bound to {collisions:?}"
    );

    // T (no modifiers) resolves to the action app-wide (App overlaps
    // every module/context, including Develop and Crop).
    let km = Keymap::default();
    assert_eq!(
        km.actions_for(InputContext::App, Modifiers::NONE, |k| k == Key::T),
        [Action::FocusTagField]
    );
}

#[test]
fn writes_config_via_temp_and_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("keybindings.txt");
    let km = Keymap::from_config("develop.flag-pick = Q\n").unwrap();
    km.save_to_path(&path).unwrap();
    assert!(path.is_file());
    assert!(!path.with_extension("tmp").exists());

    let km2 = Keymap::from_config("develop.flag-pick = W\n").unwrap();
    km2.save_to_path(&path).unwrap();
    assert!(backup_path(&path).is_file());
    let loaded = load_from_path(&path).unwrap().unwrap();
    assert_eq!(
        loaded.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::W),
        [Action::Flag(Flag::Pick)]
    );
}

/// A config as a build at `schema` would have written it: every binding it
/// knew about, with the user's own overrides applied. Ids introduced after
/// `schema` are left out, exactly as that build would have left them out.
fn config_at_schema(schema: u32, overrides: &[(&str, &str)]) -> String {
    let newer: Vec<&str> = BINDINGS_SINCE
        .iter()
        .filter(|(since, _)| *since > schema)
        .flat_map(|(_, ids)| ids.iter().copied())
        .collect();

    let mut out = String::new();
    if schema > 1 {
        out.push_str(&format!("{SCHEMA_KEY} = {schema}\n"));
    }
    for entry in Keymap::default().entries() {
        if newer.contains(&entry.id) {
            continue;
        }
        let binding = overrides
            .iter()
            .find(|(id, _)| *id == entry.id)
            .map(|(_, b)| (*b).to_string())
            .or(entry.binding)
            .unwrap_or_else(|| "None".into());
        out.push_str(&format!("{} = {}\n", entry.id, binding));
    }
    out
}

#[test]
fn new_default_yields_to_an_older_binding_and_keeps_other_customizations() {
    // The user rebound "rate 3" to 6 and undo to Ctrl+J, then updated to a
    // build that claims 6 for the new develop.label-red (#420).
    let text = config_at_schema(1, &[("develop.rate-3", "6"), ("app.undo", "Ctrl+J")]);
    let km = Keymap::from_config(&text).expect("a newly shipped default must not reject the file");

    // The user's binding wins, and the unrelated customization survives.
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Num6),
        [Action::Rate(3)]
    );
    assert_eq!(
        km.actions_for(InputContext::App, Modifiers::COMMAND, |k| k == Key::J),
        [Action::Undo]
    );
    // The new action is left unbound rather than stealing a key.
    assert_eq!(
        km.binding_label(InputContext::Develop, Action::Label(ColorLabel::Red)),
        None
    );
}

#[test]
fn new_default_keeps_its_key_when_nothing_older_collides() {
    let text = config_at_schema(1, &[("app.undo", "Ctrl+J")]);
    let km = Keymap::from_config(&text).expect("an older config must load");
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Num6),
        [Action::Label(ColorLabel::Red)]
    );
}

#[test]
fn conflict_between_two_current_bindings_is_still_reported() {
    // At the current schema nothing is new, so this is a conflict the user made.
    let text = config_at_schema(CONFIG_SCHEMA, &[("develop.rate-3", "6")]);
    let err =
        Keymap::from_config(&text).expect_err("two bindings the user saved must still conflict");
    assert!(err.contains("both use 6"), "{err}");
}

#[test]
fn partial_config_does_not_unbind_long_standing_defaults() {
    // A hand-written one-liner omits nearly every id, but omission is not the
    // signal — only the schema is — so a collision here is a real conflict.
    let err = Keymap::from_config("develop.flag-pick = U\n")
        .expect_err("a partial file must not silently unbind U");
    assert!(err.contains("both use U"), "{err}");
}

#[test]
fn a_new_default_yields_to_an_older_binding_the_file_never_names() {
    // A hand-trimmed schema-1 file: it moves rate-3 onto 6 and mentions
    // nothing else. label-red is new, so it yields even though the file names
    // only one id — omission is not what decides it, the schema is.
    let km = Keymap::from_config("develop.rate-3 = 6\n")
        .expect("a new default must not reject a file that claimed its key");
    assert_eq!(
        km.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Num6),
        [Action::Rate(3)]
    );
}

#[test]
fn a_binding_the_file_names_is_never_yielded_even_if_new() {
    // A schema-1 file that already spells out label-red — written by a build
    // that shipped the binding before the marker existed. The user wrote it
    // down, so it is a genuine conflict, not a default to drop silently.
    let err = Keymap::from_config("develop.label-red = 6\ndevelop.rate-3 = 6\n")
        .expect_err("two bindings the file names must conflict");
    assert!(err.contains("both use 6"), "{err}");
}

#[test]
fn rejects_a_repeated_schema_marker() {
    let err = Keymap::from_config("schema = 2\nschema = 1\n")
        .expect_err("a second schema line must not silently win");
    assert!(err.contains("duplicate"), "{err}");
}

#[test]
fn saved_config_records_the_current_schema() {
    let saved = Keymap::default().to_config();
    assert!(
        saved.contains(&format!("{SCHEMA_KEY} = {CONFIG_SCHEMA}")),
        "{saved}"
    );
    // And it round-trips: the marker is not mistaken for a binding id.
    Keymap::from_config(&saved).expect("a freshly written config must load");
}

#[test]
fn rejects_a_malformed_schema_marker() {
    let err = Keymap::from_config("schema = later\n").expect_err("schema must be a number");
    assert!(err.contains("schema"), "{err}");
}

#[test]
fn finish_mask_defaults_to_enter_without_overriding_old_keymaps() {
    let press =
        |map: &Keymap| map.actions_for(InputContext::Develop, Modifiers::NONE, |k| k == Key::Enter);
    assert_eq!(press(&Keymap::default()), [Action::FinishMask]);
    let custom = config_at_schema(4, &[("develop.rate-3", "Enter")]);
    let km = Keymap::from_config(&custom).expect("preserve existing Enter binding");
    assert_eq!(press(&km), [Action::Rate(3)]);
}

#[test]
fn frontend_keyboard_entries_keep_the_shared_bindings_and_exclude_gestures() {
    let map = Keymap::from_config("develop.flag-pick = Q\n").unwrap();
    let supported = map.keyboard_entries(|context, action| {
        context == InputContext::Develop && matches!(action, Action::Flag(_))
    });
    assert_eq!(supported.len(), 3);
    let pick = supported
        .iter()
        .find(|row| row.id == "develop.flag-pick")
        .unwrap();
    assert_eq!(pick.binding.as_deref(), Some("Q"));
    assert_eq!(pick.default_binding, "P");
    assert_eq!(
        map.entries().len(),
        DEFAULT_KEY_BINDINGS.len() + DEFAULT_GESTURE_BINDINGS.len()
    );
}
