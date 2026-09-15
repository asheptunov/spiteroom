//! The small modal flows: export configuration, and the assorted confirmation
//! and management overlays (#391).
//!
//! Each of these is one `Option<T>` that is `Some` exactly while its modal is
//! open. They were seven separate fields on `RpeApp`; grouping them is what
//! lets a modal's renderer borrow `&mut app.overlays.<field>` disjointly from
//! whatever other app state that modal reads, which is how the per-frame
//! `clone()` of the export and settings overlays was removed.

use rpe_catalog::AssetId;

/// Configuration for a pending export, shown as a modal overlay (File →
/// Export). Holds the options the user tunes before committing. Today that's
/// just JPEG quality, but it's structured so new options (format, resize,
/// output sharpening…) slot in here without touching the rest of the UI.
pub struct ExportDialog {
    /// The assets to export, snapshotted when the overlay opens (the whole
    /// multi-selection, or the active photo alone) so a later selection change
    /// can't retarget the export mid-dialog.
    pub assets: Vec<AssetId>,
    /// JPEG quality, 1–100.
    pub quality: u8,
}

impl ExportDialog {
    /// The concrete engine format described by the current options.
    pub fn format(&self) -> rpe_core::ExportFormat {
        rpe_core::ExportFormat::Jpeg {
            quality: self.quality,
        }
    }
}

/// A pending delete confirmation. `ids` is snapshotted when the prompt opens
/// so a later selection change can't retarget the delete mid-dialog.
pub struct DeletePrompt {
    pub ids: Vec<AssetId>,
}

/// A pending "Remove folder from catalog" confirmation (issue #231).
/// `filter`/`ids` are snapshotted when the prompt opens, same rationale as
/// [`DeletePrompt`].
pub struct HideFolderPrompt {
    pub filter: rpe_catalog::FolderFilter,
    /// Display label for the dialog (the folder's sidebar label, or the
    /// "(unknown folder)" bucket's).
    pub label: String,
    pub ids: Vec<AssetId>,
}

/// The File → Export flow: the open configuration dialog and the background
/// encoder it hands jobs to.
#[derive(Default)]
pub struct ExportFlow {
    /// Full-resolution export of the active image (encodes on a background thread).
    pub exporter: crate::export::Exporter,
    /// Open export-configuration overlay (File → Export), if any.
    pub dialog: Option<ExportDialog>,
}

/// Every remaining modal overlay, each `Some` exactly while it is open.
#[derive(Default)]
pub struct Overlays {
    /// Open Settings overlay (File > Settings), if any. Stays transient UI
    /// state built from [`crate::settings::SettingsFlow`]'s values rather than
    /// living in that flow, which holds only what is persisted.
    pub settings: Option<crate::SettingsOverlay>,
    /// Open "Check Catalog Integrity…" results overlay, if any.
    pub integrity: Option<rpe_catalog::IntegrityReport>,
    /// Open "Manage tags…" overlay (#300), if any.
    pub manage_tags: Option<crate::ManageTagsOverlay>,
    /// Pending delete confirmation (Remove from Catalog / Delete from Disk),
    /// holding the photos snapshotted when the prompt opened.
    pub delete_prompt: Option<DeletePrompt>,
    /// A pending "Remove folder from catalog" confirmation.
    pub hide_folder_prompt: Option<HideFolderPrompt>,
    /// Whether the About window is open. Carries no state of its own -- it
    /// renders the bundled artwork plus the build's version.
    pub about: bool,
}
