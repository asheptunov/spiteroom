//! Classify semantic inputs when they are introduced. The PR gate checks the
//! Covered names against the MCP server's advertised and dispatched tools.

use super::super::{Action, MouseGesture, DEFAULT_GESTURE_BINDINGS, DEFAULT_KEY_BINDINGS};

enum Coverage {
    Covered(&'static str),
    Unavailable(&'static str),
}

use Coverage::{Covered, Unavailable};

fn action_coverage(action: Action) -> Coverage {
    match action {
        Action::Undo
        | Action::Redo
        | Action::Back
        | Action::Forward
        | Action::ZoomIn
        | Action::ZoomOut
        | Action::ToggleZoom
        | Action::ToggleBeforeAfter
        | Action::ClipToggle
        | Action::ToggleFullscreen
        | Action::CopyEdits
        | Action::PasteEdits
        | Action::SelectAll
        | Action::RotateLeft
        | Action::RotateRight
        | Action::MirrorHorizontal
        | Action::MirrorVertical => Covered("app_command"),
        Action::NavigatePrevious | Action::NavigateNext => Covered("show_in_app"),
        Action::Rate(_) | Action::Flag(_) | Action::Label(_) => Covered("mark_photos"),
        Action::CropCommit | Action::CropCancel | Action::CropFlipRatio | Action::EnterCropMode => {
            Unavailable("Crop and straighten are tracked in #900.")
        }
        Action::ToggleMaskMode | Action::FinishMask | Action::BrushSmaller | Action::BrushLarger => {
            Unavailable("Mask edits are covered by edit_photos; these controls manage a manual editing session.")
        }
        Action::InterfaceLarger | Action::InterfaceSmaller => {
            Unavailable("Local interface accessibility preference.")
        }
        Action::HoldBefore | Action::ClipHold => Unavailable("Transient preview during a held key."),
        Action::ToggleDebugOverlay => Unavailable("Developer diagnostics overlay."),
        Action::OpenImport => Unavailable("Existing gap: import requires opening a local file chooser."),
        Action::CheckForUpdates => Unavailable("Local application maintenance and update consent."),
        Action::SendFeedback => Unavailable("Opens a feedback form for the user."),
        Action::DeletePhotos => Unavailable("Deleting originals is outside agent permissions."),
        Action::FocusTagField => Unavailable("Keyboard focus only; tags can be set through mark_photos."),
        Action::PanDrag => Unavailable("Transient modifier for direct pointer manipulation."),
    }
}

fn gesture_coverage(gesture: MouseGesture) -> Coverage {
    match gesture {
        MouseGesture::FineAdjust => Covered("edit_photos"),
        MouseGesture::ScrollPhotos => Covered("show_in_app"),
        MouseGesture::RulerStraighten | MouseGesture::ConstrainAspect => {
            Unavailable("Crop and straighten are tracked in #900.")
        }
        MouseGesture::SharpenMaskPreview | MouseGesture::ClippingPreview => {
            Unavailable("Transient overlay while dragging a slider.")
        }
    }
}

#[test]
fn every_semantic_input_classifies_mcp_coverage() {
    for coverage in DEFAULT_KEY_BINDINGS
        .iter()
        .map(|binding| action_coverage(binding.action))
        .chain(
            DEFAULT_GESTURE_BINDINGS
                .iter()
                .map(|binding| gesture_coverage(binding.gesture)),
        )
    {
        match coverage {
            Covered(tool) | Unavailable(tool) => assert!(!tool.trim().is_empty()),
        }
    }
}
