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
/// Export). Quality and output color apply to this batch only.
pub struct ExportDialog {
    pub(crate) destination: crate::export_destination::Choice,
    /// The assets to export, snapshotted when the overlay opens (the whole
    /// multi-selection, or the active photo alone) so a later selection change
    /// can't retarget the export mid-dialog.
    pub assets: Vec<AssetId>,
    /// JPEG quality, 1–100.
    pub quality: u8,
    pub(crate) output: crate::ui_export_profile::Selection,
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
    pub(crate) agent: Option<rpe_catalog::app_link::ExportReport>,
    /// Full-resolution export of the active image (encodes on a background thread).
    pub exporter: crate::export::Exporter,
    /// Open export-configuration overlay (File → Export), if any.
    pub dialog: Option<ExportDialog>,
}

#[path = "notices.rs"]
pub(crate) mod notices;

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
    /// Extracted bursts whose originals may be removed, awaiting an answer.
    pub bursts: crate::originals_flow::BurstCleanup,
    /// A running Delete from Disk.
    pub deletion: crate::originals_flow::DiskDeletion,
    /// A running Copy to folder.
    pub copy: crate::copy_flow::FolderCopy,
    /// Missing photos found in several places, each awaiting a choice.
    pub relink_choices: Vec<RelinkChoice>,
    /// Where Delete from Disk and burst cleanup send files.
    pub trash: crate::originals_flow::TrashSink,
    /// Whether the About window is open. Carries no state of its own -- it
    /// renders the bundled artwork plus the build's version.
    pub about: bool,
    /// Renaming photos on disk: its dialogs and the running job.
    pub rename: crate::rename_flow::RenameFlow,
    /// The message card.
    pub notices: notices::Notices,
}

#[derive(Debug, Clone)]
pub(crate) struct RelinkChoice {
    pub target: rpe_catalog::relink::RelinkExpectedTarget,
    pub paths: Vec<std::path::PathBuf>,
}

impl Overlays {
    /// Whether files are on their way to the Trash.
    pub fn moving_originals(&self) -> bool {
        self.bursts.is_busy() || self.deletion.is_busy()
    }

    /// Whether a question about original files is waiting for an answer.
    pub fn asking_about_originals(&self) -> bool {
        self.bursts.is_open() || !self.relink_choices.is_empty() || self.rename.is_open()
    }

    /// Whether original files are being copied or renamed.
    pub fn using_originals(&self) -> bool {
        self.copy.is_busy() || self.rename.is_busy()
    }
}
