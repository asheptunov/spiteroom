//! core app types: the RpeApp struct, canvas/tool/versions enums and settings-overlay state
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// How a Library grid thumbnail was activated (#191): a single click only
/// selects; a double-click also opens the photo in Develop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThumbClick {
    Single,
    Double,
}

/// The active workspace in the Develop sidebar. This is session-only UI state;
/// Versions exposes the active Primary version's durable History.
///
/// This is the *tag* of [`CanvasMode`], kept as its own `Copy` type so the
/// sidebar's selectable labels and the keymap can name a mode without
/// constructing its payload. [`CanvasMode::tool`] projects one from the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DevelopToolMode {
    Edit,
    Crop,
    Mask,
    Versions,
}

/// Who owns the Develop canvas, and the state that ownership entails.
///
/// This is one field where there used to be three (`develop_tool_mode` +
/// `crop_edit` + `mask_edit`). Those encoded 16 combinations of which only 4
/// were legal, and the invariant was defended by a runtime `debug_assert!`
/// enumerating the legal four — a check a sum type makes at compile time. The
/// payload now lives *inside* the variant that owns it, so a crop session
/// cannot outlive Crop mode and a mask session cannot outlive Mask mode: there
/// is nowhere to put one.
///
/// Crop and Mask carry their session; Edit and Versions have no canvas
/// payload. See [`RpeApp::set_develop_tool_mode`] for the single transition.
pub(crate) enum CanvasMode {
    Edit,
    /// Active crop-mode session (Develop only), entered with `R`. While present
    /// the preview renders full-frame and a draggable crop rect is overlaid.
    Crop(CropEdit),
    /// Active masking-mode session (Develop only), toggled with `M`. While
    /// present a primary drag on the photo paints the active local-adjustment
    /// mask instead of panning.
    Mask(Box<MaskEdit>),
    Versions,
}

impl CanvasMode {
    /// Which Develop sidebar workspace this mode selects. Replaces the old
    /// separate `develop_tool_mode` field, which had to be kept synchronized
    /// with the payload fields by hand.
    pub(crate) fn tool(&self) -> DevelopToolMode {
        match self {
            Self::Edit => DevelopToolMode::Edit,
            Self::Crop(_) => DevelopToolMode::Crop,
            Self::Mask(_) => DevelopToolMode::Mask,
            Self::Versions => DevelopToolMode::Versions,
        }
    }

    pub(crate) fn crop(&self) -> Option<&CropEdit> {
        match self {
            Self::Crop(edit) => Some(edit),
            _ => None,
        }
    }

    pub(crate) fn crop_mut(&mut self) -> Option<&mut CropEdit> {
        match self {
            Self::Crop(edit) => Some(edit),
            _ => None,
        }
    }

    pub(crate) fn mask(&self) -> Option<&MaskEdit> {
        match self {
            Self::Mask(edit) => Some(edit),
            _ => None,
        }
    }

    pub(crate) fn mask_mut(&mut self) -> Option<&mut MaskEdit> {
        match self {
            Self::Mask(edit) => Some(edit),
            _ => None,
        }
    }
}

/// Selected Color Grading wheel. This is view state, shared by the global and
/// per-mask panels and never serialized into a photo's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum GradeBand {
    #[default]
    Shadows,
    Midtones,
    Highlights,
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VersionsView {
    History,
    Snapshots,
}

pub(crate) struct RpeApp {
    pub(crate) session: Session,
    pub(crate) review: v2_library::Review,
    pub(crate) catalog_flow: catalog_flow::CatalogFlow,
    pub(crate) images: ImageStore,
    /// Grid/filmstrip/import thumbnails: a decode pool plus a persistent disk
    /// cache (#345). Separate from `images`, which is now only the
    /// full-resolution single-image preview path.
    pub(crate) thumbs: ThumbStore,
    /// The Develop preview: both render lanes, zoom/pan, the before/after
    /// comparison shell, the clipping-overlay triggers and cache, and the
    /// small per-panel view toggles (#395). Owning the renderers and the
    /// overlay cache together is what let the per-frame multi-megabyte RGBA
    /// clone go away — see [`PreviewState::clip_split`].
    pub(crate) preview_state: PreviewState,
    /// The File → Export flow: the open configuration dialog and the
    /// background encoder it hands jobs to.
    pub(crate) export_flow: ExportFlow,
    /// In-flight AI Select Subject job (model fetch + inference off-thread).
    pub(crate) subject: subject_select::SubjectSelector,
    /// The last Select Subject failure, shown in the masking panel until the
    /// next attempt starts.
    pub(crate) subject_error: Option<String>,
    /// User-reviewed support exports and next-launch panic recovery.
    pub(crate) support_flow: diagnostics::SupportFlow,
    /// In-memory snapshot of the catalog, kept in sync with edits. Ordered
    /// like [`Catalog::all_assets`] and indexed by id (see [`AssetSnapshot`]).
    pub(crate) assets: AssetSnapshot,
    /// Hidden assets (issue #231's non-destructive "Remove folder from
    /// catalog"), refreshed alongside `assets`. Feeds the sidebar's "Hidden"
    /// section so a folder can be restored.
    pub(crate) hidden_assets: Vec<Asset>,
    /// Filter / sort / group / collapse state for the Library grid and the
    /// Develop filmstrip, extracted in #392. Owns every input to the
    /// visible-asset computation behind private fields, so a future cached
    /// view model (#347) is invalidated by construction rather than by a
    /// hand-maintained list of call sites. See [`LibraryBrowse`].
    pub(crate) browse: LibraryBrowse,
    /// The tag editor's unsubmitted text plus its autocomplete and
    /// focus-request state (#387). Owns the buffer/owner/highlight/flag
    /// cluster so the pieces cannot drift apart; see [`TagInput`].
    pub(crate) tag_input: TagInput,
    /// Cached `list_imports()`/`count_untracked()` for the sidebar's Imports
    /// section, refreshed in [`Self::reload_assets`] so the per-frame sidebar
    /// render never queries the catalog directly.
    pub(crate) imports: Vec<ImportInfo>,
    pub(crate) untracked_count: u64,
    /// The Develop edit buffer, the version it belongs to, and the
    /// version-scoped selection state that must be cleared whenever either
    /// changes (#393). Owns `working` behind a private field so a wholesale
    /// replacement cannot leave an open crop/mask overlay holding a stale copy
    /// — the `4958a84` failure mode. See [`DevelopVersionState`].
    pub(crate) develop: DevelopVersionState,
    /// Which of the Versions panel's two lists (History / Snapshots) is
    /// showing. Shell state, not develop state: it is a view toggle that
    /// survives photo and version switches and is read only by the panel's
    /// own render, so it carries no invariant with the develop data.
    pub(crate) versions_view: VersionsView,
    /// Typed-but-not-yet-created snapshot name. Unlike the two rename
    /// buffers it has no target to pair with — a snapshot does not exist
    /// until Create is pressed — so there is no id/buffer split to close.
    pub(crate) snapshot_name_input: String,
    /// Who owns the Develop canvas: the selected sidebar workspace *and* the
    /// crop or mask session that workspace entails, as one value. The
    /// workspace can no longer disagree with the live session, because the
    /// session is stored inside the workspace. See [`CanvasMode`].
    pub(crate) canvas: CanvasMode,
    /// The File → Import… flow: the open dialog, the background importer, and
    /// the options remembered between imports.
    pub(crate) import_flow: ImportFlow,
    pub(crate) status: String,
    /// The transient "★★★" / "Red" confirmation shown under the image after a
    /// rating or color-label keystroke (#411). App chrome rather than preview
    /// state: it is driven by the keymap dispatch and outlives any one render,
    /// so it sits here beside `status` rather than in [`PreviewState`].
    pub(crate) cull_toast: CullToast,
    /// Keybindings + general settings, with the destinations they persist to
    /// (#389). Holding the keymap destination here removed a compile-time
    /// test fork: `save_keymap` is now one code path for shipped and test builds.
    pub(crate) settings_flow: SettingsFlow,
    /// Update check + install workers, their persisted state, and the feed
    /// endpoint they query (#389). Holding the endpoint here removed the
    /// crate's other compile-time test fork.
    pub(crate) update_flow: UpdateFlow,
    /// Every modal overlay that is not its own flow: Settings, integrity
    /// results, Manage tags, and the two destructive confirmations. Each is
    /// `Some` exactly while open. See [`Overlays`].
    pub(crate) overlays: Overlays,
    /// Show the developer debug overlay (top-left). Session-only: resets to
    /// `false` on every launch, toggled from Settings > Support or a keybind.
    pub(crate) debug_overlay: bool,
}

/// The button the user picked in the delete confirmation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeleteChoice {
    /// Drop the catalog rows, leave the files on disk.
    CatalogOnly,
    /// Drop the rows and move the (now-unreferenced) files to the Trash.
    Disk,
    Cancel,
}

/// "Manage tags" overlay state (#300): lists every catalog tag with its asset
/// count and offers rename/delete. `rows` is refreshed from
/// [`rpe_catalog::Catalog::list_tags`] after every mutation so counts and the
/// tag list never go stale while the window stays open across multiple edits.
pub struct ManageTagsOverlay {
    pub(crate) rows: Vec<(String, usize)>,
    /// Tag currently being renamed inline (its original name, so a Cancel or
    /// a collision can restore the row), and the in-progress edit text.
    pub(crate) renaming: Option<(String, String)>,
    /// Tag pending the destructive-delete confirmation, if any.
    pub(crate) confirm_delete: Option<String>,
    pub(crate) error: Option<String>,
}

impl ManageTagsOverlay {
    pub(crate) fn from_catalog(cat: &rpe_catalog::Catalog) -> Self {
        ManageTagsOverlay {
            rows: cat.list_tags().unwrap_or_default(),
            renaming: None,
            confirm_delete: None,
            error: None,
        }
    }
}

#[derive(Clone)]
pub struct SettingsOverlay {
    pub(crate) tab: SettingsTab,
    pub(crate) performance: Option<crate::graphics::Edit>,
    pub(crate) rows: Vec<KeybindingEdit>,
    /// Editable copy of `Settings::auto_check_updates`, applied on Apply/Done
    /// the same way keybinding edits are.
    pub(crate) auto_check_updates: bool,
    /// `Settings::auto_check_updates` as last saved, to detect unsaved edits.
    pub(crate) saved_auto_check_updates: bool,
    /// Editable copy of `Settings::clip_overlay_flash`, applied on Apply/Done
    /// the same way `auto_check_updates` is.
    pub(crate) clip_overlay_flash: bool,
    /// `Settings::clip_overlay_flash` as last saved, to detect unsaved edits.
    pub(crate) saved_clip_overlay_flash: bool,
    /// Editable copy of `Settings::scroll_reverse`, and its value as saved.
    pub(crate) scroll_reverse: settings::ScrollReverse,
    pub(crate) saved_scroll_reverse: settings::ScrollReverse,
    /// Current update channel, shown read-only (see `SettingsTab::Updates`).
    pub(crate) channel: settings::Channel,
    pub(crate) agent_previews: crate::ui_agent_sharing::Pending,
    pub(crate) message: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) confirm: Option<SettingsConfirm>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    Interface,
    Catalog,
    #[default]
    Keybindings,
    Updates,
    Support,
    Performance,
}

#[derive(Clone)]
pub(crate) struct KeybindingEdit {
    pub(crate) id: String,
    pub(crate) context: &'static str,
    pub(crate) action: String,
    pub(crate) chord: String,
    pub(crate) saved_chord: String,
    pub(crate) default_chord: String,
    pub(crate) is_alternate: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum SettingsConfirm {
    ResetDefaults,
    DiscardChanges,
}

impl SettingsOverlay {
    pub(crate) fn from_state(keymap: &Keymap, settings: &Settings) -> Self {
        Self {
            tab: SettingsTab::default(),
            performance: None,
            rows: keymap
                .entries()
                .into_iter()
                .map(|entry| {
                    let chord = entry.binding.unwrap_or_default();
                    KeybindingEdit {
                        id: entry.id.to_string(),
                        context: entry.context.label(),
                        action: entry.label,
                        saved_chord: chord.clone(),
                        chord,
                        default_chord: entry.default_binding,
                        is_alternate: entry.is_alternate,
                    }
                })
                .collect(),
            auto_check_updates: settings.auto_check_updates,
            saved_auto_check_updates: settings.auto_check_updates,
            clip_overlay_flash: settings.clip_overlay_flash,
            saved_clip_overlay_flash: settings.clip_overlay_flash,
            scroll_reverse: settings.scroll_reverse,
            saved_scroll_reverse: settings.scroll_reverse,
            channel: settings.channel,
            agent_previews: None,
            message: None,
            error: None,
            confirm: None,
        }
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.agent_previews.is_some()
            || self.rows.iter().any(|row| row.chord != row.saved_chord)
            || self
                .performance
                .as_ref()
                .is_some_and(crate::graphics::Edit::dirty)
            || self.auto_check_updates != self.saved_auto_check_updates
            || self.clip_overlay_flash != self.saved_clip_overlay_flash
            || self.scroll_reverse != self.saved_scroll_reverse
    }

    pub(crate) fn mark_saved(&mut self) {
        self.agent_previews = None;
        for row in &mut self.rows {
            row.saved_chord = row.chord.clone();
        }
        self.saved_auto_check_updates = self.auto_check_updates;
        self.saved_clip_overlay_flash = self.clip_overlay_flash;
        self.saved_scroll_reverse = self.scroll_reverse;
    }

    pub(crate) fn reset_defaults(&mut self) {
        for row in &mut self.rows {
            row.chord = row.default_chord.clone();
        }
        self.message =
            Some("Defaults restored in the editor; choose Apply or Done to save.".into());
        self.error = None;
    }

    pub(crate) fn max_binding_chars(&self) -> usize {
        self.rows
            .iter()
            .flat_map(|row| [&row.chord, &row.default_chord])
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(12)
            .max(12)
    }

    pub(crate) fn contexts(&self) -> Vec<&'static str> {
        let mut contexts = Vec::new();
        for row in &self.rows {
            if !contexts.contains(&row.context) {
                contexts.push(row.context);
            }
        }
        contexts
    }

    pub(crate) fn to_keymap(&self) -> Result<Keymap, String> {
        let entries: Vec<_> = self
            .rows
            .iter()
            .map(|row| (row.id.clone(), row.chord.clone()))
            .collect();
        Keymap::from_entries(&entries)
    }
}
