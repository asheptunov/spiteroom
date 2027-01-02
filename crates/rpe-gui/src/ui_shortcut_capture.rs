use super::*;
use egui::{Context, Event, Id, Key, Modifiers};

fn capture_id() -> Id {
    Id::new("shortcut capture")
}
#[derive(Clone, Default)]
struct Capture {
    id: String,
    label: String,
    gesture: bool,
}

pub(super) fn field(ui: &mut egui::Ui, row: &mut KeybindingEdit, width: f32) {
    let active = ui
        .data(|d| d.get_temp::<Capture>(capture_id()))
        .filter(|s| s.id == row.id);
    let label = active
        .as_ref()
        .map_or(row.chord.as_str(), |s| s.label.as_str());
    let r = super::keycaps(ui, label, width, true);
    if active.is_some() {
        ui.painter().rect_stroke(
            r.rect,
            v2::rounding(ui.ctx(), 9),
            (1.5, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }
    let gesture = row
        .default_chord
        .parse::<crate::keymap::ModifierBinding>()
        .is_ok();
    if r.on_hover_text("Press a shortcut. Escape cancels.")
        .clicked()
    {
        ui.data_mut(|d| {
            d.insert_temp(
                capture_id(),
                Capture {
                    id: row.id.clone(),
                    gesture,
                    label: if gesture {
                        "Hold modifiers"
                    } else {
                        "Press keys"
                    }
                    .into(),
                },
            )
        });
    }
}
fn modifiers(m: Modifiers) -> String {
    [
        (
            m.command,
            if cfg!(target_os = "macos") {
                "Cmd"
            } else {
                "Ctrl"
            },
        ),
        (m.alt, "Alt"),
        (m.shift, "Shift"),
    ]
    .into_iter()
    .filter_map(|(yes, label)| yes.then_some(label))
    .collect::<Vec<_>>()
    .join("+")
}
fn stroke(key: Key, m: Modifiers) -> Option<String> {
    if matches!(key, Key::Escape | Key::Tab)
        || (m.command && matches!(key, Key::C | Key::V | Key::X))
        || (m.ctrl && !m.command)
    {
        return None;
    }
    let name = crate::keymap::Chord { key, modifiers: m }.to_string();
    name.parse::<crate::keymap::Chord>().ok().map(|_| name)
}
pub(crate) fn update(ctx: &Context, overlay: &mut SettingsOverlay) {
    let Some(mut current) = ctx.data_mut(|d| d.remove_temp::<Capture>(capture_id())) else {
        return;
    };
    if overlay.tab != SettingsTab::Keybindings || ctx.input(|i| i.pointer.any_pressed()) {
        return;
    }
    let Some(row) = overlay.rows.iter_mut().find(|r| r.id == current.id) else {
        return;
    };
    let (m, key, blocked) = ctx.input_mut(|i| {
        let mut first = None;
        let mut blocked = false;
        i.events.retain(|ev| match ev {
            Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } => {
                first.get_or_insert((*key, *modifiers));
                false
            }
            Event::Paste(_) | Event::Cut | Event::Copy => {
                blocked = true;
                false
            }
            _ => true,
        });
        (i.modifiers, first, blocked)
    });
    let mods = modifiers(m);
    if let Some((key, mods)) = key {
        if key == Key::Escape {
            return;
        }
        if !current.gesture {
            if let Some(text) = stroke(key, mods) {
                row.chord = text;
                return;
            }
        }
        current.label = "Unavailable".into();
    } else if blocked {
        current.label = "Unavailable".into()
    } else if !mods.is_empty() {
        current.label = mods
    } else if current.gesture
        && current
            .label
            .parse::<crate::keymap::ModifierBinding>()
            .is_ok()
    {
        row.chord = current.label;
        return;
    } else if current.label != "Unavailable" {
        current.label = if current.gesture {
            "Hold modifiers"
        } else {
            "Press keys"
        }
        .into();
    }
    ctx.data_mut(|d| d.insert_temp(capture_id(), current));
}

#[test]
fn capture_one_chord() {
    assert!(stroke(Key::V, Modifiers::COMMAND).is_none());
    assert_eq!(stroke(Key::A, Modifiers::SHIFT).as_deref(), Some("Shift+A"));
    assert!(stroke(Key::Escape, Modifiers::NONE).is_none());
}

#[test]
fn first_escape_cancels_only_capture() {
    let mut overlay = SettingsOverlay::from_state(
        &crate::keymap::Keymap::default(),
        &crate::settings::Settings::default(),
    );
    overlay.tab = SettingsTab::Keybindings;
    let original = overlay.rows[0].chord.clone();
    let ctx = Context::default();
    ctx.data_mut(|d| {
        d.insert_temp(
            capture_id(),
            Capture {
                id: overlay.rows[0].id.clone(),
                ..Default::default()
            },
        );
    });
    ctx.input_mut(|i| {
        i.events.push(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
    });
    update(&ctx, &mut overlay);
    assert_eq!(overlay.rows[0].chord, original);
    assert!(!ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)));
    assert!(ctx.data(|d| d.get_temp::<Capture>(capture_id())).is_none());
}
