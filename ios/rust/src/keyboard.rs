//! Shared desktop shortcut registry, restricted to iPad's implemented commands.
#[allow(dead_code)]
#[path = "../../../crates/rpe-gui/src/keymap.rs"]
mod keymap;
pub(crate) use keymap::{Action, InputContext, KeybindingEntry};
use keymap::{Chord, Keymap};

use egui::{Event, Key, Modifiers};
use std::{collections::HashMap, ffi::CStr, path::Path};

pub(crate) struct Bindings(Keymap);

fn supported(context: InputContext, action: Action) -> bool {
    use Action::*;
    match context {
        InputContext::App => matches!(action, Undo | Redo),
        InputContext::Develop => matches!(
            action,
            EnterCropMode
                | NavigateNext
                | NavigatePrevious
                | ZoomIn
                | ZoomOut
                | ToggleZoom
                | BrushSmaller
                | BrushLarger
                | Rate(_)
                | Flag(_)
                | Label(_)
        ),
        InputContext::Crop => matches!(
            action,
            CropCommit | CropCancel | CropFlipRatio | ZoomIn | ZoomOut | ToggleZoom
        ),
    }
}

impl Default for Bindings {
    fn default() -> Self {
        Self::from_rows(&[]).expect("shared iPad defaults")
    }
}

impl Bindings {
    pub fn rows(&self) -> Vec<KeybindingEntry> {
        self.0.keyboard_entries(supported)
    }

    pub fn from_rows(rows: &[(String, String)]) -> Result<Self, String> {
        let defaults = Keymap::default();
        let supported_rows: HashMap<_, _> = defaults
            .keyboard_entries(supported)
            .into_iter()
            .map(|entry| (entry.id, entry))
            .collect();
        // Unavailable commands cannot compete with the keys that actually run.
        let mut entries: Vec<_> = defaults
            .entries()
            .into_iter()
            .filter(|entry| !supported_rows.contains_key(entry.id))
            .map(|entry| (entry.id.to_owned(), "None".into()))
            .collect();
        for (id, binding) in rows {
            if let Some(row) = supported_rows.get(id.as_str()) {
                if id == "crop.cancel" && binding != "Escape" {
                    return Err("Escape dismisses crop.".into());
                }
                if !binding.is_empty() && binding != "None" && id != "crop.cancel" {
                    let chord = binding.parse::<Chord>()?;
                    if capture_binding(row, chord.key, chord.modifiers).as_deref() != Some(binding)
                    {
                        return Err(format!("{} is unavailable.", binding));
                    }
                }
                entries.push((id.clone(), binding.clone()));
            }
        }
        Keymap::from_entries(&entries).map(Self)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut rows: Vec<(String, String)> =
                    serde_json::from_str(&text).map_err(|error| error.to_string())?;
                let saved: std::collections::HashSet<_> =
                    rows.iter().map(|(id, _)| id.clone()).collect();
                if saved.len() != rows.len() {
                    return Err("Duplicate saved shortcut.".into());
                }
                // iPad can gain a desktop command after these preferences were
                // saved. A newly exposed default yields to the user's assignment.
                let missing: Vec<_> = Self::default()
                    .rows()
                    .into_iter()
                    .filter(|row| !saved.contains(row.id))
                    .collect();
                let start = rows.len();
                rows.extend(missing.iter().map(|row| {
                    let binding = if row.id == "crop.cancel" {
                        "Escape"
                    } else {
                        ""
                    };
                    (row.id.to_owned(), binding.into())
                }));
                let mut map = Self::from_rows(&rows)?;
                for (index, row) in missing.into_iter().enumerate() {
                    let Some(binding) = row.binding else { continue };
                    let slot = start + index;
                    let previous = std::mem::replace(&mut rows[slot].1, binding);
                    match Self::from_rows(&rows) {
                        Ok(next) => map = next,
                        Err(_) => rows[slot].1 = previous,
                    }
                }
                Ok(map)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        use std::io::Write;
        let rows: Vec<_> = self
            .rows()
            .into_iter()
            .map(|row| (row.id, row.binding.unwrap_or_default()))
            .collect();
        let parent = path.parent().ok_or("Settings storage is unavailable.")?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
        let text = serde_json::to_vec(&rows).map_err(|err| err.to_string())?;
        file.write_all(&text).map_err(|err| err.to_string())?;
        file.as_file().sync_all().map_err(|err| err.to_string())?;
        file.persist(path).map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn action(&self, context: InputContext, key: Key, modifiers: Modifiers) -> Option<Action> {
        let (key, modifiers) = canonical_chord(key, modifiers)?;
        self.0
            .actions_for(context, modifiers, |candidate| candidate == key)
            .into_iter()
            .next()
    }
}

// Native commands use this same list. Exclude iPadOS window management and
// standard clipboard shortcuts; plain text goes through Winit.
const COMMAND_INPUTS: &CStr = c"abdefgijkloprstuyz0123456789[]";

#[cfg(target_os = "ios")]
#[no_mangle]
extern "C" fn spiteroom_shortcut_command_inputs() -> *const std::ffi::c_char {
    COMMAND_INPUTS.as_ptr()
}

fn canonical_chord(mut key: Key, mut mods: Modifiers) -> Option<(Key, Modifiers)> {
    if mods.ctrl || mods.alt || (mods.shift && !mods.command) {
        return None;
    }
    if mods.command && (key == Key::Plus || (key == Key::Equals && mods.shift)) {
        // UIKit may report either + or Shift+Equals for the same chord.
        key = Key::Plus;
        mods.shift = false;
    }
    mods.mac_cmd = false;
    Some((key, mods))
}

fn command_key(key: Key) -> bool {
    let name = key.symbol_or_name().to_ascii_lowercase();
    matches!(key, Key::Minus | Key::Plus | Key::Equals)
        || (name.chars().count() == 1 && COMMAND_INPUTS.to_str().unwrap().contains(&name))
}

/// Raw input is routed before egui begins the next UI pass. Popup memory
/// tracks the open menu at that point, unlike the current-pass popup list.
pub(crate) fn popup_or_modal_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_any_open(ctx)
        || ctx.any_popup_open()
        || ctx.memory(|memory| memory.top_modal_layer().is_some())
}

pub(crate) fn metadata_row(row: &KeybindingEntry) -> bool {
    row.id.starts_with("develop.rate-")
        || row.id.starts_with("develop.flag-")
        || row.id.starts_with("develop.label-")
}

pub(crate) fn capture_binding(row: &KeybindingEntry, key: Key, mods: Modifiers) -> Option<String> {
    let (key, mods) = canonical_chord(key, mods)?;
    if mods.command {
        if !command_key(key) {
            return None;
        }
    } else {
        let widget_key = matches!(
            key,
            Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::Enter
                | Key::Space
        );
        // Metadata and app history can act in focused Gallery and Review
        // controls. Their widget navigation and activation keys are reserved.
        if widget_key && (row.context == InputContext::App || metadata_row(row)) {
            return None;
        }
        if !widget_key
            && !matches!(key, Key::Minus | Key::Quote)
            && !(key.symbol_or_name().chars().count() == 1 && key.symbol_or_name().is_ascii())
        {
            return None;
        }
    }
    Some(
        Chord {
            key,
            modifiers: mods,
        }
        .to_string(),
    )
}

pub(crate) fn pressed(event: &Event) -> Option<(Key, Modifiers, bool)> {
    match event {
        Event::Key {
            key,
            modifiers,
            repeat,
            pressed: true,
            ..
        } => Some((*key, *modifiers, *repeat)),
        Event::Text(text) if text.chars().count() == 1 => {
            Key::from_name(text).map(|key| (key, Modifiers::NONE, false))
        }
        _ => None,
    }
}

/// Route semantic presses once, even when winit reports both a key and text.
/// A pointer press or traversal key can move focus during the same frame.
pub(crate) fn take_actions(
    events: &mut Vec<Event>,
    map: &Bindings,
    context: InputContext,
    allowed: bool,
    mut handle: impl FnMut(Action, bool) -> bool,
) {
    let mut allowed = allowed;
    let mut seen = std::collections::HashMap::new();
    events.retain(|event| match event {
        Event::PointerButton { pressed: true, .. }
        | Event::Key {
            key: Key::Tab,
            pressed: true,
            ..
        } => {
            allowed = false;
            true
        }
        Event::Key {
            key,
            pressed: false,
            ..
        } => !seen.remove(key).unwrap_or(false),
        Event::Text(text) if text.chars().count() == 1 => {
            if let Some(consumed) = Key::from_name(text).and_then(|key| seen.get(&key)) {
                return !consumed;
            }
            !allowed
                || pressed(event).and_then(|(key, modifiers, repeat)| {
                    map.action(context, key, modifiers)
                        .map(|action| handle(action, repeat))
                }) != Some(true)
        }
        Event::Key {
            key,
            pressed: true,
            modifiers,
            repeat,
            ..
        } => {
            let handled = allowed
                && map
                    .action(context, *key, *modifiers)
                    .is_some_and(|action| handle(action, *repeat));
            seen.insert(*key, handled);
            if *key == Key::Escape {
                allowed = false;
            }
            !handled
        }
        _ => true,
    });
}

#[cfg(test)]
#[path = "keyboard_tests.rs"]
mod tests;
