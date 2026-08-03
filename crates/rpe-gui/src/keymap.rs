//! Centralized, configurable input bindings for the GUI.
//!
//! GUI code dispatches semantic [`Action`]s and queries semantic [`MouseGesture`]s
//! from this module instead of matching raw `egui::Key`s or modifier flags at
//! call sites. Adding a configurable shortcut or modifier mouse gesture means
//! adding a default binding here and handling the semantic value in the view.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use egui::{InputState, Key, Modifiers};
use rpe_catalog::Flag;

const CONFIG_ENV: &str = "RPE_KEYBINDINGS";
const CONFIG_DIR_ENV: &str = "RPE_CONFIG_DIR";
const CONFIG_FILE: &str = "keybindings.txt";
const BACKUP_EXT: &str = "bak";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InputContext {
    App,
    Develop,
    Crop,
}

impl InputContext {
    pub fn label(self) -> &'static str {
        match self {
            InputContext::App => "App",
            InputContext::Develop => "Develop",
            InputContext::Crop => "Crop",
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self == other || self == InputContext::App || other == InputContext::App
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Undo,
    Redo,
    CropCommit,
    CropCancel,
    CropFlipRatio,
    EnterCropMode,
    ToggleMaskMode,
    NavigatePrevious,
    NavigateNext,
    ZoomIn,
    ZoomOut,
    ToggleZoom,
    ToggleBeforeAfter,
    HoldBefore,
    /// Develop: hold to preview highlight+shadow clipping overlays.
    ClipHold,
    /// Develop: toggle a sticky highlight+shadow clipping overlay.
    ClipToggle,
    Rate(u8),
    Flag(Flag),
    ToggleDebugOverlay,
    OpenImport,
    CheckForUpdates,
    /// Develop: hide the surrounding panels and show only the image.
    ToggleFullscreen,
    /// Library: add every visible photo to the multi-selection.
    SelectAll,
    /// Library: prompt to delete the selected photo(s) (Remove from Catalog /
    /// Delete from Disk).
    DeletePhotos,
    RotateLeft,
    RotateRight,
    MirrorHorizontal,
    MirrorVertical,
    /// Library/Develop: focus the tag editor's add-tag field (#300).
    FocusTagField,
}

impl Action {
    pub fn label(self) -> String {
        match self {
            Action::Undo => "Undo".into(),
            Action::Redo => "Redo".into(),
            Action::CropCommit => "Commit crop".into(),
            Action::CropCancel => "Cancel crop".into(),
            Action::CropFlipRatio => "Flip crop ratio".into(),
            Action::EnterCropMode => "Enter crop mode".into(),
            Action::ToggleMaskMode => "Toggle masking".into(),
            Action::NavigatePrevious => "Previous photo".into(),
            Action::NavigateNext => "Next photo".into(),
            Action::ZoomIn => "Zoom in".into(),
            Action::ZoomOut => "Zoom out".into(),
            Action::ToggleZoom => "Toggle zoom".into(),
            Action::ToggleBeforeAfter => "Toggle before/after".into(),
            Action::HoldBefore => "Hold before / active mask".into(),
            Action::ClipHold => "Hold clipping preview".into(),
            Action::ClipToggle => "Toggle clipping overlay".into(),
            Action::Rate(stars) => format!("Rate {stars}"),
            Action::Flag(Flag::Pick) => "Flag pick".into(),
            Action::Flag(Flag::Reject) => "Flag reject".into(),
            Action::Flag(Flag::Unflagged) => "Clear flag".into(),
            Action::ToggleDebugOverlay => "Toggle debug overlay".into(),
            Action::OpenImport => "Import photos".into(),
            Action::CheckForUpdates => "Check for updates".into(),
            Action::ToggleFullscreen => "Toggle fullscreen".into(),
            Action::SelectAll => "Select all".into(),
            Action::DeletePhotos => "Delete photo(s)".into(),
            Action::RotateLeft => "Rotate left".into(),
            Action::RotateRight => "Rotate right".into(),
            Action::MirrorHorizontal => "Mirror horizontal".into(),
            Action::MirrorVertical => "Mirror vertical".into(),
            Action::FocusTagField => "Focus tag field".into(),
        }
    }

    fn default_context(self) -> InputContext {
        match self {
            Action::Undo
            | Action::Redo
            | Action::ToggleDebugOverlay
            | Action::OpenImport
            | Action::CheckForUpdates
            | Action::SelectAll
            | Action::DeletePhotos
            | Action::RotateLeft
            | Action::RotateRight
            | Action::MirrorHorizontal
            | Action::MirrorVertical
            | Action::FocusTagField => InputContext::App,
            Action::CropCommit | Action::CropCancel | Action::CropFlipRatio => InputContext::Crop,
            Action::EnterCropMode
            | Action::ToggleMaskMode
            | Action::NavigatePrevious
            | Action::NavigateNext
            | Action::ZoomIn
            | Action::ZoomOut
            | Action::ToggleZoom
            | Action::ToggleBeforeAfter
            | Action::HoldBefore
            | Action::ClipHold
            | Action::ClipToggle
            | Action::Rate(_)
            | Action::Flag(_)
            | Action::ToggleFullscreen => InputContext::Develop,
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Undo => f.write_str("undo"),
            Action::Redo => f.write_str("redo"),
            Action::CropCommit => f.write_str("crop-commit"),
            Action::CropCancel => f.write_str("crop-cancel"),
            Action::CropFlipRatio => f.write_str("crop-flip-ratio"),
            Action::EnterCropMode => f.write_str("enter-crop"),
            Action::ToggleMaskMode => f.write_str("toggle-mask"),
            Action::NavigatePrevious => f.write_str("previous-photo"),
            Action::NavigateNext => f.write_str("next-photo"),
            Action::ZoomIn => f.write_str("zoom-in"),
            Action::ZoomOut => f.write_str("zoom-out"),
            Action::ToggleZoom => f.write_str("toggle-zoom"),
            Action::ToggleBeforeAfter => f.write_str("toggle-before-after"),
            Action::HoldBefore => f.write_str("hold-before"),
            Action::ClipHold => f.write_str("clip-hold"),
            Action::ClipToggle => f.write_str("clip-toggle"),
            Action::Rate(stars) => write!(f, "rate-{stars}"),
            Action::Flag(Flag::Pick) => f.write_str("flag-pick"),
            Action::Flag(Flag::Reject) => f.write_str("flag-reject"),
            Action::Flag(Flag::Unflagged) => f.write_str("flag-unflag"),
            Action::ToggleDebugOverlay => f.write_str("toggle-debug-overlay"),
            Action::OpenImport => f.write_str("open-import"),
            Action::CheckForUpdates => f.write_str("check-for-updates"),
            Action::ToggleFullscreen => f.write_str("toggle-fullscreen"),
            Action::SelectAll => f.write_str("select-all"),
            Action::DeletePhotos => f.write_str("delete-photos"),
            Action::RotateLeft => f.write_str("rotate-left"),
            Action::RotateRight => f.write_str("rotate-right"),
            Action::MirrorHorizontal => f.write_str("mirror-horizontal"),
            Action::MirrorVertical => f.write_str("mirror-vertical"),
            Action::FocusTagField => f.write_str("focus-tag-field"),
        }
    }
}

impl FromStr for Action {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "undo" => return Ok(Action::Undo),
            "redo" => return Ok(Action::Redo),
            "crop-commit" => return Ok(Action::CropCommit),
            "crop-cancel" => return Ok(Action::CropCancel),
            "crop-flip-ratio" => return Ok(Action::CropFlipRatio),
            "enter-crop" => return Ok(Action::EnterCropMode),
            "toggle-mask" => return Ok(Action::ToggleMaskMode),
            "previous-photo" => return Ok(Action::NavigatePrevious),
            "next-photo" => return Ok(Action::NavigateNext),
            "zoom-in" => return Ok(Action::ZoomIn),
            "zoom-out" => return Ok(Action::ZoomOut),
            "toggle-zoom" => return Ok(Action::ToggleZoom),
            "toggle-before-after" => return Ok(Action::ToggleBeforeAfter),
            "hold-before" => return Ok(Action::HoldBefore),
            "clip-hold" => return Ok(Action::ClipHold),
            "clip-toggle" => return Ok(Action::ClipToggle),
            "flag-pick" => return Ok(Action::Flag(Flag::Pick)),
            "flag-reject" => return Ok(Action::Flag(Flag::Reject)),
            "flag-unflag" => return Ok(Action::Flag(Flag::Unflagged)),
            "toggle-debug-overlay" => return Ok(Action::ToggleDebugOverlay),
            "open-import" => return Ok(Action::OpenImport),
            "check-for-updates" => return Ok(Action::CheckForUpdates),
            "toggle-fullscreen" => return Ok(Action::ToggleFullscreen),
            "select-all" => return Ok(Action::SelectAll),
            "delete-photos" => return Ok(Action::DeletePhotos),
            "rotate-left" => return Ok(Action::RotateLeft),
            "rotate-right" => return Ok(Action::RotateRight),
            "mirror-horizontal" => return Ok(Action::MirrorHorizontal),
            "mirror-vertical" => return Ok(Action::MirrorVertical),
            "focus-tag-field" => return Ok(Action::FocusTagField),
            _ => {}
        }
        if let Some(stars) = s.strip_prefix("rate-") {
            let stars: u8 = stars.parse().map_err(|_| format!("bad rating: {s:?}"))?;
            if stars <= 5 {
                return Ok(Action::Rate(stars));
            }
            return Err(format!("rating out of range (0-5): {s:?}"));
        }
        Err(format!("unknown action: {s:?}"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseGesture {
    FineAdjust,
    RulerStraighten,
    /// Hold while dragging the Detail panel's Masking slider to preview the
    /// sharpening edge mask (Lightroom's alt-drag overlay).
    SharpenMaskPreview,
    /// Hold while dragging the Basic panel's Whites/Blacks/Exposure sliders to
    /// preview the highlight/shadow clipping overlay.
    ClippingPreview,
}

impl MouseGesture {
    pub fn label(self) -> &'static str {
        match self {
            MouseGesture::FineAdjust => "Fine-adjust drag",
            MouseGesture::RulerStraighten => "Ruler straighten drag",
            MouseGesture::SharpenMaskPreview => "Sharpen mask preview drag",
            MouseGesture::ClippingPreview => "Clipping preview drag",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chord {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl Chord {
    const fn key(key: Key) -> Self {
        Chord {
            modifiers: Modifiers::NONE,
            key,
        }
    }

    const fn command(key: Key) -> Self {
        Chord {
            modifiers: Modifiers::COMMAND,
            key,
        }
    }

    const fn command_shift(key: Key) -> Self {
        Chord {
            modifiers: Modifiers {
                alt: false,
                ctrl: false,
                shift: true,
                mac_cmd: false,
                command: true,
            },
            key,
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_modifiers(f, self.modifiers)?;
        if has_any_modifier(self.modifiers) {
            f.write_str("+")?;
        }
        let key = match self.key {
            Key::Backslash => "\\",
            Key::OpenBracket => "[",
            Key::CloseBracket => "]",
            _ => self.key.name(),
        };
        f.write_str(key)
    }
}

impl FromStr for Chord {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut modifiers = Modifiers::NONE;
        let mut key = None;
        for token in s.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            if apply_modifier_token(&mut modifiers, token) {
                continue;
            }
            if key.is_some() {
                return Err(format!("more than one key in chord: {s:?}"));
            }
            key = Some(if token == "\\" {
                Key::Backslash
            } else {
                Key::from_name(token).ok_or_else(|| format!("unknown key: {token:?}"))?
            });
        }
        let key = key.ok_or_else(|| format!("no key in chord: {s:?}"))?;
        Ok(Chord { modifiers, key })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModifierBinding {
    modifiers: Modifiers,
}

impl ModifierBinding {
    const fn command() -> Self {
        Self {
            modifiers: Modifiers::COMMAND,
        }
    }

    const fn shift() -> Self {
        Self {
            modifiers: Modifiers::SHIFT,
        }
    }

    const fn alt() -> Self {
        Self {
            modifiers: Modifiers::ALT,
        }
    }

    fn active(self, actual: Modifiers) -> bool {
        (!self.modifiers.command || actual.command)
            && (!self.modifiers.alt || actual.alt)
            && (!self.modifiers.shift || actual.shift)
    }
}

impl fmt::Display for ModifierBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_modifiers(f, self.modifiers)
    }
}

impl FromStr for ModifierBinding {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut modifiers = Modifiers::NONE;
        let mut saw = false;
        for token in s.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            if !apply_modifier_token(&mut modifiers, token) {
                return Err(format!("unknown modifier: {token:?}"));
            }
            saw = true;
        }
        if !saw {
            return Err(format!("no modifier in binding: {s:?}"));
        }
        Ok(Self { modifiers })
    }
}

fn has_any_modifier(m: Modifiers) -> bool {
    m.command || m.alt || m.shift
}

fn command_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

fn write_modifiers(f: &mut fmt::Formatter<'_>, m: Modifiers) -> fmt::Result {
    let mut wrote = false;
    if m.command {
        f.write_str(command_label())?;
        wrote = true;
    }
    if m.alt {
        if wrote {
            f.write_str("+")?;
        }
        f.write_str("Alt")?;
        wrote = true;
    }
    if m.shift {
        if wrote {
            f.write_str("+")?;
        }
        f.write_str("Shift")?;
    }
    Ok(())
}

fn apply_modifier_token(modifiers: &mut Modifiers, token: &str) -> bool {
    match token.to_ascii_lowercase().as_str() {
        "cmd" | "command" | "ctrl" | "control" => modifiers.command = true,
        "shift" => modifiers.shift = true,
        "alt" | "option" | "opt" => modifiers.alt = true,
        _ => return false,
    }
    true
}

fn is_cleared_binding(binding: &str) -> bool {
    let binding = binding.trim();
    binding.is_empty() || binding.eq_ignore_ascii_case("none")
}

#[derive(Clone, Copy)]
pub struct KeyBindingDef {
    pub id: &'static str,
    pub context: InputContext,
    pub action: Action,
    default: Option<Chord>,
}

#[derive(Clone, Copy)]
pub struct GestureBindingDef {
    pub id: &'static str,
    pub context: InputContext,
    pub gesture: MouseGesture,
    default: ModifierBinding,
}

const DEFAULT_KEY_BINDINGS: &[KeyBindingDef] = &[
    KeyBindingDef {
        id: "app.undo",
        context: InputContext::App,
        action: Action::Undo,
        default: Some(Chord::command(Key::Z)),
    },
    KeyBindingDef {
        id: "app.redo",
        context: InputContext::App,
        action: Action::Redo,
        default: Some(Chord::command_shift(Key::Z)),
    },
    KeyBindingDef {
        id: "app.redo-alt",
        context: InputContext::App,
        action: Action::Redo,
        default: Some(Chord::command(Key::Y)),
    },
    KeyBindingDef {
        id: "app.toggle-debug-overlay",
        context: InputContext::App,
        action: Action::ToggleDebugOverlay,
        default: Some(Chord::command_shift(Key::D)),
    },
    KeyBindingDef {
        id: "app.open-import",
        context: InputContext::App,
        action: Action::OpenImport,
        default: Some(Chord::command_shift(Key::I)),
    },
    KeyBindingDef {
        id: "app.select-all",
        context: InputContext::App,
        action: Action::SelectAll,
        default: Some(Chord::command(Key::A)),
    },
    KeyBindingDef {
        id: "app.check-for-updates",
        context: InputContext::App,
        action: Action::CheckForUpdates,
        default: Some(Chord::command_shift(Key::K)),
    },
    KeyBindingDef {
        id: "app.delete-photos",
        context: InputContext::App,
        action: Action::DeletePhotos,
        default: Some(Chord::key(Key::Delete)),
    },
    KeyBindingDef {
        id: "app.delete-photos-alt",
        context: InputContext::App,
        action: Action::DeletePhotos,
        default: Some(Chord::key(Key::Backspace)),
    },
    KeyBindingDef {
        id: "app.focus-tag-field",
        context: InputContext::App,
        action: Action::FocusTagField,
        default: Some(Chord::key(Key::T)),
    },
    KeyBindingDef {
        id: "develop.toggle-fullscreen",
        context: InputContext::Develop,
        action: Action::ToggleFullscreen,
        default: Some(Chord::key(Key::F)),
    },
    KeyBindingDef {
        id: "app.rotate-left",
        context: InputContext::App,
        action: Action::RotateLeft,
        default: Some(Chord::command(Key::OpenBracket)),
    },
    KeyBindingDef {
        id: "app.rotate-right",
        context: InputContext::App,
        action: Action::RotateRight,
        default: Some(Chord::command(Key::CloseBracket)),
    },
    KeyBindingDef {
        id: "app.mirror-horizontal",
        context: InputContext::App,
        action: Action::MirrorHorizontal,
        default: Some(Chord::command_shift(Key::H)),
    },
    KeyBindingDef {
        id: "app.mirror-vertical",
        context: InputContext::App,
        action: Action::MirrorVertical,
        // Not Ctrl/Cmd+Shift+V: eframe's winit layer intercepts any Cmd+V chord
        // as a Paste command (egui_winit `is_paste_command` ignores Shift) and
        // never emits the Key::V press, so the shortcut can't reach us. U keeps
        // it paired with mirror-horizontal's Ctrl/Cmd+Shift+H.
        default: Some(Chord::command_shift(Key::U)),
    },
    KeyBindingDef {
        id: "develop.rate-0",
        context: InputContext::Develop,
        action: Action::Rate(0),
        default: Some(Chord::key(Key::Num0)),
    },
    KeyBindingDef {
        id: "develop.rate-1",
        context: InputContext::Develop,
        action: Action::Rate(1),
        default: Some(Chord::key(Key::Num1)),
    },
    KeyBindingDef {
        id: "develop.rate-2",
        context: InputContext::Develop,
        action: Action::Rate(2),
        default: Some(Chord::key(Key::Num2)),
    },
    KeyBindingDef {
        id: "develop.rate-3",
        context: InputContext::Develop,
        action: Action::Rate(3),
        default: Some(Chord::key(Key::Num3)),
    },
    KeyBindingDef {
        id: "develop.rate-4",
        context: InputContext::Develop,
        action: Action::Rate(4),
        default: Some(Chord::key(Key::Num4)),
    },
    KeyBindingDef {
        id: "develop.rate-5",
        context: InputContext::Develop,
        action: Action::Rate(5),
        default: Some(Chord::key(Key::Num5)),
    },
    KeyBindingDef {
        id: "develop.flag-pick",
        context: InputContext::Develop,
        action: Action::Flag(Flag::Pick),
        default: Some(Chord::key(Key::P)),
    },
    KeyBindingDef {
        id: "develop.flag-reject",
        context: InputContext::Develop,
        action: Action::Flag(Flag::Reject),
        default: Some(Chord::key(Key::X)),
    },
    KeyBindingDef {
        id: "develop.flag-unflag",
        context: InputContext::Develop,
        action: Action::Flag(Flag::Unflagged),
        default: Some(Chord::key(Key::U)),
    },
    KeyBindingDef {
        id: "develop.enter-crop",
        context: InputContext::Develop,
        action: Action::EnterCropMode,
        default: Some(Chord::key(Key::R)),
    },
    KeyBindingDef {
        id: "develop.toggle-mask",
        context: InputContext::Develop,
        action: Action::ToggleMaskMode,
        default: Some(Chord::key(Key::M)),
    },
    KeyBindingDef {
        id: "develop.previous-photo",
        context: InputContext::Develop,
        action: Action::NavigatePrevious,
        default: Some(Chord::key(Key::ArrowLeft)),
    },
    KeyBindingDef {
        id: "develop.next-photo",
        context: InputContext::Develop,
        action: Action::NavigateNext,
        default: Some(Chord::key(Key::ArrowRight)),
    },
    KeyBindingDef {
        id: "develop.zoom-in",
        context: InputContext::Develop,
        action: Action::ZoomIn,
        default: Some(Chord::command(Key::Equals)),
    },
    KeyBindingDef {
        id: "develop.zoom-in-alt",
        context: InputContext::Develop,
        action: Action::ZoomIn,
        default: Some(Chord::command_shift(Key::Plus)),
    },
    KeyBindingDef {
        id: "develop.zoom-out",
        context: InputContext::Develop,
        action: Action::ZoomOut,
        default: Some(Chord::command(Key::Minus)),
    },
    KeyBindingDef {
        id: "develop.toggle-zoom",
        context: InputContext::Develop,
        action: Action::ToggleZoom,
        default: Some(Chord::key(Key::Space)),
    },
    KeyBindingDef {
        id: "develop.toggle-before-after",
        context: InputContext::Develop,
        action: Action::ToggleBeforeAfter,
        default: None,
    },
    KeyBindingDef {
        id: "develop.hold-before",
        context: InputContext::Develop,
        action: Action::HoldBefore,
        default: Some(Chord::key(Key::Backslash)),
    },
    KeyBindingDef {
        id: "develop.clip-hold",
        context: InputContext::Develop,
        action: Action::ClipHold,
        default: Some(Chord::key(Key::J)),
    },
    KeyBindingDef {
        id: "develop.clip-toggle",
        context: InputContext::Develop,
        action: Action::ClipToggle,
        default: None,
    },
    KeyBindingDef {
        id: "crop.commit",
        context: InputContext::Crop,
        action: Action::CropCommit,
        default: Some(Chord::key(Key::Enter)),
    },
    KeyBindingDef {
        id: "crop.commit-alt",
        context: InputContext::Crop,
        action: Action::CropCommit,
        default: Some(Chord::key(Key::R)),
    },
    KeyBindingDef {
        id: "crop.cancel",
        context: InputContext::Crop,
        action: Action::CropCancel,
        default: Some(Chord::key(Key::Escape)),
    },
    KeyBindingDef {
        id: "crop.flip-ratio",
        context: InputContext::Crop,
        action: Action::CropFlipRatio,
        default: Some(Chord::key(Key::X)),
    },
    KeyBindingDef {
        id: "crop.zoom-in",
        context: InputContext::Crop,
        action: Action::ZoomIn,
        default: Some(Chord::command(Key::Equals)),
    },
    KeyBindingDef {
        id: "crop.zoom-in-alt",
        context: InputContext::Crop,
        action: Action::ZoomIn,
        default: Some(Chord::command_shift(Key::Plus)),
    },
    KeyBindingDef {
        id: "crop.zoom-out",
        context: InputContext::Crop,
        action: Action::ZoomOut,
        default: Some(Chord::command(Key::Minus)),
    },
    KeyBindingDef {
        id: "crop.toggle-zoom",
        context: InputContext::Crop,
        action: Action::ToggleZoom,
        default: Some(Chord::key(Key::Space)),
    },
];

const DEFAULT_GESTURE_BINDINGS: &[GestureBindingDef] = &[
    GestureBindingDef {
        id: "develop.fine-adjust",
        context: InputContext::Develop,
        gesture: MouseGesture::FineAdjust,
        default: ModifierBinding::shift(),
    },
    GestureBindingDef {
        id: "crop.ruler-straighten",
        context: InputContext::Crop,
        gesture: MouseGesture::RulerStraighten,
        default: ModifierBinding::command(),
    },
    GestureBindingDef {
        id: "develop.sharpen-mask-preview",
        context: InputContext::Develop,
        gesture: MouseGesture::SharpenMaskPreview,
        default: ModifierBinding::alt(),
    },
    GestureBindingDef {
        id: "develop.clipping-preview",
        context: InputContext::Develop,
        gesture: MouseGesture::ClippingPreview,
        default: ModifierBinding::alt(),
    },
];

#[derive(Clone, Debug)]
pub struct KeybindingEntry {
    pub id: &'static str,
    pub context: InputContext,
    pub label: String,
    pub binding: Option<String>,
    pub default_binding: String,
    pub is_alternate: bool,
}

#[derive(Clone, Debug)]
pub struct Keymap {
    chords: Vec<Option<Chord>>,
    gesture_modifiers: Vec<Option<ModifierBinding>>,
}

pub struct LoadReport {
    pub keymap: Keymap,
    pub warning: Option<String>,
}

impl Default for Keymap {
    fn default() -> Self {
        Keymap {
            chords: DEFAULT_KEY_BINDINGS.iter().map(|d| d.default).collect(),
            gesture_modifiers: DEFAULT_GESTURE_BINDINGS
                .iter()
                .map(|d| Some(d.default))
                .collect(),
        }
    }
}

impl Keymap {
    pub fn load() -> Self {
        Self::load_report().keymap
    }

    pub fn load_report() -> LoadReport {
        let Some(path) = config_path() else {
            return LoadReport {
                keymap: Self::default(),
                warning: Some("No config directory is available; using default keybindings".into()),
            };
        };

        match load_from_path(&path) {
            Ok(None) => LoadReport {
                keymap: Self::default(),
                warning: None,
            },
            Ok(Some(keymap)) => LoadReport {
                keymap,
                warning: None,
            },
            Err(primary) => {
                let backup = backup_path(&path);
                match load_from_path(&backup) {
                    Ok(Some(keymap)) => LoadReport {
                        keymap,
                        warning: Some(format!(
                            "Keybindings config is invalid ({primary}); recovered from {}",
                            backup.display()
                        )),
                    },
                    _ => LoadReport {
                        keymap: Self::default(),
                        warning: Some(format!(
                            "Keybindings config is invalid ({primary}); using defaults"
                        )),
                    },
                }
            }
        }
    }

    pub fn from_config(text: &str) -> Result<Self, String> {
        let mut map = Self::default();
        let mut seen_ids = HashSet::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (id, binding) = line
                .split_once('=')
                .ok_or_else(|| format!("line {}: expected `binding-id = binding`", n + 1))?;
            let id = normalize_binding_id(id.trim())?;
            if !seen_ids.insert(id.name()) {
                return Err(format!(
                    "line {}: duplicate binding id {:?}",
                    n + 1,
                    id.name()
                ));
            }
            map.rebind(id, binding.trim())
                .map_err(|e| format!("line {}: {e}", n + 1))?;
        }
        map.validate()?;
        Ok(map)
    }

    pub fn from_entries(entries: &[(String, String)]) -> Result<Self, String> {
        let mut map = Self::default();
        for (id, binding) in entries {
            let id = normalize_binding_id(id.trim())?;
            map.rebind(id, binding.trim())
                .map_err(|e| format!("{}: {e}", id.name()))?;
        }
        map.validate()?;
        Ok(map)
    }

    pub fn to_config(&self) -> String {
        let mut out = String::from(
            "# RawPhotoEditor keybindings and mouse modifiers (binding-id = binding)\n",
        );
        out.push_str(
            "# Edit from File > Settings > Keybindings, or by hand while the app is closed.\n",
        );
        for entry in self.entries() {
            let binding = entry.binding.as_deref().unwrap_or("None");
            out.push_str(&format!("{} = {}\n", entry.id, binding));
        }
        out
    }

    pub fn entries(&self) -> Vec<KeybindingEntry> {
        let mut entries: Vec<_> = DEFAULT_KEY_BINDINGS
            .iter()
            .zip(self.chords.iter().copied())
            .map(|(def, chord)| KeybindingEntry {
                id: def.id,
                context: def.context,
                label: def.action.label(),
                binding: chord.map(|chord| chord.to_string()),
                default_binding: def
                    .default
                    .map(|chord| chord.to_string())
                    .unwrap_or_else(|| "None".into()),
                is_alternate: def.id.ends_with("-alt"),
            })
            .collect();
        entries.extend(
            DEFAULT_GESTURE_BINDINGS
                .iter()
                .zip(self.gesture_modifiers.iter().copied())
                .map(|(def, binding)| KeybindingEntry {
                    id: def.id,
                    context: def.context,
                    label: def.gesture.label().into(),
                    binding: binding.map(|binding| binding.to_string()),
                    default_binding: def.default.to_string(),
                    is_alternate: false,
                }),
        );
        entries
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = config_path().ok_or_else(|| "No config directory is available".to_string())?;
        self.save_to_path(&path)?;
        Ok(path)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        write_replaceable(path, &self.to_config())
    }

    pub fn actions(&self, context: InputContext, input: &InputState) -> Vec<Action> {
        self.actions_for(context, input.modifiers, |k| input.key_pressed(k))
    }

    pub fn action_active(&self, context: InputContext, input: &InputState, action: Action) -> bool {
        DEFAULT_KEY_BINDINGS
            .iter()
            .zip(&self.chords)
            .filter(|(def, _)| def.action == action)
            .any(|(def, chord)| {
                (def.context == InputContext::App || def.context == context)
                    && chord.is_some_and(|chord| {
                        input.modifiers.matches_exact(chord.modifiers) && input.key_down(chord.key)
                    })
            })
    }

    pub fn gesture_active(&self, gesture: MouseGesture, modifiers: Modifiers) -> bool {
        DEFAULT_GESTURE_BINDINGS
            .iter()
            .zip(&self.gesture_modifiers)
            .find(|(def, _)| def.gesture == gesture)
            .and_then(|(_, binding)| *binding)
            .is_some_and(|binding| binding.active(modifiers))
    }

    fn actions_for(
        &self,
        context: InputContext,
        modifiers: Modifiers,
        key_pressed: impl Fn(Key) -> bool,
    ) -> Vec<Action> {
        DEFAULT_KEY_BINDINGS
            .iter()
            .zip(&self.chords)
            .filter(|(def, chord)| {
                (def.context == InputContext::App || def.context == context)
                    && chord.is_some_and(|chord| {
                        modifiers.matches_exact(chord.modifiers) && key_pressed(chord.key)
                    })
            })
            .map(|(def, _)| def.action)
            .collect()
    }

    fn rebind(&mut self, id: BindingId, binding: &str) -> Result<(), String> {
        match id {
            BindingId::Key(idx) => {
                self.chords[idx] = if is_cleared_binding(binding) {
                    None
                } else {
                    Some(binding.parse::<Chord>()?)
                };
            }
            BindingId::Gesture(idx) => {
                self.gesture_modifiers[idx] = if is_cleared_binding(binding) {
                    None
                } else {
                    Some(binding.parse::<ModifierBinding>()?)
                };
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), String> {
        for (i, a) in DEFAULT_KEY_BINDINGS.iter().enumerate() {
            for (j, b) in DEFAULT_KEY_BINDINGS.iter().enumerate().skip(i + 1) {
                if let (Some(left), Some(right)) = (self.chords[i], self.chords[j]) {
                    if left == right && a.context.overlaps(b.context) {
                        return Err(format!(
                            "{} and {} both use {} in overlapping contexts",
                            a.id, b.id, left
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum BindingId {
    Key(usize),
    Gesture(usize),
}

impl BindingId {
    fn name(self) -> &'static str {
        match self {
            BindingId::Key(idx) => DEFAULT_KEY_BINDINGS[idx].id,
            BindingId::Gesture(idx) => DEFAULT_GESTURE_BINDINGS[idx].id,
        }
    }
}

fn normalize_binding_id(raw: &str) -> Result<BindingId, String> {
    if let Some(idx) = DEFAULT_KEY_BINDINGS.iter().position(|def| def.id == raw) {
        return Ok(BindingId::Key(idx));
    }
    if let Some(idx) = DEFAULT_GESTURE_BINDINGS
        .iter()
        .position(|def| def.id == raw)
    {
        return Ok(BindingId::Gesture(idx));
    }

    // Backward compatibility with the original PR's `action = chord` file.
    let action: Action = raw.parse()?;
    let context = action.default_context();
    DEFAULT_KEY_BINDINGS
        .iter()
        .position(|def| def.context == context && def.action == action)
        .map(BindingId::Key)
        .ok_or_else(|| format!("unknown binding id: {raw:?}"))
}

fn load_from_path(path: &Path) -> Result<Option<Keymap>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Keymap::from_config(&text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(CONFIG_ENV) {
        return Some(PathBuf::from(path));
    }

    let dir = if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV) {
        PathBuf::from(dir)
    } else {
        default_config_dir()?
    };
    Some(dir.join(CONFIG_FILE))
}

fn default_config_dir() -> Option<PathBuf> {
    crate::app_paths::config_dir()
}

fn backup_path(path: &Path) -> PathBuf {
    let mut backup = path.to_path_buf();
    backup.set_extension(BACKUP_EXT);
    backup
}

fn write_replaceable(path: &Path, text: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;

    let tmp = path.with_extension("tmp");
    let backup = backup_path(path);
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    if let Ok(file) = std::fs::File::open(&tmp) {
        let _ = file.sync_all();
    }

    if path.exists() {
        let _ = std::fs::copy(path, &backup).map_err(|e| format!("{}: {e}", backup.display()))?;
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("{} -> {}: {e}", tmp.display(), path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            km.actions_for(InputContext::Crop, Modifiers::NONE, |k| k == Key::Space),
            [Action::ToggleZoom]
        );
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
        let path = tmp.path().join(CONFIG_FILE);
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
        let path = tmp.path().join(CONFIG_FILE);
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
}
