#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! `rpe-gui` — native GUI for RawPhotoEditor.
//!
//! It's a thin view over the headless engine: a [`Session`] owns the catalog and
//! the current module; this file only renders state and forwards user actions
//! (cull, edit, import) to the catalog. No image or domain logic lives here.
//!
//! Two modules mirror the engine's: **Library** (thumbnail grid + culling) and
//! **Develop** (preview + adjustment sliders). The develop preview live-renders
//! the active RAW through the real pipeline on a background thread, falling back
//! to the camera's embedded JPEG until the first render lands.

mod app_assets;
mod app_canvas;
mod app_hide_folder;
mod app_history;
mod app_import;
mod app_mask;
mod app_mask_edit;
mod app_metadata;
mod app_paths;
mod app_version;
mod clip_overlay;
mod color_wheel;
mod crop;
mod develop_preview;
mod develop_state;
mod diagnostics;
mod export;
mod filmstrip_view;
mod import;
mod import_flow;
mod keymap;
mod library_browse;
mod library_filter;
mod logging;
mod overlays;
mod platform;
mod preview_state;
mod settings;
mod snapshot;
mod subject_select;
mod tag_input;
mod tasks;
mod textures;
mod ui_crop;
mod ui_develop_view;
mod ui_export_diagnostics;
mod ui_filmstrip_crop;
mod ui_filter_bar;
mod ui_import_overlay;
mod ui_integrity_tags;
mod ui_library;
mod ui_mask_interact;
mod ui_move_mask;
mod ui_preview;
mod ui_settings_overlay;
mod ui_thumbs;
mod ui_update_settings;
mod ui_versions;
mod update_check;
mod update_install;
mod zoom;

use std::{
    fs,
    path::{Path, PathBuf},
};

use eframe::egui;
use egui::load::SizedTexture;

use crate::tag_input::TagInput;
use rpe_catalog::{
    Asset, AssetId, BackupInfo, BackupReason, Catalog, ColorLabel, DevelopAction, DevelopHistoryId,
    DevelopSnapshotId, DevelopVersion, DevelopVersionId, Flag, GroupBy, ImportFilter, ImportInfo,
    Module, OpenReport, RelinkOptions, RelinkReport, RelinkSearch, RelinkTarget, Session, Severity,
    SnapshotSource, SortKey, SortOrder,
};
use rpe_core::{
    geometry::remap_crop, BrushStroke, ClipModes, ClipSummary, ColorGrade, CombineOp, Crop,
    DevelopSettings, ExportFormat, LocalAdjustments, Mask, MaskComponent, MaskGeometry,
    Orientation, Profile, RangeChannel, RangeMask, RenderedMaskCoverage, RgbHistogram, StrokePoint,
    WhiteBalance, DEFAULT_JPEG_QUALITY,
};

use color_wheel::color_wheel;
use develop_preview::PreviewOptions;
use develop_state::DevelopVersionState;
use export::ExportJob;
use import::ImportOutcome;
use import_flow::{ImportFlow, ImportOverlay};
use keymap::{Action, InputContext, Keymap, MouseGesture};
use library_browse::{dedup_section_order, LibraryBrowse};
use library_filter::{group_by_label, sort_key_label, CullFilter, LibraryFilter, RatingFilter};
use overlays::{DeletePrompt, ExportDialog, ExportFlow, HideFolderPrompt, Overlays};
use preview_state::PreviewState;
use settings::{Settings, SettingsFlow};
use snapshot::AssetSnapshot;
use tasks::TaskStatus;
use textures::ImageStore;
use update_check::{UpdateCheckOutcome, UpdateFlow};
use update_install::InstallOutcome;

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--print-keybindings") {
        print!("{}", Keymap::load().to_config());
        return Ok(());
    }

    logging::init(app_paths::logs_dir());
    platform::prepare();

    let catalog_path = std::env::args()
        .nth(1)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(app_paths::catalog_path);

    if let Err(e) = ensure_catalog_parent(&catalog_path) {
        logging::log_line(format!(
            "failed to create catalog directory for {}: {e}",
            catalog_path.display()
        ));
        std::process::exit(1);
    }

    // A failed open no longer exits: the user gets a recovery screen (list
    // backups, restore, retry) instead of the app silently vanishing.
    let state = match Catalog::open_with_report(&catalog_path) {
        Ok((catalog, report)) => {
            logging::log_line(format!("opened catalog: {}", catalog_path.display()));
            RpeAppState::Open(Box::new(RpeApp::new_with_report(catalog, report)))
        }
        Err(e) => {
            logging::log_line(format!(
                "failed to open catalog {}: {e}",
                catalog_path.display()
            ));
            RpeAppState::Recovery(RecoveryScreen::new(catalog_path, e.to_string()))
        }
    };

    let options = eframe::NativeOptions {
        // See `platform::renderer` for the cross-platform backend rationale.
        renderer: platform::renderer(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_title("RawPhotoEditor"),
        ..Default::default()
    };

    eframe::run_native(
        "RawPhotoEditor",
        options,
        Box::new(move |cc| {
            // Ctrl+= / Ctrl+- zoom the develop *image*, not the whole UI —
            // egui's built-in UI scaling would otherwise eat those keys.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            Ok(Box::new(state))
        }),
    )
}

/// Top-level app state: either a normally open catalog, or — replacing the
/// old log-and-`exit(1)` behavior — a recovery screen offering to restore
/// from a backup and retry.
enum RpeAppState {
    Open(Box<RpeApp>),
    Recovery(RecoveryScreen),
}

impl eframe::App for RpeAppState {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match self {
            RpeAppState::Open(app) => app.ui(ui, frame),
            RpeAppState::Recovery(screen) => match screen.ui(ui) {
                RecoveryOutcome::None => {}
                RecoveryOutcome::Recovered(catalog) => {
                    *self = RpeAppState::Open(Box::new(RpeApp::new(catalog)));
                }
                // Same shutdown path as the OS close button / quit shortcut,
                // rather than a raw process exit from inside a paint callback.
                RecoveryOutcome::Quit => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            },
        }
    }
}

/// Shown in place of the normal app when the catalog fails to open. Lists
/// known backups (read directly off disk — no open catalog is needed) and
/// offers to restore one and retry.
struct RecoveryScreen {
    catalog_path: PathBuf,
    error: String,
    backups: Vec<BackupInfo>,
    restore_error: Option<String>,
}

enum RecoveryOutcome {
    None,
    Recovered(Catalog),
    Quit,
}

impl RecoveryScreen {
    fn new(catalog_path: PathBuf, error: String) -> Self {
        let backups = rpe_catalog::list_backups(&catalog_path).unwrap_or_default();
        Self {
            catalog_path,
            error,
            backups,
            restore_error: None,
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> RecoveryOutcome {
        let mut outcome = RecoveryOutcome::None;
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading("Catalog couldn't be opened");
            ui.label(format!("Path: {}", self.catalog_path.display()));
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
            ui.add_space(16.0);

            if self.backups.is_empty() {
                ui.label("No backups were found next to this catalog.");
            } else {
                ui.label("Restore from a backup (newest first):");
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for backup in &self.backups {
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "{:<12} {}  {}",
                                    backup.reason.as_str(),
                                    backup.created_at_display(),
                                    backup.path.display()
                                ));
                                if ui.button("Restore from this backup").clicked() {
                                    match restore_and_reopen(&self.catalog_path, &backup.path) {
                                        Ok(cat) => outcome = RecoveryOutcome::Recovered(cat),
                                        Err(msg) => self.restore_error = Some(msg),
                                    }
                                }
                            });
                        }
                    });
            }

            if let Some(err) = &self.restore_error {
                ui.add_space(8.0);
                ui.colored_label(egui::Color32::LIGHT_RED, err);
            }

            ui.add_space(16.0);
            if ui.button("Quit").clicked() {
                outcome = RecoveryOutcome::Quit;
            }
        });
        outcome
    }
}

/// Restore `catalog_path` from `backup_path` and reopen it, folding both
/// steps' errors into one message for the recovery screen to display.
fn restore_and_reopen(catalog_path: &Path, backup_path: &Path) -> Result<Catalog, String> {
    rpe_catalog::restore_backup(catalog_path, backup_path)
        .map_err(|e| format!("restore failed: {e}"))?;
    Catalog::open(catalog_path)
        .map_err(|e| format!("restored, but the catalog still won't open: {e}"))
}

fn ensure_catalog_parent(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

/// How a Library grid thumbnail was activated (#191): a single click only
/// selects; a double-click also opens the photo in Develop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThumbClick {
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
enum DevelopToolMode {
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
enum CanvasMode {
    Edit,
    /// Active crop-mode session (Develop only), entered with `R`. While present
    /// the preview renders full-frame and a draggable crop rect is overlaid.
    Crop(CropEdit),
    /// Active masking-mode session (Develop only), toggled with `M`. While
    /// present a primary drag on the photo paints the active local-adjustment
    /// mask instead of panning.
    Mask(MaskEdit),
    Versions,
}

impl CanvasMode {
    /// Which Develop sidebar workspace this mode selects. Replaces the old
    /// separate `develop_tool_mode` field, which had to be kept synchronized
    /// with the payload fields by hand.
    fn tool(&self) -> DevelopToolMode {
        match self {
            Self::Edit => DevelopToolMode::Edit,
            Self::Crop(_) => DevelopToolMode::Crop,
            Self::Mask(_) => DevelopToolMode::Mask,
            Self::Versions => DevelopToolMode::Versions,
        }
    }

    fn crop(&self) -> Option<&CropEdit> {
        match self {
            Self::Crop(edit) => Some(edit),
            _ => None,
        }
    }

    fn crop_mut(&mut self) -> Option<&mut CropEdit> {
        match self {
            Self::Crop(edit) => Some(edit),
            _ => None,
        }
    }

    fn mask(&self) -> Option<&MaskEdit> {
        match self {
            Self::Mask(edit) => Some(edit),
            _ => None,
        }
    }

    fn mask_mut(&mut self) -> Option<&mut MaskEdit> {
        match self {
            Self::Mask(edit) => Some(edit),
            _ => None,
        }
    }
}

/// Selected Color Grading wheel. This is view state, shared by the global and
/// per-mask panels and never serialized into a photo's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GradeBand {
    #[default]
    Shadows,
    Midtones,
    Highlights,
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionsView {
    History,
    Snapshots,
}

struct RpeApp {
    session: Session,
    images: ImageStore,
    /// The Develop preview: both render lanes, zoom/pan, the before/after
    /// comparison shell, the clipping-overlay triggers and cache, and the
    /// small per-panel view toggles (#395). Owning the renderers and the
    /// overlay cache together is what let the per-frame multi-megabyte RGBA
    /// clone go away — see [`PreviewState::clip_split`].
    preview_state: PreviewState,
    /// The File → Export flow: the open configuration dialog and the
    /// background encoder it hands jobs to.
    export_flow: ExportFlow,
    /// In-flight AI Select Subject job (model fetch + inference off-thread).
    subject: subject_select::SubjectSelector,
    /// The last Select Subject failure, shown in the masking panel until the
    /// next attempt starts.
    subject_error: Option<String>,
    /// Privacy preview for an explicitly user-initiated local diagnostic export.
    diagnostics_dialog: Option<diagnostics::DiagnosticsDialog>,
    /// Test-only replacement for the native diagnostics save picker.
    #[cfg(test)]
    diagnostics_save_path: Option<PathBuf>,
    /// In-memory snapshot of the catalog, kept in sync with edits. Ordered
    /// like [`Catalog::all_assets`] and indexed by id (see [`AssetSnapshot`]).
    assets: AssetSnapshot,
    /// Hidden assets (issue #231's non-destructive "Remove folder from
    /// catalog"), refreshed alongside `assets`. Feeds the sidebar's "Hidden"
    /// section so a folder can be restored.
    hidden_assets: Vec<Asset>,
    /// Filter / sort / group / collapse state for the Library grid and the
    /// Develop filmstrip, extracted in #392. Owns every input to the
    /// visible-asset computation behind private fields, so a future cached
    /// view model (#347) is invalidated by construction rather than by a
    /// hand-maintained list of call sites. See [`LibraryBrowse`].
    browse: LibraryBrowse,
    /// The tag editor's unsubmitted text plus its autocomplete and
    /// focus-request state (#387). Owns the buffer/owner/highlight/flag
    /// cluster so the pieces cannot drift apart; see [`TagInput`].
    tag_input: TagInput,
    /// Cached `list_imports()`/`count_untracked()` for the sidebar's Imports
    /// section, refreshed in [`Self::reload_assets`] so the per-frame sidebar
    /// render never queries the catalog directly.
    imports: Vec<ImportInfo>,
    untracked_count: u64,
    /// The Develop edit buffer, the version it belongs to, and the
    /// version-scoped selection state that must be cleared whenever either
    /// changes (#393). Owns `working` behind a private field so a wholesale
    /// replacement cannot leave an open crop/mask overlay holding a stale copy
    /// — the `4958a84` failure mode. See [`DevelopVersionState`].
    develop: DevelopVersionState,
    /// Which of the Versions panel's two lists (History / Snapshots) is
    /// showing. Shell state, not develop state: it is a view toggle that
    /// survives photo and version switches and is read only by the panel's
    /// own render, so it carries no invariant with the develop data.
    versions_view: VersionsView,
    /// Typed-but-not-yet-created snapshot name. Unlike the two rename
    /// buffers it has no target to pair with — a snapshot does not exist
    /// until Create is pressed — so there is no id/buffer split to close.
    snapshot_name_input: String,
    /// Who owns the Develop canvas: the selected sidebar workspace *and* the
    /// crop or mask session that workspace entails, as one value. The
    /// workspace can no longer disagree with the live session, because the
    /// session is stored inside the workspace. See [`CanvasMode`].
    canvas: CanvasMode,
    /// The File → Import… flow: the open dialog, the background importer, and
    /// the options remembered between imports.
    import_flow: ImportFlow,
    status: String,
    /// Keybindings + general settings, with the destinations they persist to
    /// (#389). Holding the keymap destination here removed a compile-time
    /// test fork: `save_keymap` is now one code path for shipped and test builds.
    settings_flow: SettingsFlow,
    /// Update check + install workers, their persisted state, and the feed
    /// endpoint they query (#389). Holding the endpoint here removed the
    /// crate's other compile-time test fork.
    update_flow: UpdateFlow,
    /// Every modal overlay that is not its own flow: Settings, integrity
    /// results, Manage tags, and the two destructive confirmations. Each is
    /// `Some` exactly while open. See [`Overlays`].
    overlays: Overlays,
    /// Show the developer debug overlay (top-left). Session-only: resets to
    /// `false` on every launch, toggled from Settings > Developer or a keybind.
    debug_overlay: bool,
}

/// The button the user picked in the delete confirmation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeleteChoice {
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
    rows: Vec<(String, usize)>,
    /// Tag currently being renamed inline (its original name, so a Cancel or
    /// a collision can restore the row), and the in-progress edit text.
    renaming: Option<(String, String)>,
    /// Tag pending the destructive-delete confirmation, if any.
    confirm_delete: Option<String>,
    error: Option<String>,
}

impl ManageTagsOverlay {
    fn from_catalog(cat: &rpe_catalog::Catalog) -> Self {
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
    tab: SettingsTab,
    rows: Vec<KeybindingEdit>,
    /// Editable copy of `Settings::auto_check_updates`, applied on Apply/Done
    /// the same way keybinding edits are.
    auto_check_updates: bool,
    /// `Settings::auto_check_updates` as last saved, to detect unsaved edits.
    saved_auto_check_updates: bool,
    /// Editable copy of `Settings::clip_overlay_flash`, applied on Apply/Done
    /// the same way `auto_check_updates` is.
    clip_overlay_flash: bool,
    /// `Settings::clip_overlay_flash` as last saved, to detect unsaved edits.
    saved_clip_overlay_flash: bool,
    /// Current update channel, shown read-only (see `SettingsTab::Updates`).
    channel: settings::Channel,
    message: Option<String>,
    error: Option<String>,
    confirm: Option<SettingsConfirm>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SettingsTab {
    #[default]
    Keybindings,
    Updates,
    Developer,
}

#[derive(Clone)]
struct KeybindingEdit {
    id: String,
    context: &'static str,
    action: String,
    chord: String,
    saved_chord: String,
    default_chord: String,
    is_alternate: bool,
}

#[derive(Clone, Copy)]
enum SettingsConfirm {
    ResetDefaults,
    DiscardChanges,
}

impl SettingsOverlay {
    fn from_state(keymap: &Keymap, settings: &Settings) -> Self {
        Self {
            tab: SettingsTab::default(),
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
            channel: settings.channel,
            message: None,
            error: None,
            confirm: None,
        }
    }

    fn is_dirty(&self) -> bool {
        self.rows.iter().any(|row| row.chord != row.saved_chord)
            || self.auto_check_updates != self.saved_auto_check_updates
            || self.clip_overlay_flash != self.saved_clip_overlay_flash
    }

    fn mark_saved(&mut self) {
        for row in &mut self.rows {
            row.saved_chord = row.chord.clone();
        }
        self.saved_auto_check_updates = self.auto_check_updates;
        self.saved_clip_overlay_flash = self.clip_overlay_flash;
    }

    fn reset_defaults(&mut self) {
        for row in &mut self.rows {
            row.chord = row.default_chord.clone();
        }
        self.message =
            Some("Defaults restored in the editor; choose Apply or Done to save.".into());
        self.error = None;
    }

    fn max_binding_chars(&self) -> usize {
        self.rows
            .iter()
            .flat_map(|row| [&row.chord, &row.default_chord])
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(12)
            .max(12)
    }

    fn contexts(&self) -> Vec<&'static str> {
        let mut contexts = Vec::new();
        for row in &self.rows {
            if !contexts.contains(&row.context) {
                contexts.push(row.context);
            }
        }
        contexts
    }

    fn to_keymap(&self) -> Result<Keymap, String> {
        let entries: Vec<_> = self
            .rows
            .iter()
            .map(|row| (row.id.clone(), row.chord.clone()))
            .collect();
        Keymap::from_entries(&entries)
    }
}

/// Develop histogram display mode.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum HistogramView {
    /// Perceptual luminance only.
    Luma,
    /// Overlaid R/G/B channels.
    #[default]
    Rgb,
}

/// Which comparison shell is active. The shell is intentionally separate from
/// the image roles, so later culling views can reuse wipe/split with A/B assets.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum ComparisonShell {
    #[default]
    Single,
    Wipe,
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DisplayImage {
    After,
    Before,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct BeforeAfter {
    shell: ComparisonShell,
    toggled_before: bool,
    holding_before: bool,
    wipe: f32,
}

impl Default for BeforeAfter {
    fn default() -> Self {
        Self {
            shell: ComparisonShell::Single,
            toggled_before: false,
            holding_before: false,
            wipe: 0.5,
        }
    }
}

struct PreviewFrame<'a> {
    full: egui::Vec2,
    after_tex: &'a egui::TextureHandle,
    before_tex: Option<egui::TextureHandle>,
    compare: BeforeAfter,
    /// Which shown render the clipping overlay should classify: the identity
    /// (`asset`, `version`, `path`) that [`LivePreview::rgba_for`] resolves to
    /// a buffer, not the buffer itself. `None` when no overlay is visible this
    /// frame, so the painter does no clipping work at all.
    ///
    /// This used to carry the RGBA bytes **owned**: the painter needs
    /// `&mut self` while `rgba_for` borrows the preview immutably, so ~7 MB
    /// was cloned every frame the overlay was up purely to break that alias.
    /// It is an identity now because [`PreviewState::clip_split`] can hand the
    /// painter the borrowed buffer and `&mut` of the overlay cache as one
    /// disjoint pair, which is what the clone was standing in for.
    clip_source: Option<(AssetId, DevelopVersionId, &'a Path)>,
    /// `LivePreview::shown_generation`, matching `clip_source` — the clip
    /// overlay cache's invalidation key (rebuild when this changes).
    clip_generation: u64,
}

impl BeforeAfter {
    fn display(self) -> DisplayImage {
        if self.holding_before || self.toggled_before {
            DisplayImage::Before
        } else {
            DisplayImage::After
        }
    }

    fn needs_before(self) -> bool {
        self.display() == DisplayImage::Before || self.shell != ComparisonShell::Single
    }

    fn set_shell(&mut self, shell: ComparisonShell) {
        self.shell = shell;
        if shell != ComparisonShell::Single {
            self.toggled_before = false;
        }
    }
}

/// In-progress crop-mode state. Holds the rectangle and straighten angle
/// being edited (a full [`Crop`]) and what gesture the current pointer drag
/// is performing. Edits write through to `working.crop` as they settle (see
/// [`RpeApp::write_through_crop`]), so undo/redo works live inside the mode;
/// Esc reverts to `entered`.
struct CropEdit {
    crop: Crop,
    /// `working.crop` when the mode was entered — what Esc reverts to.
    entered: Option<Crop>,
    active: Option<CropDrag>,
    /// Selected aspect ratio. Only constrains resizing while `locked`; kept
    /// around when unlocked so the padlock can re-apply the last choice.
    ratio: crop::AspectRatio,
    /// Whether resize handles are constrained to `ratio` (Lightroom's padlock);
    /// `false` is free-form. Free-form is the absence of a lock, not a ratio.
    locked: bool,
    /// Pixel aspect (w/h) of the on-screen preview, refreshed each frame by the
    /// central panel. Cached here so the sidebar ratio controls — which run
    /// before the image is laid out — can convert a pixel ratio to the
    /// normalized rect ratio without the image rect in hand.
    img_aspect: f32,
}

impl CropEdit {
    /// Snap the rect to the active `ratio` (center-held, shrink-to-fit) using
    /// the cached preview aspect. Called whenever a lock engages or the ratio
    /// changes while locked.
    fn snap_to_ratio(&mut self) {
        self.crop = crop::fit_ratio(self.crop, self.ratio.normalized(self.img_aspect));
        self.refit_angle();
    }

    /// Re-fit the rect to its straighten angle after a reshape that doesn't
    /// know about rotation (ratio snap / flip), keeping the rotated footprint
    /// inside the image. A no-op when level.
    fn refit_angle(&mut self) {
        if self.crop.angle != 0.0 {
            self.crop = crop::fit_angle(self.crop, self.crop.angle, self.img_aspect);
        }
    }
}

/// The gesture an in-progress crop-mode pointer drag is performing.
#[derive(Clone, Copy)]
enum CropDrag {
    /// Reshaping or moving the rect via one of the nine handles.
    Resize(crop::Handle),
    /// Corner-anchor rotation: the straighten angle follows the pointer's
    /// sweep about the crop center. `base` is the state at drag start; each
    /// frame re-fits from it, so sweeping back toward level grows the rect
    /// back instead of ratcheting it smaller.
    Rotate { base: Crop, start_ptr: f32 },
    /// Ruler straighten: a line dragged along something that should be
    /// horizontal or vertical; on release the angle turns to match.
    Ruler {
        start: egui::Pos2,
        current: egui::Pos2,
    },
    /// Panning the (possibly zoomed-in) view: a press that hit neither a
    /// handle, the move-anchor, nor a rotate zone. Disambiguates "drag the
    /// crop rect" (via the center move-anchor) from "pan the view".
    Pan,
}

/// The `DevelopSettings` representation of an edited crop rect: a full-frame,
/// unrotated rect collapses to `None` so it stays a render passthrough.
fn settings_crop(crop: Crop) -> Option<Crop> {
    (!crop.is_full_frame()).then_some(crop)
}

/// The develop recipe the before/after compare renders for the "before" view:
/// the working crop and orientation (so framing lines up) with every tonal and
/// color edit reset to the as-shot baseline.
fn before_compare_settings(working: &DevelopSettings) -> DevelopSettings {
    DevelopSettings {
        crop: working.crop,
        orientation: working.orientation,
        ..DevelopSettings::default()
    }
}

/// The Develop recipe shown by Mask mode's before preview: every global edit,
/// crop/orientation, and unrelated mask stays intact; only the active mask's
/// application is omitted. Returning `None` for a stale index keeps the normal
/// edited preview visible rather than accidentally comparing a different mask.
fn mask_before_compare_settings(
    working: &DevelopSettings,
    active_mask: usize,
) -> Option<DevelopSettings> {
    let mut before = working.clone();
    (active_mask < before.masks.len()).then(|| {
        before.masks.remove(active_mask);
        before
    })
}

/// On macOS the `trash` crate defaults to `DeleteMethod::Finder`, which drives
/// Finder over AppleScript (`osascript`) — ~330 ms per file in practice, so a
/// multi-file "Delete from Disk" freezes the UI for seconds and can even hit an
/// AppleEvent timeout (issue #166). Forcing `NsFileManager` (`trashItemAtURL`)
/// is a direct Foundation call, ~35× faster (~9 ms/file), needs no Finder
/// automation permission, and still lands the file in the Trash (recoverable).
fn move_to_trash(path: &Path) -> Result<(), trash::Error> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut ctx = trash::TrashContext::default();
        ctx.set_delete_method(DeleteMethod::NsFileManager);
        ctx.delete(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::delete(path)
    }
}

/// GUI recovery follows [`rpe_catalog::rescan`]'s path-availability rule while
/// honoring a previously persisted missing flag. Observing this does not write
/// the flag; only an explicit rescan reconciles catalog state.
fn effective_missing(asset: &Asset) -> bool {
    asset.missing || !asset.path.exists()
}

/// A folder row trusts persisted descendant counts, but only infers current
/// unavailability when the represented folder path itself is absent.
fn folder_recovery_available(folder: &rpe_catalog::FolderNode) -> bool {
    folder.contains_missing() || folder.path.as_deref().is_some_and(|path| !path.exists())
}

/// The current brush settings for a masking session — Lightroom's Size,
/// Feather, Flow, and Density, plus the erase toggle. Mirror [`BrushStroke`]'s
/// per-stroke fields; every stroke started while these are set carries a copy,
/// so re-tuning the brush only affects strokes painted afterward.
#[derive(Clone, Copy)]
struct BrushParams {
    /// Radius as a fraction of the cropped frame's long edge (see [`BrushStroke::size`]).
    size: f32,
    feather: f32,
    flow: f32,
    density: f32,
    erase: bool,
    /// Lightroom's "Auto Mask" (see [`BrushStroke::auto_mask`]).
    auto_mask: bool,
}

impl Default for BrushParams {
    fn default() -> Self {
        BrushParams {
            size: 0.12,
            feather: 0.5,
            flow: 0.5,
            density: 1.0,
            erase: false,
            auto_mask: false,
        }
    }
}

/// In-progress masking-mode state (Develop only). Strokes write through to
/// `working.masks[active]` as they're painted, so undo/redo and the live render
/// pick them up like any other edit; the mode is dropped when the active asset
/// changes (masks are per-photo). `M` toggles it.
struct MaskEdit {
    /// Index into `working.masks`, or `None` until the first mask is created
    /// (on the first paint stroke or the "+ Add" button).
    active: Option<usize>,
    /// The live brush, carried across strokes for the session.
    brush: BrushParams,
    /// Whether a paint drag is in progress (so extends append to the current
    /// stroke rather than starting a new one).
    painting: bool,
    /// Tint painted pixels red to visualize coverage (Lightroom's mask overlay).
    show_overlay: bool,
    /// Sticky counterpart to the configurable hold-before action. This is
    /// session-only view state: it never enters [`DevelopSettings`] or History.
    preview_before: bool,
    /// Cached coverage-overlay texture, rebuilt only when the active mask value
    /// or the grid size changes — the `(strokes-hash, resolution)` cache key
    /// the issue calls for, realized as value-equality on the mask.
    overlay: Option<OverlayCache>,
    /// The gradient handle a pointer drag is moving, for Linear/Radial masks
    /// (`None` when not dragging one). Brush masks paint instead.
    handle_drag: Option<MaskHandle>,
    /// In-progress "grab anywhere inside a radial mask's body to move it"
    /// drag (`None` when not dragging one). Unlike a named handle — a small,
    /// precise target that's fine to snap under the cursor on grab — the body
    /// can be clicked anywhere inside a potentially large ellipse, so this
    /// remembers the click's offset from center and re-applies it each frame,
    /// translating by the exact pointer delta instead of jumping the ellipse
    /// to be centered under the cursor.
    body_drag: Option<BodyDrag>,
    /// Which component of the active mask the panel + preview edit (masks
    /// combine several components, Lightroom-style). Clamped to the mask's
    /// component count on use.
    active_component: usize,
}

/// Anchor state for a mask-body move drag (see [`MaskEdit::body_drag`]):
/// the pointer's normalized-frame position and the geometry's own anchor
/// (e.g. a radial's `center`) at the moment the drag was grabbed.
#[derive(Clone, Copy)]
struct BodyDrag {
    anchor_uv: [f32; 2],
    origin: [f32; 2],
}

/// A draggable handle on a gradient mask, in the develop preview.
#[derive(Clone, Copy, PartialEq)]
enum MaskHandle {
    /// Linear gradient endpoints.
    LinearStart,
    LinearEnd,
    /// Midpoint of the gradient line: dragging translates both endpoints
    /// together, preserving the gradient's direction and length — Lightroom's
    /// "move pin" for the graduated filter.
    LinearMove,
    /// Radial center (moves the ellipse), per-axis edge handles (resize), and a
    /// rotation handle off the ellipse edge (tilt).
    RadialCenter,
    RadialEdgeX,
    RadialEdgeY,
    RadialRotate,
    /// The feather boundary, a fixed diagonal point on the ring where the
    /// falloff begins (`1 - feather` of the way to the edge). Dragging it sets
    /// `feather` from the drop point's ellipse-normalized distance from
    /// center, so it can be dropped anywhere, not just back on the ring —
    /// Lightroom's draggable inner feather ellipse.
    RadialFeather,
    /// Rectangle: two opposite corners (drag either to move/resize the box).
    RectMin,
    RectMax,
}

/// A pixel-aware mask overlay matching one accepted live-preview generation.
struct OverlayCache {
    generation: u64,
    mask_index: usize,
    dims: (usize, usize),
    view: Crop,
    tex: egui::TextureHandle,
}

fn mask_overlay_image(coverage: &RenderedMaskCoverage) -> egui::ColorImage {
    let pixels = coverage
        .coverage
        .iter()
        .map(|&value| {
            let alpha = (value * OVERLAY_ALPHA).clamp(0.0, 1.0);
            egui::Color32::from_rgba_unmultiplied(255, 60, 60, (alpha * 255.0) as u8)
        })
        .collect();
    egui::ColorImage::new([coverage.width, coverage.height], pixels)
}

/// A rasterized clipping overlay, kept until the source buffer, visible ends,
/// or (while flashing) the flash phase change. Unlike `OverlayCache` this is
/// keyed by `LivePreview::shown_generation` rather than a value comparison —
/// there's no cheap equality check for a multi-megapixel RGBA buffer, so a
/// generation counter bumped on every new shown frame stands in for one.
struct ClipOverlayCache {
    generation: u64,
    modes: ClipModes,
    /// Discretized flash phase this was built for (`None` when flash is off);
    /// rebuilding once per discrete step, not continuously, keeps the flash
    /// from pinning the overlay texture upload to every frame.
    flash_step: Option<u32>,
    tex: egui::TextureHandle,
}

/// A masking-session control action, collected from the sidebar widgets and
/// applied after the layout closure so the widgets needn't borrow `self`.
enum MaskAction {
    Select(usize),
    Add,
    AddGeometry(MaskGeometry),
    Delete,
    /// Move the mask at `.0` to index `.1` in `working.masks`, changing which
    /// mask paints on top where they overlap (the render applies masks in Vec
    /// order, later ones over earlier ones).
    Move(usize, usize),
}

/// A component-level action within the active mask, collected from the widgets
/// and applied after the layout closure.
enum ComponentAction {
    Select(usize),
    /// Add a geometry component with the given combine op — Lightroom's
    /// Add/Subtract/Intersect tool rows create the component with its op preset
    /// (issue #267) instead of adding as Add then flipping the Combine dropdown.
    Add(MaskGeometry, CombineOp),
    Delete,
}

/// An empty brush geometry (strokes accumulate as painted) — the "Add: Brush"
/// default and the scaffold a lazily-created mask starts from.
fn empty_brush_geometry() -> MaskGeometry {
    MaskGeometry::Brush {
        strokes: Vec::new(),
    }
}

/// A centered linear gradient, a vertical band across the middle third of the
/// frame — a sensible starting point the user then drags into place.
fn default_linear_geometry() -> MaskGeometry {
    MaskGeometry::Linear {
        start: [0.5, 0.35],
        end: [0.5, 0.65],
    }
}

/// A centered radial gradient covering the middle of the frame, feathered.
fn default_radial_geometry() -> MaskGeometry {
    MaskGeometry::Radial {
        center: [0.5, 0.5],
        radius: [0.3, 0.3],
        feather: 0.5,
        angle: 0.0,
    }
}

/// A centered rectangle covering the middle half of the frame — the starting
/// box for "Intersect with → Rectangle" (constrain a mask to a region), which
/// the user then drags by its corners.
fn default_rect_geometry() -> MaskGeometry {
    MaskGeometry::Rect {
        min: [0.25, 0.25],
        max: [0.75, 0.75],
        feather: 0.0,
    }
}

/// Rotate a normalized-frame offset counter-clockwise by `angle` degrees — the
/// forward rotation `R(θ)` whose inverse the core's radial fill applies to the
/// sample point (`crates/rpe-core/src/mask.rs`). Used to place the rotated
/// ellipse's edge/rotate handles and draw its outline so the GUI matches the
/// coverage exactly.
fn rotate_uv(offset: [f32; 2], angle: f32) -> [f32; 2] {
    let (sin, cos) = angle.to_radians().sin_cos();
    [
        cos * offset[0] - sin * offset[1],
        sin * offset[0] + cos * offset[1],
    ]
}

/// Radius-fraction gap between a radial's `ry` edge and its rotation handle, in
/// normalized-frame units.
const RADIAL_ROTATE_GAP: f32 = 0.08;

/// The radial's ellipse-normalized distance of `uv` from `center` (0 = center,
/// 1 = the outer edge), mirroring `rpe_core::mask::fill_radial`'s falloff
/// test. Used both to hit-test "is this point inside the ellipse" (for body
/// dragging) and to derive `feather` from a dropped feather-handle position.
fn radial_ellipse_distance(uv: [f32; 2], center: [f32; 2], radius: [f32; 2], angle: f32) -> f32 {
    let (rx, ry) = (radius[0].max(1e-6), radius[1].max(1e-6));
    let dx = uv[0] - center[0];
    let dy = uv[1] - center[1];
    let (sin, cos) = angle.to_radians().sin_cos();
    let rot_x = cos * dx + sin * dy;
    let rot_y = -sin * dx + cos * dy;
    let (nx, ny) = (rot_x / rx, rot_y / ry);
    (nx * nx + ny * ny).sqrt()
}

/// The `feather` value (0..=1) such that the falloff's inner boundary passes
/// through `uv` — dropping the feather handle at `uv` sets feather directly
/// from its ellipse-normalized distance from center, so it can land anywhere,
/// not just back on the ring it started from.
fn radial_feather_at(uv: [f32; 2], center: [f32; 2], radius: [f32; 2], angle: f32) -> f32 {
    (1.0 - radial_ellipse_distance(uv, center, radius, angle)).clamp(0.0, 1.0)
}

/// `geometry`'s `center` if it is a [`MaskGeometry::Radial`] and `uv` falls
/// inside its ellipse (including the feathered ring, so a click anywhere the
/// mask visibly paints grabs the body) — the origin a body-move drag
/// translates from. `None` for any other geometry or an outside click; linear
/// and rect masks move only via their named handles, since they have no
/// bounded "inside" a click could land in.
fn radial_body_origin(geometry: &MaskGeometry, uv: [f32; 2]) -> Option<[f32; 2]> {
    match geometry {
        MaskGeometry::Radial {
            center,
            radius,
            angle,
            ..
        } if radial_ellipse_distance(uv, *center, *radius, *angle) <= 1.0 => Some(*center),
        _ => None,
    }
}

/// The draggable handles of a gradient geometry, as `(handle, uv)` pairs in
/// normalized final-frame coords. Empty for a brush (painted, not handle-driven).
fn mask_handles(geometry: &MaskGeometry) -> Vec<(MaskHandle, [f32; 2])> {
    match geometry {
        // Painted/baked coverage: no handles to drag.
        MaskGeometry::Brush { .. } | MaskGeometry::Raster { .. } => Vec::new(),
        MaskGeometry::Linear { start, end } => {
            vec![
                (MaskHandle::LinearStart, *start),
                (MaskHandle::LinearEnd, *end),
                (
                    MaskHandle::LinearMove,
                    [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5],
                ),
            ]
        }
        MaskGeometry::Radial {
            center,
            radius,
            angle,
            feather,
        } => {
            // Edge/rotate handles ride the rotated ellipse frame, so they track
            // the tilt (`angle` CCW). The rotate handle sits just past the ry
            // edge along the ellipse's own y-axis.
            let at = |off: [f32; 2]| {
                let r = rotate_uv(off, *angle);
                [center[0] + r[0], center[1] + r[1]]
            };
            // The feather handle rests on the diagonal at the falloff's inner
            // radius (`1 - feather` of the way out), so it visibly slides
            // toward the edge as feather shrinks to 0.
            let inner = 1.0 - feather.clamp(0.0, 1.0);
            let diag = std::f32::consts::FRAC_1_SQRT_2;
            vec![
                (MaskHandle::RadialCenter, *center),
                (MaskHandle::RadialEdgeX, at([radius[0], 0.0])),
                (MaskHandle::RadialEdgeY, at([0.0, radius[1]])),
                (
                    MaskHandle::RadialRotate,
                    at([0.0, -(radius[1] + RADIAL_ROTATE_GAP)]),
                ),
                (
                    MaskHandle::RadialFeather,
                    at([radius[0] * inner * diag, radius[1] * inner * diag]),
                ),
            ]
        }
        // Two opposite corners; dragging either moves/resizes the box.
        MaskGeometry::Rect { min, max, .. } => {
            vec![(MaskHandle::RectMin, *min), (MaskHandle::RectMax, *max)]
        }
    }
}

/// A short, human label for a mask's geometry type, for the mask list.
fn geometry_label(geometry: &MaskGeometry) -> &'static str {
    match geometry {
        MaskGeometry::Brush { .. } => "Brush",
        MaskGeometry::Linear { .. } => "Linear",
        MaskGeometry::Radial { .. } => "Radial",
        MaskGeometry::Rect { .. } => "Rectangle",
        // Rasters are named for the AI selection that baked them, not the
        // storage format. Catalogs written before #236 carry no source, and the
        // only selection that could have made them was Select Subject.
        MaskGeometry::Raster { source, .. } => match source {
            Some(s) => s.label(),
            None => "Subject",
        },
    }
}

/// A short label for a mask in the list: its first component's kind, plus a
/// count when it combines several.
fn mask_kind_label(mask: &Mask) -> String {
    match mask.components.split_first() {
        None => "empty".into(),
        Some((first, [])) => geometry_label(&first.geometry).into(),
        Some((first, rest)) => format!("{} +{}", geometry_label(&first.geometry), rest.len()),
    }
}

/// The Lightroom-style label for a combine op.
fn combine_op_label(op: CombineOp) -> &'static str {
    match op {
        CombineOp::Add => "Add",
        CombineOp::Subtract => "Subtract",
        CombineOp::Intersect => "Intersect",
    }
}

/// The label for a range channel.
fn range_channel_label(channel: RangeChannel) -> &'static str {
    match channel {
        RangeChannel::Luminance => "Luminance",
        RangeChannel::Red => "Red",
        RangeChannel::Green => "Green",
        RangeChannel::Blue => "Blue",
    }
}

/// Map a screen point to a normalized coordinate of the displayed (cropped,
/// oriented) frame — the space brush strokes are stored in. `img_rect` is the
/// on-screen image rect (already under zoom/pan), so this inverts the same
/// mapping `zoom::image_rect` produced, and painting works at any zoom/pan.
/// Values outside `[0,1]` mean the pointer is off the image (allowed: a stroke
/// may spill past the frame edge, and the rasterizer bounds it).
fn img_uv(img_rect: egui::Rect, screen: egui::Pos2) -> [f32; 2] {
    [
        (screen.x - img_rect.left()) / img_rect.width().max(1.0),
        (screen.y - img_rect.top()) / img_rect.height().max(1.0),
    ]
}

/// The photo's whole oriented frame in preview pixels, inferred from the
/// displayed (view-cropped) frame `full` (#270). Only the *ratio* matters to
/// the mask mapping below — both the anchor and view crops divide the same
/// oriented frame — so a preview-scale value is exact for this purpose; the
/// GUI has no need (and no cheap way) to know the sensor's true dimensions.
/// Self-consistent by construction: `view.final_dims(ow, oh) == (full.x,
/// full.y)`. Callers pass `img_rect.size()` for `full`: it is a uniform
/// scale of the true preview `full` size (`zoom::image_rect` never distorts
/// aspect ratio), so it carries the identical ratio.
fn oriented_from_view(full: egui::Vec2, view: Crop) -> (f32, f32) {
    (
        full.x / view.width.max(1e-6),
        full.y / view.height.max(1e-6),
    )
}

/// Pan delta for a middle-button drag over the preview: the frame's pointer
/// `delta` while the middle button is held and the pointer is within `area`,
/// otherwise zero. Middle-drag pans in every mode (see [`RpeApp::preview_image`])
/// — including while crop/masking owns the primary pointer — so it never paints
/// a stroke. A fixed navigation gesture, intentionally not rebindable.
fn middle_drag_delta(
    middle_down: bool,
    pointer: Option<egui::Pos2>,
    area: egui::Rect,
    delta: egui::Vec2,
) -> egui::Vec2 {
    if middle_down && pointer.is_some_and(|p| area.contains(p)) {
        delta
    } else {
        egui::Vec2::ZERO
    }
}

/// Peak alpha of the red coverage tint at full coverage (Lightroom-ish 50%).
const OVERLAY_ALPHA: f32 = 0.5;
/// Clip-overlay flash rate when `Settings.clip_overlay_flash` is enabled.
const CLIP_FLASH_RATE_HZ: f32 = 1.5;

/// Minimum normalized move between successive stroke samples, so a still
/// pointer held down doesn't bloat the stroke with duplicate points.
const MIN_STROKE_STEP: f32 = 0.002;

/// A crop-ratio control action, collected from the sidebar widgets and applied
/// after the layout closure so the nested combo box needn't borrow `self`.
enum RatioAction {
    Unlock,
    ToggleLock,
    Set(crop::AspectRatio),
    Flip,
}

/// In-memory undo/redo of develop adjustments for the active asset+version. A
/// continuous slider drag coalesces into a single step: a snapshot is only
/// taken when the edit *settles* (no pointer button held), so one drag isn't
/// 100 undo steps. Reset whenever the active asset OR the active Develop
/// version changes (#276) — an undo issued right after switching versions
/// must never undo the *other* version's last change.
struct EditHistory {
    /// The asset this history tracks (guards against applying it cross-asset).
    asset: Option<AssetId>,
    /// The Develop version this history tracks (guards against applying it
    /// cross-version after a version switch/create/delete, #276).
    version: Option<DevelopVersionId>,
    /// The last settled state — what the next edit is diffed against.
    settled: DevelopSettings,
    undo: Vec<DevelopSettings>,
    redo: Vec<DevelopSettings>,
    /// Explicit action classification wins over Auto until the edit settles.
    pending_action: DevelopAction,
}

impl Default for EditHistory {
    fn default() -> Self {
        Self {
            asset: None,
            version: None,
            settled: DevelopSettings::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            pending_action: DevelopAction::Auto,
        }
    }
}

impl RpeApp {
    fn new(catalog: Catalog) -> Self {
        Self::new_with_settings_path(catalog, settings::settings_path())
    }

    /// Constructs an app whose settings are loaded from, and later persisted to, one path.
    fn new_with_settings_path(catalog: Catalog, settings_path: Option<PathBuf>) -> Self {
        let keymap_report = Keymap::load_report();
        let keymap_warning = keymap_report.warning.clone();
        let mut app = RpeApp {
            session: Session::new(catalog),
            images: ImageStore::default(),
            preview_state: PreviewState::new(FILMSTRIP_DEFAULT_HEIGHT),
            export_flow: ExportFlow::default(),
            subject: subject_select::SubjectSelector::default(),
            diagnostics_dialog: None,
            #[cfg(test)]
            diagnostics_save_path: None,

            subject_error: None,
            assets: AssetSnapshot::default(),
            hidden_assets: Vec::new(),
            browse: LibraryBrowse::default(),
            tag_input: TagInput::default(),
            imports: Vec::new(),
            untracked_count: 0,
            develop: DevelopVersionState::default(),
            versions_view: VersionsView::History,
            snapshot_name_input: String::new(),
            canvas: CanvasMode::Edit,
            import_flow: ImportFlow::new(),
            status: String::new(),
            settings_flow: SettingsFlow::new(keymap_report.keymap, settings_path),
            update_flow: UpdateFlow::default(),
            overlays: Overlays::default(),
            debug_overlay: false,
        };
        app.reload_assets();
        app.status = if let Some(warning) = keymap_warning {
            format!("{} asset(s); {warning}", app.assets.len())
        } else {
            format!("{} asset(s)", app.assets.len())
        };
        app
    }

    /// Like [`RpeApp::new`], but surfaces an [`OpenReport`] from
    /// [`Catalog::open_with_report`] as a one-time status banner (e.g. "catalog
    /// upgraded from v1; backup saved to …") so open-time side effects aren't
    /// silent.
    fn new_with_report(catalog: Catalog, report: OpenReport) -> Self {
        let mut app = Self::new(catalog);
        if let Some(v) = report.migrated_from {
            let backup = report
                .premigration_backup
                .as_ref()
                .map(|b| format!("; backup saved to {}", b.path.display()))
                .unwrap_or_default();
            app.status = format!("catalog upgraded from v{v}{backup}");
        }
        app
    }

    fn reload_assets(&mut self) {
        self.assets
            .replace_all(self.session.catalog.all_assets().unwrap_or_default());
        self.hidden_assets = self.session.catalog.hidden_assets().unwrap_or_default();
        self.images.clear();
        self.imports = self.session.catalog.list_imports().unwrap_or_default();
        self.untracked_count = self.session.catalog.count_untracked().unwrap_or(0);
    }

    fn asset(&self, id: AssetId) -> Option<&Asset> {
        self.assets.get(id)
    }

    fn asset_mut(&mut self, id: AssetId) -> Option<&mut Asset> {
        self.assets.get_mut(id)
    }

    /// Delegates to [`LibraryBrowse`], which owns the filter state. These
    /// wrappers exist because the browsing methods need `self.assets` and
    /// nearly every call site already has `&self`.
    /// Distinct tags across the loaded catalog, sorted and deduped
    /// case-insensitively, for the filter bar's tag dropdown — offering only
    /// tags that actually exist avoids typos that would match nothing.
    fn distinct_tags(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut tags = Vec::new();
        for a in &self.assets {
            for t in &a.cull.tags {
                if seen.insert(t.to_ascii_lowercase()) {
                    tags.push(t.clone());
                }
            }
        }
        tags.sort_by_key(|t| t.to_ascii_lowercase());
        tags
    }

    fn visible_assets_ordered(&self) -> Vec<&Asset> {
        self.browse.visible_assets_ordered(&self.assets)
    }

    fn visible_asset_ids(&self) -> Vec<AssetId> {
        self.browse.visible_asset_ids(&self.assets)
    }

    fn selection_order(&self) -> Vec<AssetId> {
        self.browse.selection_order(&self.assets)
    }

    /// Each of these applies the browse-state change and then re-anchors the
    /// selection — the one thing [`LibraryBrowse`] can't do itself, since the
    /// selection lives in `session`.
    fn set_library_filter(&mut self, filter: Option<LibraryFilter>) {
        self.browse.set_library_filter(filter);
        self.after_filter_change();
    }

    fn set_cull_filter(&mut self, filter: CullFilter) {
        self.browse.set_cull_filter(filter);
        self.after_filter_change();
    }

    fn set_sort(&mut self, key: SortKey, order: SortOrder) {
        self.browse.set_sort(key, order);
        self.after_filter_change();
    }

    fn set_group_by(&mut self, group_by: Option<GroupBy>) {
        self.browse.set_group_by(group_by);
        self.after_filter_change();
    }

    /// Flips inter-group order only. Doesn't call `after_filter_change`:
    /// unlike `set_group_by`/`set_sort`, which change *what*/how many photos
    /// are visible or their within-section order, flipping section order
    /// can't invalidate the active selection.
    fn set_group_order(&mut self, order: SortOrder) {
        self.browse.set_group_order(order);
    }

    fn group_sections(&self, visible: &[&Asset]) -> Vec<(String, Vec<AssetId>)> {
        self.browse.group_sections(visible)
    }

    /// Re-anchor the selection after any filter change: keep it if it's still
    /// visible, move it to the first visible photo otherwise, clear it when
    /// nothing matches.
    fn after_filter_change(&mut self) {
        let visible = self.visible_asset_ids();
        if visible.is_empty() {
            self.session.select(Vec::new());
        } else if self
            .session
            .active_id()
            .is_some_and(|id| !visible.contains(&id))
        {
            self.session.set_active(visible[0]);
        }
        self.preview_state.filmstrip_mut().set_scrolled(None);
    }

    fn relink_missing_folder(&mut self, old_folder: PathBuf) {
        if let Some(new_folder) = platform::pick_folder() {
            self.run_relink(RelinkOptions {
                target: RelinkTarget::Folder(old_folder),
                search: RelinkSearch::Directory(new_folder),
                fan_out: true,
            });
        }
    }

    fn relink_missing_asset_from_file(&mut self, id: AssetId) {
        if let Some(file) = platform::pick_file() {
            self.run_relink(RelinkOptions {
                target: RelinkTarget::Asset(id),
                search: RelinkSearch::File(file),
                fan_out: true,
            });
        }
    }

    fn relink_missing_asset_from_folder(&mut self, id: AssetId) {
        if let Some(folder) = platform::pick_folder() {
            self.run_relink(RelinkOptions {
                target: RelinkTarget::Asset(id),
                search: RelinkSearch::Directory(folder),
                fan_out: true,
            });
        }
    }

    fn run_relink(&mut self, options: RelinkOptions) {
        match rpe_catalog::relink_with(&self.session.catalog, &options) {
            Ok(report) => self.apply_relink_report(report),
            Err(e) => self.status = format!("relink failed: {e}"),
        }
    }

    fn apply_relink_report(&mut self, report: RelinkReport) {
        let relinked = report.relinked.len();
        let still_missing = report.still_missing.len();
        let candidates = report.candidates_hashed;
        self.reload_assets();
        let filter = self.browse.library_filter().cloned();
        self.set_library_filter(filter);
        self.status = format!(
            "relinked {relinked}, {still_missing} still missing ({candidates} candidate(s) checked)"
        );
    }
}

/// The status line a finished import leaves behind (the same report line the
/// old blocking import showed, prefixed when the user stopped it early).
fn import_status(report: &rpe_catalog::ImportReport, cancelled: bool) -> String {
    let stopped = if cancelled { "import stopped — " } else { "" };
    let rolls = if report.rolls_detected > 0 {
        format!(
            ", {} roll(s) → {} frame(s)",
            report.rolls_detected, report.roll_frames_imported
        )
    } else {
        String::new()
    };
    let copied = if report.copied > 0 {
        format!(", copied {} file(s)", report.copied)
    } else {
        String::new()
    };
    let extracted = if report.rolls_extracted > 0 {
        format!(", extracted {} roll(s)", report.rolls_extracted)
    } else {
        String::new()
    };
    let restored = if report.restored > 0 {
        format!(", restored {} hidden", report.restored)
    } else {
        String::new()
    };
    format!(
        "{stopped}imported {}, skipped {} dup(s), {} failed{rolls}{copied}{extracted}{restored}",
        report.imported_count(),
        report.skipped_duplicates,
        report.failed.len()
    )
}

/// Sidebar row label for one import event: `YYYY-MM-DD HH:MM — <folder> (N)`,
/// or without the `— <folder>` part when no source was recorded. `<folder>`
/// is the source path's last component (falling back to the full string for
/// a path with none, e.g. a drive root).
fn import_row_label(info: &ImportInfo) -> String {
    let when = info.started_at.get(..16).unwrap_or(&info.started_at);
    let when = when.replacen('T', " ", 1);
    match &info.source {
        Some(source) => {
            let folder = std::path::Path::new(source)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| source.clone());
            format!("{when} — {folder} ({})", info.asset_count)
        }
        None => format!("{when} ({})", info.asset_count),
    }
}

/// A short one-line summary of a release's (Markdown) notes body, shown under
/// the "Update available" message in the Updates tab: the first non-empty
/// line, stripped of a leading Markdown heading marker, capped so a long
/// paragraph doesn't blow out the settings window.
fn notes_summary(notes: &str) -> String {
    const MAX_CHARS: usize = 160;
    let first_line = notes
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .trim_start_matches('#')
        .trim();
    truncate(first_line, MAX_CHARS)
}

impl RpeApp {
    // eframe 0.34 hands us the root `Ui` (not a `Context`); panels are shown
    // with `show_inside(ui)`. Called from `RpeAppState`'s `eframe::App` impl —
    // `RpeApp` itself only runs once a catalog is open.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.sync_working();
        self.handle_keys(&ctx);
        self.maybe_start_auto_check(&ctx);

        self.top_bar(ui);
        self.update_toast_ui(&ctx);

        match self.session.module() {
            Module::Library => self.library_view(ui, &ctx),
            Module::Develop => self.develop_view(ui, &ctx),
        }

        // The modal overlays live at the top level, so they surface over whichever module is active.
        self.import_overlay_ui(&ctx);
        self.export_overlay(&ctx);
        self.settings_overlay_ui(&ctx);
        self.integrity_overlay_ui(&ctx);
        self.diagnostics_overlay_ui(&ctx);
        self.manage_tags_overlay_ui(&ctx);
        self.delete_overlay_ui(&ctx);
        self.hide_folder_overlay_ui(&ctx);
        self.debug_overlay_ui(&ctx);
        self.pump_import();
        if let Some(outcome) = self.export_flow.exporter.poll() {
            self.status = outcome.summary();
        }
        self.pump_update_check();
        self.pump_update_install(&ctx);
        self.pump_subject_select();
        if self.export_flow.exporter.is_busy()
            || self.import_flow.importer.is_busy()
            || self.update_flow.checker.is_busy()
            || self.update_flow.installer.is_busy()
            || self.subject.is_busy()
        {
            ctx.request_repaint();
        }
    }

    fn develop_controls(&mut self, ui: &mut egui::Ui, id: AssetId) {
        self.develop_header_controls(ui, id);

        ui.separator();
        ui.label(egui::RichText::new("Develop tools").strong());
        ui.horizontal(|ui| {
            for (mode, label) in [
                (DevelopToolMode::Edit, "Edit"),
                (DevelopToolMode::Crop, "Crop"),
                (DevelopToolMode::Mask, "Mask"),
                (DevelopToolMode::Versions, "Versions"),
            ] {
                if ui
                    .selectable_label(self.tool_mode() == mode, label)
                    .clicked()
                {
                    self.set_develop_tool_mode(mode);
                }
            }
        });
        ui.small("Edits live-render immediately and save when each action settles.");

        if self.tool_mode() == DevelopToolMode::Versions {
            self.versions_controls(ui);
            return;
        }

        self.develop_compare_controls(ui);
        self.develop_crop_controls(ui);

        if self.tool_mode() != DevelopToolMode::Edit {
            if self.tool_mode() == DevelopToolMode::Mask {
                self.masking_controls(ui);
            }
            return;
        }

        self.develop_histogram(ui, id);

        // Holding Shift slows every slider for fine adjustment; double-clicking
        // a slider resets it to its default.
        let fine = ui.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::FineAdjust, i.modifiers)
        });

        // Make slider rails fill the (resizable) pane, leaving room for the value
        // box and label that egui lays out to their right.
        ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE).max(80.0);

        self.develop_profile_controls(ui);
        self.develop_wb_controls(ui, id, fine);

        let mut edited = self.develop_tone_controls(ui, fine);
        edited |= self.develop_detail_controls(ui, fine);
        if edited {
            self.stage_working(DevelopAction::Auto);
        }

        ui.separator();
        if ui.button("Reset develop").clicked() {
            self.develop
                .replace_working(DevelopSettings::default(), &mut self.canvas);
            self.stage_working(DevelopAction::Reset);
            self.commit_edit();
        }
    }

    /// Header/cull block: metadata heading, rating, flag, colour label, tags.
    fn develop_header_controls(&mut self, ui: &mut egui::Ui, id: AssetId) {
        // --- header / cull ---
        if let Some(a) = self.asset(id) {
            ui.heading(truncate(&a.display_name(), 28));
            ui.label(format!("{} {}", a.metadata.make, a.metadata.model));
            if let Some(iso) = a.metadata.iso {
                ui.label(format!(
                    "{} · f/{} · ISO {} · {}mm",
                    a.metadata.shutter_display().unwrap_or_default(),
                    a.metadata
                        .aperture
                        .map(|x| format!("{x:.1}"))
                        .unwrap_or_default(),
                    iso,
                    a.metadata
                        .focal_length
                        .map(|x| format!("{x:.0}"))
                        .unwrap_or_default(),
                ));
            }
        }
        ui.separator();

        // Rating
        let cur_rating = self.asset(id).map(|a| a.cull.rating).unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label("Rating");
            for s in 1..=5u8 {
                let filled = s <= cur_rating;
                if ui.selectable_label(filled, "★").clicked() {
                    self.toggle_rating(id, s);
                }
            }
        });

        // Flag
        let cur_flag = self
            .asset(id)
            .map(|a| a.cull.flag)
            .unwrap_or(Flag::Unflagged);
        ui.horizontal(|ui| {
            ui.label("Flag");
            if ui
                .selectable_label(cur_flag == Flag::Pick, "Pick")
                .clicked()
            {
                self.set_flag(id, Flag::Pick);
            }
            if ui
                .selectable_label(cur_flag == Flag::Reject, "Reject")
                .clicked()
            {
                self.set_flag(id, Flag::Reject);
            }
            if ui
                .selectable_label(cur_flag == Flag::Unflagged, "None")
                .clicked()
            {
                self.set_flag(id, Flag::Unflagged);
            }
        });

        // Color label
        let cur_label = self
            .asset(id)
            .map(|a| a.cull.label)
            .unwrap_or(ColorLabel::None);
        ui.horizontal(|ui| {
            ui.label("Color");
            egui::ComboBox::from_id_salt("label_combo")
                .selected_text(cur_label.as_str())
                .show_ui(ui, |ui| {
                    for l in [
                        ColorLabel::None,
                        ColorLabel::Red,
                        ColorLabel::Yellow,
                        ColorLabel::Green,
                        ColorLabel::Blue,
                        ColorLabel::Purple,
                    ] {
                        if ui.selectable_label(cur_label == l, l.as_str()).clicked() {
                            self.set_label(id, l);
                        }
                    }
                });
        });

        ui.separator();
        self.tag_editor(ui, id);
    }

    /// Before/after comparison controls (Single/Wipe/Split shells).
    fn develop_compare_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        let comparison_enabled = self.tool_mode() == DevelopToolMode::Edit;
        ui.add_enabled_ui(comparison_enabled, |ui| {
            ui.label(egui::RichText::new("Compare").strong());
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        self.preview_state.before_after().shell == ComparisonShell::Single,
                        "Single",
                    )
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Single);
                }
                if ui
                    .selectable_label(
                        self.preview_state.before_after().shell == ComparisonShell::Wipe,
                        "Wipe",
                    )
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Wipe);
                }
                if ui
                    .selectable_label(
                        self.preview_state.before_after().shell == ComparisonShell::Split,
                        "Split",
                    )
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Split);
                }
            });
            if self.preview_state.before_after().shell == ComparisonShell::Single {
                let label = if self.preview_state.before_after().toggled_before {
                    "Show after"
                } else {
                    "Show before"
                };
                if ui
                    .button(label)
                    .on_hover_text("Toggle the develop preview between edited and unedited")
                    .clicked()
                {
                    self.toggle_before();
                }
            } else if self.preview_state.before_after().toggled_before {
                self.preview_state.before_after_mut().toggled_before = false;
            }
            if self.preview_state.before_after().shell == ComparisonShell::Wipe {
                ui.add(
                    egui::Slider::new(&mut self.preview_state.before_after_mut().wipe, 0.0..=1.0)
                        .show_value(false),
                );
            }
        });
    }

    /// Crop workspace: enter/apply/cancel/reset, orientation, aspect ratio.
    fn develop_crop_controls(&mut self, ui: &mut egui::Ui) {
        // --- Crop workspace ---
        if self.tool_mode() == DevelopToolMode::Crop {
            ui.horizontal(|ui| {
                ui.label("Crop");
                if self.crop_edit().is_some() {
                    if ui
                        .button("Apply")
                        .on_hover_text("Apply the crop and exit crop mode")
                        .clicked()
                    {
                        self.set_develop_tool_mode(DevelopToolMode::Edit);
                    }
                    if ui
                        .button("Cancel")
                        .on_hover_text("Revert to the pre-crop-mode crop and exit")
                        .clicked()
                    {
                        self.cancel_crop();
                    }
                    if ui
                        .button("Reset")
                        .on_hover_text("Reset the crop to the full frame")
                        .clicked()
                    {
                        self.reset_crop_edit();
                    }
                } else if ui.button("Crop").on_hover_text("Enter crop mode").clicked() {
                    self.set_develop_tool_mode(DevelopToolMode::Crop);
                }
            });

            ui.horizontal(|ui| {
                ui.label("Orient");
                if ui
                    .button("⟲")
                    .on_hover_text("Rotate 90° counter-clockwise")
                    .clicked()
                {
                    self.apply_orientation_delta(Orientation::Rotate270);
                }
                if ui
                    .button("⟳")
                    .on_hover_text("Rotate 90° clockwise")
                    .clicked()
                {
                    self.apply_orientation_delta(Orientation::Rotate90);
                }
                if ui
                    .button("↔")
                    .on_hover_text("Mirror horizontally")
                    .clicked()
                {
                    self.apply_orientation_delta(Orientation::MirrorHorizontal);
                }
                if ui.button("↕").on_hover_text("Mirror vertically").clicked() {
                    self.apply_orientation_delta(Orientation::MirrorVertical);
                }
            });

            // Aspect-ratio row (crop mode only): padlock + preset picker + flip. The
            // widgets only record an action so the nested combo box doesn't borrow
            // `self`; it's applied once the row closes.
            if let Some((ratio, locked)) = self.crop_edit().map(|e| (e.ratio, e.locked)) {
                let mut action = None;
                ui.horizontal(|ui| {
                    ui.label("Aspect");
                    if ui
                        .selectable_label(locked, if locked { "🔒" } else { "🔓" })
                        .on_hover_text(if locked {
                            "Unlock — resize freely"
                        } else {
                            "Lock resizing to the selected ratio"
                        })
                        .clicked()
                    {
                        action = Some(RatioAction::ToggleLock);
                    }
                    let selected = if locked {
                        ratio.label()
                    } else {
                        "Free".to_string()
                    };
                    egui::ComboBox::from_id_salt("crop_ratio")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(!locked, "Free").clicked() {
                                action = Some(RatioAction::Unlock);
                            }
                            for r in crop::AspectRatio::PRESETS {
                                if ui
                                    .selectable_label(locked && r == ratio, r.label())
                                    .clicked()
                                {
                                    action = Some(RatioAction::Set(r));
                                }
                            }
                        });
                    if ui
                        .add_enabled(ratio.is_flippable(), egui::Button::new("Flip"))
                        .on_hover_text("Swap the ratio's orientation")
                        .clicked()
                    {
                        action = Some(RatioAction::Flip);
                    }
                });
                match action {
                    Some(RatioAction::Unlock) => self.unlock_crop(),
                    Some(RatioAction::ToggleLock) => self.toggle_crop_lock(),
                    Some(RatioAction::Set(r)) => self.set_crop_ratio(r),
                    Some(RatioAction::Flip) => self.flip_crop_ratio(),
                    None => {}
                }
            }
        }
    }

    /// Live-render histogram with per-channel clip summary and sticky toggles.
    fn develop_histogram(&mut self, ui: &mut egui::Ui, id: AssetId) {
        // --- Histogram (of the live render, so it reflects every edit) ---
        ui.horizontal(|ui| {
            ui.label("Histogram");
            ui.selectable_value(
                self.preview_state.hist_view_mut(),
                HistogramView::Luma,
                "Luma",
            );
            ui.selectable_value(
                self.preview_state.hist_view_mut(),
                HistogramView::Rgb,
                "RGB",
            );
        });
        // Keyed on the active Develop version too, so the histogram never
        // shows a stale read from the previously-active version (#276).
        let version = self.develop.working_version.unwrap_or(-1);
        let hist = self
            .asset(id)
            .and_then(|a| self.preview_state.preview().histogram(id, version, &a.path));
        if let Some(hist) = hist {
            // The histogram's own edge bins already tell us per-channel clip
            // membership (bin 0 = clipped-low, bin `bins-1` = clipped-high) —
            // cheaper than a second full-image scan just for the triangle
            // color. This is an OR-across-pixels summary only ("does R clip
            // anywhere"), not the per-pixel co-occurrence table the image
            // overlay needs (see `ClipSummary`'s doc comment).
            let last = hist.r.len().saturating_sub(1);
            let clips = |bins: &[u32]| bins.first().copied().unwrap_or(0) > 0;
            let clips_high = |bins: &[u32]| bins.get(last).copied().unwrap_or(0) > 0;
            let summary = ClipSummary {
                high_channels: (clips_high(&hist.r) as u8) << 2
                    | (clips_high(&hist.g) as u8) << 1
                    | (clips_high(&hist.b) as u8),
                low_channels: (clips(&hist.r) as u8) << 2
                    | (clips(&hist.g) as u8) << 1
                    | (clips(&hist.b) as u8),
            };
            if let Some(end) = draw_histogram(ui, hist, self.preview_state.hist_view(), summary) {
                match end {
                    ClipEnd::High => self.preview_state.clip_mut().toggle_sticky_high(),
                    ClipEnd::Low => self.preview_state.clip_mut().toggle_sticky_low(),
                }
            }
        } else {
            // No render yet — keep the layout stable with an empty frame.
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 4.0, egui::Color32::from_gray(20));
        }
    }

    /// Profile picker (Camera / Monochrome / Linear base look).
    fn develop_profile_controls(&mut self, ui: &mut egui::Ui) {
        // --- Profile (the base look everything else sits on) ---
        let profile_label = |p: Profile| match p {
            Profile::Camera => "Camera default",
            Profile::Monochrome => "Monochrome (B&W)",
            Profile::Linear => "Linear (none)",
        };
        let before = self.develop.working().profile;
        let working = self.develop.working_mut();
        ui.horizontal(|ui| {
            ui.label("Profile");
            egui::ComboBox::from_id_salt("develop_profile")
                .selected_text(profile_label(working.profile))
                .show_ui(ui, |ui| {
                    for p in Profile::ALL {
                        ui.selectable_value(&mut working.profile, p, profile_label(p));
                    }
                });
        });
        if self.develop.working().profile != before {
            self.stage_working(DevelopAction::Auto);
        }
    }

    /// White balance: As-shot / Custom with Temp and Tint sliders.
    fn develop_wb_controls(&mut self, ui: &mut egui::Ui, id: AssetId, fine: bool) {
        // --- White balance ---
        // The camera's as-shot WB as a Lightroom-scale (temperature, tint)
        // label, so the panel can show the numbers in As-shot mode and seed
        // Custom from them (#38). Uses `Calibration::default()` to match the
        // preview renderer (`CpuRenderer::default()`); feeding this label into a
        // Custom WB reproduces the As-shot render exactly (see
        // `render::effective_wb` and its `as_shot_equals_custom_at_calibrated_label`
        // test).
        let (label_temp, label_tint) = self
            .asset(id)
            .map(|a| {
                let c = a.metadata.wb_coeffs;
                let (t0, tint0) = rpe_core::color::estimate_temp_tint(
                    &a.metadata.color_matrix,
                    [c[0], c[1], c[2]],
                );
                rpe_core::calibration::Calibration::default().as_shot_wb_label(t0, tint0)
            })
            .unwrap_or((5500.0, 0.0));

        let mut changed = false;
        let (mut is_custom, mut temp, mut tint) = match self.develop.working().white_balance {
            WhiteBalance::AsShot => (false, label_temp, label_tint),
            WhiteBalance::Custom { temperature, tint } => (true, temperature, tint),
        };
        ui.horizontal(|ui| {
            ui.label("White balance");
            if ui.selectable_label(!is_custom, "As shot").clicked() && is_custom {
                is_custom = false;
                changed = true;
            }
            if ui.selectable_label(is_custom, "Custom").clicked() && !is_custom {
                is_custom = true;
                changed = true;
            }
        });
        // Temp/tint show in both modes (Lightroom always shows the numbers); in
        // As-shot they display the camera's reading. Editing either converts to
        // Custom, seeded from the as-shot label already loaded into temp/tint.
        // The slider helper maps the wide Kelvin range logarithmically so
        // mid-drag sensitivity stays usable near daylight; double-click resets
        // to the as-shot value.
        let temp_changed = slider(
            ui,
            "Temp (K)",
            &mut temp,
            2000.0..=50000.0,
            label_temp,
            fine,
        );
        let tint_changed = slider(ui, "Tint", &mut tint, -150.0..=150.0, label_tint, fine);
        if (temp_changed || tint_changed) && !is_custom {
            is_custom = true; // editing WB while As-shot converts to Custom, like Lightroom
        }
        changed |= temp_changed || tint_changed;
        if changed {
            self.develop.working_mut().white_balance = if is_custom {
                WhiteBalance::Custom {
                    temperature: temp,
                    tint,
                }
            } else {
                WhiteBalance::AsShot
            };
            self.stage_working(DevelopAction::Auto);
        }
    }

    /// Tone/colour sliders (exposure, contrast, HSL-ish, colour grading).
    /// Returns whether any control changed, for the caller to stage once.
    fn develop_tone_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        // --- Tone / color sliders ---
        // Defaults drive double-click-to-reset; every adjustment defaults to 0.
        let d = DevelopSettings::default();
        let w = self.develop.working_mut();
        let mut edited = false;
        let (exposure_changed, exposure_resp) = slider_with_response(
            ui,
            "Exposure",
            &mut w.exposure,
            -5.0..=5.0,
            d.exposure,
            fine,
        );
        edited |= exposure_changed;
        edited |= slider(
            ui,
            "Contrast",
            &mut w.contrast,
            -100.0..=100.0,
            d.contrast,
            fine,
        );
        edited |= slider(
            ui,
            "Highlights",
            &mut w.highlights,
            -100.0..=100.0,
            d.highlights,
            fine,
        );
        edited |= slider(
            ui,
            "Shadows",
            &mut w.shadows,
            -100.0..=100.0,
            d.shadows,
            fine,
        );
        let (whites_changed, whites_resp) =
            slider_with_response(ui, "Whites", &mut w.whites, -100.0..=100.0, d.whites, fine);
        edited |= whites_changed;
        let (blacks_changed, blacks_resp) =
            slider_with_response(ui, "Blacks", &mut w.blacks, -100.0..=100.0, d.blacks, fine);
        edited |= blacks_changed;

        // Alt-drag Whites/Blacks/Exposure previews the clipping overlay
        // (Lightroom-style): Whites -> highlight only, Blacks -> shadow only,
        // Exposure -> both (it can push either end). Transient, recomputed
        // every frame this panel runs - stored in `ClipOverlayState`'s alt inputs
        // (not resolved into final visibility here) because this panel is
        // skipped entirely in Develop fullscreen mode (no sidebar), while the
        // hold hotkey and sticky toggle must still work there; the final
        // `ClipOverlayState::resolve` call happens unconditionally in
        // `develop_view` instead, reading these as inputs.
        let clip_gesture = ui.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::ClippingPreview, i.modifiers)
        });
        let exposure_dragging = clip_gesture && exposure_resp.is_pointer_button_down_on();
        self.preview_state.clip_mut().set_alt(
            (clip_gesture && whites_resp.is_pointer_button_down_on()) || exposure_dragging,
            (clip_gesture && blacks_resp.is_pointer_button_down_on()) || exposure_dragging,
        );
        ui.separator();
        // Vibrance/Saturation span −100..+100 — −100 fully desaturates (the
        // standard Lightroom/Capture One convention), not a 0 floor.
        edited |= slider(
            ui,
            "Vibrance",
            &mut w.vibrance,
            -100.0..=100.0,
            d.vibrance,
            fine,
        );
        edited |= slider(
            ui,
            "Saturation",
            &mut w.saturation,
            -100.0..=100.0,
            d.saturation,
            fine,
        );
        edited |= slider(ui, "Dehaze", &mut w.dehaze, -100.0..=100.0, d.dehaze, fine);

        ui.separator();
        ui.label("Color Grading");
        edited |= color_grading_controls(
            ui,
            &mut w.color_grade,
            self.preview_state.grade_band_mut(),
            fine,
        );

        edited
    }

    /// Detail panel: AI denoise, sharpening, and manual noise reduction.
    /// Returns whether any control changed, for the caller to stage once.
    fn develop_detail_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        // --- Detail (sharpening) ---
        // Lightroom's Detail panel, with its raw-file defaults pre-applied
        // (capture sharpening). Holding the mask-preview modifier (Alt) while
        // dragging Masking swaps the preview for the edge-mask overlay:
        // white = sharpened, black = suppressed.
        let d = DevelopSettings::default();
        let w = self.develop.working_mut();
        let mut edited = false;
        ui.separator();
        ui.label("Detail");
        ui.horizontal(|ui| {
            let response = ui.checkbox(&mut w.ai_denoise.enabled, "Denoise");
            edited |= response.changed();
            response.on_hover_text(
                "Denoise — run the cached AI denoiser; manual Color/Luminance NR is disabled while on",
            );
            ui.small("?").on_hover_text(
                "AI Denoise runs once per photo in the background and blends the cached result",
            );
        });
        edited |= slider(
            ui,
            "AI Amount",
            &mut w.ai_denoise.amount,
            0.0..=100.0,
            d.ai_denoise.amount,
            fine,
        );
        edited |= slider(
            ui,
            "Amount",
            &mut w.sharpen.amount,
            0.0..=150.0,
            d.sharpen.amount,
            fine,
        );
        edited |= slider(
            ui,
            "Radius",
            &mut w.sharpen.radius,
            0.5..=3.0,
            d.sharpen.radius,
            fine,
        );
        edited |= slider(
            ui,
            "Detail",
            &mut w.sharpen.detail,
            0.0..=100.0,
            d.sharpen.detail,
            fine,
        );
        let (masking_changed, masking_resp) = slider_with_response(
            ui,
            "Masking",
            &mut w.sharpen.masking,
            0.0..=100.0,
            d.sharpen.masking,
            fine,
        );
        edited |= masking_changed;
        let mask_gesture = ui.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::SharpenMaskPreview, i.modifiers)
        });
        self.preview_state
            .set_sharpen_mask_view(mask_gesture && masking_resp.is_pointer_button_down_on());

        ui.add_enabled_ui(!w.ai_denoise.enabled, |ui| {
            edited |= slider(ui, "Color", &mut w.color_nr, 0.0..=100.0, d.color_nr, fine);
            edited |= slider(
                ui,
                "Luminance",
                &mut w.luma_nr,
                0.0..=100.0,
                d.luma_nr,
                fine,
            );
        });

        edited
    }

    /// The Masking panel section: enter/leave the tool, pick/add/delete masks,
    /// tune the brush, and edit the active mask's local adjustments. Painting
    /// itself happens over the preview (see [`Self::mask_interact_and_paint`]).
    fn masking_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Masking").strong());
            if self.mask_edit().is_some() {
                if ui
                    .button("Done")
                    .on_hover_text("Leave masking (M)")
                    .clicked()
                {
                    self.set_develop_tool_mode(DevelopToolMode::Edit);
                }
            } else {
                // Cold entry: start any mask type in one click. Brush opens a
                // paintable session (mask created on the first stroke); Linear
                // and Radial enter masking *and* drop that gradient in place, so
                // creating a gradient no longer requires a Brush detour first.
                let crop_free = self.crop_edit().is_none();
                if ui
                    .add_enabled(crop_free, egui::Button::new("Brush"))
                    .on_hover_text("Start a painted brush mask (M)")
                    .clicked()
                {
                    self.enter_mask_mode();
                }
                if ui
                    .add_enabled(crop_free, egui::Button::new("Linear"))
                    .on_hover_text("Start a linear gradient mask — drag its handles on the photo")
                    .clicked()
                {
                    self.start_geometry_mask(default_linear_geometry());
                }
                if ui
                    .add_enabled(crop_free, egui::Button::new("Radial"))
                    .on_hover_text("Start a radial gradient mask — drag its handles on the photo")
                    .clicked()
                {
                    self.start_geometry_mask(default_radial_geometry());
                }
            }
        });
        if self.mask_edit().is_none() {
            return;
        }
        ui.small("Brush masks paint on drag; gradient masks drag their handles. Ctrl+wheel zooms.");

        let has_active_mask = self
            .mask_edit()
            .as_ref()
            .and_then(|edit| edit.active)
            .is_some_and(|index| index < self.develop.working().masks.len());
        let showing_mask_before = self.mask_before_preview_active();
        let before_label = if showing_mask_before {
            "Show mask after"
        } else {
            "Show mask before"
        };
        if ui
            .add_enabled(has_active_mask, egui::Button::new(before_label))
            .on_hover_text(
                "Compare without the active mask; hold the configured Hold before shortcut for a momentary preview",
            )
            .clicked()
        {
            self.toggle_mask_before_preview();
        }

        // Select Subject needs the active photo's file to render for the
        // model; captured here so the row closures below stay borrow-simple.
        let subject_input = self
            .session
            .active_id()
            .and_then(|id| self.asset(id).map(|a| (id, a.path.clone())));
        let subject_busy = self.subject.is_busy();

        // --- mask list (layer rows; overlap order matters) ---
        let count = self.develop.working().masks.len();
        let active = self.mask_edit().and_then(|e| e.active);
        let mut mask_action: Option<MaskAction> = None;
        self.masking_mask_list(
            ui,
            count,
            active,
            &subject_input,
            subject_busy,
            &mut mask_action,
        );

        // --- active-mask editor ---
        if let Some(idx) = active.filter(|&i| i < count) {
            self.masking_active_mask_editor(
                ui,
                idx,
                &subject_input,
                subject_busy,
                &mut mask_action,
            );
        } else {
            ui.small("No mask yet — add a Brush, Linear, or Radial mask above.");
        }

        match mask_action {
            Some(MaskAction::Select(i)) => {
                if let Some(edit) = self.mask_edit_mut() {
                    edit.active = Some(i);
                    edit.active_component = 0;
                    edit.handle_drag = None;
                    edit.overlay = None;
                }
            }
            Some(MaskAction::Add) => self.add_brush_mask(),
            Some(MaskAction::AddGeometry(g)) => self.add_geometry_mask(g),
            Some(MaskAction::Delete) => self.delete_active_mask(),
            Some(MaskAction::Move(from, to)) => self.move_mask(from, to),
            None => {}
        }
    }

    /// The mask layer list, Add/AI-Select row, subject status, and coverage
    /// overlay toggle. Records any pick/add/reorder into `mask_action`.
    #[allow(clippy::type_complexity)]
    fn masking_mask_list(
        &mut self,
        ui: &mut egui::Ui,
        count: usize,
        active: Option<usize>,
        subject_input: &Option<(AssetId, std::path::PathBuf)>,
        subject_busy: bool,
        mask_action: &mut Option<MaskAction>,
    ) {
        if count > 1 {
            ui.small("Masks apply top-to-bottom; a lower row paints over the ones above it where they overlap.");
        }
        for i in 0..count {
            ui.horizontal(|ui| {
                let kind = mask_kind_label(&self.develop.working().masks[i]);
                if ui
                    .selectable_label(active == Some(i), format!("{} · {kind}", i + 1))
                    .clicked()
                {
                    *mask_action = Some(MaskAction::Select(i));
                }
                // Reorder controls: ▲ moves a mask earlier (painted under), ▼
                // later (painted on top). Disabled at the ends.
                if ui
                    .add_enabled(i > 0, egui::Button::new("▲").small())
                    .on_hover_text("Move up (apply earlier / under)")
                    .clicked()
                {
                    *mask_action = Some(MaskAction::Move(i, i - 1));
                }
                if ui
                    .add_enabled(i + 1 < count, egui::Button::new("▼").small())
                    .on_hover_text("Move down (apply later / on top)")
                    .clicked()
                {
                    *mask_action = Some(MaskAction::Move(i, i + 1));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Add:");
            if ui
                .button("Brush")
                .on_hover_text("A painted brush mask")
                .clicked()
            {
                *mask_action = Some(MaskAction::Add);
            }
            if ui
                .button("Linear")
                .on_hover_text("A linear gradient — drag its handles on the photo")
                .clicked()
            {
                *mask_action = Some(MaskAction::AddGeometry(default_linear_geometry()));
            }
            if ui
                .button("Radial")
                .on_hover_text("A radial (elliptical) gradient — drag its handles on the photo")
                .clicked()
            {
                *mask_action = Some(MaskAction::AddGeometry(default_radial_geometry()));
            }
            if let Some((id, path)) = &subject_input {
                // One menu for every AI selection (#236), rather than a button
                // per target — the Add row is already wide, and this is the
                // shape Lightroom's "Create Mask" list uses.
                ui.menu_button("AI Select ⏷", |ui| {
                    for ai in subject_select::AiTarget::ALL {
                        if ui
                            .add_enabled(!subject_busy, egui::Button::new(ai.label()))
                            .on_hover_text(ai.tooltip())
                            .clicked()
                        {
                            self.subject_error = None;
                            self.subject.start(
                                ui.ctx(),
                                path.clone(),
                                self.develop.working().clone(),
                                subject_select::SubjectTarget {
                                    asset: *id,
                                    kind: subject_select::SubjectTargetKind::NewMask,
                                    // A new mask's single component is the base; op is ignored.
                                    op: CombineOp::Add,
                                    ai,
                                    anchor: self.develop.working().crop.unwrap_or_default(),
                                },
                            );
                            ui.close();
                        }
                    }
                });
            }
        });

        // Select Subject progress/error, next to the buttons that start it.
        if let Some(status) = self.subject.status() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label(status);
            });
        }
        if let Some(err) = &self.subject_error {
            ui.colored_label(ui.visuals().error_fg_color, format!("AI Select: {err}"));
        }

        // Overlay toggle.
        let mut show_overlay = self.mask_edit().is_some_and(|e| e.show_overlay);
        if ui
            .checkbox(&mut show_overlay, "Show coverage overlay")
            .changed()
        {
            if let Some(edit) = self.mask_edit_mut() {
                edit.show_overlay = show_overlay;
            }
        }
    }

    /// The active mask's editor: delete/invert/opacity, the component list and
    /// operation menus, the active component, and its local adjustments.
    #[allow(clippy::type_complexity)]
    fn masking_active_mask_editor(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        subject_input: &Option<(AssetId, std::path::PathBuf)>,
        subject_busy: bool,
        mask_action: &mut Option<MaskAction>,
    ) {
        {
            ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE).max(80.0);
            let fine = ui.input(|i| {
                self.settings_flow
                    .keymap
                    .gesture_active(MouseGesture::FineAdjust, i.modifiers)
            });
            let mut changed = false;
            let mut comp_action: Option<ComponentAction> = None;

            ui.horizontal(|ui| {
                if ui.button("Delete mask").clicked() {
                    *mask_action = Some(MaskAction::Delete);
                }
                let m = &mut self.develop.working_mut().masks[idx];
                changed |= ui
                    .checkbox(&mut m.invert, "Invert")
                    .on_hover_text("Adjust everywhere the mask does not cover")
                    .changed();
            });

            changed |= slider(
                ui,
                "Opacity",
                &mut self.develop.working_mut().masks[idx].opacity,
                0.0..=1.0,
                1.0,
                fine,
            );

            // --- component list (Lightroom's combine model) ---
            ui.separator();
            ui.label(egui::RichText::new("Components").strong());
            let ncomp = self.develop.working().masks[idx].components.len();
            let ci = self
                .mask_edit()
                .as_ref()
                .map_or(0, |e| e.active_component)
                .min(ncomp.saturating_sub(1));
            ui.horizontal_wrapped(|ui| {
                for c in 0..ncomp {
                    let comp = &self.develop.working().masks[idx].components[c];
                    let label = if c == 0 {
                        geometry_label(&comp.geometry).to_string()
                    } else {
                        format!(
                            "{} {}",
                            combine_op_label(comp.op),
                            geometry_label(&comp.geometry)
                        )
                    };
                    if ui.selectable_label(ci == c, label).clicked() {
                        comp_action = Some(ComponentAction::Select(c));
                    }
                }
            });
            // Each operation is a compact menu whose choices create a component
            // with that operation preset. This keeps the Lightroom workflow
            // discoverable without expanding the panel by one row per operation.
            for op in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
                if let Some(action) =
                    self.component_operation_menu(ui, idx, op, subject_input.clone(), subject_busy)
                {
                    comp_action = Some(action);
                }
            }
            if ncomp > 1 && ui.button("Remove component").clicked() {
                comp_action = Some(ComponentAction::Delete);
            }

            // --- active component: combine op, invert, geometry controls ---
            changed |= self.masking_active_component(ui, idx, ci, ncomp, fine);

            // --- local adjustments (reuse the develop slider widgets) ---
            changed |= self.masking_local_adjustments(ui, idx, fine);

            if changed {
                self.stage_working(DevelopAction::Mask);
            }

            match comp_action {
                Some(ComponentAction::Select(c)) => {
                    if let Some(edit) = self.mask_edit_mut() {
                        edit.active_component = c;
                        edit.handle_drag = None;
                        edit.overlay = None;
                    }
                }
                Some(ComponentAction::Add(g, op)) => self.add_component(g, op),
                Some(ComponentAction::Delete) => self.delete_active_component(),
                None => {}
            }
        }
    }

    /// The active component's controls: combine op, invert, brush/geometry
    /// params, and range refinement. Returns whether anything changed.
    fn masking_active_component(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        ci: usize,
        ncomp: usize,
        fine: bool,
    ) -> bool {
        let mut changed = false;
        if ci < ncomp {
            if ci > 0 {
                let mut op = self.develop.working().masks[idx].components[ci].op;
                egui::ComboBox::from_label("Combine")
                    .selected_text(combine_op_label(op))
                    .show_ui(ui, |ui| {
                        for o in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
                            ui.selectable_value(&mut op, o, combine_op_label(o));
                        }
                    });
                if op != self.develop.working().masks[idx].components[ci].op {
                    self.develop.working_mut().masks[idx].components[ci].op = op;
                    changed = true;
                }
            }
            changed |= ui
                .checkbox(
                    &mut self.develop.working_mut().masks[idx].components[ci].invert,
                    "Invert this component",
                )
                .changed();

            let is_brush = matches!(
                self.develop.working_mut().masks[idx].components[ci].geometry,
                MaskGeometry::Brush { .. }
            );
            if is_brush {
                ui.label("Brush");
                let bd = BrushParams::default();
                // `brush` (mask_edit) and the masks Vec are disjoint fields.
                let brush = &mut self.mask_edit_mut().expect("masking").brush;
                slider(ui, "Size", &mut brush.size, 0.005..=0.5, bd.size, fine);
                slider(
                    ui,
                    "Feather",
                    &mut brush.feather,
                    0.0..=1.0,
                    bd.feather,
                    fine,
                );
                slider(ui, "Flow", &mut brush.flow, 0.0..=1.0, bd.flow, fine);
                slider(
                    ui,
                    "Density",
                    &mut brush.density,
                    0.0..=1.0,
                    bd.density,
                    fine,
                );
                ui.checkbox(&mut brush.erase, "Erase")
                    .on_hover_text("Subtract strokes from this component");
                ui.checkbox(&mut brush.auto_mask, "Auto Mask")
                    .on_hover_text(
                        "Auto Mask — limit each dab to colors like the one under the brush \
                         center, so strokes stop at edges",
                    );
            } else {
                ui.small("Drag the handles on the photo to position it.");
                match &mut self.develop.working_mut().masks[idx].components[ci].geometry {
                    MaskGeometry::Radial { feather, .. } => {
                        changed |= slider(ui, "Feather", feather, 0.0..=1.0, 0.5, fine);
                    }
                    MaskGeometry::Rect { feather, .. } => {
                        changed |= slider(ui, "Feather", feather, 0.0..=1.0, 0.0, fine);
                    }
                    _ => {}
                }
            }

            // --- range refinement (luminance/color) ---
            ui.separator();
            let mut has_range = self.develop.working().masks[idx].components[ci]
                .range
                .is_some();
            if ui
                .checkbox(&mut has_range, "Range")
                .on_hover_text("Keep coverage only where the pixel's luminance/color is in range")
                .changed()
            {
                self.develop.working_mut().masks[idx].components[ci].range =
                    has_range.then(RangeMask::default);
                changed = true;
            }
            if let Some(range) = &mut self.develop.working_mut().masks[idx].components[ci].range {
                let mut channel = range.channel;
                egui::ComboBox::from_label("Channel")
                    .selected_text(range_channel_label(channel))
                    .show_ui(ui, |ui| {
                        for ch in [
                            RangeChannel::Luminance,
                            RangeChannel::Red,
                            RangeChannel::Green,
                            RangeChannel::Blue,
                        ] {
                            ui.selectable_value(&mut channel, ch, range_channel_label(ch));
                        }
                    });
                if channel != range.channel {
                    range.channel = channel;
                    changed = true;
                }
                changed |= slider(ui, "Low", &mut range.low, 0.0..=1.0, 0.0, fine);
                changed |= slider(ui, "High", &mut range.high, 0.0..=1.0, 1.0, fine);
                changed |= slider(
                    ui,
                    "Range feather",
                    &mut range.feather,
                    0.0..=1.0,
                    0.25,
                    fine,
                );
            }
        }

        changed
    }

    /// The active mask's local adjustment sliders (tone, colour, grading,
    /// effects, detail). Returns whether any slider changed.
    fn masking_local_adjustments(&mut self, ui: &mut egui::Ui, idx: usize, fine: bool) -> bool {
        let mut changed = false;
        ui.separator();
        ui.label("Adjustments");
        let d = LocalAdjustments::default();
        let a = &mut self.develop.working_mut().masks[idx].adjustments;
        changed |= slider(
            ui,
            "Exposure",
            &mut a.exposure,
            -5.0..=5.0,
            d.exposure,
            fine,
        );
        changed |= slider(
            ui,
            "Contrast",
            &mut a.contrast,
            -100.0..=100.0,
            d.contrast,
            fine,
        );
        changed |= slider(
            ui,
            "Highlights",
            &mut a.highlights,
            -100.0..=100.0,
            d.highlights,
            fine,
        );
        changed |= slider(
            ui,
            "Shadows",
            &mut a.shadows,
            -100.0..=100.0,
            d.shadows,
            fine,
        );
        changed |= slider(ui, "Whites", &mut a.whites, -100.0..=100.0, d.whites, fine);
        changed |= slider(ui, "Blacks", &mut a.blacks, -100.0..=100.0, d.blacks, fine);

        // Lightroom's mask "Color" group. Temp/Tint are relative
        // −100..+100 shifts here, not the global panel's absolute Kelvin —
        // a mask has no illuminant of its own to be absolute about. The
        // labels "Tint" and "Dehaze" repeat the global panel's, which is
        // safe (and already the pattern for Exposure/Contrast/…):
        // `develop_controls` returns into this panel instead of drawing the
        // global sliders, so the two never render in the same frame.
        ui.separator();
        ui.label("Color");
        changed |= slider(ui, "Temp", &mut a.temp, -100.0..=100.0, d.temp, fine);
        changed |= slider(ui, "Tint", &mut a.tint, -100.0..=100.0, d.tint, fine);
        changed |= slider(ui, "Hue", &mut a.hue, -100.0..=100.0, d.hue, fine);
        changed |= slider(
            ui,
            "Vibrance",
            &mut a.vibrance,
            -100.0..=100.0,
            d.vibrance,
            fine,
        );
        changed |= slider(
            ui,
            "Saturation",
            &mut a.saturation,
            -100.0..=100.0,
            d.saturation,
            fine,
        );

        ui.separator();
        ui.label("Color Grading");
        changed |= color_grading_controls(
            ui,
            &mut a.color_grade,
            self.preview_state.grade_band_mut(),
            fine,
        );

        ui.separator();
        ui.label("Effects");
        changed |= slider(ui, "Dehaze", &mut a.dehaze, -100.0..=100.0, d.dehaze, fine);

        ui.separator();
        ui.label("Detail");
        changed |= slider(
            ui,
            "Local Sharpness",
            &mut a.sharpness,
            0.0..=100.0,
            d.sharpness,
            fine,
        );
        changed |= slider(ui, "Local Noise", &mut a.noise, 0.0..=100.0, d.noise, fine);

        changed
    }

    /// Dispatch keyboard shortcuts. `InputContext::App` actions (e.g. the
    /// debug-overlay toggle) fire regardless of module or active asset;
    /// Develop/Crop actions only fire in Develop with a photo selected.
    ///
    /// Note: `Action::Undo`/`Action::Redo` and the rotate/mirror actions are
    /// also `InputContext::App` per [`Action::default_context`], but are
    /// dispatched below in the Develop-only loop rather than here, so they
    /// remain Develop-scoped as undo/redo always have been — none of them has
    /// meaning in the Library module today (there's nothing to undo or
    /// reorient outside an edit session). `InputContext::App` is what makes
    /// them fire in both the Develop and Crop query contexts below, since
    /// crop mode should stay rotatable. Widening their module scope is a
    /// separate change; this function only adds a home for App actions that
    /// genuinely are module-independent.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        // A focused text box owns the keyboard: shortcuts must not fire while
        // the user is typing.
        if ctx.text_edit_focused() {
            self.preview_state.before_after_mut().holding_before = false;
            return;
        }

        for action in ctx.input(|i| self.settings_flow.keymap.actions(InputContext::App, i)) {
            if action == Action::ToggleDebugOverlay {
                self.debug_overlay = !self.debug_overlay;
            }
            if action == Action::OpenImport {
                self.open_import_overlay();
            }
            if action == Action::CheckForUpdates {
                self.start_update_check(ctx, false);
            }
            if action == Action::SelectAll {
                let order = self.selection_order();
                self.session.select_all(&order);
            }
            if action == Action::DeletePhotos {
                self.open_delete_prompt();
            }
            if action == Action::FocusTagField && self.tag_editor_will_render() {
                self.tag_input.request_focus();
            }
        }

        // Esc collapses a Library multi-selection back to the active photo.
        // Handled here rather than as a rebindable binding because Esc is an
        // overloaded modal exit (crop-cancel in Crop, fullscreen-exit in
        // Develop); an App-context Esc binding would collide with those in the
        // keymap's overlap check. Only consumes Esc while actually multi-selected.
        if self.session.module() == Module::Library
            && self.session.selection_len() > 1
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.session.clear_selection();
        }

        if self.session.module() != Module::Develop {
            return;
        }
        // Develop/Crop actions only make sense with a photo in focus; batch
        // cull targets are resolved per-action from the selection.
        let Some(_id) = self.session.active_id() else {
            return;
        };

        let context = if self.crop_edit().is_some() {
            InputContext::Crop
        } else {
            InputContext::Develop
        };
        self.preview_state.before_after_mut().holding_before = ctx.input(|i| {
            self.settings_flow
                .keymap
                .action_active(context, i, Action::HoldBefore)
        });
        let actions = ctx.input(|i| self.settings_flow.keymap.actions(context, i));
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        for action in actions {
            match action {
                Action::Undo => self.undo(),
                Action::Redo => self.redo(),
                Action::CropCommit => self.set_develop_tool_mode(DevelopToolMode::Edit),
                Action::CropCancel => {
                    self.cancel_crop();
                    self.set_develop_tool_mode(DevelopToolMode::Edit);
                }
                Action::CropFlipRatio => self.flip_crop_ratio(),
                Action::EnterCropMode => {
                    let target = if self.tool_mode() == DevelopToolMode::Crop {
                        DevelopToolMode::Edit
                    } else {
                        DevelopToolMode::Crop
                    };
                    self.set_develop_tool_mode(target);
                }
                Action::ToggleMaskMode => self.toggle_mask_mode(),
                Action::NavigatePrevious => self.navigate(-1),
                Action::NavigateNext => self.navigate(1),
                Action::ZoomIn => self.preview_state.zoom_mut().zoom_by(zoom::KEY_STEP, None),
                Action::ZoomOut => self
                    .preview_state
                    .zoom_mut()
                    .zoom_by(1.0 / zoom::KEY_STEP, None),
                Action::ToggleZoom => self.preview_state.zoom_mut().toggle(pointer),
                Action::ToggleBeforeAfter => self.toggle_before(),
                Action::HoldBefore => {}
                Action::ClipToggle => self.toggle_clip_sticky(),
                Action::ClipHold => {}
                Action::Rate(stars) => self.rate_selection(stars),
                Action::Flag(flag) => self.flag_selection(flag),
                Action::ToggleFullscreen => {
                    self.preview_state.filmstrip_mut().toggle_fullscreen();
                }
                Action::RotateLeft => self.apply_orientation_delta(Orientation::Rotate270),
                Action::RotateRight => self.apply_orientation_delta(Orientation::Rotate90),
                Action::MirrorHorizontal => {
                    self.apply_orientation_delta(Orientation::MirrorHorizontal)
                }
                Action::MirrorVertical => self.apply_orientation_delta(Orientation::MirrorVertical),
                // Dispatched above, unconditionally, before the Develop gate.
                Action::ToggleDebugOverlay => {}
                Action::OpenImport => {}
                Action::CheckForUpdates => {}
                Action::SelectAll => {}
                Action::DeletePhotos => {}
                Action::FocusTagField => {}
            }
        }

        // Esc dismisses fullscreen (a modal-style exit, so it's handled here
        // rather than as a rebindable binding — Esc is crop-cancel in Crop
        // context). Only consumes the key while actually fullscreen.
        if self.preview_state.filmstrip().fullscreen()
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.preview_state.filmstrip_mut().set_fullscreen(false);
        }
    }

    /// Top-left developer overlay: frame timing, build/version metadata, and
    /// memory use. Read-only (no interactive widgets), so it never steals
    /// focus/clicks from the photo.
    fn debug_overlay_ui(&mut self, ctx: &egui::Context) {
        if !self.debug_overlay {
            return;
        }
        // Without this, FPS/memory only update on input, not on a timer.
        // Throttled (not every frame) so the overlay doesn't pin the app to
        // continuous redraws for as long as it's open.
        ctx.request_repaint_after(std::time::Duration::from_millis(200));

        let rows = self.debug_overlay_rows(ctx);
        egui::Area::new(egui::Id::new("debug_overlay"))
            .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 48.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    for (label, value) in rows {
                        if value.is_empty() {
                            ui.strong(label);
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(label);
                                ui.monospace(value);
                            });
                        }
                    }
                });
            });
    }

    /// Metric rows for the debug overlay, grouped under section headers (a
    /// header row has an empty value). Adding a metric is just pushing another
    /// row here — no new abstraction needed.
    fn debug_overlay_rows(&self, ctx: &egui::Context) -> Vec<(String, String)> {
        let mut rows = Vec::new();

        rows.push(("Timing".into(), String::new()));
        let dt = ctx.input(|i| i.stable_dt);
        rows.push((
            "frame".into(),
            format!("{:.1} ms ({:.0} fps)", dt * 1000.0, 1.0 / dt),
        ));
        rows.push((
            "render".into(),
            match self.preview_state.preview().last_render_ms() {
                Some(ms) => format!("{ms:.1} ms"),
                None => "n/a".into(),
            },
        ));

        rows.push(("Build".into(), String::new()));
        rows.push(("version".into(), env!("CARGO_PKG_VERSION").into()));
        rows.push((
            "profile".into(),
            if cfg!(debug_assertions) {
                "debug".into()
            } else {
                "release".into()
            },
        ));
        rows.push((
            "git".into(),
            std::hint::black_box(GIT_SHA_MARKER)
                .strip_prefix("rpe-git-sha:")
                .unwrap_or(GIT_SHA_MARKER)
                .into(),
        ));

        rows.push(("Memory".into(), String::new()));
        rows.push((
            "mem".into(),
            match memory_stats::memory_stats() {
                Some(stats) => format!("{:.1} MiB", stats.physical_mem as f64 / (1024.0 * 1024.0)),
                None => "n/a".into(),
            },
        ));

        rows
    }
}

fn asset_preview_full_size(asset: &Asset) -> egui::Vec2 {
    let size = egui::vec2(asset.metadata.width as f32, asset.metadata.height as f32);
    if asset.metadata.orientation.swaps_dimensions() {
        egui::vec2(size.y, size.x)
    } else {
        size
    }
}

fn wheel_step_from_lines(delta_y: f32) -> isize {
    if delta_y < 0.0 {
        1
    } else if delta_y > 0.0 {
        -1
    } else {
        0
    }
}

fn consume_point_wheel_steps(points: &mut f32) -> isize {
    const POINTS_PER_PHOTO: f32 = 120.0;

    let mut steps = 0isize;
    while *points >= POINTS_PER_PHOTO {
        steps += 1;
        *points -= POINTS_PER_PHOTO;
    }
    while *points <= -POINTS_PER_PHOTO {
        steps -= 1;
        *points += POINTS_PER_PHOTO;
    }
    steps
}
fn comparison_badge(ui: &egui::Ui, pos: egui::Pos2, label: &str) {
    let rect = egui::Rect::from_min_size(pos + egui::vec2(8.0, 8.0), egui::vec2(58.0, 22.0));
    ui.painter()
        .rect_filled(rect, 4.0, egui::Color32::from_black_alpha(170));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
}

fn settings_binding_cell(ui: &mut egui::Ui, row: &mut KeybindingEdit, binding_width: f32) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut row.chord)
                .desired_width(binding_width)
                .hint_text("Unbound"),
        );
        if ui
            .small_button("x")
            .on_hover_text("Clear binding")
            .clicked()
        {
            row.chord.clear();
        }
        if ui
            .small_button("Reset")
            .on_hover_text("Restore this binding to its default")
            .clicked()
        {
            row.chord = row.default_chord.clone();
        }
    });
}
/// Default export filename: the source's stem with `format`'s extension
/// (e.g. `IMG_1234.CR2` → `IMG_1234.jpg`).
fn export_filename(original: &str, format: ExportFormat) -> String {
    let stem = std::path::Path::new(original)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export");
    format!("{stem}.{}", format.extension())
}

/// A destination path for `name` in `dir` that clashes with neither an existing
/// file nor another job in the same batch (tracked in `used`): `name`, else
/// `stem-1.ext`, `-2`, … So two selected photos sharing a stem, or a re-export
/// into the same folder, never silently overwrite. Names claimed here are added
/// to `used`.
fn unique_export_path(
    dir: &Path,
    name: &str,
    used: &mut std::collections::HashSet<PathBuf>,
) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    for n in 0.. {
        let candidate = match (n, ext) {
            (0, _) => name.to_string(),
            (n, Some(e)) => format!("{stem}-{n}.{e}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let path = dir.join(candidate);
        if !used.contains(&path) && !path.exists() {
            used.insert(path.clone());
            return path;
        }
    }
    unreachable!("0.. yields a free name")
}

// ---- small view helpers ------------------------------------------------

/// Greppable marker embedded in the release binary so packaging can verify a
/// real git SHA survived the build (see `scripts/check_git_sha.py`). At
/// `opt-level = 3` (this workspace's release profile, independent of LTO)
/// rustc/LLVM proves the string is never observably read and drops the data
/// entirely — neither `#[used] static` (vs. `const`) nor routing the read
/// through `debug_overlay_rows` is sufficient on its own. The read site must
/// wrap this in `std::hint::black_box` to defeat that; `#[used]` is kept as
/// defense in depth against the static itself being dropped if the read site
/// ever changes.
#[used]
static GIT_SHA_MARKER: &str = concat!("rpe-git-sha:", env!("RPE_GIT_SHA"));

/// Fraction of a drag applied in fine-adjustment mode (Shift held), so small
/// mouse movements translate to small value changes.
const FINE_ADJUST_SCALE: f32 = 0.2;

/// Horizontal space (px) reserved to the right of a slider rail for its value
/// box and text label, so the rail itself can fill the rest of the pane.
const SLIDER_LABEL_RESERVE: f32 = 140.0;

/// Initial height (px) of the Develop filmstrip panel, used only to seed the
/// very first render (#323 made the panel resizable — after that, the live
/// height comes from `RpeApp::filmstrip_height`, which tracks the user's
/// drag). Matches the pre-#323 fixed height so existing sessions don't jump.
const FILMSTRIP_DEFAULT_HEIGHT: f32 = 106.0;

/// Minimum height (px) the Develop filmstrip panel can be dragged to. A bit
/// below the pre-#323 fixed height (106px): enough for a legible thumbnail
/// plus the rating/flag row, without the thumbnail collapsing to unreadable.
const FILMSTRIP_MIN_HEIGHT: f32 = 90.0;

/// Maximum height (px) the Develop filmstrip panel can be dragged to. Large
/// enough for a genuinely useful "browse at a glance" strip (Lightroom's own
/// filmstrip caps out in a similar range) while still leaving the central
/// preview and the develop controls sidebar usable on a typical display.
const FILMSTRIP_MAX_HEIGHT: f32 = 320.0;

/// Height (px) reserved below a filmstrip cell's thumbnail for the
/// always-visible rating/flag row (#8 follow-up — the filmstrip previously
/// showed no cull metadata). Fixed regardless of panel height so the row
/// stays legible at every size in [`FILMSTRIP_MIN_HEIGHT`,
/// `FILMSTRIP_MAX_HEIGHT`]; see [`RpeApp::filmstrip_thumb_height`].
const FILMSTRIP_METADATA_ROW_HEIGHT: f32 = 40.0;

/// Height (pt) of the zoom readout strip under the develop preview.
const ZOOM_BAR_HEIGHT: f32 = 22.0;

/// Width (pt) of the Library folder-tree collapse/expand triangle slot. Leaf
/// folders reserve the same width so every label lines up regardless of whether
/// a row can be collapsed (#230).
const FOLDER_TOGGLE_WIDTH: f32 = 14.0;

/// The asset `delta` steps away from `active` in `assets` order (the order the
/// Library grid shows). `None` when `active` isn't in the list or the step
/// walks off an end — navigation stops there rather than wrapping.
fn neighbor(assets: &[AssetId], active: AssetId, delta: isize) -> Option<AssetId> {
    let idx = assets.iter().position(|id| *id == active)?;
    idx.checked_add_signed(delta)
        .and_then(|i| assets.get(i))
        .copied()
}

/// How many *new* import-grid thumbnails may decode in one frame. Cached ones
/// are free; fresh embedded-JPEG decodes are what would stall the UI.
const IMPORT_THUMB_BUDGET: usize = 4;

/// How many new Library thumbnails may decode in one frame. Keep this small:
/// filter changes can reveal many uncached photos, and decoding is synchronous.
const LIBRARY_THUMB_BUDGET: usize = 4;

/// One cell of the import grid: a thumbnail (budgeted lazy decode), a checkbox
/// with the filename, and an "in catalog" marker on rows that can't re-import.
fn import_cell(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    images: &mut ImageStore,
    cand: &rpe_catalog::ScanCandidate,
    checked: &mut bool,
    budget: &mut usize,
) {
    let cell_w = 150.0;
    let thumb_h = 100.0;
    let name = cand
        .path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    ui.allocate_ui(egui::vec2(cell_w, thumb_h + 40.0), |ui| {
        ui.vertical(|ui| {
            let cached = images.path_thumb_cached(&cand.path);
            let tex = if cached {
                images.path_thumb(ctx, &cand.path)
            } else if *budget > 0 {
                *budget -= 1;
                images.path_thumb(ctx, &cand.path)
            } else {
                None // pending: over this frame's decode budget
            };
            let clicked = if let Some(tex) = tex {
                let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, thumb_h));
                let mut img =
                    egui::Image::new(SizedTexture::new(tex.id(), size)).maintain_aspect_ratio(true);
                if cand.already_imported {
                    // Grayed like Lightroom's suspected duplicates.
                    img = img.tint(egui::Color32::from_gray(100));
                }
                ui.add(egui::Button::image(img).selected(*checked))
                    .on_hover_text(&name)
                    .clicked()
            } else {
                let label = if cached { "(no preview)" } else { "…" };
                ui.add_sized(
                    egui::vec2(cell_w, thumb_h),
                    egui::Button::new(label).selected(*checked),
                )
                .on_hover_text(&name)
                .clicked()
            };

            if cand.already_imported {
                let mut dummy = false;
                ui.add_enabled(false, egui::Checkbox::new(&mut dummy, truncate(&name, 16)));
                ui.small("already in catalog");
            } else {
                ui.checkbox(checked, truncate(&name, 16));
                if clicked {
                    *checked = !*checked;
                }
            }
        });
    });
}

/// Human-readable file size for the import summary.
fn fmt_bytes(b: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let b = b as f64;
    if b >= 1000.0 * MB {
        format!("{:.2} GB", b / (1000.0 * MB))
    } else {
        format!("{:.1} MB", b / MB)
    }
}

/// One-line hover description for a develop-panel slider, keyed by its label.
/// Every label passed to [`slider`]/[`slider_with_response`] must have an
/// entry here — `slider_description_is_complete` (in `mod smoke`) renders the
/// full develop and masking panels and fails if any rendered slider's label
/// falls through to `None`, so a new control can't ship without a tooltip.
/// Format: `"<Name> — <what it does>"`.
fn slider_description(label: &str) -> Option<&'static str> {
    Some(match label {
        "Temp (K)" => "Temp (K) — white balance color temperature in Kelvin",
        // Shared by the global WB panel and the mask panel's relative shift;
        // the two never render together, so one entry serves both.
        "Tint" => "Tint — green↔magenta white-balance shift",
        "Temp" => "Temp — warms or cools the masked area (blue↔yellow)",
        "Hue" => "Hue — rotates the masked area's colors around the color wheel",
        "Exposure" => "Exposure — overall brightness in stops",
        "Contrast" => "Contrast — spread between midtone highlights and shadows",
        "Highlights" => "Highlights — recovers or darkens the brightest tones",
        "Shadows" => "Shadows — lifts or deepens the darkest tones",
        "Whites" => "Whites — sets the white clipping point",
        "Blacks" => "Blacks — sets the black clipping point",
        "Vibrance" => "Vibrance — boosts muted colors while protecting skin tones",
        "Saturation" => "Saturation — boosts all colors' intensity equally",
        "Dehaze" => "Dehaze — cuts atmospheric haze and adds local contrast",
        "Grade Hue" => "Grade Hue — tint color for the selected tonal band's wheel",
        "Grade Saturation" => {
            "Grade Saturation — tint strength for the selected band; 0 disables the wheel"
        }
        "Grade Luminance" => {
            "Grade Luminance — brightens or darkens the selected tonal band"
        }
        "Blending" => "Blending — how much the shadow/midtone/highlight bands overlap",
        "Balance" => "Balance — shifts the crossovers; positive gives highlights more reach",
        "Local Sharpness" => {
            "Local Sharpness — adds extra edge sharpening within the masked area"
        }
        "Local Noise" => "Local Noise — denoises the masked area independently of the global Detail panel",
        "Amount" => "Amount — sharpening strength",
        "Radius" => "Radius — size of the sharpened edge detail",
        "Detail" => "Detail — how strongly sharpening affects fine texture vs. edges",
        "Masking" => "Masking — limits sharpening to edges, protecting flat areas",
        "AI Amount" => "AI Amount — blends the cached machine-learning denoise plate into the photo",
        "Opacity" => "Opacity — overall strength multiplier for this mask's adjustments",
        "Color" => "Color — reduces colored speckle; 25 matches the automatic default. Best judged at 100% zoom.",
        "Luminance" => "Luminance — smooths brightness grain; 0 preserves original detail. Best judged at 100% zoom.",
        "Size" => "Size — brush diameter",
        "Feather" => "Feather — softness of the brush or mask edge",
        "Flow" => "Flow — how much effect each stroke pass applies",
        "Density" => "Density — maximum strength a stroke can build up to",
        "Low" => "Low — lower bound of the range mask",
        "High" => "High — upper bound of the range mask",
        "Range feather" => "Range feather — softness at the range mask's edge",
        _ => return None,
    })
}

fn color_grading_controls(
    ui: &mut egui::Ui,
    grade: &mut ColorGrade,
    band: &mut GradeBand,
    fine: bool,
) -> bool {
    ui.horizontal(|ui| {
        for (candidate, label) in [
            (GradeBand::Shadows, "Shadows"),
            (GradeBand::Midtones, "Midtones"),
            (GradeBand::Highlights, "Highlights"),
            (GradeBand::Global, "Global"),
        ] {
            if ui.selectable_label(*band == candidate, label).clicked() {
                *band = candidate;
            }
        }
    });

    let mut changed = false;
    let wheel = match band {
        GradeBand::Shadows => &mut grade.shadows,
        GradeBand::Midtones => &mut grade.midtones,
        GradeBand::Highlights => &mut grade.highlights,
        GradeBand::Global => &mut grade.global,
    };
    ui.vertical_centered(|ui| {
        let size = ui.available_width().clamp(80.0, 140.0);
        changed |= color_wheel(
            ui,
            "grade_color_wheel",
            &mut wheel.hue,
            &mut wheel.sat,
            size,
        )
        .changed();
    });
    changed |= slider(ui, "Grade Hue", &mut wheel.hue, 0.0..=360.0, 0.0, fine);
    changed |= slider(
        ui,
        "Grade Saturation",
        &mut wheel.sat,
        0.0..=100.0,
        0.0,
        fine,
    );
    changed |= slider(
        ui,
        "Grade Luminance",
        &mut wheel.luma,
        -100.0..=100.0,
        0.0,
        fine,
    );
    changed |= slider(ui, "Blending", &mut grade.blending, 0.0..=100.0, 50.0, fine);
    changed |= slider(ui, "Balance", &mut grade.balance, -100.0..=100.0, 0.0, fine);
    changed
}

/// A develop adjustment slider with three ergonomic extras over a bare
/// [`egui::Slider`]: **double-click resets** to `default`, holding Shift (`fine`)
/// slows the drag for precise tweaks, and positive values carry an explicit `+`
/// sign. Returns whether `value` changed.
fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    fine: bool,
) -> bool {
    slider_with_response(ui, label, value, range, default, fine).0
}

/// [`slider`], additionally handing back the rail's [`egui::Response`] — for
/// callers that key behavior off the interaction itself (e.g. the Masking
/// slider's held-modifier mask overlay).
fn slider_with_response(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    fine: bool,
) -> (bool, egui::Response) {
    let before = *value;
    let (lo, hi) = (*range.start() as f64, *range.end() as f64);
    // Bipolar sliders (those that can go negative, e.g. ±100 adjustments) show an
    // explicit '+' on positives; unipolar ones (e.g. Temp in Kelvin) don't.
    let signed = lo < 0.0;
    // Wide unipolar ranges (only Temp today) get a log mapping, like
    // Lightroom's temperature control — linear would cram 2000–8000K, where
    // photos actually live, into the first sliver of travel.
    let logarithmic = !signed && lo > 0.0 && hi / lo >= 10.0;
    // Per-slider key for the drag anchor we stash across frames.
    let anchor_id = ui.id().with(label);
    let mut anchor: Option<(f64, f64)> = ui.memory(|m| m.data.get_temp(anchor_id));

    // Drive the value through get/set so the handle and the numeric readout (both
    // painted from `get`) reflect the value live. The stock `Slider` maps the
    // cursor's absolute position straight to the value; in fine mode that made the
    // display track the cursor 1:1 and snap back to the scaled value only on
    // release. Instead we anchor at the drag's start `(cursor_value, real_value)`
    // and advance the real value by a scaled fraction of the cursor's travel since.
    // That's a pure function of the *current* cursor position, so it stays correct
    // even when egui re-runs a frame (a sizing pass would otherwise double-apply a
    // relative delta). Coarse drags keep the absolute mapping, incl. click-to-jump.
    let resp = ui.add(
        egui::Slider::from_get_set(lo..=hi, |set| {
            if let Some(new_abs) = set {
                *value = if fine {
                    let (a0, v0) = *anchor.get_or_insert((new_abs, *value as f64));
                    fine_adjust(v0 as f32, (new_abs - a0) as f32, &range)
                } else {
                    (new_abs as f32).clamp(lo as f32, hi as f32)
                };
            }
            *value as f64
        })
        .text(label)
        .logarithmic(logarithmic)
        .custom_formatter(move |n, decimals| {
            // Match egui's default formatting, but on bipolar sliders show an
            // explicit '+' on positives (it already shows '-' on negatives).
            let s = egui::emath::format_with_decimals_in_range(n, decimals);
            if signed && !s.starts_with('-') && s.bytes().any(|b| b.is_ascii_digit() && b != b'0') {
                format!("+{s}")
            } else {
                s
            }
        }),
    );
    let resp = match slider_description(label) {
        Some(desc) => resp.on_hover_text(desc),
        None => resp,
    };

    // Hold the anchor for the duration of the press; drop it on release so the
    // next drag re-anchors.
    if fine && resp.is_pointer_button_down_on() {
        if let Some(a) = anchor {
            ui.memory_mut(|m| m.data.insert_temp(anchor_id, a));
        }
    } else {
        ui.memory_mut(|m| m.data.remove::<(f64, f64)>(anchor_id));
    }

    let mut changed = *value != before;
    // The slider rail doesn't reliably surface double-clicks through `ui.add`;
    // re-interact for click sensing so double-click-to-reset works.
    if resp.interact(egui::Sense::click()).double_clicked() {
        *value = default;
        changed = true;
    }
    (changed, resp)
}

/// Fine-adjustment step: advance the drag's anchor value by a scaled fraction of
/// how far the cursor has travelled (in value units) since the anchor was set.
/// Result is clamped to `range`.
fn fine_adjust(anchor: f32, cursor_travel: f32, range: &std::ops::RangeInclusive<f32>) -> f32 {
    (anchor + cursor_travel * FINE_ADJUST_SCALE).clamp(*range.start(), *range.end())
}

/// Paint a develop histogram (luma or overlaid R/G/B) into the next ~96px-tall
/// strip of `ui`. Bars are normalized to the peak of the drawn channel(s).
/// Which end a histogram clip-triangle click toggles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClipEnd {
    High,
    Low,
}

/// Side length (screen px) of each corner clip-indicator triangle.
const CLIP_TRIANGLE_SIZE: f32 = 14.0;

/// Passive corner clip color for a channel bitmask (bit 2=R, bit 1=G, bit 0=B):
/// white if no channel clips, the single/blended channel color(s) otherwise -
/// this is a cheap "does it clip at all" indicator, not the full per-pixel
/// tint table `rpe_core::HIGH_CLIP_COLORS`/`LOW_CLIP_COLORS` use for the image
/// overlay (see `RenderedImage::clip_summary`'s doc comment for why the two
/// can't share a table: histogram bins are per-channel independent, so this
/// mask is only ever an OR of "does R/G/B clip somewhere", never itself a
/// per-pixel co-occurrence value).
fn clip_indicator_color(channels: u8) -> egui::Color32 {
    if channels == 0 {
        return egui::Color32::from_gray(90); // no clipping: dim, inert triangle
    }
    let r = channels & 0b100 != 0;
    let g = channels & 0b010 != 0;
    let b = channels & 0b001 != 0;
    egui::Color32::from_rgb(
        if r { 255 } else { 40 },
        if g { 255 } else { 40 },
        if b { 255 } else { 40 },
    )
}

/// Draw the develop histogram with two passive corner clip-indicator triangles
/// (bottom-left = shadow/low, top-right = highlight/high), colored by which
/// channels clip anywhere (`summary`). The triangles don't toggle themselves,
/// but a click on one reports which end to flip; the caller owns the sticky
/// overlay state (Basic-panel triangles just report, App applies).
fn draw_histogram(
    ui: &mut egui::Ui,
    hist: &RgbHistogram,
    view: HistogramView,
    summary: ClipSummary,
) -> Option<ClipEnd> {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(20));

    // Draw one channel's bars, normalizing counts against `peak`. Translucent
    // fills mean overlapping channels brighten toward white (additive-ish).
    let bars = |bins: &[u32], peak: u32, color: egui::Color32| {
        if peak == 0 || bins.is_empty() {
            return;
        }
        let bw = rect.width() / bins.len() as f32;
        for (i, &c) in bins.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let frac = (c as f32 / peak as f32).clamp(0.0, 1.0);
            let h = frac * rect.height();
            let x = rect.left() + i as f32 * bw;
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, rect.bottom() - h),
                    egui::pos2(x + bw + 0.75, rect.bottom()),
                ),
                0.0,
                color,
            );
        }
    };

    match view {
        HistogramView::Luma => bars(&hist.luma, hist.luma_peak(), egui::Color32::from_gray(205)),
        HistogramView::Rgb => {
            let peak = hist.rgb_peak();
            bars(
                &hist.r,
                peak,
                egui::Color32::from_rgba_unmultiplied(255, 70, 70, 150),
            );
            bars(
                &hist.g,
                peak,
                egui::Color32::from_rgba_unmultiplied(70, 230, 70, 150),
            );
            bars(
                &hist.b,
                peak,
                egui::Color32::from_rgba_unmultiplied(80, 130, 255, 150),
            );
        }
    }

    // Corner triangles: bottom-left = shadow/low, top-right = highlight/high.
    let s = CLIP_TRIANGLE_SIZE.min(rect.width()).min(rect.height());
    let low_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - s),
        egui::pos2(rect.left() + s, rect.bottom()),
    );
    let high_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - s, rect.top()),
        egui::pos2(rect.right(), rect.top() + s),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            low_rect.left_top(),
            low_rect.left_bottom(),
            low_rect.right_bottom(),
        ],
        clip_indicator_color(summary.low_channels),
        egui::Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![
            high_rect.right_top(),
            high_rect.right_bottom(),
            high_rect.left_top(),
        ],
        clip_indicator_color(summary.high_channels),
        egui::Stroke::NONE,
    ));

    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            if low_rect.contains(pos) {
                return Some(ClipEnd::Low);
            }
            if high_rect.contains(pos) {
                return Some(ClipEnd::High);
            }
        }
    }
    None
}

/// Fit `tex` inside `bounds` preserving aspect ratio.
fn fit_size(tex: egui::Vec2, bounds: egui::Vec2) -> egui::Vec2 {
    if tex.x <= 0.0 || tex.y <= 0.0 {
        return bounds;
    }
    // Thumbnails never upscale (unlike the preview's fit, which must).
    tex * zoom::fit_scale(tex, bounds).min(1.0)
}

fn stars(n: u8) -> String {
    let n = n.min(5) as usize;
    format!("{}{}", "★".repeat(n), "·".repeat(5 - n))
}

fn flag_glyph(f: Flag) -> &'static str {
    // U+2713/U+2717 (✓/✗) aren't covered by any of egui's bundled default
    // fonts and render as tofu boxes; U+2714/U+2716 (✔/✖) are in
    // NotoEmoji-Regular and emoji-icon-font, so use those instead.
    match f {
        Flag::Pick => "✔",
        Flag::Reject => "✖",
        Flag::Unflagged => " ",
    }
}

/// Compact `×N` text indicator for a photo with more than one Develop version
/// (Primary + alternatives, #276), shown in the Library grid and filmstrip.
/// `None` for the common case (exactly one version) so callers can skip
/// rendering anything rather than showing a no-op `×1`. Versions never appear
/// as separate grid/filmstrip items — this is the only per-photo trace of
/// there being more than one.
fn version_count_indicator(version_count: usize) -> Option<String> {
    (version_count > 1).then(|| format!("×{version_count}"))
}

fn label_color(l: ColorLabel) -> egui::Color32 {
    match l {
        ColorLabel::Red => egui::Color32::from_rgb(220, 60, 60),
        ColorLabel::Yellow => egui::Color32::from_rgb(220, 200, 60),
        ColorLabel::Green => egui::Color32::from_rgb(70, 200, 90),
        ColorLabel::Blue => egui::Color32::from_rgb(70, 130, 220),
        ColorLabel::Purple => egui::Color32::from_rgb(160, 90, 210),
        ColorLabel::None => egui::Color32::GRAY,
    }
}

/// Border stroke for a labeled thumbnail (grid + filmstrip), so a color label
/// reads at a glance instead of relying on the tiny `●` swatch. `None` draws
/// nothing rather than a gray ring.
fn thumb_border(label: ColorLabel) -> Option<egui::Stroke> {
    (label != ColorLabel::None).then(|| egui::Stroke::new(3.0_f32, label_color(label)))
}

/// Paints a [`thumb_border`] stroke around a thumbnail's response rect, shared
/// by the grid and filmstrip so both draw the same corner radius/kind.
fn paint_thumb_border(ui: &egui::Ui, rect: egui::Rect, border: Option<egui::Stroke>) {
    if let Some(stroke) = border {
        ui.painter()
            .rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
    }
}

/// Tint applied to a rejected thumbnail so it reads as dull/culled
/// (Lightroom's grayed rejects), shared by the grid and filmstrip. Matches
/// the "already imported" dim used for suspected duplicates in the import
/// dialog.
fn thumb_tint(flag: Flag) -> Option<egui::Color32> {
    (flag == Flag::Reject).then(|| egui::Color32::from_gray(100))
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

#[cfg(test)]
#[path = "main_smoke.rs"]
mod smoke;

#[cfg(test)]
#[path = "diagnostics_ui_tests.rs"]
mod diagnostics_ui_tests;
