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
use rpe_catalog::{ColorLabel, Flag};

const CONFIG_ENV: &str = "RPE_KEYBINDINGS";
const CONFIG_DIR_ENV: &str = "RPE_CONFIG_DIR";
const CONFIG_FILE: &str = "keybindings.txt";
const BACKUP_EXT: &str = "bak";
/// Schema number written into every saved config, and the highest one this
/// build understands. **Bump it whenever a default binding is added on a key
/// that was previously free**, and list the new ids in [`BINDINGS_SINCE`].
///
/// A file's schema tells load which defaults the user has actually seen, so a
/// default shipped after they saved can yield to their own binding instead of
/// invalidating the whole file (#420).
const CONFIG_SCHEMA: u32 = 6;

/// Key binding ids that were given a *default key* after a given schema,
/// newest first. A file at schema `n` has never shown the user any id listed
/// under a schema `> n`, so those defaults can yield to what it already binds.
///
/// Only ids added after schema 1 appear here; everything else predates the
/// marker and counts as seen by every file. Ids that ship unbound never
/// contend for a key, so they do not belong here — `develop.label-purple` and
/// `develop.label-none` arrived with these but have no default.
const BINDINGS_SINCE: &[(u32, &[&str])] = &[
    (6, &["app.back", "app.forward"]),
    (5, &["develop.finish-mask"]),
    (4, &["app.copy-edits", "app.paste-edits"]),
    (
        3,
        &[
            "app.interface-larger",
            "app.interface-larger-alt",
            "app.interface-smaller",
        ],
    ),
    (
        2,
        &[
            "develop.label-red",
            "develop.label-yellow",
            "develop.label-green",
            "develop.label-blue",
        ],
    ),
];

const SCHEMA_KEY: &str = "schema";
const CROP_TOGGLE_ZOOM_ID: &str = "crop.toggle-zoom";
const CROP_PAN_DRAG_ID: &str = "crop.pan-drag";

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
    FinishMask,
    NavigatePrevious,
    NavigateNext,
    Back,
    Forward,
    InterfaceLarger,
    InterfaceSmaller,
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
    /// Develop: set the color label, or clear it when the photo already has
    /// this one (#411). Orthogonal to [`Action::Rate`] — labels and stars are
    /// independent fields, so neither keystroke disturbs the other.
    Label(ColorLabel),
    ToggleDebugOverlay,
    OpenImport,
    CheckForUpdates,
    /// Open the Send Feedback window.
    SendFeedback,
    /// Develop: hide the surrounding panels and show only the image.
    ToggleFullscreen,
    /// Library: add every visible photo to the multi-selection.
    CopyEdits,
    PasteEdits,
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
    /// Crop: hold while dragging to pan the view instead of moving the crop
    /// rect, which owns the whole crop interior (#417). Queried as a held key
    /// via [`Keymap::action_active`], not dispatched as a press.
    PanDrag,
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
            Action::FinishMask => "Finish masking".into(),
            Action::NavigatePrevious => "Previous photo".into(),
            Action::NavigateNext => "Next photo".into(),
            Action::Back => "Go back".into(),
            Action::Forward => "Go forward".into(),
            Action::InterfaceLarger => "Increase interface size".into(),
            Action::InterfaceSmaller => "Decrease interface size".into(),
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
            Action::Label(ColorLabel::None) => "Clear label".into(),
            Action::Label(label) => format!("Label {}", label.as_str()),
            Action::ToggleDebugOverlay => "Toggle debug overlay".into(),
            Action::OpenImport => "Import photos".into(),
            Action::CheckForUpdates => "Check for updates".into(),
            Action::SendFeedback => "Send feedback".into(),
            Action::ToggleFullscreen => "Toggle fullscreen".into(),
            Action::CopyEdits => "Copy edits".into(),
            Action::PasteEdits => "Paste edits".into(),
            Action::SelectAll => "Select all".into(),
            Action::DeletePhotos => "Delete photo(s)".into(),
            Action::RotateLeft => "Rotate left".into(),
            Action::RotateRight => "Rotate right".into(),
            Action::MirrorHorizontal => "Mirror horizontal".into(),
            Action::MirrorVertical => "Mirror vertical".into(),
            Action::FocusTagField => "Focus tag field".into(),
            Action::PanDrag => "Hold to pan drag".into(),
        }
    }

    pub(crate) fn default_context(self) -> InputContext {
        match self {
            Action::Undo
            | Action::Redo
            | Action::InterfaceLarger
            | Action::InterfaceSmaller
            | Action::ToggleDebugOverlay
            | Action::OpenImport
            | Action::CheckForUpdates
            | Action::SendFeedback
            | Action::CopyEdits
            | Action::PasteEdits
            | Action::SelectAll
            | Action::DeletePhotos
            | Action::RotateLeft
            | Action::RotateRight
            | Action::MirrorHorizontal
            | Action::MirrorVertical
            | Action::FocusTagField
            | Action::Back
            | Action::Forward => InputContext::App,
            Action::CropCommit | Action::CropCancel | Action::CropFlipRatio | Action::PanDrag => {
                InputContext::Crop
            }
            Action::EnterCropMode
            | Action::FinishMask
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
            | Action::Label(_)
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
            Action::FinishMask => f.write_str("finish-mask"),
            Action::ToggleMaskMode => f.write_str("toggle-mask"),
            Action::NavigatePrevious => f.write_str("previous-photo"),
            Action::NavigateNext => f.write_str("next-photo"),
            Action::Back => f.write_str("back"),
            Action::Forward => f.write_str("forward"),
            Action::InterfaceLarger => f.write_str("interface-larger"),
            Action::InterfaceSmaller => f.write_str("interface-smaller"),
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
            // Spelled from the model so the config vocabulary cannot drift from
            // `ColorLabel`; `FromStr` parses it back with `ColorLabel::parse`.
            Action::Label(label) => write!(f, "label-{}", label.as_str()),
            Action::ToggleDebugOverlay => f.write_str("toggle-debug-overlay"),
            Action::OpenImport => f.write_str("open-import"),
            Action::CheckForUpdates => f.write_str("check-for-updates"),
            Action::SendFeedback => f.write_str("send-feedback"),
            Action::ToggleFullscreen => f.write_str("toggle-fullscreen"),
            Action::CopyEdits => f.write_str("copy-edits"),
            Action::PasteEdits => f.write_str("paste-edits"),
            Action::SelectAll => f.write_str("select-all"),
            Action::DeletePhotos => f.write_str("delete-photos"),
            Action::RotateLeft => f.write_str("rotate-left"),
            Action::RotateRight => f.write_str("rotate-right"),
            Action::MirrorHorizontal => f.write_str("mirror-horizontal"),
            Action::MirrorVertical => f.write_str("mirror-vertical"),
            Action::FocusTagField => f.write_str("focus-tag-field"),
            Action::PanDrag => f.write_str("pan-drag"),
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
            "finish-mask" => return Ok(Action::FinishMask),
            "toggle-mask" => return Ok(Action::ToggleMaskMode),
            "previous-photo" => return Ok(Action::NavigatePrevious),
            "next-photo" => return Ok(Action::NavigateNext),
            "back" => return Ok(Action::Back),
            "forward" => return Ok(Action::Forward),
            "interface-larger" => return Ok(Action::InterfaceLarger),
            "interface-smaller" => return Ok(Action::InterfaceSmaller),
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
            "send-feedback" => return Ok(Action::SendFeedback),
            "toggle-fullscreen" => return Ok(Action::ToggleFullscreen),
            "copy-edits" => return Ok(Action::CopyEdits),
            "paste-edits" => return Ok(Action::PasteEdits),
            "select-all" => return Ok(Action::SelectAll),
            "delete-photos" => return Ok(Action::DeletePhotos),
            "rotate-left" => return Ok(Action::RotateLeft),
            "rotate-right" => return Ok(Action::RotateRight),
            "mirror-horizontal" => return Ok(Action::MirrorHorizontal),
            "mirror-vertical" => return Ok(Action::MirrorVertical),
            "focus-tag-field" => return Ok(Action::FocusTagField),
            "pan-drag" => return Ok(Action::PanDrag),
            _ => {}
        }
        if let Some(label) = s.strip_prefix("label-") {
            // `ColorLabel::parse` accepts "" as None; a bare "label-" is a
            // malformed id rather than a spelling of clear-label ("label-none").
            if label.is_empty() {
                return Err(format!("unknown action: {s:?}"));
            }
            return ColorLabel::parse(label)
                .map(Action::Label)
                .ok_or_else(|| format!("unknown color label: {s:?}"));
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
    /// Hold while dragging a crop handle to hold the crop's current aspect
    /// ratio; releasing returns to freeform. Only meaningful when no preset
    /// ratio is padlocked.
    ConstrainAspect,
    /// Held while scrolling over the photo to change photos.
    ScrollPhotos,
}

impl MouseGesture {
    pub fn label(self) -> &'static str {
        match self {
            MouseGesture::FineAdjust => "Fine-adjust drag",
            MouseGesture::RulerStraighten => "Ruler straighten drag",
            MouseGesture::SharpenMaskPreview => "Sharpen mask preview drag",
            MouseGesture::ClippingPreview => "Clipping preview drag",
            MouseGesture::ConstrainAspect => "Constrain crop aspect drag",
            MouseGesture::ScrollPhotos => "Change photos by scrolling",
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

    /// Option on macOS, where Cmd+[ and Cmd+] already rotate the photo.
    const fn alt(key: Key) -> Self {
        Chord {
            modifiers: Modifiers::ALT,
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
        if !has_any_modifier(self.modifiers) {
            return f.write_str(scroll::PLAIN);
        }
        write_modifiers(f, self.modifiers)
    }
}

impl FromStr for ModifierBinding {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut modifiers = Modifiers::NONE;
        if s.trim().eq_ignore_ascii_case(scroll::PLAIN) {
            return Ok(Self { modifiers });
        }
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
        id: "app.back",
        context: InputContext::App,
        action: Action::Back,
        default: Some(Chord::alt(Key::ArrowLeft)),
    },
    KeyBindingDef {
        id: "app.forward",
        context: InputContext::App,
        action: Action::Forward,
        default: Some(Chord::alt(Key::ArrowRight)),
    },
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
        id: "app.interface-larger",
        context: InputContext::App,
        action: Action::InterfaceLarger,
        default: Some(Chord::command_shift(Key::Plus)),
    },
    KeyBindingDef {
        id: "app.interface-larger-alt",
        context: InputContext::App,
        action: Action::InterfaceLarger,
        default: Some(Chord::command_shift(Key::Equals)),
    },
    KeyBindingDef {
        id: "app.interface-smaller",
        context: InputContext::App,
        action: Action::InterfaceSmaller,
        default: Some(Chord::command_shift(Key::Minus)),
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
        id: "app.copy-edits",
        context: InputContext::App,
        action: Action::CopyEdits,
        default: Some(Chord::command_shift(Key::B)),
    },
    KeyBindingDef {
        id: "app.paste-edits",
        context: InputContext::App,
        action: Action::PasteEdits,
        default: Some(Chord::command_shift(Key::P)),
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
        id: "app.send-feedback",
        context: InputContext::App,
        action: Action::SendFeedback,
        default: None,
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
    // Color labels (#411): 6-9 for Red/Yellow/Green/Blue, matching Lightroom's
    // defaults. Purple and clear-label are listed so they show up in the
    // Keybindings settings and can be bound by hand, but ship unbound —
    // Lightroom leaves Purple unbound too, and 0 is already Rate 0.
    KeyBindingDef {
        id: "develop.label-red",
        context: InputContext::Develop,
        action: Action::Label(ColorLabel::Red),
        default: Some(Chord::key(Key::Num6)),
    },
    KeyBindingDef {
        id: "develop.label-yellow",
        context: InputContext::Develop,
        action: Action::Label(ColorLabel::Yellow),
        default: Some(Chord::key(Key::Num7)),
    },
    KeyBindingDef {
        id: "develop.label-green",
        context: InputContext::Develop,
        action: Action::Label(ColorLabel::Green),
        default: Some(Chord::key(Key::Num8)),
    },
    KeyBindingDef {
        id: "develop.label-blue",
        context: InputContext::Develop,
        action: Action::Label(ColorLabel::Blue),
        default: Some(Chord::key(Key::Num9)),
    },
    KeyBindingDef {
        id: "develop.label-purple",
        context: InputContext::Develop,
        action: Action::Label(ColorLabel::Purple),
        default: None,
    },
    KeyBindingDef {
        id: "develop.label-none",
        context: InputContext::Develop,
        action: Action::Label(ColorLabel::None),
        default: None,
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
        default: Some(Chord::command(Key::Plus)),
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
        id: "develop.finish-mask",
        context: InputContext::Develop,
        action: Action::FinishMask,
        default: Some(Chord::key(Key::Enter)),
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
        default: Some(Chord::command(Key::Plus)),
    },
    KeyBindingDef {
        id: "crop.zoom-out",
        context: InputContext::Crop,
        action: Action::ZoomOut,
        default: Some(Chord::command(Key::Minus)),
    },
    KeyBindingDef {
        // Space is the pan-drag hold in crop mode (below), matching Lightroom,
        // so crop's toggle-zoom moves off it rather than losing the capability.
        id: "crop.toggle-zoom",
        context: InputContext::Crop,
        action: Action::ToggleZoom,
        default: Some(Chord::key(Key::Z)),
    },
    KeyBindingDef {
        id: "crop.pan-drag",
        context: InputContext::Crop,
        action: Action::PanDrag,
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
    // Shares the Crop context with `crop.ruler-straighten` (Cmd). Not a
    // collision: `ModifierBinding::active` is subset-permissive, so Cmd+Shift
    // satisfies both, but the ruler is latched once at `drag_started` while
    // this is read only mid-drag on an already-latched resize — the two can
    // never be in force at the same moment.
    GestureBindingDef {
        id: "crop.constrain-aspect",
        context: InputContext::Crop,
        gesture: MouseGesture::ConstrainAspect,
        default: ModifierBinding::shift(),
    },
    GestureBindingDef {
        id: "develop.scroll-photos",
        context: InputContext::Develop,
        gesture: MouseGesture::ScrollPhotos,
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
        // A file written before the marker existed carries no `schema` line;
        // treat it as schema 1, the state of the defaults at that time.
        let mut schema = 1;
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (id, binding) = line
                .split_once('=')
                .ok_or_else(|| format!("line {}: expected `binding-id = binding`", n + 1))?;
            if id.trim() == SCHEMA_KEY {
                if !seen_ids.insert(SCHEMA_KEY) {
                    return Err(format!(
                        "line {}: duplicate binding id {SCHEMA_KEY:?}",
                        n + 1
                    ));
                }
                schema = binding
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| format!("line {}: expected `{SCHEMA_KEY} = <number>`", n + 1))?;
                continue;
            }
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
        map.migrate_crop_space(&seen_ids);
        map.yield_new_defaults(schema, &seen_ids);
        map.validate()?;
        Ok(map)
    }

    /// Let a binding the user already had win over a default that shipped
    /// after they saved their config (#420).
    ///
    /// A file's `schema` marker says which defaults the user has seen. A
    /// binding introduced under a *later* schema is one they have never been
    /// shown and cannot have chosen, so if its default collides with a chord
    /// their file already uses, leave the new binding unbound instead of
    /// failing [`Self::validate`] — which would discard every unrelated
    /// customization in the file too.
    ///
    /// A collision between two bindings that both predate the file is a
    /// genuine conflict the user created, and still errors.
    fn yield_new_defaults(&mut self, schema: u32, seen_ids: &HashSet<&'static str>) {
        // A binding the file names is one the user (or a build they ran) chose
        // to write down, whatever the schema says; only an id the file never
        // mentions is one this build injected on their behalf.
        let new_ids: HashSet<&str> = BINDINGS_SINCE
            .iter()
            .filter(|(since, _)| *since > schema)
            .flat_map(|(_, ids)| ids.iter().copied())
            .filter(|id| !seen_ids.contains(id))
            .collect();
        if new_ids.is_empty() {
            return;
        }

        for (idx, def) in DEFAULT_KEY_BINDINGS.iter().enumerate() {
            if !new_ids.contains(def.id) {
                continue;
            }
            let Some(chord) = self.chords[idx] else {
                continue;
            };
            let context = def.context;
            // Compare against every binding the user's file already had — not
            // just ids it named — so a default cannot take a key that an
            // older, unlisted binding is holding.
            let collides = DEFAULT_KEY_BINDINGS.iter().enumerate().any(|(other, def)| {
                !new_ids.contains(def.id)
                    && self.chords[other] == Some(chord)
                    && context.overlaps(def.context)
            });
            if collides {
                self.chords[idx] = None;
            }
        }
    }

    /// Space moved from crop's toggle-zoom to its pan-drag hold (#417). A file
    /// written before that still says `crop.toggle-zoom = Space` and says
    /// nothing about `crop.pan-drag`, which then takes its new default —
    /// Space — and collides, costing the user their whole saved keymap. Drop
    /// the stale toggle-zoom binding back to its own new default instead.
    fn migrate_crop_space(&mut self, seen_ids: &HashSet<&'static str>) {
        if seen_ids.contains(CROP_PAN_DRAG_ID) {
            return;
        }
        let Some(toggle) = binding_index(CROP_TOGGLE_ZOOM_ID) else {
            return;
        };
        let Some(pan) = binding_index(CROP_PAN_DRAG_ID) else {
            return;
        };
        if self.chords[toggle] == DEFAULT_KEY_BINDINGS[pan].default {
            self.chords[toggle] = DEFAULT_KEY_BINDINGS[toggle].default;
        }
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
        let mut out = format!(
            "# {} keybindings and mouse modifiers (binding-id = binding)\n",
            crate::branding::APP_NAME
        );
        out.push_str(
            "# Edit from File > Settings > Keybindings, or by hand while the app is closed.\n",
        );
        // Records which defaults this file's author had been shown, so a later
        // build can tell a newly shipped default from one the user kept (#420).
        out.push_str(&format!("{SCHEMA_KEY} = {CONFIG_SCHEMA}\n"));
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

    /// How `action`'s binding in `context` should be written in on-screen
    /// hint text, or `None` if it is unbound. Reads the live keymap so a hint
    /// keeps naming the right key after the user rebinds it.
    pub fn binding_label(&self, context: InputContext, action: Action) -> Option<String> {
        DEFAULT_KEY_BINDINGS
            .iter()
            .zip(&self.chords)
            .find(|(def, chord)| {
                def.action == action
                    && (def.context == InputContext::App || def.context == context)
                    && chord.is_some()
            })
            .and_then(|(_, chord)| chord.map(|c| c.to_string()))
    }

    /// Display string for the modifier `gesture` is bound to, or `None` when
    /// the binding has been cleared. The gesture counterpart of
    /// [`Self::binding_label`], so an on-screen hint can name the live binding
    /// rather than a hard-coded key.
    pub fn gesture_label(&self, gesture: MouseGesture) -> Option<String> {
        DEFAULT_GESTURE_BINDINGS
            .iter()
            .zip(&self.gesture_modifiers)
            .find(|(def, _)| def.gesture == gesture)
            .and_then(|(_, binding)| binding.map(|b| b.to_string()))
    }

    // The shortcut actually pressed can be an alternate binding.
    pub(crate) fn pressed_label(
        &self,
        context: InputContext,
        action: Action,
        input: &InputState,
    ) -> Option<String> {
        DEFAULT_KEY_BINDINGS
            .iter()
            .zip(&self.chords)
            .find_map(|(def, chord)| {
                let chord = (*chord)?;
                (def.action == action
                    && (def.context == InputContext::App || def.context == context)
                    && input.modifiers.matches_exact(chord.modifiers)
                    && input.key_pressed(chord.key))
                .then(|| chord.to_string())
            })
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
                    let parsed = binding.parse::<ModifierBinding>()?;
                    scroll::check(DEFAULT_GESTURE_BINDINGS[idx].gesture, parsed)?;
                    Some(parsed)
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

/// Index of a key binding by its stable id, for the few places that need to
/// reach a specific default (see [`Keymap::migrate_crop_space`]).
fn binding_index(id: &str) -> Option<usize> {
    DEFAULT_KEY_BINDINGS.iter().position(|def| def.id == id)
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
#[path = "keymap_tests.rs"]
mod tests;

#[path = "keymap_scroll.rs"]
pub(crate) mod scroll;

#[path = "keymap_grid.rs"]
pub(crate) mod grid;
