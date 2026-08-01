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

mod app_paths;
mod color_wheel;
mod crop;
mod develop_preview;
mod export;
mod import;
mod keymap;
mod logging;
mod platform;
mod presets;
mod settings;
mod subject_select;
mod tasks;
mod textures;
mod update_check;
mod update_install;
mod zoom;

use std::{
    fs,
    path::{Path, PathBuf},
};

use eframe::egui;
use egui::load::SizedTexture;

use rpe_catalog::{
    Asset, AssetId, BackupInfo, BackupReason, Catalog, ColorLabel, DevelopAction,
    DevelopHistoryEntry, DevelopHistoryId, DevelopSnapshot, DevelopSnapshotId, DevelopVersion,
    DevelopVersionId, Flag, FolderFilter, GroupBy, ImportFilter, ImportInfo, IntegrityReport,
    Module, OpenReport, RelinkOptions, RelinkReport, RelinkSearch, RelinkTarget, Session, Severity,
    SnapshotSource, SortKey, SortOrder,
};
use rpe_core::{
    geometry::remap_crop, BrushStroke, ClipModes, ClipSummary, ColorGrade, CombineOp, Crop,
    DevelopPreset, DevelopSettings, ExportFormat, LocalAdjustments, Mask, MaskComponent,
    MaskGeometry, Orientation, Profile, RangeChannel, RangeMask, RenderedImage,
    RenderedMaskCoverage, RgbHistogram, StrokePoint, WhiteBalance, DEFAULT_JPEG_QUALITY,
};

use color_wheel::color_wheel;
use develop_preview::{LivePreview, PreviewOptions};
use export::{ExportJob, Exporter};
use import::{ImportOutcome, Importer};
use keymap::{Action, InputContext, Keymap, MouseGesture};
use presets::PresetLibrary;
use settings::{Settings, UpdateState};
use tasks::TaskStatus;
use textures::ImageStore;
use update_check::{UpdateCheckOutcome, UpdateChecker};
use update_install::{InstallOutcome, UpdateInstaller};
use zoom::PreviewZoom;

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

/// Order two assets the same way [`Catalog::all_assets`] does
/// (`ORDER BY captured_at IS NULL, captured_at, filename`): capture time
/// ascending with nulls last, then filename. SQLite's default BINARY collation
/// on these ASCII columns matches Rust's `str`/`Option<&str>` ordering, so an
/// in-memory merge stays byte-for-byte consistent with a full reload.
fn asset_order_less(a: &Asset, b: &Asset) -> bool {
    (
        a.captured_at.is_none(),
        a.captured_at.as_deref(),
        a.filename.as_str(),
    ) < (
        b.captured_at.is_none(),
        b.captured_at.as_deref(),
        b.filename.as_str(),
    )
}

/// Insert one asset into an already-sorted snapshot at the position that keeps
/// it ordered like [`Catalog::all_assets`]. Lets the live import fill merge just
/// the new rows instead of an O(n) full catalog reload every frame (#159).
fn insert_asset_sorted(assets: &mut Vec<Asset>, asset: Asset) {
    let pos = assets.partition_point(|a| asset_order_less(a, &asset));
    assets.insert(pos, asset);
}

/// One active Library sidebar selection. `None` (not part of this enum —
/// see [`RpeApp::library_filter`]) means "All Photos". The sidebar has one
/// section per variant; selecting a row in either section replaces whatever
/// was active, so folder and import selections are mutually exclusive by
/// construction.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LibraryFilter {
    Folder(FolderFilter),
    Import(ImportFilter),
}

impl LibraryFilter {
    fn matches(&self, asset: &Asset) -> bool {
        match self {
            LibraryFilter::Folder(f) => f.matches(asset),
            LibraryFilter::Import(f) => f.matches(asset),
        }
    }
}

/// Display label for a [`SortKey`] in the Library sort control (#8). The
/// engine's `SortKey::parse` is for CLI text, not UI display, so the GUI owns
/// its own labels here.
fn sort_key_label(key: SortKey) -> &'static str {
    match key {
        SortKey::CaptureTime => "Capture time",
        SortKey::ImportTime => "Import time",
        SortKey::Rating => "Rating",
        SortKey::Filename => "Filename",
        SortKey::Iso => "ISO",
        SortKey::FocalLength => "Focal length",
    }
}

/// Display label for a [`GroupBy`] (or no grouping) in the Library group
/// control (#8). Mirrors [`sort_key_label`] — the engine owns keying, the GUI
/// owns display strings.
fn group_by_label(group_by: Option<GroupBy>) -> &'static str {
    match group_by {
        None => "None",
        Some(GroupBy::Date) => "Date",
        Some(GroupBy::Rating) => "Rating",
        Some(GroupBy::Label) => "Color",
        Some(GroupBy::Flag) => "Flag",
        Some(GroupBy::Make) => "Make",
        Some(GroupBy::Model) => "Model",
        Some(GroupBy::Lens) => "Lens",
        Some(GroupBy::Tag) => "Tag",
        Some(GroupBy::Folder) => "Folder",
        Some(GroupBy::Import) => "Import",
    }
}

/// Rating half of the Library filter bar: a star count read through a
/// comparator — Lightroom's ≥ / = / ≤ filter modes — plus an explicit
/// "unrated only" for finding photos that still need culling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RatingFilter {
    AtLeast(u8),
    Exactly(u8),
    AtMost(u8),
    Unrated,
}

/// How a star click in the filter bar reads. Mirrors Lightroom's comparator
/// toggle, including its default of ≥ ("rated N or more").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RatingOp {
    #[default]
    AtLeast,
    Exactly,
    AtMost,
}

impl RatingOp {
    fn apply(self, stars: u8) -> RatingFilter {
        match self {
            RatingOp::AtLeast => RatingFilter::AtLeast(stars),
            RatingOp::Exactly => RatingFilter::Exactly(stars),
            RatingOp::AtMost => RatingFilter::AtMost(stars),
        }
    }

    /// Toggle order matches Lightroom's comparator menu: ≥ → = → ≤.
    fn cycle(self) -> Self {
        match self {
            RatingOp::AtLeast => RatingOp::Exactly,
            RatingOp::Exactly => RatingOp::AtMost,
            RatingOp::AtMost => RatingOp::AtLeast,
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            RatingOp::AtLeast => "≥",
            RatingOp::Exactly => "=",
            RatingOp::AtMost => "≤",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            RatingOp::AtLeast => "at least",
            RatingOp::Exactly => "exactly",
            RatingOp::AtMost => "at most",
        }
    }
}

/// Star/flag/label/tag criteria from the filter bar above the Library grid.
/// Orthogonal to the sidebar's folder/import selection ([`LibraryFilter`]): a
/// photo must match both, so "3+ stars in this folder" composes naturally.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CullFilter {
    rating: Option<RatingFilter>,
    flag: Option<Flag>,
    /// Exact match, mirroring `rpe_catalog::Filter` (#8). `Some(ColorLabel::None)`
    /// is a legitimate choice: "show only unlabeled photos".
    label: Option<ColorLabel>,
    /// Case-insensitive match against one of an asset's tags, mirroring
    /// `rpe_catalog::Filter::matches`'s `eq_ignore_ascii_case`.
    tag: Option<String>,
}

impl CullFilter {
    fn is_active(&self) -> bool {
        self.rating.is_some() || self.flag.is_some() || self.label.is_some() || self.tag.is_some()
    }

    fn matches(&self, asset: &Asset) -> bool {
        let rating_ok = match self.rating {
            None => true,
            Some(RatingFilter::AtLeast(n)) => asset.cull.rating >= n,
            Some(RatingFilter::Exactly(n)) => asset.cull.rating == n,
            Some(RatingFilter::AtMost(n)) => asset.cull.rating <= n,
            Some(RatingFilter::Unrated) => asset.cull.rating == 0,
        };
        let tag_ok = self
            .tag
            .as_deref()
            .is_none_or(|tag| asset.cull.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)));
        rating_ok
            && tag_ok
            && self.flag.is_none_or(|f| asset.cull.flag == f)
            && self.label.is_none_or(|l| asset.cull.label == l)
    }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DevelopToolMode {
    Edit,
    Crop,
    Mask,
    Versions,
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
    /// Live-rendered develop preview (renders on a background thread).
    preview: LivePreview,
    /// Separate render lane for comparison views that need the unedited source.
    before_preview: LivePreview,
    /// View-only before/after comparison shell state.
    before_after: BeforeAfter,
    /// Full-resolution export of the active image (encodes on a background thread).
    exporter: Exporter,
    /// In-flight AI Select Subject job (model fetch + inference off-thread).
    subject: subject_select::SubjectSelector,
    /// The last Select Subject failure, shown in the masking panel until the
    /// next attempt starts.
    subject_error: Option<String>,
    /// Open export-configuration overlay (File → Export), if any.
    export_dialog: Option<ExportDialog>,
    /// In-memory snapshot of the catalog, kept in sync with edits.
    assets: Vec<Asset>,
    /// Hidden assets (issue #231's non-destructive "Remove folder from
    /// catalog"), refreshed alongside `assets`. Feeds the sidebar's "Hidden"
    /// section so a folder can be restored.
    hidden_assets: Vec<Asset>,
    /// A pending "Remove folder from catalog" confirmation.
    hide_folder_prompt: Option<HideFolderPrompt>,
    /// Folder or import currently selected in the Library sidebar; `None`
    /// means all photos.
    library_filter: Option<LibraryFilter>,
    /// Star/flag criteria from the Library filter bar, ANDed with
    /// `library_filter` (#165). Default = no filtering.
    cull_filter: CullFilter,
    /// Comparator the filter bar's star clicks read through (≥/=/≤). Kept
    /// outside [`CullFilter`] so the choice survives clearing the filter.
    rating_op: RatingOp,
    /// Typed-but-not-yet-added text in the tag editor's add field. Shared by
    /// the Develop and Library placements since only one is ever visible at
    /// a time (Library vs. Develop module).
    tag_input: String,
    /// Which photo `tag_input` was typed for. Navigating to a different photo
    /// (in either placement) must not carry unsubmitted text over to it, so
    /// [`Self::tag_editor`] clears the buffer whenever its `id` no longer
    /// matches this.
    tag_input_owner: Option<AssetId>,
    /// Index into the tag editor's current autocomplete suggestion list
    /// highlighted by Up/Down. `TextEdit` claims arrow keys itself (cursor
    /// movement) before egui's own focus-navigation would ever see them, so
    /// reaching the suggestion list by arrow key needs this rather than
    /// real keyboard focus; Tab/Shift+Tab still reach it via egui's normal
    /// focus order. `None` when nothing is arrow-highlighted, so Enter
    /// submits the typed text as-is.
    tag_suggestion_index: Option<usize>,
    /// Set when [`keymap::Action::FocusTagField`] fires (#300); consumed by
    /// [`Self::tag_editor`] on the next render to focus its add-tag field.
    /// A flag rather than calling `request_focus` directly from the keymap
    /// dispatch because the field's `egui::Id`/widget only exists inside
    /// `tag_editor`'s per-frame render, which may or may not run before the
    /// next frame depending on which module/panel is showing.
    want_focus_tag_field: bool,
    /// Library sort key/direction (#8), applied to the filtered set. Default
    /// reproduces `Catalog::all_assets`' capture-time-ascending order so an
    /// unset sort is a no-op on the default view.
    sort_key: SortKey,
    sort_order: SortOrder,
    /// Library group-by dimension (#8), applied to the filtered+sorted set.
    /// `None` renders the flat grid unchanged.
    group_by: Option<GroupBy>,
    /// Inter-group order (#8 follow-up): reverses the section order from
    /// `rpe_catalog::group_ids_ordered` without touching within-section photo
    /// order (that's `sort_order`, above). Ignored when `group_by` is `None`.
    group_order: SortOrder,
    /// Sections collapsed by a header click, keyed by the section's display
    /// key string so membership survives re-grouping/filtering frame to frame
    /// without an index that shifts (#8 follow-up). Collapsed = present.
    /// View-only: the flat selection order still includes a collapsed
    /// section's ids in position.
    collapsed_groups: std::collections::HashSet<String>,
    /// Cached `list_imports()`/`count_untracked()` for the sidebar's Imports
    /// section, refreshed in [`Self::reload_assets`] so the per-frame sidebar
    /// render never queries the catalog directly.
    imports: Vec<ImportInfo>,
    untracked_count: u64,
    /// Develop adjustments for the active asset (the edit buffer).
    working: DevelopSettings,
    working_id: Option<AssetId>,
    /// Undo/redo of `working` for the active asset. Reset whenever the active
    /// Develop version changes (photo switch or an explicit version
    /// switch/create/delete, #276) — an undo/redo stack never crosses either
    /// boundary.
    history: EditHistory,
    /// The Develop version currently edited (Primary unless the user switched
    /// to an alternative, #276) and its durable newest-first History.
    working_version: Option<DevelopVersionId>,
    develop_history: Vec<DevelopHistoryEntry>,
    /// Named immutable Develop milestones for the active version.
    develop_snapshots: Vec<DevelopSnapshot>,
    /// Every Develop version of the active asset (Primary first, then
    /// alternatives by ordinal), backing the Versions-mode picker (#276).
    /// Refreshed alongside `working_version` by [`Self::load_version_state`].
    develop_versions: Vec<DevelopVersion>,
    /// Original built-ins plus the atomically persisted user preset library.
    presets: PresetLibrary,
    /// Name entered beside "Save current" in the Develop Presets section.
    preset_name_input: String,
    /// User-preset row currently showing its inline rename editor.
    preset_rename_index: Option<usize>,
    preset_rename_input: String,
    versions_view: VersionsView,
    snapshot_name_input: String,
    snapshot_rename_id: Option<DevelopSnapshotId>,
    snapshot_rename_input: String,
    /// Version currently being renamed in the picker, if any.
    version_rename_id: Option<DevelopVersionId>,
    version_rename_input: String,
    selected_history: Option<DevelopHistoryId>,
    /// Entry whose restore failed and remains available for an immediate retry.
    pending_restore: Option<DevelopHistoryId>,
    /// Active crop-mode session (Develop only), entered with `R`. While present
    /// the preview renders full-frame and a draggable crop rect is overlaid.
    crop_edit: Option<CropEdit>,
    /// Active masking-mode session (Develop only), toggled with `M`. While
    /// present a primary drag on the photo paints the active local-adjustment
    /// mask instead of panning.
    mask_edit: Option<MaskEdit>,
    /// The selected Develop sidebar workspace. Kept synchronized with the
    /// canvas-owning crop and mask sessions by `set_develop_tool_mode`.
    develop_tool_mode: DevelopToolMode,
    /// Develop preview zoom/pan — pure view state, never part of the edit.
    zoom: PreviewZoom,
    /// Open import dialog (File → Import…), if any.
    import_overlay: Option<ImportOverlay>,
    /// Background import of the dialog's checked files (probes on a worker
    /// thread; frames fold into the catalog between frames).
    importer: Importer,
    /// Roll-file (burst CR3) handling, remembered across imports and seeded
    /// into each new import dialog.
    roll_policy: rpe_catalog::RollPolicy,
    /// File handling (Add vs Copy + destination), remembered the same way.
    file_handling: rpe_catalog::FileHandling,
    /// Extract burst/roll frames to standalone DNGs on import, remembered the
    /// same way.
    extract_frames: bool,
    status: String,
    /// Which channels the develop histogram draws.
    hist_view: HistogramView,
    /// Color Grading wheel selected in the global or mask panel.
    grade_band: GradeBand,
    /// Show the sharpening edge-mask overlay instead of the photo this frame
    /// (the Masking slider is being dragged with the mask-preview modifier
    /// held). Recomputed by the develop panel every frame.
    sharpen_mask_view: bool,
    /// Sticky highlight clipping overlay (toggle hotkey / histogram top-right
    /// triangle). Persists across frames until toggled off; unlike the
    /// alt-drag/hold previews it isn't recomputed every frame.
    clip_sticky_high: bool,
    /// Sticky shadow clipping overlay (toggle hotkey / histogram bottom-left
    /// triangle). See `clip_sticky_high`.
    clip_sticky_low: bool,
    /// This frame's Whites/Exposure alt-drag state, set by `develop_controls`'s
    /// Basic tone panel. Only meaningful while that panel actually ran (i.e.
    /// not in Develop fullscreen, where alt-dragging a hidden slider is
    /// impossible) - `develop_view` resets it to `false` on frames the panel
    /// is skipped, so a drag that was in progress when fullscreen was entered
    /// can't wedge the overlay on.
    clip_alt_high: bool,
    /// This frame's Blacks/Exposure alt-drag state. See `clip_alt_high`.
    clip_alt_low: bool,
    /// This frame's resolved (show_high, show_low) clipping overlay
    /// visibility: `resolve_clip_visibility`'s output, computed once in the
    /// Basic tone panel (which sees the slider drags and the hold hotkey) and
    /// read by the preview painter. Transient, recomputed every frame.
    clip_overlay_visible: (bool, bool),
    /// Rasterized clipping overlay texture, kept until stale (see
    /// `ClipOverlayCache`).
    clip_overlay_cache: Option<ClipOverlayCache>,
    /// The asset the filmstrip last auto-scrolled into view, so a change of
    /// active photo scrolls once instead of pinning the strip every frame.
    filmstrip_scrolled: Option<AssetId>,
    /// Develop: when true, hide the filmstrip and controls sidebar and show
    /// only the image (distraction-free). Toggled with `F`, exited with `Esc`.
    develop_fullscreen: bool,
    /// Live height (px) of the Develop filmstrip panel, updated from the
    /// panel's actual rect every frame it's shown (#323). Session-only: a
    /// plain field, not on-disk settings — general layout persistence is
    /// #27's to own. Skipping the panel in fullscreen leaves this untouched,
    /// so leaving fullscreen restores the last chosen height rather than
    /// resetting it.
    filmstrip_height: f32,
    /// Residual point-based wheel motion toward the next photo, kept so high-
    /// resolution scroll devices scrub one image at a time without overshoot.
    preview_wheel_points: f32,
    /// Keyboard bindings loaded from the user profile, with defaults as fallback.
    keymap: Keymap,
    /// Test-only destination for an injected keymap file.
    #[cfg(test)]
    keymap_path: Option<PathBuf>,
    /// General settings (auto-check-for-updates, update channel) loaded from
    /// the user profile, with defaults as fallback.
    settings: Settings,
    /// Settings destination selected once at startup. Keeping it with the app
    /// prevents later saves from observing a changed process environment.
    settings_path: Option<PathBuf>,
    /// Open Settings overlay (File > Settings), if any.
    settings_overlay: Option<SettingsOverlay>,
    /// Background manual update check (File > Check for Updates, or the
    /// Updates settings tab's "Check now" button).
    update_checker: UpdateChecker,
    /// Background one-click update install (Updates tab's "Install update"
    /// button): downloads + verifies the platform installer, then the app
    /// hands off to it and exits (#183).
    update_installer: UpdateInstaller,
    /// Local update-check state (last check time, dismissed version),
    /// persisted to `update_state.json`.
    update_state: UpdateState,
    /// Outcome of the last finished update check, shown in the Updates tab
    /// and (for `Available`) as a toast-style notice near the top bar.
    last_update_check: Option<UpdateCheckOutcome>,
    /// `notes_summary` of `last_update_check`'s release notes, computed once
    /// in `pump_update_check` rather than every frame the Updates tab renders
    /// an `Available` outcome (the notes text itself never changes between
    /// frames).
    last_update_notes_summary: Option<String>,
    /// Whether the in-flight (or last-finished) check was the silent,
    /// throttled startup auto-check (#181) rather than a manual one — gates
    /// whether `pump_update_check` surfaces a `Failed` outcome to the status
    /// bar/Updates tab (auto-check failures must stay silent) and whether the
    /// top-bar toast should show at all (a manual check's result belongs in
    /// the Updates tab and status bar, not a toast).
    update_check_silent: bool,
    /// Test-only feed endpoint for the real update-check click-through test.
    #[cfg(test)]
    update_feed_base_url: Option<String>,
    /// Set once the startup auto-check has been attempted, so it never fires
    /// more than once per launch regardless of how many frames render before
    /// a catalog reload or other early-frame work finishes.
    auto_check_started: bool,
    /// Open "Check Catalog Integrity…" results overlay, if any.
    integrity_overlay: Option<IntegrityReport>,
    /// Open "Manage tags…" overlay (#300), if any.
    manage_tags_overlay: Option<ManageTagsOverlay>,
    /// Pending delete confirmation (Remove from Catalog / Delete from Disk),
    /// holding the photos snapshotted when the prompt opened.
    delete_prompt: Option<DeletePrompt>,
    /// Show the developer debug overlay (top-left). Session-only: resets to
    /// `false` on every launch, toggled from Settings > Developer or a keybind.
    debug_overlay: bool,
}

/// Configuration for a pending export, shown as a modal overlay (File →
/// Export). Holds the options the user tunes before committing. Today that's
/// just JPEG quality, but it's structured so new options (format, resize,
/// output sharpening…) slot in here without touching the rest of the UI.
#[derive(Clone)]
struct ExportDialog {
    /// The assets to export, snapshotted when the overlay opens (the whole
    /// multi-selection, or the active photo alone) so a later selection change
    /// can't retarget the export mid-dialog.
    assets: Vec<AssetId>,
    /// JPEG quality, 1–100.
    quality: u8,
}

impl ExportDialog {
    /// The concrete engine format described by the current options.
    fn format(&self) -> ExportFormat {
        ExportFormat::Jpeg {
            quality: self.quality,
        }
    }
}

/// A pending delete confirmation. `ids` is snapshotted when the prompt opens
/// so a later selection change can't retarget the delete mid-dialog.
struct DeletePrompt {
    ids: Vec<AssetId>,
}

/// A pending "Remove folder from catalog" confirmation (issue #231).
/// `filter`/`ids` are snapshotted when the prompt opens, same rationale as
/// [`DeletePrompt`].
struct HideFolderPrompt {
    filter: rpe_catalog::FolderFilter,
    /// Display label for the dialog (the folder's sidebar label, or the
    /// "(unknown folder)" bucket's).
    label: String,
    ids: Vec<AssetId>,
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
struct ManageTagsOverlay {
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
struct SettingsOverlay {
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

/// State of the Import… dialog (Lightroom-style): a scanned source folder
/// shown as a checkable thumbnail grid, plus the options applied on import.
struct ImportOverlay {
    /// Source folder as picked/typed; scanned on pick, Enter, or Scan.
    dir: String,
    /// Include subfolders in the scan.
    recursive: bool,
    /// Roll-burst handling for this import.
    rolls: rpe_catalog::RollPolicy,
    /// Copy files into a destination instead of referencing them in place.
    copy: bool,
    /// Copy destination folder as picked/typed.
    copy_dest: String,
    /// Lay copies out in dated subfolders (`YYYY/YYYY-MM-DD/`).
    dated: bool,
    /// Extract each unpacked burst/roll frame into its own standalone DNG so
    /// per-frame delete is safe (costs ~N× storage). Only applies with the
    /// Unpack roll policy.
    extract_frames: bool,
    /// The scan: each supported file with its checked state. Files already in
    /// the catalog scan in unchecked and can't be checked.
    rows: Vec<(rpe_catalog::ScanCandidate, bool)>,
    /// Whether `rows` reflects a completed scan of `dir` (drives the empty
    /// state: "choose a folder" vs "nothing found").
    scanned: bool,
    /// Scan failure to surface, if any.
    error: Option<String>,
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
    /// The exact RGBA buffer `after_tex` was uploaded from (dims + bytes), if
    /// a real render has landed yet — `None` while still showing the fallback
    /// embedded-JPEG texture, in which case there's nothing to classify and
    /// the clip overlay is skipped for this frame. Owned (not borrowed): the
    /// preview painter needs `&mut self` while `LivePreview::rgba_for` borrows
    /// `self.preview` immutably, so the clone happens once here rather than
    /// fighting the borrow checker for a same-frame read-only alias.
    clip_source: Option<(usize, usize, Vec<u8>)>,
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

/// Resolve this frame's clipping-overlay visibility per end from the current
/// triggers. `alt_high`/`alt_low`/`hold` are transient (recomputed every frame,
/// from the live Whites/Blacks/Exposure alt-drag state and the hold hotkey);
/// `sticky_high`/`sticky_low` are the only state that persists across frames
/// (the toggle hotkey and histogram triangle clicks). Extracted as a pure
/// function so the resolution logic is unit-testable without egui/App
/// scaffolding.
fn resolve_clip_visibility(
    alt_high: bool,
    alt_low: bool,
    hold: bool,
    sticky_high: bool,
    sticky_low: bool,
) -> (bool, bool) {
    let show_high = alt_high || hold || sticky_high;
    let show_low = alt_low || hold || sticky_low;
    (show_high, show_low)
}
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
        let (presets, preset_warning) = PresetLibrary::load(settings_path.as_deref());
        let mut app = RpeApp {
            session: Session::new(catalog),
            images: ImageStore::default(),
            preview: LivePreview::default(),
            before_preview: LivePreview::default(),
            before_after: BeforeAfter::default(),
            exporter: Exporter::default(),
            subject: subject_select::SubjectSelector::default(),
            subject_error: None,
            export_dialog: None,
            assets: Vec::new(),
            hidden_assets: Vec::new(),
            hide_folder_prompt: None,
            library_filter: None,
            cull_filter: CullFilter::default(),
            rating_op: RatingOp::default(),
            tag_input: String::new(),
            tag_input_owner: None,
            tag_suggestion_index: None,
            want_focus_tag_field: false,
            sort_key: SortKey::CaptureTime,
            sort_order: SortOrder::Asc,
            group_by: None,
            group_order: SortOrder::Asc,
            collapsed_groups: std::collections::HashSet::new(),
            imports: Vec::new(),
            untracked_count: 0,
            working: DevelopSettings::default(),
            working_id: None,
            history: EditHistory::default(),
            working_version: None,
            develop_history: Vec::new(),
            develop_snapshots: Vec::new(),
            develop_versions: Vec::new(),
            presets,
            preset_name_input: String::new(),
            preset_rename_index: None,
            preset_rename_input: String::new(),
            versions_view: VersionsView::History,
            snapshot_name_input: String::new(),
            snapshot_rename_id: None,
            snapshot_rename_input: String::new(),
            version_rename_id: None,
            version_rename_input: String::new(),
            selected_history: None,
            pending_restore: None,
            crop_edit: None,
            develop_tool_mode: DevelopToolMode::Edit,
            mask_edit: None,
            zoom: PreviewZoom::default(),
            import_overlay: None,
            importer: Importer::default(),
            roll_policy: rpe_catalog::RollPolicy::default(),
            file_handling: rpe_catalog::FileHandling::default(),
            extract_frames: true,
            status: String::new(),
            hist_view: HistogramView::default(),
            grade_band: GradeBand::default(),
            sharpen_mask_view: false,
            clip_sticky_high: false,
            clip_sticky_low: false,
            clip_alt_high: false,
            clip_alt_low: false,
            clip_overlay_visible: (false, false),
            clip_overlay_cache: None,
            filmstrip_scrolled: None,
            develop_fullscreen: false,
            filmstrip_height: FILMSTRIP_DEFAULT_HEIGHT,
            preview_wheel_points: 0.0,
            keymap: keymap_report.keymap,
            #[cfg(test)]
            keymap_path: None,
            settings: settings_path
                .as_deref()
                .map(Settings::load_from)
                .unwrap_or_default(),
            settings_path,
            settings_overlay: None,
            update_checker: UpdateChecker::default(),
            update_installer: UpdateInstaller::default(),
            update_state: UpdateState::load(),
            #[cfg(test)]
            update_feed_base_url: None,
            last_update_check: None,
            last_update_notes_summary: None,
            update_check_silent: false,
            auto_check_started: false,
            integrity_overlay: None,
            manage_tags_overlay: None,
            delete_prompt: None,
            debug_overlay: false,
        };
        app.reload_assets();
        let mut warnings = Vec::new();
        if let Some(warning) = keymap_warning {
            warnings.push(warning);
        }
        if let Some(warning) = preset_warning {
            warnings.push(warning);
        }
        app.status = format!("{} asset(s)", app.assets.len());
        if !warnings.is_empty() {
            app.status.push_str("; ");
            app.status.push_str(&warnings.join("; "));
        }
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
        self.assets = self.session.catalog.all_assets().unwrap_or_default();
        self.hidden_assets = self.session.catalog.hidden_assets().unwrap_or_default();
        self.images.clear();
        self.imports = self.session.catalog.list_imports().unwrap_or_default();
        self.untracked_count = self.session.catalog.count_untracked().unwrap_or(0);
    }

    fn asset(&self, id: AssetId) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    fn asset_mut(&mut self, id: AssetId) -> Option<&mut Asset> {
        self.assets.iter_mut().find(|a| a.id == id)
    }

    fn filter_matches(&self, asset: &Asset) -> bool {
        self.library_filter
            .as_ref()
            .is_none_or(|f| f.matches(asset))
            && self.cull_filter.matches(asset)
    }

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

    /// The filtered, sorted asset list backing the grid, filmstrip, and
    /// select-all order. This is the *only* call site for `rpe_catalog::sort`
    /// (#8) — grid/filmstrip/selection all read through it so they can't drift
    /// out of sync with each other. Borrows rather than clones the matching
    /// assets; `rpe_catalog::sort` sorts `[&Asset]` just as well as `[Asset]`.
    fn visible_assets_ordered(&self) -> Vec<&Asset> {
        let mut visible: Vec<&Asset> = self
            .assets
            .iter()
            .filter(|a| self.filter_matches(a))
            .collect();
        rpe_catalog::sort(&mut visible, self.sort_key, self.sort_order);
        visible
    }

    fn visible_asset_ids(&self) -> Vec<AssetId> {
        self.visible_assets_ordered()
            .into_iter()
            .map(|a| a.id)
            .collect()
    }

    /// The one flat id order shift-click range-select and Select All resolve
    /// positions against, shared by the grid, the Develop filmstrip, and
    /// `Action::SelectAll` (#8) so they can't disagree on what a "range"
    /// means. With no grouping this is just `visible_asset_ids`. With
    /// grouping active it's every section's ids concatenated in display
    /// order, deduped to each id's first occurrence — under `GroupBy::Tag` a
    /// multi-tagged asset appears in more than one section, and
    /// `Session::select_range`/`select_all` need one canonical position per
    /// id.
    fn selection_order(&self) -> Vec<AssetId> {
        if self.group_by.is_none() {
            return self.visible_asset_ids();
        }
        let visible = self.visible_assets_ordered();
        Self::dedup_section_order(&self.group_sections(&visible))
    }

    /// Concatenate `sections`' ids in display order, deduped to each id's
    /// first occurrence (see [`Self::selection_order`]). A free function over
    /// already-computed sections so callers that build sections for other
    /// reasons (namely `library_view`, which also needs them for rendering)
    /// don't pay to recompute them.
    fn dedup_section_order(sections: &[(String, Vec<AssetId>)]) -> Vec<AssetId> {
        let mut order: Vec<AssetId> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (_, ids) in sections {
            for id in ids {
                if seen.insert(*id) {
                    order.push(*id);
                }
            }
        }
        order
    }

    /// Only a drift guard now (#8): `library_view` renders sections via
    /// `group_sections` and a locally built id-to-path map instead of this
    /// wrapper, but the test suite still asserts it agrees with
    /// `visible_asset_ids` and `visible_assets_ordered` so the three can't
    /// quietly diverge.
    #[cfg(test)]
    fn visible_items(&self) -> Vec<(AssetId, PathBuf)> {
        self.visible_assets_ordered()
            .into_iter()
            .map(|a| (a.id, a.path.clone()))
            .collect()
    }

    fn set_library_filter(&mut self, filter: Option<LibraryFilter>) {
        self.library_filter = filter;
        self.after_filter_change();
    }

    fn set_cull_filter(&mut self, filter: CullFilter) {
        self.cull_filter = filter;
        self.after_filter_change();
    }

    fn set_sort(&mut self, key: SortKey, order: SortOrder) {
        self.sort_key = key;
        self.sort_order = order;
        self.after_filter_change();
    }

    fn set_group_by(&mut self, group_by: Option<GroupBy>) {
        self.group_by = group_by;
        // Collapse state is keyed by the bare display-key string, which isn't
        // namespaced by dimension — e.g. a `Tag` named "red" would collide
        // with `Label`'s "red" section. Clearing on every dimension switch is
        // simpler than namespacing the key and avoids a section silently
        // rendering pre-collapsed under a dimension the user never touched.
        self.collapsed_groups.clear();
        self.after_filter_change();
    }

    /// Flips inter-group order only — see `group_order`'s field doc. Doesn't
    /// call `after_filter_change`: unlike `set_group_by`/`set_sort`, which
    /// change *what*/how many photos are visible or their within-section
    /// order, flipping section order can't invalidate the active selection.
    fn set_group_order(&mut self, order: SortOrder) {
        self.group_order = order;
    }

    /// Test convenience for [`Self::group_sections`] over a freshly computed
    /// visible list. Production code calls `group_sections` directly so it can
    /// reuse a `visible_assets_ordered()` it already computed this frame (see
    /// `library_view`) instead of paying for filter+sort twice.
    #[cfg(test)]
    fn visible_sections(&self) -> Vec<(String, Vec<AssetId>)> {
        self.group_sections(&self.visible_assets_ordered())
    }

    /// [`Self::visible_sections`], but over an already-computed visible list —
    /// for callers (namely `library_view`) that also need that list for other
    /// per-frame work and shouldn't pay for `visible_assets_ordered`'s filter
    /// + sort twice.
    fn group_sections(&self, visible: &[&Asset]) -> Vec<(String, Vec<AssetId>)> {
        match self.group_by {
            None => vec![(String::new(), visible.iter().map(|a| a.id).collect())],
            Some(by) => rpe_catalog::group_ids_ordered(visible, by, self.group_order),
        }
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
        self.filmstrip_scrolled = None;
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
        let filter = self.library_filter.clone();
        self.set_library_filter(filter);
        self.status = format!(
            "relinked {relinked}, {still_missing} still missing ({candidates} candidate(s) checked)"
        );
    }
    /// Ensure the edit buffer, active-version identity, and durable
    /// History/Snapshots/version list match the active asset's currently
    /// *selected* Develop version (Primary unless the user switched to an
    /// alternative, #276) — restoring per-photo version selection on a photo
    /// switch the same way it survives a file-backed catalog reopen.
    fn sync_working(&mut self) {
        let active = self.session.active_id();
        if active != self.working_id {
            // Resolve any canvas-owning session against the old photo first.
            self.set_develop_tool_mode(DevelopToolMode::Edit);
            self.working = active
                .and_then(|id| self.asset(id))
                .map(|a| a.develop.clone())
                .unwrap_or_default();
            self.working_id = active;
            self.working_version = None;
            self.develop_history.clear();
            self.develop_snapshots.clear();
            self.develop_versions.clear();
            self.selected_history = None;
            self.snapshot_rename_id = None;
            self.pending_restore = None;
            self.version_rename_id = None;

            if let Some(id) = active {
                match self.session.catalog.active_develop_version(id) {
                    Ok(version) => self.load_version_state(id, version),
                    Err(error) => {
                        self.status = format!(
                            "Couldn't load the active Develop version: {error}. Switch photos to retry."
                        );
                    }
                }
            }

            // The zoom mode and level carry over (Lightroom-style: stepping
            // through photos at 1:1 stays at 1:1) but the pan doesn't.
            self.zoom.recenter();
            self.reset_edit_history();
        }
    }

    /// Load `version`'s Develop state as the working edit buffer for `asset_id`
    /// and refresh its durable History, Snapshots, and the asset's version
    /// list — the single hook for "the active Develop version changed
    /// underneath the editor" (#276), shared by a photo switch
    /// ([`Self::sync_working`]) and an explicit version switch/create/delete
    /// within the same photo ([`Self::select_version`],
    /// [`Self::create_version`], [`Self::delete_version`]). Does not touch
    /// `self.history` (undo/redo) or the crop/mask session — callers that
    /// change the active version reset those themselves, since a photo switch
    /// and a same-photo version switch differ in what else must reset (zoom
    /// recenters on a photo switch but not a version switch, for instance).
    fn load_version_state(&mut self, asset_id: AssetId, version: DevelopVersion) {
        self.working = version.develop;
        self.working_version = Some(version.id);
        match self.session.catalog.develop_history(version.id) {
            Ok(history) => self.develop_history = history,
            Err(error) => {
                self.status =
                    format!("Couldn't load Develop History: {error}. Switch photos to retry.");
            }
        }
        match self.session.catalog.develop_snapshots(version.id) {
            Ok(snapshots) => self.develop_snapshots = snapshots,
            Err(error) => {
                self.status =
                    format!("Couldn't load Develop Snapshots: {error}. Switch photos to retry.");
            }
        }
        match self.session.catalog.develop_versions(asset_id) {
            Ok(versions) => self.develop_versions = versions,
            Err(error) => {
                self.status =
                    format!("Couldn't load Develop versions: {error}. Switch photos to retry.");
            }
        }
    }

    /// Reset session undo/redo to the current `working`/`working_id`/
    /// `working_version` — session undo/redo never crosses a photo switch or
    /// a Develop version switch (#276): an undo issued right after switching
    /// must never undo the previous photo's or version's last change.
    fn reset_edit_history(&mut self) {
        self.history = EditHistory {
            asset: self.working_id,
            version: self.working_version,
            settled: self.working.clone(),
            undo: Vec::new(),
            redo: Vec::new(),
            pending_action: DevelopAction::Auto,
        };
    }

    /// Resolve any canvas-owning Crop/Mask session and commit any settled but
    /// not-yet-persisted edit — the shared precondition for every action that
    /// changes which Develop version is active underneath the editor
    /// (switch/create/delete, #276), so a version transition never leaves an
    /// uncommitted crop/mask hanging or drops the user's latest tweak from a
    /// version `create` copy.
    ///
    /// This is the same resolution [`Self::set_develop_tool_mode`]'s
    /// `DevelopToolMode::Versions` arm performs on *entering* Versions mode;
    /// it's factored out here (rather than routed back through
    /// `set_develop_tool_mode`) because a version action can fire while
    /// already in Versions mode, where `set_develop_tool_mode(Versions)`
    /// would be a same-target transition and thus a confusing way to spell
    /// "resolve Crop/Mask again." Both call sites resolve to exactly
    /// `confirm_crop` + `exit_mask_mode`; if that resolution ever grows a
    /// third step, add it here — `set_develop_tool_mode`'s Versions arm calls
    /// this same function so the two can never drift apart.
    fn resolve_for_version_change(&mut self) {
        self.confirm_crop();
        self.exit_mask_mode();
        self.commit_edit();
    }

    /// Finish switching the active Develop version underneath the editor —
    /// the single hook for "a version action just committed" shared by
    /// [`Self::select_version`], [`Self::create_version`], and the
    /// active-version branch of [`Self::delete_version`] (#276): clear
    /// version-scoped UI selection state, load the new version's Develop
    /// state/History/Snapshots/version list, reset undo/redo, resync any open
    /// crop/mask session, and refresh the in-memory asset cache (so
    /// `export_settings_for`/the Library grid's version-count indicator for
    /// this asset don't read stale data if the user switches away before
    /// anything else would have refreshed it).
    fn finish_version_change(&mut self, asset_id: AssetId, version: DevelopVersion) {
        self.selected_history = None;
        self.snapshot_rename_id = None;
        self.pending_restore = None;
        self.version_rename_id = None;
        self.load_version_state(asset_id, version);
        self.reset_edit_history();
        self.sync_crop_edit();
        self.sync_mask_edit();
        self.reload_assets();
    }

    /// Switch the active Develop version for the active asset (Versions mode
    /// picker, #276): resolve Crop/Mask, persist the selection, then re-sync
    /// `working`/`working_version`/History/Snapshots/undo-redo the same way a
    /// photo switch does.
    fn select_version(&mut self, version_id: DevelopVersionId) {
        let Some(asset_id) = self.working_id else {
            return;
        };
        if self.working_version == Some(version_id) {
            return; // already active — a picker click on the current row is a no-op
        }
        self.resolve_for_version_change();
        match self
            .session
            .catalog
            .select_develop_version(asset_id, version_id)
        {
            Ok(()) => match self.session.catalog.active_develop_version(asset_id) {
                Ok(version) => {
                    self.finish_version_change(asset_id, version);
                    self.status = "Switched Develop version.".to_string();
                }
                Err(error) => {
                    self.status = format!("Switched Develop version, but couldn't reload it: {error}. Switch photos to retry.");
                }
            },
            Err(error) => {
                self.status = format!("Couldn't switch Develop version: {error}.");
            }
        }
    }

    /// Create a new alternative Develop version from the active version's
    /// complete current state, then switch to it (#276). Resolves Crop/Mask
    /// and commits any settled-but-unpersisted edit first, so the copy always
    /// includes the user's latest tweak rather than a stale persisted state.
    fn create_version(&mut self) {
        let Some(asset_id) = self.working_id else {
            return;
        };
        self.resolve_for_version_change();
        match self.session.catalog.create_develop_version(asset_id) {
            Ok(version) => {
                let name = version.name.clone();
                self.finish_version_change(asset_id, version);
                self.status = format!("Created Develop version \"{name}\".");
            }
            Err(error) => {
                self.status = format!("Couldn't create Develop version: {error}.");
            }
        }
    }

    /// Begin renaming `version_id` in the picker, seeding the rename buffer
    /// with its current name.
    fn begin_rename_version(&mut self, version_id: DevelopVersionId, current_name: &str) {
        self.version_rename_id = Some(version_id);
        self.version_rename_input = current_name.to_string();
    }

    /// Rename a Develop version (Primary included — only its `is_primary`
    /// role is immutable, not its name). The catalog resolves a colliding
    /// name to a deterministic suffix (`Version (2)`, …) and hands back the
    /// final name; surface it in the status line whenever the *version's own
    /// name actually changed to something other than what the user typed*,
    /// so a silent rename never looks like data loss — mirroring
    /// [`Self::rename_develop_snapshot`]'s before/after comparison rather
    /// than comparing the result against the raw request (which would
    /// misreport a case-only or whitespace-only request, where the catalog's
    /// own no-op path returns the version's unchanged existing name, as if it
    /// had collided with a *different* version).
    fn rename_version(&mut self, version_id: DevelopVersionId) {
        let Some(asset_id) = self.working_id else {
            return;
        };
        let requested = self.version_rename_input.trim().to_string();
        let previous_name = self
            .develop_versions
            .iter()
            .find(|v| v.id == version_id)
            .map(|v| v.name.clone());
        match self
            .session
            .catalog
            .rename_develop_version(asset_id, version_id, &requested)
        {
            Ok(version) => {
                let changed = previous_name.as_deref() != Some(version.name.as_str());
                if let Some(existing) = self
                    .develop_versions
                    .iter_mut()
                    .find(|v| v.id == version_id)
                {
                    existing.name = version.name.clone();
                }
                self.version_rename_id = None;
                self.version_rename_input.clear();
                self.reload_assets();
                self.status = if !changed {
                    "Develop version name unchanged.".to_string()
                } else if version.name == requested {
                    "Develop version renamed.".to_string()
                } else {
                    format!(
                        "Develop version renamed to \"{}\" (\"{requested}\" was already in use).",
                        version.name
                    )
                };
            }
            Err(error) => {
                self.status = format!("Couldn't rename Develop version: {error}.");
            }
        }
    }

    /// Delete an alternative Develop version (never Primary — the picker
    /// disables that control, but the catalog call is also safe to make
    /// defensively). Re-syncs to Primary when the deleted version was active
    /// (the catalog already reselected it); otherwise only the version list
    /// needs a refresh since the current selection is untouched.
    fn delete_version(&mut self, version_id: DevelopVersionId) {
        let Some(asset_id) = self.working_id else {
            return;
        };
        if self
            .develop_versions
            .iter()
            .any(|v| v.id == version_id && v.is_primary)
        {
            self.status = "The Primary Develop version can't be deleted.".to_string();
            return;
        }
        let was_active = self.working_version == Some(version_id);
        if was_active {
            self.resolve_for_version_change();
        }
        match self
            .session
            .catalog
            .delete_develop_version(asset_id, version_id)
        {
            Ok(()) => {
                if was_active {
                    match self.session.catalog.active_develop_version(asset_id) {
                        Ok(version) => self.finish_version_change(asset_id, version),
                        Err(error) => {
                            self.status = format!(
                                "Deleted Develop version, but couldn't reload the new active version: {error}. Switch photos to retry."
                            );
                            return;
                        }
                    }
                } else {
                    match self.session.catalog.develop_versions(asset_id) {
                        Ok(versions) => self.develop_versions = versions,
                        Err(error) => {
                            self.status = format!(
                                "Deleted Develop version, but couldn't refresh the version list: {error}."
                            );
                            return;
                        }
                    }
                    self.reload_assets();
                }
                self.status = "Deleted Develop version.".to_string();
            }
            Err(error) => {
                self.status = format!("Couldn't delete Develop version: {error}.");
            }
        }
    }

    /// Persist the current working state atomically with one durable History row.
    /// On failure the live working state stays available for retry, while the
    /// asset cache is restored to the last successfully settled state.
    fn persist_working(&mut self, action: DevelopAction) -> bool {
        let (Some(asset_id), Some(version_id)) = (self.working_id, self.working_version) else {
            self.status =
                "Couldn't save Develop History: no active Develop version. Switch photos to retry."
                    .to_string();
            return false;
        };

        match self
            .session
            .catalog
            .commit_develop(version_id, &self.working, action)
        {
            Ok(created) => {
                if let Some(entry) = created {
                    self.develop_history.insert(0, entry);
                }
                let working = self.working.clone();
                if let Some(asset) = self.asset_mut(asset_id) {
                    asset.develop = working;
                }
                self.status = "Develop edit saved.".to_string();
                true
            }
            Err(error) => {
                let settled = self.history.settled.clone();
                if let Some(asset) = self.asset_mut(asset_id) {
                    asset.develop = settled;
                }
                self.status = format!(
                    "Couldn't save Develop edit: {error}. Your change is still visible; release the pointer or repeat the action to retry."
                );
                false
            }
        }
    }

    /// Record one settled edit. Mid-drag staging never writes the catalog, so a
    /// continuous gesture coalesces into exactly this one transaction.
    fn commit_edit(&mut self) {
        if self.history.asset != self.working_id
            || self.history.version != self.working_version
            || self.working == self.history.settled
        {
            return;
        }
        let action = self.history.pending_action;
        let previous = self.history.settled.clone();
        if self.persist_working(action) {
            self.history.undo.push(previous);
            self.history.redo.clear();
            self.history.settled = self.working.clone();
            self.history.pending_action = DevelopAction::Auto;
        }
    }

    /// Commit a settled edit once the user stops dragging (no pointer held).
    fn record_history(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.pointer.any_down()) {
            self.commit_edit();
        }
    }

    fn undo(&mut self) {
        let Some(previous) = self.history.undo.last().cloned() else {
            return;
        };
        let current = self.working.clone();
        self.working = previous.clone();
        self.history.pending_action = DevelopAction::Undo;
        if self.persist_working(DevelopAction::Undo) {
            self.history.undo.pop();
            self.history.redo.push(current);
            self.history.settled = previous;
            self.history.pending_action = DevelopAction::Auto;
            self.sync_crop_edit();
            self.sync_mask_edit();
        }
    }

    fn redo(&mut self) {
        let Some(next) = self.history.redo.last().cloned() else {
            return;
        };
        let current = self.working.clone();
        self.working = next.clone();
        self.history.pending_action = DevelopAction::Redo;
        if self.persist_working(DevelopAction::Redo) {
            self.history.redo.pop();
            self.history.undo.push(current);
            self.history.settled = next;
            self.history.pending_action = DevelopAction::Auto;
            self.sync_crop_edit();
            self.sync_mask_edit();
        }
    }

    fn create_develop_snapshot(&mut self, source: SnapshotSource) {
        let Some(version_id) = self.working_version else {
            self.status = "Couldn't create snapshot: no active Develop version.".to_string();
            return;
        };
        match self
            .session
            .catalog
            .create_snapshot(version_id, source, &self.snapshot_name_input)
        {
            Ok(snapshot) => {
                self.develop_snapshots.insert(0, snapshot);
                self.snapshot_name_input.clear();
                self.status = "Develop snapshot created.".to_string();
            }
            Err(error) => {
                self.status = format!("Couldn't create Develop snapshot: {error}.");
            }
        }
    }

    fn rename_develop_snapshot(&mut self, snapshot_id: DevelopSnapshotId) {
        let Some(version_id) = self.working_version else {
            return;
        };
        let previous_name = self
            .develop_snapshots
            .iter()
            .find(|candidate| candidate.id == snapshot_id)
            .map(|snapshot| snapshot.name.clone());
        match self.session.catalog.rename_snapshot(
            version_id,
            snapshot_id,
            &self.snapshot_rename_input,
        ) {
            Ok(snapshot) => {
                let changed = previous_name.as_deref() != Some(snapshot.name.as_str());
                if let Some(existing) = self
                    .develop_snapshots
                    .iter_mut()
                    .find(|candidate| candidate.id == snapshot_id)
                {
                    *existing = snapshot;
                }
                self.snapshot_rename_id = None;
                self.snapshot_rename_input.clear();
                self.status = if changed {
                    "Develop snapshot renamed.".to_string()
                } else {
                    "Develop snapshot name unchanged.".to_string()
                };
            }
            Err(error) => {
                self.status = format!("Couldn't rename Develop snapshot: {error}.");
            }
        }
    }

    fn delete_develop_snapshot(&mut self, snapshot_id: DevelopSnapshotId) {
        let Some(version_id) = self.working_version else {
            return;
        };
        match self
            .session
            .catalog
            .delete_snapshot(version_id, snapshot_id)
        {
            Ok(()) => {
                self.develop_snapshots
                    .retain(|snapshot| snapshot.id != snapshot_id);
                self.status = "Develop snapshot deleted.".to_string();
            }
            Err(error) => {
                self.status = format!("Couldn't delete Develop snapshot: {error}.");
            }
        }
    }

    fn restore_snapshot_entry(&mut self, snapshot_id: DevelopSnapshotId) {
        let Some(version_id) = self.working_version else {
            self.status = "Couldn't restore snapshot: no active Develop version.".to_string();
            return;
        };
        match self
            .session
            .catalog
            .restore_snapshot(version_id, snapshot_id)
        {
            Ok(entry) => {
                let previous = self.history.settled.clone();
                self.working = entry.develop.clone();
                if self.working != previous {
                    self.history.undo.push(previous);
                    self.history.redo.clear();
                }
                self.history.settled = self.working.clone();
                self.history.pending_action = DevelopAction::Auto;
                if let Some(asset_id) = self.working_id {
                    let working = self.working.clone();
                    if let Some(asset) = self.asset_mut(asset_id) {
                        asset.develop = working;
                    }
                }
                self.develop_history.insert(0, entry);
                self.sync_crop_edit();
                self.sync_mask_edit();
                self.status = "Develop snapshot restored.".to_string();
            }
            Err(error) => {
                self.status = format!(
                    "Couldn't restore Develop snapshot: {error}. Select it again to retry."
                );
            }
        }
    }

    /// Restore a complete historical snapshot and append a new restoration row.
    fn restore_history_entry(&mut self, history_id: DevelopHistoryId) {
        let Some(version_id) = self.working_version else {
            self.status =
                "Couldn't restore Develop History: no active Develop version.".to_string();
            return;
        };
        match self.session.catalog.restore_history(version_id, history_id) {
            Ok(entry) => {
                let previous = self.history.settled.clone();
                self.working = entry.develop.clone();
                if self.working != previous {
                    self.history.undo.push(previous);
                    self.history.redo.clear();
                }
                self.history.settled = self.working.clone();
                self.history.pending_action = DevelopAction::Auto;
                self.pending_restore = None;
                if let Some(asset_id) = self.working_id {
                    let working = self.working.clone();
                    if let Some(asset) = self.asset_mut(asset_id) {
                        asset.develop = working;
                    }
                }
                self.develop_history.insert(0, entry);
                self.sync_crop_edit();
                self.sync_mask_edit();
                self.status = "Develop History state restored.".to_string();
            }
            Err(error) => {
                self.pending_restore = Some(history_id);
                self.status = format!(
                    "Couldn't restore Develop History: {error}. Select the entry again to retry."
                );
            }
        }
    }
    /// Mirror `working.crop` back into an open crop-mode session: undo/redo
    /// (or a develop reset) can change the crop out from under the overlay,
    /// which must follow rather than write the stale rect back. Any
    /// in-progress drag is dropped — its base state no longer exists.
    fn sync_crop_edit(&mut self) {
        if let Some(edit) = self.crop_edit.as_mut() {
            edit.crop = self.working.crop.unwrap_or_default();
            edit.active = None;
        }
    }

    /// The single state transition for Develop tool selection. Moving away
    /// from Crop confirms its live write-through edit; moving away from Mask
    /// clears the session and its preview overlay.
    fn set_develop_tool_mode(&mut self, target: DevelopToolMode) {
        match target {
            DevelopToolMode::Edit => {
                self.confirm_crop();
                self.exit_mask_mode();
            }
            DevelopToolMode::Crop => {
                self.exit_mask_mode();
                self.enter_crop_mode();
            }
            DevelopToolMode::Mask => {
                self.confirm_crop();
                self.enter_mask_mode();
            }
            DevelopToolMode::Versions => {
                self.confirm_crop();
                self.exit_mask_mode();
            }
        }
        self.develop_tool_mode = target;
        debug_assert!(matches!(
            (
                self.develop_tool_mode,
                self.crop_edit.is_some(),
                self.mask_edit.is_some()
            ),
            (DevelopToolMode::Edit, false, false)
                | (DevelopToolMode::Crop, true, false)
                | (DevelopToolMode::Mask, false, true)
                | (DevelopToolMode::Versions, false, false)
        ));
    }

    /// `M`: enter masking mode, or leave it if already active.
    fn toggle_mask_mode(&mut self) {
        let target = if self.develop_tool_mode == DevelopToolMode::Mask {
            DevelopToolMode::Edit
        } else {
            DevelopToolMode::Mask
        };
        self.set_develop_tool_mode(target);
    }

    /// Enter masking mode, selecting the most recent existing mask (Lightroom
    /// shows the latest) or leaving `active` empty until the first stroke or
    /// "+ Add" creates one. A no-op while cropping — the two tools are
    /// mutually exclusive and crop owns the pointer.
    fn enter_mask_mode(&mut self) {
        if self.crop_edit.is_some() || self.mask_edit.is_some() {
            return;
        }
        // Masking and the before/after comparison are mutually exclusive: the
        // pointer belongs to the mask, not a compare view, and the mask overlay
        // is only meaningful over the edited image. Reset to the plain
        // after-view on entry (symmetric with the compare controls cancelling
        // masking below).
        self.before_after.set_shell(ComparisonShell::Single);
        self.before_after.toggled_before = false;
        self.develop_tool_mode = DevelopToolMode::Mask;
        self.mask_edit = Some(MaskEdit {
            active: self.working.masks.len().checked_sub(1),
            brush: BrushParams::default(),
            painting: false,
            show_overlay: true,
            preview_before: false,
            overlay: None,
            handle_drag: None,
            body_drag: None,
            active_component: 0,
        });
    }

    fn exit_mask_mode(&mut self) {
        self.mask_edit = None;
        if self.develop_tool_mode == DevelopToolMode::Mask {
            self.develop_tool_mode = DevelopToolMode::Edit;
        }
    }

    /// Switch the before/after comparison shell, cancelling any masking session.
    /// Wipe/Split always show the unedited image and Single-with-before shows it
    /// too, so comparing and masking are mutually exclusive — the pointer belongs
    /// to the compare view. `Single` (the plain after-view) is neutral, but we
    /// still exit masking only when leaving after-view; entering `Single` from a
    /// compare shell doesn't re-enter masking.
    fn set_comparison_shell(&mut self, shell: ComparisonShell) {
        if shell != ComparisonShell::Single {
            self.exit_mask_mode();
        }
        self.before_after.set_shell(shell);
    }

    /// Toggle the Single-shell "show before" preview. Turning it on shows the
    /// unedited image, so it cancels masking; turning it back off does not
    /// re-enter masking. No-op outside the Single shell (Wipe/Split have no
    /// before toggle).
    fn toggle_before(&mut self) {
        if self.before_after.shell != ComparisonShell::Single {
            return;
        }
        let showing_before = !self.before_after.toggled_before;
        if showing_before {
            self.exit_mask_mode();
        }
        self.before_after.toggled_before = showing_before;
    }

    /// Whether Mask mode is currently showing the recipe with its active mask
    /// omitted. The same semantic hold-before key used by normal Develop
    /// comparison becomes mask-specific while a mask session owns the canvas.
    fn mask_before_preview_active(&self) -> bool {
        self.mask_edit.as_ref().is_some_and(|edit| {
            edit.active
                .is_some_and(|index| index < self.working.masks.len())
                && (edit.preview_before || self.before_after.holding_before)
        })
    }

    /// Toggle Mask mode's sticky before preview. Unlike generic before/after,
    /// this deliberately keeps the masking session alive and changes no recipe.
    fn toggle_mask_before_preview(&mut self) {
        let valid_active = self.mask_edit.as_ref().is_some_and(|edit| {
            edit.active
                .is_some_and(|index| index < self.working.masks.len())
        });
        if valid_active {
            if let Some(edit) = self.mask_edit.as_mut() {
                edit.preview_before = !edit.preview_before;
            }
        }
    }

    /// Resolve the view-only Mask-before recipe only while its hold/toggle is
    /// active. Production preview selection and headless rendered-output tests
    /// share this exact seam.
    fn mask_before_settings(&self) -> Option<DevelopSettings> {
        if !self.mask_before_preview_active() {
            return None;
        }
        let active = self.mask_edit.as_ref()?.active?;
        mask_before_compare_settings(&self.working, active)
    }

    /// Toggle the sticky clipping overlay (the toggle hotkey, `develop.clip-toggle`):
    /// both ends flip together to `!(high || low)` — pressing once when either or
    /// both are off turns both on; pressing again turns both off. Independent of
    /// the histogram triangles, which flip exactly one end each.
    fn toggle_clip_sticky(&mut self) {
        let on = !(self.clip_sticky_high || self.clip_sticky_low);
        self.clip_sticky_high = on;
        self.clip_sticky_low = on;
    }

    /// Keep the active-mask index valid after an undo/redo/reset changed
    /// `working.masks` out from under the session; drop any in-progress stroke
    /// and the stale overlay cache.
    fn sync_mask_edit(&mut self) {
        let n = self.working.masks.len();
        if let Some(edit) = self.mask_edit.as_mut() {
            edit.painting = false;
            edit.handle_drag = None;
            edit.overlay = None;
            edit.active = if n == 0 {
                None
            } else {
                Some(edit.active.map_or(n - 1, |i| i.min(n - 1)))
            };
            edit.active_component = 0;
        }
    }

    /// Append a fresh empty mask and select it. Undoable like any edit.
    fn add_brush_mask(&mut self) {
        self.add_geometry_mask(empty_brush_geometry());
    }

    /// Append a single-component mask carrying `geometry`, anchored to the
    /// current crop (#270), select it, and persist.
    fn add_geometry_mask(&mut self, geometry: MaskGeometry) {
        let anchor = self.working.crop.unwrap_or_default();
        self.push_anchored_geometry_mask(geometry, anchor);
    }

    /// As [`Self::add_geometry_mask`], but anchored to an explicit crop
    /// rather than the current one (#270) — used to land an async Select
    /// Subject result under the crop captured at spawn time, which may no
    /// longer be the current crop by the time inference finishes.
    fn push_anchored_geometry_mask(&mut self, geometry: MaskGeometry, anchor: Crop) {
        let mut mask = Mask::from_geometry(geometry);
        mask.components[0].anchor = Some(anchor);
        self.push_mask(mask);
    }

    /// One-click gradient entry: enter masking (if not cropping) and immediately
    /// create a mask of `geometry`, so a Linear/Radial mask can be started from a
    /// cold develop panel without first clicking Brush to open the tool. A no-op
    /// while cropping (`enter_mask_mode` won't open, so no mask is created).
    fn start_geometry_mask(&mut self, geometry: MaskGeometry) {
        self.enter_mask_mode();
        if self.mask_edit.is_some() {
            self.add_geometry_mask(geometry);
        }
    }

    fn push_mask(&mut self, mask: Mask) {
        self.working.masks.push(mask);
        let idx = self.working.masks.len() - 1;
        if let Some(edit) = self.mask_edit.as_mut() {
            edit.active = Some(idx);
            edit.active_component = 0;
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// The active mask + component indices, each clamped to what exists.
    fn active_mask_component(&self) -> Option<(usize, usize)> {
        let edit = self.mask_edit.as_ref()?;
        let mi = edit.active?;
        let mask = self.working.masks.get(mi)?;
        if mask.components.is_empty() {
            return None;
        }
        Some((mi, edit.active_component.min(mask.components.len() - 1)))
    }

    /// The active mask component's anchor crop, or the current crop when
    /// there is no active component or it isn't anchored (#270) — the same
    /// "`None` means the current crop" fallback [`rpe_core::mask`] applies.
    fn active_anchor(&self) -> Crop {
        self.active_mask_component()
            .and_then(|(mi, ci)| self.working.masks[mi].components.get(ci))
            .and_then(|c| c.anchor)
            .unwrap_or_else(|| self.working.crop.unwrap_or_default())
    }

    /// Display uv → the active component's anchor uv (#270). `full` is the
    /// displayed frame's size (see [`oriented_from_view`]); identity when the
    /// active component's anchor equals the current crop, which is the
    /// overwhelmingly common case (a component just authored, or one never
    /// anchored under an older crop).
    fn to_anchor_uv(&self, uv: [f32; 2], full: egui::Vec2) -> [f32; 2] {
        let view = self.working.crop.unwrap_or_default();
        let anchor = self.active_anchor();
        let (ow, oh) = oriented_from_view(full, view);
        view.remap_uv(&anchor, uv, ow, oh)
    }

    /// The active component's anchor uv → display uv (#270) — the exact
    /// inverse of [`Self::to_anchor_uv`], used to draw a component's own
    /// stored (anchor-space) geometry at its correct on-screen position.
    fn to_display_uv(&self, uv: [f32; 2], full: egui::Vec2) -> [f32; 2] {
        let view = self.working.crop.unwrap_or_default();
        let anchor = self.active_anchor();
        let (ow, oh) = oriented_from_view(full, view);
        anchor.remap_uv(&view, uv, ow, oh)
    }

    /// Convert a brush size (fraction of the *current view's* long edge, what
    /// the size slider means to the user) into the fraction of the active
    /// component's anchor frame that spans the same on-screen pixel extent
    /// (#270) — so a stroke painted onto a component anchored under an older
    /// crop keeps the radius the user actually set.
    fn remap_size_to_anchor(&self, size: f32, full: egui::Vec2) -> f32 {
        let view = self.working.crop.unwrap_or_default();
        let anchor = self.active_anchor();
        let (ow, oh) = oriented_from_view(full, view);
        view.remap_size(&anchor, size, ow, oh)
    }

    /// Add a combine component (`Add` by default) to the active mask,
    /// anchored to the current crop (#270), and select it — Lightroom's "add
    /// to / subtract from" a mask.
    fn add_component(&mut self, geometry: MaskGeometry, op: CombineOp) {
        let anchor = self.working.crop.unwrap_or_default();
        let Some(mi) = self.mask_edit.as_ref().and_then(|e| e.active) else {
            return;
        };
        let Some(mask) = self.working.masks.get_mut(mi) else {
            return;
        };
        mask.components
            .push(MaskComponent::anchored(geometry, op, anchor));
        let ci = mask.components.len() - 1;
        if let Some(edit) = self.mask_edit.as_mut() {
            edit.active_component = ci;
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Render one compact Lightroom-style component-operation menu. Synchronous
    /// geometry choices return through `ComponentAction` so the caller can
    /// apply them after the panel has finished borrowing its widgets; AI
    /// choices start the existing worker after the popup closes.
    fn component_operation_menu(
        &mut self,
        ui: &mut egui::Ui,
        mask_idx: usize,
        op: CombineOp,
        subject_input: Option<(rpe_catalog::AssetId, std::path::PathBuf)>,
        subject_busy: bool,
    ) -> Option<ComponentAction> {
        let (label, hint) = match op {
            CombineOp::Add => ("Add", "Add another mask component to the active mask"),
            CombineOp::Subtract => (
                "Subtract",
                "Remove another mask component from the active mask",
            ),
            CombineOp::Intersect => (
                "Intersect with",
                "Keep only the overlap between the active mask and another component",
            ),
        };
        let mut action = None;
        let mut ai_choice = None;
        let menu = ui.menu_button(label, |ui| {
            ui.set_min_width(150.0);
            ui.label("Choose a mask component");
            ui.separator();
            for (name, geometry, option_hint) in [
                (
                    "Brush",
                    empty_brush_geometry(),
                    "Paint this component on the photo",
                ),
                (
                    "Linear",
                    default_linear_geometry(),
                    "Use a linear gradient component",
                ),
                (
                    "Radial",
                    default_radial_geometry(),
                    "Use a radial gradient component",
                ),
                (
                    "Rectangle",
                    default_rect_geometry(),
                    "Constrain the component to an axis-aligned rectangle",
                ),
            ] {
                if ui.button(name).on_hover_text(option_hint).clicked() {
                    action = Some(ComponentAction::Add(geometry, op));
                    ui.close();
                }
            }
            if let Some((asset, path)) = &subject_input {
                ui.separator();
                // Every AI Select entry (#236), not just Subject/Background.
                for ai in subject_select::AiTarget::ALL {
                    if ui
                        .add_enabled(!subject_busy, egui::Button::new(ai.label()))
                        .on_hover_text(ai.tooltip())
                        .clicked()
                    {
                        ai_choice = Some((*asset, path.clone(), ai));
                        ui.close();
                    }
                }
            }
        });
        menu.response.on_hover_text(hint);
        if let Some((asset, path, ai)) = ai_choice {
            self.start_subject_component(ui.ctx(), asset, path, mask_idx, op, ai);
        }
        action
    }

    /// Launch an AI selection as a combine component on mask `mask_idx` with the
    /// given op — the async equivalent of an `Add`/`Subtract`/`Intersect` tool
    /// button. The op rides `SubjectTarget` so it survives the off-thread job and
    /// is applied when the baked raster lands (see `pump_subject_select`). The
    /// current crop is captured now as the raster's anchor (#270) — the same
    /// clone-point as the settings the worker renders with (`self.working`),
    /// since the raster's grid spans the frame it was segmented from, which
    /// may no longer be the current crop by the time inference finishes.
    fn start_subject_component(
        &mut self,
        ctx: &egui::Context,
        asset: rpe_catalog::AssetId,
        path: std::path::PathBuf,
        mask_idx: usize,
        op: CombineOp,
        ai: subject_select::AiTarget,
    ) {
        self.subject_error = None;
        let anchor = self.working.crop.unwrap_or_default();
        self.subject.start(
            ctx,
            path,
            self.working.clone(),
            subject_select::SubjectTarget {
                asset,
                kind: subject_select::SubjectTargetKind::AddToMask(mask_idx),
                op,
                ai,
                anchor,
            },
        );
    }

    /// Absorb a finished Select Subject job: attach the baked raster to the
    /// target captured at click time, re-validated against the present — the
    /// photo may have changed and the target mask may be gone by the time
    /// inference lands.
    fn pump_subject_select(&mut self) {
        let Some(outcome) = self.subject.poll() else {
            return;
        };
        match outcome {
            Ok((geometry, target)) => {
                self.subject_error = None;
                if self.session.active_id() != Some(target.asset) {
                    // The user moved on; a subject raster is only meaningful
                    // for the photo it was segmented from.
                    self.status =
                        "Select Subject finished after the photo changed; discarded.".to_string();
                    return;
                }
                match target.kind {
                    subject_select::SubjectTargetKind::AddToMask(mi)
                        if mi < self.working.masks.len() =>
                    {
                        // Directly by index — the mask may no longer be the
                        // active one, but it's still the one the user asked on.
                        self.working.masks[mi]
                            .components
                            .push(MaskComponent::anchored(geometry, target.op, target.anchor));
                        let ci = self.working.masks[mi].components.len() - 1;
                        if let Some(edit) = self.mask_edit.as_mut() {
                            if edit.active == Some(mi) {
                                edit.active_component = ci;
                            }
                            edit.overlay = None;
                        }
                        self.stage_working(DevelopAction::Mask);
                    }
                    // Target mask deleted mid-flight: land the result as a
                    // fresh mask rather than dropping ~a minute of work. Still
                    // anchored to the crop captured at spawn (#270), not
                    // whatever the current crop is now.
                    subject_select::SubjectTargetKind::AddToMask(_)
                    | subject_select::SubjectTargetKind::NewMask => {
                        self.push_anchored_geometry_mask(geometry, target.anchor)
                    }
                }
            }
            Err(e) => self.subject_error = Some(e),
        }
    }

    /// Remove the active component (a mask keeps at least one; delete the mask
    /// itself to drop the last).
    fn delete_active_component(&mut self) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        if self.working.masks[mi].components.len() <= 1 {
            return;
        }
        self.working.masks[mi].components.remove(ci);
        if let Some(edit) = self.mask_edit.as_mut() {
            edit.active_component = ci.saturating_sub(1);
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Remove the active mask and re-point the selection. Undoable.
    fn delete_active_mask(&mut self) {
        let Some(idx) = self.mask_edit.as_ref().and_then(|e| e.active) else {
            return;
        };
        if idx >= self.working.masks.len() {
            return;
        }
        self.working.masks.remove(idx);
        self.stage_working(DevelopAction::Mask);
        self.sync_mask_edit();
    }

    /// Begin a brush stroke at `screen`, creating the active mask first if the
    /// session doesn't have one. The whole press→drag→release is one undo step
    /// because `record_history` only commits once the pointer is up.
    fn brush_begin(&mut self, img_rect: egui::Rect, screen: egui::Pos2) {
        let Some(params) = self.mask_edit.as_ref().map(|e| e.brush) else {
            return;
        };
        // Resolve (or lazily create) the mask to paint into. A freshly
        // created mask is anchored to the current crop (#270) — as is every
        // authoring site — so painting into it is the identity mapping below.
        let mi = match self.mask_edit.as_ref().and_then(|e| e.active) {
            Some(i) if i < self.working.masks.len() => i,
            _ => {
                let anchor = self.working.crop.unwrap_or_default();
                let mut mask = Mask::from_geometry(empty_brush_geometry());
                mask.components[0].anchor = Some(anchor);
                self.working.masks.push(mask);
                let i = self.working.masks.len() - 1;
                if let Some(edit) = self.mask_edit.as_mut() {
                    edit.active = Some(i);
                    edit.active_component = 0;
                }
                i
            }
        };
        let ci = self
            .mask_edit
            .as_ref()
            .map_or(0, |e| e.active_component)
            .min(self.working.masks[mi].components.len().saturating_sub(1));
        // Map the click through the target component's anchor (#270): a
        // no-op for the common just-created/never-re-cropped case, but keeps
        // the stroke on the pixels under the cursor when painting more onto a
        // component anchored under an older crop. `size` converts the same
        // way so the on-screen brush radius the user set is preserved.
        let full = img_rect.size();
        let uv = self.to_anchor_uv(img_uv(img_rect, screen), full);
        let size = self.remap_size_to_anchor(params.size, full);
        // Only brush components take strokes; on a gradient component the tool is
        // a no-op (the preview drives handles there instead).
        if let Some(MaskGeometry::Brush { strokes }) = self.working.masks[mi]
            .components
            .get_mut(ci)
            .map(|c| &mut c.geometry)
        {
            strokes.push(BrushStroke {
                points: vec![StrokePoint {
                    pos: uv,
                    pressure: 1.0,
                }],
                size,
                feather: params.feather,
                flow: params.flow,
                density: params.density,
                erase: params.erase,
                auto_mask: params.auto_mask,
            });
        }
        if let Some(edit) = self.mask_edit.as_mut() {
            edit.painting = true;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Extend the in-progress stroke with another sample, skipping points that
    /// barely moved so a held-still pointer doesn't bloat the polyline.
    /// `pressure` is a constant 1.0 — egui surfaces stylus force only on touch
    /// events, not the mouse/pen pointer path, so P2 records uniform pressure.
    fn brush_extend(&mut self, img_rect: egui::Rect, screen: egui::Pos2) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        // Map through the active component's anchor (#270), same as
        // `brush_begin` — a no-op unless it outlived a crop change.
        let uv = self.to_anchor_uv(img_uv(img_rect, screen), img_rect.size());
        let mut appended = false;
        // Only brush components take strokes (see `brush_begin`).
        if let Some(MaskGeometry::Brush { strokes }) = self.working.masks[mi]
            .components
            .get_mut(ci)
            .map(|c| &mut c.geometry)
        {
            if let Some(stroke) = strokes.last_mut() {
                let far_enough = stroke.points.last().is_none_or(|p| {
                    let (dx, dy) = (p.pos[0] - uv[0], p.pos[1] - uv[1]);
                    dx * dx + dy * dy > MIN_STROKE_STEP * MIN_STROKE_STEP
                });
                if far_enough {
                    stroke.points.push(StrokePoint {
                        pos: uv,
                        pressure: 1.0,
                    });
                    appended = true;
                }
            }
        }
        if appended {
            self.stage_working(DevelopAction::Mask);
        }
    }

    /// While crop mode is open, mirror the in-progress rect into `working` (a
    /// full-frame rect collapses to `None`, staying a render passthrough) so
    /// every settled gesture lands on the undo stack like any slider edit —
    /// undo/redo works live inside crop mode, Lightroom-style. Called once
    /// per develop frame, after the overlay has processed input.
    fn write_through_crop(&mut self) {
        let Some(edit) = &self.crop_edit else {
            return;
        };
        let target = settings_crop(edit.crop);
        if self.working.crop != target {
            self.working.crop = target;
            self.stage_working(DevelopAction::Crop);
        }
    }

    /// Stage a live preview state without touching SQLite. Explicit action
    /// classification is retained until the next successful settle.
    fn stage_working(&mut self, action: DevelopAction) {
        if action != DevelopAction::Auto {
            self.history.pending_action = action;
        }
        if let Some(id) = self.working_id {
            let working = self.working.clone();
            if let Some(asset) = self.asset_mut(id) {
                asset.develop = working;
            }
        }
    }

    /// Apply a 90°-rotate or mirror `delta` to the orientation override,
    /// remapping the crop (and any open crop-mode session) with it so both
    /// keep selecting the same image content. One call = one undo step.
    fn apply_orientation_delta(&mut self, delta: Orientation) {
        let current = self.working.orientation.unwrap_or_default();
        let next = current.then(delta);
        self.working.orientation = (next != Orientation::Normal).then_some(next);
        self.working.crop = self.working.crop.map(|c| remap_crop(c, delta));

        if let Some(edit) = self.crop_edit.as_mut() {
            edit.crop = remap_crop(edit.crop, delta);
            edit.entered = edit.entered.map(|c| remap_crop(c, delta));
            edit.active = None;
            if delta.swaps_dimensions() {
                if let crop::AspectRatio::Ratio(w, h) = edit.ratio {
                    edit.ratio = crop::AspectRatio::Ratio(h, w);
                }
            }
        }

        let action = match delta {
            Orientation::Rotate270 => DevelopAction::RotateLeft,
            Orientation::Rotate90 => DevelopAction::RotateRight,
            Orientation::MirrorHorizontal | Orientation::MirrorVertical => DevelopAction::Mirror,
            _ => DevelopAction::Auto,
        };
        self.stage_working(action);
        self.commit_edit();
    }

    fn set_rating(&mut self, id: AssetId, stars: u8) {
        if self.session.catalog.set_rating(id, stars).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.rating = stars.min(5);
            }
        }
    }

    /// Apply a star rating with toggle semantics: setting the value an asset
    /// already has clears it back to 0 (Lightroom behavior). Shared by the
    /// rating keybindings and the star strip so key and mouse agree.
    fn toggle_rating(&mut self, id: AssetId, stars: u8) {
        let cur = self.asset(id).map(|a| a.cull.rating).unwrap_or(0);
        let new = if cur == stars { 0 } else { stars };
        self.set_rating(id, new);
    }

    fn set_flag(&mut self, id: AssetId, flag: Flag) {
        if self.session.catalog.set_flag(id, flag).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.flag = flag;
            }
        }
    }

    fn set_label(&mut self, id: AssetId, label: ColorLabel) {
        if self.session.catalog.set_label(id, label).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.label = label;
            }
        }
    }

    /// Maps typed tag text to the spelling that should actually be stored:
    /// trimmed, and if it case-insensitively matches an existing tag anywhere
    /// in the catalog, the existing spelling is reused instead of the newly
    /// typed casing (so "Portrait" and "portrait" never become two rows).
    /// `None` for empty/whitespace-only input.
    fn canonical_tag(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(
            self.distinct_tags()
                .into_iter()
                .find(|t| t.eq_ignore_ascii_case(trimmed))
                .unwrap_or_else(|| trimmed.to_string()),
        )
    }

    /// Whether [`Self::tag_editor`] will actually render this frame - the
    /// only two places that call it, [`Self::library_metadata_panel`] and
    /// Develop's `develop_panel` (see `develop_view`), both require an active
    /// photo present in [`Self::assets`], and Develop additionally skips the
    /// whole panel in `develop_fullscreen`. [`Action::FocusTagField`]'s
    /// dispatch checks this before setting [`Self::want_focus_tag_field`], so
    /// the one-shot flag can't go unconsumed this frame and then fire later
    /// on an unrelated future photo/frame (e.g. pressing the shortcut with
    /// nothing selected in Library, or while Develop is fullscreen).
    fn tag_editor_will_render(&self) -> bool {
        let Some(id) = self.session.active_id() else {
            return false;
        };
        if self.asset(id).is_none() {
            return false;
        }
        match self.session.module() {
            Module::Library => true,
            Module::Develop => !self.develop_fullscreen,
        }
    }

    /// Adds `raw` (normalized via [`Self::canonical_tag`]) to every photo in
    /// [`Self::cull_targets`], mirroring [`Self::set_flag`]/[`Self::set_label`]:
    /// write through the catalog, then update the in-memory copy so
    /// group/filter-by-tag refresh without a reload.
    fn add_tag_to_targets(&mut self, raw: &str) {
        let Some(tag) = self.canonical_tag(raw) else {
            return;
        };
        for id in self.cull_targets() {
            if self.session.catalog.add_tag(id, &tag).is_ok() {
                self.resync_tags(id);
            }
        }
    }

    /// Removes `tag` (the exact stored spelling, e.g. from a chip) from every
    /// photo in [`Self::cull_targets`], mirroring [`Self::add_tag_to_targets`].
    fn remove_tag_from_targets(&mut self, tag: &str) {
        for id in self.cull_targets() {
            if self.session.catalog.remove_tag(id, tag).is_ok() {
                self.resync_tags(id);
            }
        }
    }

    /// Refreshes `id`'s in-memory `cull.tags` from the catalog's own
    /// [`Catalog::tags_for`] rather than hand-splicing the `Vec`, so the
    /// displayed order always matches what a reload would produce and can't
    /// drift from the DB's ordering/dedup rules.
    fn resync_tags(&mut self, id: AssetId) {
        if let Ok(tags) = self.session.catalog.tags_for(id) {
            if let Some(a) = self.asset_mut(id) {
                a.cull.tags = tags;
            }
        }
    }

    /// Resyncs every in-memory asset whose `cull.tags` case-insensitively
    /// contains `tag` (matching SQLite's `COLLATE NOCASE` semantics that
    /// [`Catalog::rename_tag`]/[`Catalog::delete_tag`] use), so a catalog-wide
    /// tag mutation's affected assets can't drift from what the SQL actually
    /// changed. Shared by [`Self::rename_tag_globally`]/
    /// [`Self::delete_tag_globally`] so the matching rule lives in one place.
    fn resync_assets_with_tag(&mut self, tag: &str) {
        let affected: Vec<AssetId> = self
            .assets
            .iter()
            .filter(|a| a.cull.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)))
            .map(|a| a.id)
            .collect();
        for id in affected {
            self.resync_tags(id);
        }
    }

    /// Renames `old` to `new` catalog-wide (#300), merging into `new` if it
    /// already exists (see [`Catalog::rename_tag`]). On success, every
    /// in-memory asset that carried `old` is resynced via
    /// [`Self::resync_assets_with_tag`] so group/filter-by-tag reflect the
    /// change without a reload - the same principle as
    /// [`Self::add_tag_to_targets`], just fanned out catalog-wide instead of
    /// to [`Self::cull_targets`].
    fn rename_tag_globally(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.session
            .catalog
            .rename_tag(old, new)
            .map_err(|e| e.to_string())?;
        self.resync_assets_with_tag(old);
        Ok(())
    }

    /// Deletes `name` catalog-wide (#300), mirroring
    /// [`Self::rename_tag_globally`]'s in-memory refresh.
    fn delete_tag_globally(&mut self, name: &str) -> Result<(), String> {
        self.session
            .catalog
            .delete_tag(name)
            .map_err(|e| e.to_string())?;
        self.resync_assets_with_tag(name);
        Ok(())
    }

    /// Which assets a cull keystroke targets: the whole multi-selection when
    /// there is one, otherwise just the active photo. Keeps single-select
    /// behavior identical to before while letting a Shift/Cmd selection be
    /// rated or flagged in one keystroke.
    fn cull_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if sel.len() > 1 {
            sel.to_vec()
        } else {
            self.session.active_id().into_iter().collect()
        }
    }

    /// The photos a delete acts on: the whole multi-selection, or the active
    /// photo alone when nothing else is selected.
    fn delete_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if !sel.is_empty() {
            sel.to_vec()
        } else {
            self.session.active_id().into_iter().collect()
        }
    }

    /// Batch star rating with toggle semantics decided by the active (primary)
    /// photo: pressing the value it already has clears the whole selection to
    /// 0, otherwise every selected photo gets `stars` (Lightroom behavior).
    fn rate_selection(&mut self, stars: u8) {
        let anchor = self
            .session
            .active_id()
            .and_then(|id| self.asset(id))
            .map(|a| a.cull.rating)
            .unwrap_or(0);
        let new = if anchor == stars { 0 } else { stars };
        for id in self.cull_targets() {
            self.set_rating(id, new);
        }
    }

    /// Apply a flag to every selected photo (or the active one when there is no
    /// multi-selection).
    fn flag_selection(&mut self, flag: Flag) {
        for id in self.cull_targets() {
            self.set_flag(id, flag);
        }
    }

    /// Open the delete confirmation for the current selection. Library-only and
    /// a no-op when the prompt is already open or nothing is selected, so a
    /// stray Delete/Backspace mid-edit can't fire it. Develop's filmstrip
    /// context menu uses [`Self::open_delete_prompt_for`] explicitly instead.
    fn open_delete_prompt(&mut self) {
        if self.session.module() != Module::Library {
            return;
        }
        let ids = self.delete_targets();
        self.open_delete_prompt_for(ids);
    }

    /// The ids a thumbnail's right-click menu acts on: the whole selection
    /// when the clicked photo is part of it, otherwise just the clicked photo —
    /// so a right-click never disturbs an existing multi-selection (#229).
    /// Module-agnostic: it only reads the live selection, so the same
    /// resolution rule applies to the Library grid and the Develop filmstrip
    /// (#322).
    fn context_menu_targets(&self, id: AssetId) -> Vec<AssetId> {
        if self.session.is_selected(id) {
            self.session.selection().to_vec()
        } else {
            vec![id]
        }
    }

    /// Open the delete confirmation for an explicit set of ids (the right-click
    /// menu's target — the whole selection, or just the clicked photo when it
    /// isn't part of the selection; #229). A right-click can't spawn a second
    /// prompt or a destructive path of its own. Allowed from both Library and
    /// Develop (#322) — [`fixup_selection_after_delete`] and [`develop_view`]'s
    /// missing-active-photo fallback keep Develop's active photo and filmstrip
    /// selection valid after the removal either way.
    fn open_delete_prompt_for(&mut self, ids: Vec<AssetId>) {
        let module_allows = matches!(self.session.module(), Module::Library | Module::Develop);
        if self.delete_prompt.is_some() || !module_allows {
            return;
        }
        if !ids.is_empty() {
            self.delete_prompt = Some(DeletePrompt { ids });
        }
    }

    /// Copy the given photos' original files into `dir` (#229's right-click
    /// "Copy to folder…"). Never overwrites — [`unique_export_path`] suffixes
    /// name collisions, including two same-named files from different folders —
    /// and skips any source that isn't a reachable file (e.g. an unplugged
    /// external drive, mirroring [`delete_from_disk`]'s drive-safe behavior)
    /// rather than erroring. Reports the copied/skipped tally in the status
    /// line.
    fn copy_assets_to_folder(&mut self, ids: &[AssetId], dir: &Path) {
        let mut used = std::collections::HashSet::new();
        let mut copied = 0;
        let mut skipped = 0;
        for &id in ids {
            let Some(src) = self.asset(id).map(|a| a.path.clone()) else {
                continue;
            };
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|_| src.is_file());
            let Some(name) = name else {
                skipped += 1;
                continue;
            };
            let dest = unique_export_path(dir, &name, &mut used);
            match std::fs::copy(&src, &dest) {
                Ok(_) => copied += 1,
                Err(_) => skipped += 1,
            }
        }
        self.status = if skipped > 0 {
            format!("Copied {copied} file(s); skipped {skipped} (unreachable or unwritable)")
        } else {
            format!("Copied {copied} file(s) to {}", dir.display())
        };
    }

    /// Reveal one photo's original file in the system file browser (#229's
    /// right-click "Reveal" entry). Surfaces any failure in the status line.
    fn reveal_asset(&mut self, id: AssetId) {
        let Some(path) = self.asset(id).map(|a| a.path.clone()) else {
            return;
        };
        if let Err(e) = platform::reveal_path(&path) {
            self.status = e;
        }
    }

    /// Remove photos from the catalog only, leaving their files on disk.
    fn remove_from_catalog(&mut self, ids: &[AssetId]) {
        let mut removed = 0;
        for &id in ids {
            match self.session.catalog.remove_asset(id) {
                Ok(_) => removed += 1,
                Err(e) => self.status = format!("delete failed: {e}"),
            }
        }
        self.finish_delete(removed, 0, 0);
    }

    /// Delete photos from the catalog *and* move their files to the OS Trash
    /// (recoverable). A file is only trashed once no other catalogued asset
    /// references it, so deleting one frame of a roll never destroys the
    /// others' shared file. Files that aren't reachable — e.g. on an unplugged
    /// external drive — are skipped entirely (catalog entry kept) so a
    /// disconnected volume can never orphan the catalog; the user can reconnect
    /// and retry, or use Remove from Catalog.
    fn delete_from_disk(&mut self, ids: &[AssetId]) {
        let mut removed = 0;
        let mut trashed = 0;
        let mut skipped = 0;
        for &id in ids {
            let Some(path) = self.asset(id).map(|a| a.path.clone()) else {
                continue;
            };
            if !path.exists() {
                skipped += 1;
                continue;
            }
            match self.session.catalog.remove_asset(id) {
                Ok(info) => {
                    removed += 1;
                    if info.other_refs == 0 {
                        match move_to_trash(&info.path) {
                            Ok(()) => trashed += 1,
                            Err(e) => {
                                self.status =
                                    format!("couldn't Trash {}: {e}", info.path.display());
                            }
                        }
                    }
                }
                Err(e) => self.status = format!("delete failed: {e}"),
            }
        }
        self.finish_delete(removed, trashed, skipped);
    }

    /// Resync in-memory state after a delete and report the outcome.
    fn finish_delete(&mut self, removed: usize, trashed: usize, skipped: usize) {
        self.delete_prompt = None;
        if removed > 0 {
            self.reload_assets();
            self.fixup_selection_after_delete();
        }
        if removed == 0 && skipped == 0 {
            return;
        }
        let mut msg = format!("Removed {removed} photo(s) from the catalog");
        if trashed > 0 {
            msg += &format!("; moved {trashed} file(s) to the Trash");
        }
        if skipped > 0 {
            msg += &format!(
                "; skipped {skipped} on an unavailable location \
                 (reconnect the drive, or use Remove from Catalog)"
            );
        }
        self.status = msg;
    }

    /// After assets were removed, drop deleted ids from the selection and
    /// re-point the active photo at a surviving visible asset (or clear it).
    fn fixup_selection_after_delete(&mut self) {
        let visible = self.visible_asset_ids();
        let surviving: Vec<AssetId> = self
            .session
            .selection()
            .iter()
            .copied()
            .filter(|id| visible.contains(id))
            .collect();
        if !surviving.is_empty() {
            self.session.select(surviving);
        } else if let Some(first) = visible.first().copied() {
            self.session.set_active(first);
        } else {
            self.session.select(Vec::new());
        }
    }

    /// Confirmation modal for deleting the selected photos.
    fn delete_overlay_ui(&mut self, ctx: &egui::Context) {
        let n = match &self.delete_prompt {
            Some(p) => p.ids.len(),
            None => return,
        };

        let mut choice: Option<DeleteChoice> = None;
        let mut keep_open = true;
        egui::Window::new("Delete photos")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Delete {n} selected photo{}?",
                    if n == 1 { "" } else { "s" }
                ));
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(
                        "“Remove from Catalog” leaves the file on disk. \
                         “Delete from Disk” moves the file to the Trash (recoverable). \
                         Roll frames that share a file only delete the file once the last \
                         frame is removed; files on an unavailable drive are skipped.",
                    )
                    .weak(),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Remove from Catalog").clicked() {
                        choice = Some(DeleteChoice::CatalogOnly);
                    }
                    if ui.button("Delete from Disk").clicked() {
                        choice = Some(DeleteChoice::Disk);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(DeleteChoice::Cancel);
                    }
                });
            });

        // Esc or the window's close button cancels.
        if !keep_open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            choice = choice.or(Some(DeleteChoice::Cancel));
        }

        if let Some(choice) = choice {
            let ids = self.delete_prompt.take().map(|p| p.ids).unwrap_or_default();
            match choice {
                DeleteChoice::CatalogOnly => self.remove_from_catalog(&ids),
                DeleteChoice::Disk => self.delete_from_disk(&ids),
                DeleteChoice::Cancel => {}
            }
        }
    }

    /// Open the "Remove folder from catalog" confirmation for a folder row
    /// (issue #231's non-destructive alternative to Delete). A no-op if the
    /// folder is currently empty or a prompt is already open, mirroring
    /// [`Self::open_delete_prompt_for`]'s guards.
    fn open_hide_folder_prompt(&mut self, filter: rpe_catalog::FolderFilter, label: String) {
        if self.hide_folder_prompt.is_some() {
            return;
        }
        let ids: Vec<AssetId> = self
            .assets
            .iter()
            .filter(|a| filter.matches(a))
            .map(|a| a.id)
            .collect();
        if !ids.is_empty() {
            self.hide_folder_prompt = Some(HideFolderPrompt { filter, label, ids });
        }
    }

    /// Hide a folder's assets from the library (issue #231): rows and
    /// `develop` state are untouched, and original files are never read or
    /// written — only [`rpe_catalog::Catalog::all_assets`] stops listing
    /// them. If the hidden folder was the active Library filter, clear it
    /// (the folder disappears from the sidebar, so nothing is left to filter
    /// by).
    fn hide_folder(&mut self, prompt: HideFolderPrompt) {
        let n = match self.session.catalog.hide_assets(&prompt.ids) {
            Ok(n) => n,
            Err(e) => {
                self.status = format!("couldn't remove folder from catalog: {e}");
                return;
            }
        };
        if self.library_filter.as_ref() == Some(&LibraryFilter::Folder(prompt.filter)) {
            self.library_filter = None;
        }
        self.reload_assets();
        self.fixup_selection_after_delete();
        self.status = format!(
            "Removed “{}” from the catalog ({n} photo{}); restore it from Hidden in the sidebar",
            prompt.label,
            if n == 1 { "" } else { "s" }
        );
    }

    /// Restore every hidden asset under `filter` (issue #231's "Hidden"
    /// sidebar section) — the paired undo for [`Self::hide_folder`].
    fn restore_hidden_folder(&mut self, filter: rpe_catalog::FolderFilter) {
        let ids: Vec<AssetId> = self
            .hidden_assets
            .iter()
            .filter(|a| filter.matches(a))
            .map(|a| a.id)
            .collect();
        match self.session.catalog.unhide_assets(&ids) {
            Ok(n) => {
                self.reload_assets();
                self.status = format!(
                    "Restored {n} photo{} to the catalog",
                    if n == 1 { "" } else { "s" }
                );
            }
            Err(e) => self.status = format!("couldn't restore folder: {e}"),
        }
    }

    /// Confirmation modal for removing a folder from the catalog (#231).
    fn hide_folder_overlay_ui(&mut self, ctx: &egui::Context) {
        let label = match &self.hide_folder_prompt {
            Some(p) => p.label.clone(),
            None => return,
        };
        let n = self
            .hide_folder_prompt
            .as_ref()
            .expect("checked above")
            .ids
            .len();

        let mut confirmed = false;
        let mut cancelled = false;
        let mut keep_open = true;
        egui::Window::new("Remove folder from catalog")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Remove “{label}” ({n} photo{}) from the catalog?",
                    if n == 1 { "" } else { "s" }
                ));
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(
                        "This only hides the folder from the library — develop edits are \
                         kept and original files are never touched. Restore it anytime from \
                         Hidden in the sidebar, or re-import the folder to bring it back.",
                    )
                    .weak(),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Remove from Catalog").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });

        if !keep_open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancelled = true;
        }
        if confirmed {
            if let Some(prompt) = self.hide_folder_prompt.take() {
                self.hide_folder(prompt);
            }
        } else if cancelled {
            self.hide_folder_prompt = None;
        }
    }

    /// Open the import dialog. Opens blank — the dialog's own "📂 Choose
    /// folder…" button or manual path entry is how a source gets picked — and
    /// is a no-op if the dialog is already open, so it never clobbers
    /// in-progress selections.
    fn open_import_overlay(&mut self) {
        if self.import_overlay.is_some() {
            return;
        }
        let (copy, copy_dest, dated) = match &self.file_handling {
            rpe_catalog::FileHandling::Add => (false, String::new(), true),
            rpe_catalog::FileHandling::Copy { dest, dated } => {
                (true, dest.display().to_string(), *dated)
            }
        };
        let ov = ImportOverlay {
            dir: String::new(),
            recursive: true,
            rolls: self.roll_policy,
            copy,
            copy_dest,
            dated,
            extract_frames: self.extract_frames,
            rows: Vec::new(),
            scanned: false,
            error: None,
        };
        self.import_overlay = Some(ov);
    }

    /// (Re)scan the dialog's source folder into its rows. Discovery only — no
    /// hashing or decoding — so it's cheap even on a big card dump.
    fn scan_overlay(&mut self, ov: &mut ImportOverlay) {
        ov.error = None;
        let dir = PathBuf::from(ov.dir.trim());
        if dir.as_os_str().is_empty() {
            ov.rows.clear();
            ov.scanned = false;
            return;
        }
        ov.scanned = true;
        match rpe_catalog::scan_dir(&self.session.catalog, &dir, ov.recursive) {
            Ok(scan) => {
                ov.rows = scan
                    .into_iter()
                    .map(|c| {
                        let checked = !c.already_imported;
                        (c, checked)
                    })
                    .collect();
            }
            Err(e) => {
                ov.rows.clear();
                ov.error = Some(e.to_string());
            }
        }
    }

    /// Kick off a background import of the dialog's checked files and remember
    /// its options for next time. The cheap path pre-flight runs here (the
    /// catalog stays on the UI thread); the expensive probing starts on a
    /// worker and [`Self::pump_import`] folds results in as they land.
    fn import_checked(&mut self, ctx: &egui::Context, ov: &ImportOverlay) {
        let picked: Vec<PathBuf> = ov
            .rows
            .iter()
            .filter(|(_, checked)| *checked)
            .map(|(c, _)| c.path.clone())
            .collect();
        self.roll_policy = ov.rolls;
        self.extract_frames = ov.extract_frames;
        self.file_handling = if ov.copy {
            rpe_catalog::FileHandling::Copy {
                dest: PathBuf::from(ov.copy_dest.trim()),
                dated: ov.dated,
            }
        } else {
            rpe_catalog::FileHandling::Add
        };
        let options = rpe_catalog::ImportOptions {
            rolls: ov.rolls,
            handling: self.file_handling.clone(),
            extract_frames: ov.extract_frames,
        };
        let scanned_dir = PathBuf::from(ov.dir.trim());
        let kickoff = rpe_catalog::split_new_paths(&self.session.catalog, picked).and_then(
            |(to_probe, already_catalogued)| {
                let plan = rpe_catalog::ProbePlan::new(&self.session.catalog, options)?;
                let import_id = self.session.catalog.begin_import(Some(&scanned_dir))?;
                Ok((to_probe, already_catalogued, plan, import_id))
            },
        );
        match kickoff {
            Ok((to_probe, already_catalogued, plan, import_id)) => {
                self.status = format!("importing {} file(s)…", to_probe.len());
                self.importer
                    .start(ctx, to_probe, plan, already_catalogued, Some(import_id));
            }
            Err(e) => self.status = format!("import failed: {e}"),
        }
    }

    /// Fold finished probes into the catalog and surface the outcome when the
    /// background import ends. Runs every frame (a no-op while idle).
    fn pump_import(&mut self) {
        let pump = self.importer.pump(&self.session.catalog);
        // Merge just the newly-inserted rows into the snapshot so the library
        // fills in live without reloading the whole catalog every frame:
        // `all_assets()` is O(n) (~48 ms at 5k assets) and would stall editing
        // during a large import (#159). Nothing is removed, so the image cache
        // stays warm (no `images.clear()`). A canonical `reload_assets()` runs
        // once the import settles, below, to reconcile counts and ordering.
        if !pump.newly_imported.is_empty() {
            for id in &pump.newly_imported {
                if let Ok(Some(asset)) = self.session.catalog.get(*id) {
                    insert_asset_sorted(&mut self.assets, asset);
                }
            }
            self.imports = self.session.catalog.list_imports().unwrap_or_default();
            self.untracked_count = self.session.catalog.count_untracked().unwrap_or(0);
        }
        match pump.finished {
            Some(ImportOutcome::Done { report, cancelled }) => {
                // In-place burst originals fully superseded by per-frame DNGs
                // are moved to the Trash (recoverable), once every frame is
                // verified. Skip any now unreachable (e.g. unplugged volume)
                // rather than failing the import.
                for container in &report.replaced_containers {
                    if container.exists() {
                        let _ = move_to_trash(container);
                    }
                }
                // Canonical reconcile now that the import has settled: reloads
                // from the catalog (fixes any incremental-merge drift, drops
                // stale textures) and refreshes counts one final time.
                self.reload_assets();
                self.status = import_status(&report, cancelled);
            }
            Some(ImportOutcome::Failed(e)) => self.status = format!("import failed: {e}"),
            None => {}
        }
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
        self.manage_tags_overlay_ui(&ctx);
        self.delete_overlay_ui(&ctx);
        self.hide_folder_overlay_ui(&ctx);
        self.debug_overlay_ui(&ctx);
        self.pump_import();
        if let Some(outcome) = self.exporter.poll() {
            self.status = outcome.summary();
        }
        self.pump_update_check();
        self.pump_update_install(&ctx);
        self.pump_subject_select();
        if self.exporter.is_busy()
            || self.importer.is_busy()
            || self.update_checker.is_busy()
            || self.update_installer.is_busy()
            || self.subject.is_busy()
        {
            ctx.request_repaint();
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar").show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("RawPhotoEditor");
                ui.separator();

                // File menu — export lives here (Lightroom-style), not inline
                // in the develop sidebar, so it can grow richer options.
                let active = self.session.active_id();
                ui.menu_button("File", |ui| {
                    if ui
                        .button("Import…")
                        .on_hover_text("Scan a folder and choose which photos to import")
                        .clicked()
                    {
                        self.open_import_overlay();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            !self.export_targets().is_empty(),
                            egui::Button::new("Export…"),
                        )
                        .on_hover_text(
                            "Configure and export the selected photo(s) (or the active image)",
                        )
                        .clicked()
                    {
                        self.open_export_dialog();
                        ui.close();
                    }
                    let can_delete = self.session.module() == Module::Library
                        && (!self.session.selection().is_empty() || active.is_some());
                    if ui
                        .add_enabled(can_delete, egui::Button::new("Delete Photo(s)…"))
                        .on_hover_text(
                            "Remove the selected photo(s) from the catalog, or move their \
                             files to the Trash (Delete/Backspace)",
                        )
                        .clicked()
                    {
                        self.open_delete_prompt();
                        ui.close();
                    }
                    if ui.button("Settings...").clicked() {
                        self.open_settings_overlay();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            !self.update_checker.is_busy(),
                            egui::Button::new("Check for Updates"),
                        )
                        .on_hover_text("Check for a newer release")
                        .clicked()
                    {
                        self.start_update_check(ui.ctx(), false);
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button("Back Up Catalog Now")
                        .on_hover_text("Take a manual backup into the catalog's backups/ folder")
                        .clicked()
                    {
                        self.status = match self.session.catalog.backup(BackupReason::Manual) {
                            Ok(info) => format!("backed up to {}", info.path.display()),
                            Err(e) => format!("backup failed: {e}"),
                        };
                        ui.close();
                    }
                    if ui.button("Check Catalog Integrity…").clicked() {
                        self.open_integrity_overlay();
                        ui.close();
                    }
                    if ui.button("Manage Tags…").clicked() {
                        self.open_manage_tags_overlay();
                        ui.close();
                    }
                });
                ui.separator();

                let module = self.session.module();
                if ui
                    .selectable_label(module == Module::Library, "Library")
                    .clicked()
                {
                    self.session.enter_module(Module::Library);
                }
                let has_active = self.session.active_id().is_some();
                ui.add_enabled_ui(has_active, |ui| {
                    if ui
                        .selectable_label(module == Module::Develop, "Develop")
                        .clicked()
                    {
                        self.session.enter_module(Module::Develop);
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Active background work renders through the shared task
                    // strip (#60); the plain status line sits beside it.
                    let mut active = Vec::new();
                    let mut import_task = None;
                    if let Some((done, total)) = self.importer.progress() {
                        import_task = Some(active.len());
                        active.push(TaskStatus {
                            label: "Importing".into(),
                            progress: Some((done, total)),
                            cancelable: true,
                        });
                    }
                    if self.exporter.is_busy() {
                        // Determinate, phase-labelled progress (#60): e.g.
                        // "Exporting — Rendering" with the bar at that phase's
                        // weight. Falls back to a bare "Exporting" spinner until
                        // the first phase is reported.
                        let label = match self.exporter.phase_label() {
                            Some(phase) => format!("Exporting — {phase}"),
                            None => "Exporting".into(),
                        };
                        active.push(TaskStatus {
                            label,
                            progress: self.exporter.progress(),
                            cancelable: false,
                        });
                    }
                    if tasks::tasks_ui(ui, &active) == import_task && import_task.is_some() {
                        self.importer.cancel();
                    }
                    ui.label(&self.status);
                });
            });
        });
    }

    /// Library-side per-photo metadata panel (#299): shows the active photo's
    /// name and the shared [`Self::tag_editor`], so tags can be assigned
    /// without opening Develop. A muted placeholder stands in when nothing is
    /// selected, rather than an empty panel.
    fn library_metadata_panel(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self
            .session
            .active_id()
            .filter(|id| self.asset(*id).is_some())
        else {
            ui.weak("Select a photo to view and edit its tags.");
            return;
        };
        ui.heading(truncate(&self.asset(id).unwrap().display_name(), 28));
        ui.separator();
        self.tag_editor(ui, id);
    }

    fn library_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Panel::left("library_folders")
            .resizable(true)
            .default_size(260.0)
            .size_range(200.0..=420.0)
            .show_inside(ui, |ui| self.library_sidebar(ui));

        // Only reserved when there's a photo to show metadata for - an empty
        // selection would otherwise permanently cost the grid ~300px of
        // width for a single placeholder sentence.
        if self
            .session
            .active_id()
            .is_some_and(|id| self.asset(id).is_some())
        {
            egui::Panel::right("library_metadata")
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=480.0)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.library_metadata_panel(ui));
                });
        }

        egui::CentralPanel::default().show_inside(ui, |ui| {
            if self.assets.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label("Catalog is empty - choose File → Import… to add photos.");
                });
                return;
            }

            // The bar renders even when it filters everything out — it's the
            // only way to clear the filter again.
            self.filter_bar(ui);
            self.sort_bar(ui);
            self.group_bar(ui);
            ui.separator();

            // Computed once and reused below for the empty check, the paths
            // map, and the render loop — `visible_assets_ordered` filters and
            // sorts the whole catalog, so calling it more than once per frame
            // is wasted work on a large library (#8).
            let visible = self.visible_assets_ordered();
            if visible.is_empty() {
                let msg = if self.cull_filter.is_active() {
                    "No photos match the filter."
                } else {
                    "No photos in the selected folder."
                };
                ui.centered_and_justified(|ui| {
                    ui.label(msg);
                });
                return;
            }
            let paths: std::collections::HashMap<AssetId, PathBuf> =
                visible.iter().map(|a| (a.id, a.path.clone())).collect();
            let sections = self.group_sections(&visible);
            drop(visible);
            let order = Self::dedup_section_order(&sections);
            // Decoding an embedded JPEG (and especially rendering a fallback
            // preview from RAW) is synchronous. Limit fresh thumbnail work so
            // changing a filter keeps the UI responsive while the matching
            // photos fill in over subsequent frames.
            let mut thumb_budget = LIBRARY_THUMB_BUDGET;

            egui::ScrollArea::vertical().show(ui, |ui| {
                for (key, ids) in &sections {
                    let collapsed = self.group_by.is_some() && self.collapsed_groups.contains(key);
                    if self.group_by.is_some() {
                        let caret = if collapsed { "▶" } else { "▼" };
                        if ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{caret} {key} ({})", ids.len()))
                                        .heading(),
                                )
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text(if collapsed {
                                "Click to expand"
                            } else {
                                "Click to collapse"
                            })
                            .clicked()
                        {
                            if collapsed {
                                self.collapsed_groups.remove(key);
                            } else {
                                self.collapsed_groups.insert(key.clone());
                            }
                        }
                        ui.add_space(4.0);
                    }
                    // Collapsing only skips rendering this section's
                    // thumbnails; `order` (built from `sections` above, before
                    // this loop) still lists a collapsed section's ids in
                    // position, so shift-range selection and arrow navigation
                    // are unaffected either way (#8 follow-up).
                    if !collapsed {
                        ui.horizontal_wrapped(|ui| {
                            for id in ids {
                                let Some(path) = paths.get(id) else {
                                    continue;
                                };
                                let selected = self.session.is_selected(*id);
                                if let Some(click) =
                                    self.thumb_cell(ui, ctx, *id, path, selected, &mut thumb_budget)
                                {
                                    self.on_thumb_click(
                                        ui,
                                        *id,
                                        &order,
                                        click == ThumbClick::Double,
                                    );
                                }
                            }
                        });
                    }
                    if self.group_by.is_some() {
                        ui.add_space(12.0);
                    }
                }
            });
            if thumb_budget == 0 {
                // There may be more matching thumbnails to decode. Ask egui
                // for another frame so the grid progresses without requiring
                // user input or making the filter change feel stuck.
                ctx.request_repaint();
            }
        });
    }

    /// Lightroom-style filter bar above the Library grid (#165): star rating
    /// read through a ≥/=/≤ comparator toggle (Lightroom's, default ≥;
    /// `Unrated` means exactly none) and pick/reject state. Every control
    /// toggles — clicking the active one clears it — and the whole bar
    /// composes with the sidebar selection.
    fn filter_bar(&mut self, ui: &mut egui::Ui) {
        let shown = self
            .assets
            .iter()
            .filter(|a| self.filter_matches(a))
            .count();
        let mut next = self.cull_filter.clone();
        let mut op = self.rating_op;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Filter").weak());
            ui.add_space(4.0);
            let stars = match next.rating {
                Some(RatingFilter::AtLeast(n))
                | Some(RatingFilter::Exactly(n))
                | Some(RatingFilter::AtMost(n)) => n,
                _ => 0,
            };
            if ui
                .button(op.symbol())
                .on_hover_text(format!(
                    "Stars filter mode: rated {} N — click to switch (≥ / = / ≤)",
                    op.describe()
                ))
                .clicked()
            {
                op = op.cycle();
                if stars > 0 {
                    next.rating = Some(op.apply(stars));
                }
            }
            for n in 1..=5u8 {
                if ui
                    .selectable_label(n <= stars, "★")
                    .on_hover_text(format!("Show photos rated {} {n} star(s)", op.describe()))
                    .clicked()
                {
                    next.rating = if stars == n { None } else { Some(op.apply(n)) };
                }
            }
            let unrated = next.rating == Some(RatingFilter::Unrated);
            if ui
                .selectable_label(unrated, "Unrated")
                .on_hover_text("Show only photos with no star rating")
                .clicked()
            {
                next.rating = if unrated {
                    None
                } else {
                    Some(RatingFilter::Unrated)
                };
            }
            ui.separator();
            for (flag, label, hover) in [
                (Flag::Pick, "Picked", "Show only picked photos"),
                (Flag::Unflagged, "Unflagged", "Show only unflagged photos"),
                (Flag::Reject, "Rejected", "Show only rejected photos"),
            ] {
                let on = next.flag == Some(flag);
                if ui
                    .selectable_label(on, label)
                    .on_hover_text(hover)
                    .clicked()
                {
                    next.flag = if on { None } else { Some(flag) };
                }
            }
            ui.separator();
            for label in [
                ColorLabel::Red,
                ColorLabel::Yellow,
                ColorLabel::Green,
                ColorLabel::Blue,
                ColorLabel::Purple,
                ColorLabel::None,
            ] {
                let text = match label {
                    ColorLabel::None => "Unlabeled",
                    ColorLabel::Red => "Red",
                    ColorLabel::Yellow => "Yellow",
                    ColorLabel::Green => "Green",
                    ColorLabel::Blue => "Blue",
                    ColorLabel::Purple => "Purple",
                };
                let on = next.label == Some(label);
                if ui
                    .selectable_label(on, egui::RichText::new(text).color(label_color(label)))
                    .on_hover_text(format!("Show only photos labeled {text}"))
                    .clicked()
                {
                    next.label = if on { None } else { Some(label) };
                }
            }
            let tags = self.distinct_tags();
            if !tags.is_empty() {
                ui.separator();
                egui::ComboBox::from_id_salt("filter_tag_combo")
                    .selected_text(next.tag.as_deref().unwrap_or("Tag"))
                    .show_ui(ui, |ui| {
                        for tag in &tags {
                            let on = next
                                .tag
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(tag));
                            if ui.selectable_label(on, tag).clicked() {
                                next.tag = if on { None } else { Some(tag.clone()) };
                            }
                        }
                    });
            }
            if self.cull_filter.is_active() {
                ui.separator();
                if ui.button("Clear").clicked() {
                    next = CullFilter::default();
                }
                ui.label(egui::RichText::new(format!("{shown} of {}", self.assets.len())).weak());
            }
        });
        self.rating_op = op;
        if next != self.cull_filter {
            self.set_cull_filter(next);
        }
    }

    /// Library sort control (#8): a key combo plus a direction toggle,
    /// mirroring the filter bar's visual weight. Drives the single
    /// [`Self::visible_assets_ordered`] materializer, so the grid, filmstrip,
    /// and select-all order always agree.
    fn sort_bar(&mut self, ui: &mut egui::Ui) {
        let mut key = self.sort_key;
        let mut order = self.sort_order;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Sort").weak());
            ui.add_space(4.0);
            egui::ComboBox::from_id_salt("sort_key_combo")
                .selected_text(sort_key_label(key))
                .show_ui(ui, |ui| {
                    for k in SortKey::ALL {
                        ui.selectable_value(&mut key, k, sort_key_label(k));
                    }
                });
            let (glyph, hover) = match order {
                SortOrder::Asc => ("⏫", "Ascending — click for descending"),
                SortOrder::Desc => ("⏬", "Descending — click for ascending"),
            };
            if ui.button(glyph).on_hover_text(hover).clicked() {
                order = order.toggled();
            }
        });
        if key != self.sort_key || order != self.sort_order {
            self.set_sort(key, order);
        }
    }

    /// Library group-by control (#8): a "None" + ten `GroupBy` dimensions
    /// combo, mirroring `sort_bar`'s shape. Picking a value renders the grid
    /// as sections (see `group_sections`/`library_view`). A direction toggle
    /// (#8 follow-up) mirrors `sort_bar`'s ⏫/⏬ button but flips inter-group
    /// order only — within-section photo order is unaffected — so it's
    /// hidden when `group_by` is `None`, where there are no sections to
    /// reorder.
    fn group_bar(&mut self, ui: &mut egui::Ui) {
        let mut group_by = self.group_by;
        let mut group_order = self.group_order;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Group by").weak());
            ui.add_space(4.0);
            egui::ComboBox::from_id_salt("group_by_combo")
                .selected_text(group_by_label(group_by))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut group_by, None, group_by_label(None));
                    for g in GroupBy::ALL {
                        ui.selectable_value(&mut group_by, Some(g), group_by_label(Some(g)));
                    }
                });
            if group_by.is_some() {
                let (glyph, hover) = match group_order {
                    SortOrder::Asc => ("⏫", "Group order: ascending — click for descending"),
                    SortOrder::Desc => ("⏬", "Group order: descending — click for ascending"),
                };
                if ui.button(glyph).on_hover_text(hover).clicked() {
                    group_order = group_order.toggled();
                }
            }
        });
        if group_by != self.group_by {
            self.set_group_by(group_by);
        }
        if group_order != self.group_order {
            self.set_group_order(group_order);
        }
    }

    fn library_sidebar(&mut self, ui: &mut egui::Ui) {
        let all_label = format!("All Photos ({})", self.assets.len());
        if ui
            .selectable_label(self.library_filter.is_none(), all_label)
            .clicked()
        {
            self.set_library_filter(None);
        }
        ui.separator();

        self.imports_section(ui);
        ui.separator();
        self.folders_section(ui);
        if !self.hidden_assets.is_empty() {
            ui.separator();
            self.hidden_folders_section(ui);
        }
    }

    /// Folders removed from the catalog (issue #231), each with a "Restore"
    /// action. Only rendered when at least one asset is hidden. Reuses
    /// [`rpe_catalog::folder_tree`] over `hidden_assets`, so nesting and
    /// recursive counts match `folders_section` exactly.
    fn hidden_folders_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Hidden");
        ui.add_space(4.0);
        let folders = rpe_catalog::folder_tree(&self.hidden_assets);
        let mut restore: Option<rpe_catalog::FolderFilter> = None;
        egui::ScrollArea::vertical()
            .id_salt("hidden_folders_section")
            .show(ui, |ui| {
                for folder in &folders {
                    ui.horizontal(|ui| {
                        ui.add_space(folder.depth as f32 * 14.0);
                        let hover = folder
                            .path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "Assets with no known parent folder".to_string());
                        ui.weak(format!("{} ({})", folder.label, folder.total_assets))
                            .on_hover_text(hover);
                        if ui
                            .small_button("Restore")
                            .on_hover_text("Bring this folder back into the catalog")
                            .clicked()
                        {
                            restore = Some(folder.filter());
                        }
                    });
                }
            });
        if let Some(filter) = restore {
            self.restore_hidden_folder(filter);
        }
    }

    fn imports_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Imports");
        ui.add_space(4.0);
        // Rows read `self.imports`/`self.library_filter` by reference and only
        // record a click; `set_library_filter` (which mutates `self`) runs
        // after the scroll area closure ends, so no per-frame clone is needed
        // just to sidestep the borrow.
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("imports_section")
            .max_height(200.0)
            .show(ui, |ui| {
                for info in &self.imports {
                    let target = LibraryFilter::Import(ImportFilter::Known(info.id));
                    let selected = self.library_filter.as_ref() == Some(&target);
                    let label = import_row_label(info);
                    let hover = info.source.as_deref().unwrap_or("no source recorded");
                    if ui
                        .selectable_label(selected, label)
                        .on_hover_text(hover)
                        .clicked()
                    {
                        clicked = Some(target);
                    }
                }
                if self.untracked_count > 0 {
                    let target = LibraryFilter::Import(ImportFilter::Untracked);
                    let selected = self.library_filter.as_ref() == Some(&target);
                    let label = format!("(untracked) ({})", self.untracked_count);
                    if ui
                        .selectable_label(selected, label)
                        .on_hover_text("Photos imported before import tracking")
                        .clicked()
                    {
                        clicked = Some(target);
                    }
                }
            });
        if let Some(target) = clicked {
            self.set_library_filter(Some(target));
        }
    }

    /// Flip a folder's collapsed state and persist it. Collapse state is
    /// low-stakes UI state, so a failed save degrades silently (it's also
    /// flushed again on a clean exit); we don't interrupt the user with an
    /// error dialog the way a keybinding save failure does.
    fn toggle_folder_collapsed(&mut self, path: PathBuf) {
        if !self.settings.collapsed_folders.remove(&path) {
            self.settings.collapsed_folders.insert(path);
        }
        let _ = self.persist_settings();
    }

    fn folders_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Folders");
        ui.add_space(4.0);
        let folders = rpe_catalog::folder_tree(&self.assets);

        // A folder shows a collapse triangle iff some node sits below it. Build
        // the set of ancestor paths up front rather than peeking the list order:
        // `folder_tree` sorts by path, and a sibling whose name sorts before the
        // path separator (e.g. "trip-2024" vs "trip/raw") can interleave between
        // a parent and its descendants, so adjacency is not a reliable
        // has-children signal — set membership is.
        let mut parents: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for folder in &folders {
            if let Some(path) = &folder.path {
                for ancestor in path.ancestors().skip(1) {
                    parents.insert(ancestor.to_path_buf());
                }
            }
        }

        egui::ScrollArea::vertical()
            .id_salt("folders_section")
            .show(ui, |ui| {
                for folder in &folders {
                    // Skip any folder living under a collapsed ancestor. Nested
                    // collapses are handled by checking every ancestor, not a
                    // single running prefix (descendants aren't contiguous).
                    if let Some(path) = &folder.path {
                        if path
                            .ancestors()
                            .skip(1)
                            .any(|a| self.settings.collapsed_folders.contains(a))
                        {
                            continue;
                        }
                    }

                    ui.horizontal(|ui| {
                        ui.add_space(folder.depth as f32 * 14.0);

                        // Collapse/expand triangle for parent folders; leaves get
                        // an equal-width spacer so their labels stay aligned.
                        let has_children =
                            folder.path.as_ref().is_some_and(|p| parents.contains(p));
                        if has_children {
                            let path = folder.path.clone().expect("parent has a path");
                            let collapsed = self.settings.collapsed_folders.contains(&path);
                            let glyph = if collapsed { "▸" } else { "▾" };
                            let hint = if collapsed { "Expand" } else { "Collapse" };
                            let toggled = ui
                                .add_sized(
                                    [FOLDER_TOGGLE_WIDTH, ui.spacing().interact_size.y],
                                    egui::Button::new(glyph).frame(false),
                                )
                                .on_hover_text(hint)
                                .clicked();
                            if toggled {
                                self.toggle_folder_collapsed(path);
                            }
                        } else {
                            ui.add_space(FOLDER_TOGGLE_WIDTH);
                        }

                        let target = LibraryFilter::Folder(folder.filter());
                        let selected = self.library_filter.as_ref() == Some(&target);
                        let recovery_available = folder_recovery_available(folder);
                        let mut label = format!("{} ({})", folder.label, folder.total_assets);
                        if recovery_available {
                            label.push_str(" !");
                        }
                        let hover = folder
                            .path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "Assets with no known parent folder".to_string());
                        let response = ui.selectable_label(selected, label).on_hover_text(hover);
                        if response.clicked() {
                            self.set_library_filter(Some(target));
                        }
                        let filter = folder.filter();
                        let hide_label = folder.label.clone();
                        let missing_path = folder.path.clone().filter(|_| recovery_available);
                        response.context_menu(|ui| {
                            if let Some(path) = &missing_path {
                                if ui.button("Find missing folder...").clicked() {
                                    ui.close();
                                    self.relink_missing_folder(path.clone());
                                }
                            }
                            if ui
                                .button("Remove from catalog...")
                                .on_hover_text(
                                    "Hide this folder from the library; edits are kept and \
                                     files on disk are untouched",
                                )
                                .clicked()
                            {
                                ui.close();
                                self.open_hide_folder_prompt(filter.clone(), hide_label.clone());
                            }
                        });
                    });
                }
            });
    }

    /// The shared photo right-click menu — Copy to folder / Reveal / Export /
    /// Delete, plus the missing-photo relink entries — used by both the
    /// Library grid's [`thumb_cell`] and the Develop filmstrip's
    /// [`filmstrip`] so the two menus cannot drift apart (#322). `id` is the
    /// specific tile that was right-clicked; Copy/Export/Delete act on
    /// [`context_menu_targets`]`(id)` (the whole selection when `id` is part
    /// of it, otherwise just `id`), while Reveal and the relink entries
    /// always act on `id` itself — `reveal_asset` only ever opens one file,
    /// so a multi-target reveal wouldn't mean anything; this matches the
    /// Library menu's existing asymmetry (#229).
    fn thumb_context_menu(&mut self, ui: &mut egui::Ui, id: AssetId) {
        let targets = self.context_menu_targets(id);
        if ui.button("Copy to folder...").clicked() {
            ui.close();
            if let Some(dir) = platform::pick_folder() {
                self.copy_assets_to_folder(&targets, &dir);
            }
        }
        if ui.button("Reveal in file browser").clicked() {
            ui.close();
            self.reveal_asset(id);
        }
        if ui.button("Export...").clicked() {
            ui.close();
            self.open_export_dialog_for(targets.clone());
        }
        ui.separator();
        if ui.button("Delete...").clicked() {
            ui.close();
            self.open_delete_prompt_for(targets);
        }
        if self.asset(id).is_some_and(effective_missing) {
            ui.separator();
            if ui.button("Find missing photo...").clicked() {
                ui.close();
                self.relink_missing_asset_from_file(id);
            }
            if ui.button("Find missing folder...").clicked() {
                ui.close();
                self.relink_missing_asset_from_folder(id);
            }
        }
    }

    /// Render one grid thumbnail. Returns `true` when the tile was clicked;
    /// the caller applies the selection semantics (plain / Shift / Cmd+Ctrl)
    /// where the full visible order is available. `is_selected` drives the
    /// highlight so every multi-selected tile reads as selected.
    /// Render one grid thumbnail. Reports how the cell was activated: a
    /// single click only selects, a double-click also opens Develop (#191,
    /// Lightroom's grid behavior). Checked double-first since egui reports
    /// the second click as both `clicked` and `double_clicked`.
    fn thumb_cell(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        id: AssetId,
        path: &std::path::Path,
        is_selected: bool,
        thumb_budget: &mut usize,
    ) -> Option<ThumbClick> {
        let cell_w = 210.0;
        let mut clicked = None;
        ui.allocate_ui(egui::vec2(cell_w, 200.0), |ui| {
            ui.vertical(|ui| {
                // One lookup, reused below for the border/tint and the
                // caption row — `asset()` is a linear scan, so a thumbnail
                // must not pay for it twice per frame.
                let asset_info = self.asset(id).map(|a| {
                    (
                        a.cull.flag,
                        a.cull.label,
                        a.cull.rating,
                        a.is_edited(),
                        a.display_name(),
                        a.versions.version_count,
                    )
                });
                let tint = asset_info.as_ref().and_then(|(flag, ..)| thumb_tint(*flag));
                let border = asset_info
                    .as_ref()
                    .and_then(|(_, label, ..)| thumb_border(*label));
                // The wrapped layout still visits every cell in the scroll
                // area, but only decode thumbnails that intersect the
                // viewport. This makes scrolling and filter changes lazy in
                // both dimensions rather than merely rate-limited.
                let cell_visible = ui.is_rect_visible(ui.max_rect());
                let cached = self.images.thumb_cached(id, path);
                let (tex, pending) = if cached {
                    (self.images.thumb(ctx, id, path), false)
                } else if !cell_visible {
                    (None, true)
                } else if *thumb_budget > 0 {
                    *thumb_budget -= 1;
                    (self.images.thumb(ctx, id, path), false)
                } else {
                    (None, true)
                };
                let response = if let Some(tex) = tex {
                    let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, 150.0));
                    let mut img = egui::Image::new(SizedTexture::new(tex.id(), size))
                        .maintain_aspect_ratio(true);
                    if let Some(tint) = tint {
                        img = img.tint(tint);
                    }
                    ui.add(egui::Button::image(img).selected(is_selected))
                } else {
                    ui.add_sized(
                        egui::vec2(cell_w, 150.0),
                        egui::Button::new(if pending { "…" } else { "(no preview)" })
                            .selected(is_selected),
                    )
                };
                paint_thumb_border(ui, response.rect, border);
                clicked = if response.double_clicked() {
                    Some(ThumbClick::Double)
                } else if response.clicked() {
                    Some(ThumbClick::Single)
                } else {
                    None
                };
                // Every thumbnail gets Copy / Reveal / Export / Delete via the
                // shared helper (#322), which the Develop filmstrip's
                // `filmstrip` also calls so the two menus can't drift apart.
                response.context_menu(|ui| self.thumb_context_menu(ui, id));

                if let Some((flag, _, rating, is_edited, name, version_count)) = asset_info {
                    ui.label(truncate(&name, 26));
                    ui.horizontal(|ui| {
                        ui.label(stars(rating));
                        ui.label(flag_glyph(flag));
                        if is_edited {
                            ui.label("✎");
                        }
                        // Develop versions (#276) never appear as separate
                        // grid items — this compact count is the only trace
                        // of there being more than one.
                        if let Some(indicator) = version_count_indicator(version_count) {
                            ui.small(indicator)
                                .on_hover_text(format!("{version_count} Develop versions"));
                        }
                    });
                }
            });
        });
        clicked
    }

    /// Apply a grid/filmstrip click to the selection, honoring modifiers:
    /// Cmd/Ctrl toggles one, Shift selects the range from the anchor, and a
    /// plain click selects one — opening it in Develop only when `open` (the
    /// grid's double-click; #191). `order` is the visible order used to
    /// resolve a Shift range.
    fn on_thumb_click(&mut self, ui: &egui::Ui, id: AssetId, order: &[AssetId], open: bool) {
        let mods = ui.input(|i| i.modifiers);
        if mods.command {
            self.session.toggle_selected(id);
        } else if mods.shift {
            self.session.select_range(order, id);
        } else {
            self.session.select_single(id);
            if open {
                self.session.enter_module(Module::Develop);
            }
        }
    }

    fn develop_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(active_id) = self.session.active_id() else {
            self.develop_fullscreen = false;
            self.session.enter_module(Module::Library);
            return;
        };

        // Fullscreen shows only the image: skip the filmstrip and the controls
        // sidebar so the CentralPanel below fills the window.
        if !self.develop_fullscreen {
            // Laid out first so the strip spans the window's full width, running
            // under both the preview and the sidebar (Lightroom's filmstrip).
            // Resizable (#323): dragging the top edge changes the strip's
            // height between FILMSTRIP_MIN_HEIGHT and FILMSTRIP_MAX_HEIGHT.
            // `default_size` only seeds the very first render — egui then
            // tracks the dragged size itself — but we also mirror the live
            // rect back into `filmstrip_height` every frame so `filmstrip()`
            // can derive cell sizing from it and the value survives photo
            // switches and fullscreen toggles without relying on egui's
            // internal panel memory.
            let filmstrip_response = egui::Panel::bottom("filmstrip")
                .resizable(true)
                .default_size(self.filmstrip_height)
                .size_range(FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT)
                .show_inside(ui, |ui| {
                    // `Panel::show_inside` persists its content response rect
                    // as the next panel size. The horizontal ScrollArea only
                    // asks for its content's natural height, so without this
                    // fill constraint every frame shrinks the panel back to
                    // the minimum and discards a resize drag.
                    ui.set_min_height(ui.max_rect().height());
                    self.filmstrip(ui, ctx);
                });
            self.filmstrip_height = filmstrip_response
                .response
                .rect
                .height()
                .clamp(FILMSTRIP_MIN_HEIGHT, FILMSTRIP_MAX_HEIGHT);

            egui::Panel::right("develop_panel")
                .resizable(true)
                .default_size(360.0)
                .size_range(300.0..=560.0)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        self.develop_controls(ui, active_id);
                    });
                });
        } else {
            // The Basic tone panel (source of alt-drag clip previews) doesn't
            // run in fullscreen, so a drag that was live when fullscreen was
            // entered can't be tracked anymore - treat it as released rather
            // than leaving stale `true` values from the last real frame.
            self.clip_alt_high = false;
            self.clip_alt_low = false;
        }

        // Resolved unconditionally (fullscreen or not) so the hold hotkey and
        // sticky toggle/triangle state keep working even with the Basic panel
        // hidden - only the alt-drag inputs go away in fullscreen (above).
        let clip_hold = ctx.input(|i| {
            self.keymap
                .action_active(InputContext::Develop, i, Action::ClipHold)
        });
        self.clip_overlay_visible = resolve_clip_visibility(
            self.clip_alt_high,
            self.clip_alt_low,
            clip_hold,
            self.clip_sticky_high,
            self.clip_sticky_low,
        );

        egui::CentralPanel::default().show_inside(ui, |ui| {
            let Some((path, original_missing)) = self
                .asset(active_id)
                .map(|a| (a.path.clone(), effective_missing(a)))
            else {
                return;
            };
            if original_missing {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.heading("Original file not found");
                        ui.label(path.display().to_string());
                        ui.add_space(8.0);
                        if ui.button("Find missing photo...").clicked() {
                            self.relink_missing_asset_from_file(active_id);
                        }
                        if ui.button("Find missing folder...").clicked() {
                            self.relink_missing_asset_from_folder(active_id);
                        }
                    });
                });
                return;
            }
            // While cropping, render the full frame (crop disabled) so the rect
            // can be dragged back out to the original bounds; commit re-applies
            // it. The downsample still follows the live zoom — only once a real
            // render has reported full resolution: sizing off the embedded-JPEG
            // stand-in would kick off a needlessly fine render on every photo
            // switch.
            //
            // Every preview cache lookup below is also keyed on `version` —
            // the active Develop version, not just the asset — so switching
            // versions of the same photo never shows the previous version's
            // stale render/histogram/before-texture (#276). `sync_working`
            // guarantees `working_version` matches `active_id` by the time
            // this runs; fall back to a version that can't match any cache
            // entry if it's somehow unset yet (first frame after a load
            // error), rather than aliasing version 0 with a real version.
            let version = self.working_version.unwrap_or(-1);
            let cropping = self.crop_edit.is_some();
            let full_frame;
            let downsample = self
                .preview
                .full_size_for(active_id, version, &path)
                .and(self.zoom.render_downsample());
            let settings = if cropping {
                full_frame = DevelopSettings {
                    crop: None,
                    ..self.working.clone()
                };
                &full_frame
            } else {
                &self.working
            };
            // While the Masking slider is alt-dragged, show the edge-mask
            // overlay in place of the photo (never during crop mode, which
            // needs the real frame under its rect).
            let mask_view = self.sharpen_mask_view && !cropping;
            let mask_overlay = (!cropping && !mask_view)
                .then(|| {
                    self.mask_edit
                        .as_ref()
                        .filter(|edit| edit.show_overlay)
                        .and_then(|edit| edit.active)
                })
                .flatten();
            self.preview.update(
                ctx,
                active_id,
                version,
                &path,
                settings,
                PreviewOptions {
                    downsample,
                    sharpen_mask: mask_view,
                    mask_overlay,
                },
            );

            let mask_before_settings = self.mask_before_settings();
            let compare = if cropping {
                BeforeAfter::default()
            } else if self.mask_edit.is_some() {
                BeforeAfter {
                    holding_before: mask_before_settings.is_some(),
                    ..BeforeAfter::default()
                }
            } else {
                self.before_after
            };
            let before_settings =
                mask_before_settings.unwrap_or_else(|| before_compare_settings(&self.working));
            if compare.needs_before() {
                // Comparison views always show the photo, never coverage tint.
                // In Mask mode this recipe omits only the active mask; generic
                // Develop comparison still renders the as-shot baseline.
                self.before_preview.update(
                    ctx,
                    active_id,
                    version,
                    &path,
                    &before_settings,
                    PreviewOptions {
                        downsample,
                        ..Default::default()
                    },
                );
            }

            let rendering = self.preview.is_rendering()
                || (compare.needs_before() && self.before_preview.is_rendering());
            let err = self
                .preview
                .error()
                .or_else(|| {
                    compare
                        .needs_before()
                        .then(|| self.before_preview.error())
                        .flatten()
                })
                .map(str::to_string);
            // Show the live render; until it lands, fall back to the embedded JPEG.
            let fallback = self.images.preview(ctx, active_id, &path);
            let after_tex = self
                .preview
                .texture_for(active_id, version, &path)
                .cloned()
                .or_else(|| fallback.clone());
            let before_tex = compare.needs_before().then(|| {
                self.before_preview
                    .texture_for(active_id, version, &path)
                    .cloned()
                    .or_else(|| fallback.clone())
            });

            if let Some(after_tex) = after_tex {
                let full = self
                    .preview
                    .full_size_for(active_id, version, &path)
                    .or_else(|| self.asset(active_id).map(asset_preview_full_size))
                    .unwrap_or_else(|| after_tex.size_vec2());
                // Only present once a real render has landed (the fallback
                // embedded-JPEG texture has no matching RGBA buffer to
                // classify) AND at least one overlay is actually visible this
                // frame - `clip_overlay_visible` was already resolved in
                // `develop_controls` earlier this same frame. Skips an
                // otherwise-unconditional multi-megabyte clone of the preview
                // buffer on every frame the overlay isn't shown.
                let clip_source = (self.clip_overlay_visible.0 || self.clip_overlay_visible.1)
                    .then(|| self.preview.rgba_for(active_id, version, &path))
                    .flatten()
                    .map(|(w, h, rgba)| (w, h, rgba.to_vec()));
                let clip_generation = self.preview.shown_generation();
                self.preview_image(
                    ui,
                    ctx,
                    PreviewFrame {
                        full,
                        after_tex: &after_tex,
                        before_tex: before_tex.flatten(),
                        compare,
                        clip_source,
                        clip_generation,
                    },
                );
            } else if let Some(e) = &err {
                ui.centered_and_justified(|ui| {
                    ui.colored_label(egui::Color32::LIGHT_RED, format!("render failed: {e}"))
                });
            } else {
                ui.centered_and_justified(|ui| ui.label("(rendering...)"));
            }

            if rendering {
                egui::Area::new(egui::Id::new("render_status"))
                    .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 12.0))
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("rendering…");
                            });
                        });
                    });
            }
        });

        // Crop-mode edits land in `working` immediately…
        self.write_through_crop();
        // …and, like a slider edit, snapshot for undo once the drag settles.
        self.record_history(ctx);
    }

    /// Ctrl+scroll (or pinch) zoom about the pointer, while `resp` is
    /// hovered. Shared by the ordinary preview gesture set and crop mode,
    /// which otherwise routes pointer interaction through its own overlay.
    fn zoom_on_scroll(&mut self, ui: &egui::Ui, resp: &egui::Response) {
        if !resp.hovered() {
            return;
        }
        let factor = ui.input(|i| i.zoom_delta());
        if factor != 1.0 {
            self.zoom.zoom_by(factor, resp.hover_pos());
        }
    }

    /// Draw the develop preview and the zoom readout strip beneath it. The
    /// image sits under the zoom/pan view state, laid out manually (rather
    /// than centered_and_justified) so the exact on-screen rect is always
    /// known. Interactions match Lightroom's: a click toggles fit ↔ zoom into
    /// the clicked point, dragging pans a zoomed image, and Ctrl+scroll (or
    /// pinch) zooms about the pointer. Crop mode instead pins the view to fit
    /// — its overlay maps the crop rect and handles onto the fitted rect —
    /// and owns the pointer.
    fn preview_image(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, frame: PreviewFrame<'_>) {
        let PreviewFrame {
            full,
            after_tex,
            before_tex,
            compare,
            clip_source,
            clip_generation,
        } = frame;
        let cropping = self.crop_edit.is_some();
        let masking = self.mask_edit.is_some();
        let mask_before = masking && compare.display() == DisplayImage::Before;
        // Crop and masking both take the pointer for their own overlay; the
        // ordinary pan/click/zoom gesture set is theirs to supersede.
        let tool_owns_pointer = cropping || masking;
        let mut avail = ui.available_size();
        avail.y = (avail.y - ZOOM_BAR_HEIGHT).max(0.0);
        let sense = if tool_owns_pointer {
            egui::Sense::hover()
        } else {
            egui::Sense::click_and_drag()
        };
        let (area, resp) = ui.allocate_exact_size(avail, sense);

        let ppp = ctx.pixels_per_point();

        // Gestures first, against the geometry cached at the last paint, so
        // this frame's rect already reflects this frame's pan/zoom. In crop or
        // masking mode `resp` is hover-only (the tool overlay owns the
        // drag/click pointer below), but Ctrl+scroll still zooms about the
        // pointer — the rest of the non-tool gesture set (click-to-toggle,
        // drag-to-pan, the zoom/grab cursor) is superseded by the tool's own
        // handling.
        if tool_owns_pointer {
            self.zoom_on_scroll(ui, &resp);
        } else {
            let dragging = resp.dragged_by(egui::PointerButton::Primary);
            match compare.shell {
                ComparisonShell::Single => {
                    if dragging {
                        self.zoom.pan(resp.drag_delta());
                    }
                    if resp.clicked() {
                        self.zoom.toggle(resp.interact_pointer_pos());
                    }
                    self.zoom_on_scroll(ui, &resp);
                    if resp.hovered() {
                        if let Some(delta) = ui.input(|i| self.preview_wheel_navigation_delta(i)) {
                            self.navigate(delta);
                        }
                    }
                    let cursor = if self.zoom.is_fit() {
                        egui::CursorIcon::ZoomIn
                    } else if dragging {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::Grab
                    };
                    resp.clone().on_hover_cursor(cursor);
                }
                ComparisonShell::Wipe => {
                    resp.clone()
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                }
                ComparisonShell::Split => {}
            }
        }

        // Middle-button drag pans in every mode — including while crop or masking
        // owns the primary pointer — so a zoomed-in mask can be repositioned at
        // 1:1 without leaving the tool, and without painting a stray stroke (the
        // brush/handle interactions act on the *primary* button only). Read
        // straight from pointer input rather than through a `Response` so it can't
        // contend with the tool's own primary-drag interaction over the same rect.
        // This is a fixed navigation gesture, like the click-to-toggle-zoom and
        // primary-drag-pan handled above; it is intentionally not rebindable — the
        // keymap gesture framework models modifier keys, not mouse buttons.
        let middle_pan = ui.input(|i| {
            middle_drag_delta(
                i.pointer.middle_down(),
                i.pointer.latest_pos(),
                area,
                i.pointer.delta(),
            )
        });
        if middle_pan != egui::Vec2::ZERO {
            self.zoom.pan(middle_pan);
        }

        let (img_rect, percent, fitted) = {
            let rect = self.zoom.image_rect(area, full, ppp);
            (
                rect,
                self.zoom.percent().unwrap_or(100.0),
                self.zoom.is_fit(),
            )
        };

        let mut image = egui::Image::new(SizedTexture::new(after_tex.id(), img_rect.size()));
        // A straighten angle previews live: the full-frame image is drawn
        // rotated on screen about the crop center — the same pivot and
        // clockwise-positive convention as the engine — so the axis-aligned
        // crop rect frames exactly what the final render will contain.
        if let Some(c) = self.crop_edit.as_ref().map(|e| e.crop) {
            if c.angle != 0.0 {
                image = image.rotate(
                    c.angle.to_radians(),
                    egui::vec2(c.x + c.width / 2.0, c.y + c.height / 2.0),
                );
            }
        }
        // Where the "after" image is currently visible on screen, for the clip
        // overlay below (which is always classified from the after RGBA, so it
        // must only ever be painted where the after image itself is showing —
        // never over a Before pane, and at Split's own right-hand rect, not
        // the undivided `img_rect`). An extra clip rect narrows Wipe's after
        // region to the same slice the after image itself is clipped to.
        let mut after_overlay_rect: Option<egui::Rect> = None;
        let mut after_overlay_clip: Option<egui::Rect> = None;
        // A zoomed (or rotated) image pokes past its area; clip so it can't
        // paint over the readout strip or neighboring panels.
        ui.scope(|ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            match (compare.shell, before_tex.as_ref()) {
                (_, None) => {
                    image.paint_at(ui, img_rect);
                    after_overlay_rect = Some(img_rect);
                }
                (ComparisonShell::Single, _) if compare.display() == DisplayImage::After => {
                    image.paint_at(ui, img_rect);
                    after_overlay_rect = Some(img_rect);
                }
                (ComparisonShell::Single, Some(before)) => {
                    egui::Image::new(SizedTexture::new(before.id(), img_rect.size()))
                        .paint_at(ui, img_rect);
                    comparison_badge(ui, img_rect.left_top(), "Before");
                    // Before is shown, not After — no overlay this frame.
                }
                (ComparisonShell::Wipe, Some(before)) => {
                    image.paint_at(ui, img_rect);
                    let split_x = img_rect.left() + img_rect.width() * compare.wipe;
                    let before_clip = egui::Rect::from_min_max(
                        img_rect.min,
                        egui::pos2(split_x, img_rect.bottom()),
                    );
                    ui.scope(|ui| {
                        ui.set_clip_rect(before_clip.intersect(area).intersect(ui.clip_rect()));
                        egui::Image::new(SizedTexture::new(before.id(), img_rect.size()))
                            .paint_at(ui, img_rect);
                    });
                    ui.painter().line_segment(
                        [
                            egui::pos2(split_x, img_rect.top()),
                            egui::pos2(split_x, img_rect.bottom()),
                        ],
                        egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
                    );
                    let handle = egui::pos2(split_x, img_rect.center().y);
                    ui.painter()
                        .circle_filled(handle, 8.0, egui::Color32::from_black_alpha(170));
                    ui.painter().circle_stroke(
                        handle,
                        8.0,
                        egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
                    );
                    comparison_badge(ui, img_rect.left_top(), "Before");
                    comparison_badge(ui, egui::pos2(split_x + 8.0, img_rect.top()), "After");
                    // The after image only shows right of `split_x` here;
                    // narrow the overlay to the same slice so it doesn't
                    // bleed onto the before pane at the left.
                    after_overlay_rect = Some(img_rect);
                    after_overlay_clip = Some(egui::Rect::from_min_max(
                        egui::pos2(split_x, img_rect.top()),
                        img_rect.max,
                    ));
                }
                (ComparisonShell::Split, Some(before)) => {
                    let gap = 12.0;
                    let half = (area.width() - gap).max(0.0) / 2.0;
                    let left_area =
                        egui::Rect::from_min_size(area.min, egui::vec2(half, area.height()));
                    let right_area = egui::Rect::from_min_size(
                        egui::pos2(left_area.right() + gap, area.top()),
                        egui::vec2(half, area.height()),
                    );
                    let left_rect = zoom::fit_rect(left_area, full);
                    let right_rect = zoom::fit_rect(right_area, full);
                    egui::Image::new(SizedTexture::new(before.id(), left_rect.size()))
                        .paint_at(ui, left_rect);
                    egui::Image::new(SizedTexture::new(after_tex.id(), right_rect.size()))
                        .paint_at(ui, right_rect);
                    comparison_badge(ui, left_rect.left_top(), "Before");
                    comparison_badge(ui, right_rect.left_top(), "After");
                    // The after image lives at `right_rect` here, not the
                    // undivided `img_rect` — paint the overlay there instead.
                    after_overlay_rect = Some(right_rect);
                }
            }
        });
        // Highlight/shadow clipping overlay, painted on top of wherever the
        // "after" image (the buffer it was classified from) is actually
        // visible this frame — never over a Before pane. Never during crop
        // mode (the raw frame is shown there for dragging the rect, and
        // clipping isn't the point of that mode); like the mask coverage
        // overlay, clipped to the preview area.
        if !cropping {
            if let (Some(overlay_rect), Some((w, h, rgba))) = (after_overlay_rect, clip_source) {
                let (show_high, show_low) = self.clip_overlay_visible;
                if show_high || show_low {
                    ui.scope(|ui| {
                        let mut clip = area.intersect(ui.clip_rect());
                        if let Some(extra) = after_overlay_clip {
                            clip = clip.intersect(extra);
                        }
                        ui.set_clip_rect(clip);
                        self.draw_clip_overlay(
                            ui,
                            ctx,
                            overlay_rect,
                            w,
                            h,
                            rgba,
                            clip_generation,
                            show_high,
                            show_low,
                        );
                    });
                }
            }
        }
        if !cropping && compare.shell == ComparisonShell::Wipe && resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.before_after.wipe =
                    ((pos.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0);
            }
        }
        if cropping {
            self.crop_interact_and_paint(ui, ctx, img_rect, area);
        } else if masking && !mask_before {
            self.mask_interact_and_paint(ui, ctx, img_rect, area);
        }

        ui.vertical_centered(|ui| {
            let label = if fitted {
                format!("Fit · {percent:.0}%")
            } else {
                format!("{percent:.0}%")
            };
            // egui's zoom modifier is `Modifiers::COMMAND`, which is ⌘ on macOS
            // and Ctrl elsewhere — name the right key per platform so the hint
            // doesn't send Mac users to a key that never zooms.
            let zoom_key = if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl"
            };
            ui.label(egui::RichText::new(label).weak()).on_hover_text(format!(
                "Wheel changes photo | {zoom_key}+wheel zooms | click toggles fit/zoom | drag pans | middle-drag pans (works while masking)",
            ));
        });
    }

    /// Thumbnail cell height (px) derived from the live filmstrip panel
    /// height (#323), leaving [`FILMSTRIP_METADATA_ROW_HEIGHT`] below it for
    /// the rating/flag row. `filmstrip_height` is always clamped to
    /// [`FILMSTRIP_MIN_HEIGHT`, `FILMSTRIP_MAX_HEIGHT`], so this stays
    /// positive and legible across the whole resizable range.
    fn filmstrip_thumb_height(&self) -> f32 {
        (self.filmstrip_height - FILMSTRIP_METADATA_ROW_HEIGHT).max(1.0)
    }

    /// Bottom strip of thumbnails in library order (Lightroom's filmstrip):
    /// click a cell to switch photos, ←/→ step through them (see
    /// [`Self::handle_keys`]), right-click for Copy / Reveal / Export /
    /// Delete via the same [`Self::thumb_context_menu`] the Library grid
    /// uses (#322). Reuses the Library grid's lazily-cached thumbs. When the
    /// active photo changes — keys, a cell click, or the grid — the strip
    /// scrolls it into view once.
    fn filmstrip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let active = self.session.active_id();
        // Snapshot to avoid borrowing self in the loop (same as the grid).
        let items: Vec<(AssetId, PathBuf, String, u8, Flag, ColorLabel, usize)> = self
            .visible_assets_ordered()
            .into_iter()
            .map(|a| {
                (
                    a.id,
                    a.path.clone(),
                    a.display_name(),
                    a.cull.rating,
                    a.cull.flag,
                    a.cull.label,
                    a.versions.version_count,
                )
            })
            .collect();
        // Shift-click range math must agree with the grid, so it reads the
        // same grouped/deduped order as `library_view` (#8) even though the
        // filmstrip itself always lays out flat by sort order — a range
        // selected in one view must mean the same photos in the other.
        let order = self.selection_order();
        let thumb_height = self.filmstrip_thumb_height();
        ui.scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (id, path, name, rating, flag, label, version_count) in &items {
                        let is_active = active == Some(*id);
                        let is_selected = self.session.is_selected(*id);
                        let cell = egui::vec2(thumb_height * 1.4, thumb_height);
                        ui.vertical(|ui| {
                            let tint = thumb_tint(*flag);
                            let resp = if let Some(tex) = self.images.thumb(ctx, *id, path) {
                                let size = fit_size(tex.size_vec2(), cell);
                                let mut img = egui::Image::new(SizedTexture::new(tex.id(), size))
                                    .maintain_aspect_ratio(true);
                                if let Some(tint) = tint {
                                    img = img.tint(tint);
                                }
                                ui.add(egui::Button::image(img).selected(is_selected))
                            } else {
                                // No embedded preview — a labelled cell keeps
                                // the strip navigable all the same.
                                ui.add_sized(
                                    cell,
                                    egui::Button::new(truncate(name, 12)).selected(is_selected),
                                )
                            }
                            .on_hover_text(name);
                            paint_thumb_border(ui, resp.rect, thumb_border(*label));
                            if is_active && self.filmstrip_scrolled != Some(*id) {
                                resp.scroll_to_me(Some(egui::Align::Center));
                                self.filmstrip_scrolled = Some(*id);
                            }
                            // Already in Develop: a filmstrip click only ever
                            // needs to move the selection.
                            if resp.clicked() {
                                self.on_thumb_click(ui, *id, &order, false);
                            }
                            // Same shared Copy / Reveal / Export / Delete menu
                            // as the Library grid (#322) — right-clicking a
                            // selected filmstrip photo acts on the whole
                            // selection, an unselected one acts alone without
                            // disturbing it, via `context_menu_targets`.
                            resp.context_menu(|ui| self.thumb_context_menu(ui, *id));
                            // Rating stays visible at all times (#8 follow-up)
                            // rather than hover-only — it's the highest-value
                            // signal for culling from the filmstrip.
                            ui.horizontal(|ui| {
                                ui.label(stars(*rating));
                                ui.label(flag_glyph(*flag));
                                // Develop versions (#276) never appear as
                                // separate filmstrip items — this compact
                                // count is the only trace of there being more
                                // than one.
                                if let Some(indicator) = version_count_indicator(*version_count) {
                                    ui.small(indicator)
                                        .on_hover_text(format!("{version_count} Develop versions"));
                                }
                            });
                        });
                    }
                });
            });
        });
    }

    /// Step the active photo by `delta` in library order (filmstrip arrows).
    /// The next frame's [`Self::sync_working`] swaps the edit buffer, undo
    /// history, and crop mode over to the new photo.
    fn navigate(&mut self, delta: isize) {
        if let Some(active) = self.session.active_id() {
            let visible = self.visible_asset_ids();
            if let Some(next) = neighbor(&visible, active, delta) {
                self.session.set_active(next);
            }
        }
    }

    fn preview_wheel_navigation_delta(&mut self, input: &egui::InputState) -> Option<isize> {
        if input.modifiers.any() {
            self.preview_wheel_points = 0.0;
            return None;
        }

        let mut steps = 0isize;
        let mut saw_point_event = false;
        for event in &input.events {
            let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if modifiers.any() || delta.y == 0.0 {
                continue;
            }
            match unit {
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                    steps += wheel_step_from_lines(delta.y);
                }
                egui::MouseWheelUnit::Point => {
                    saw_point_event = true;
                    self.preview_wheel_points -= delta.y;
                }
            }
        }

        if steps != 0 {
            self.preview_wheel_points = 0.0;
            return Some(steps);
        }

        if saw_point_event {
            let steps = consume_point_wheel_steps(&mut self.preview_wheel_points);
            if steps != 0 {
                return Some(steps);
            }
        }

        None
    }

    /// Drive and draw the crop overlay over the full-frame preview at
    /// `img_rect`: grab a resize handle, corner rotate zone, or ruler line on
    /// press; reshape or straighten on drag; paint the dimmed margin / grid /
    /// handles; and show a keybinding hint. `bounds` is the whole central
    /// area — the dim covers it because a straightened preview is drawn
    /// rotated and pokes outside `img_rect`.
    fn crop_interact_and_paint(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        bounds: egui::Rect,
    ) {
        let Some(edit) = self.crop_edit.as_mut() else {
            return;
        };
        // Refresh the cached preview aspect so the sidebar ratio controls (which
        // run earlier in the frame) have it on the next frame.
        edit.img_aspect = img_rect.width() / img_rect.height();
        let aspect = edit.img_aspect;

        let resp = ui.interact(
            bounds,
            ui.id().with("crop_area"),
            egui::Sense::click_and_drag(),
        );
        // The configured ruler gesture draws a line along something that should
        // be level (or plumb) instead of grabbing the rect.
        let ruler_armed = ctx.input(|i| {
            self.keymap
                .gesture_active(MouseGesture::RulerStraighten, i.modifiers)
        });
        if resp.drag_started() {
            // Pick from the *press* point, not `interact_pointer_pos()`: by the
            // time a drag registers the pointer has already moved past egui's
            // drag threshold, which would miss the handle it was pressed on
            // (the hover cursor and the grab must agree on the same spot).
            edit.active = ctx.input(|i| i.pointer.press_origin()).map(|p| {
                if ruler_armed && img_rect.contains(p) {
                    CropDrag::Ruler {
                        start: p,
                        current: p,
                    }
                } else if let Some(h) = crop::pick_handle(img_rect, &edit.crop, p) {
                    CropDrag::Resize(h)
                } else if crop::pick_rotate(img_rect, &edit.crop, p) {
                    let center = crop::crop_screen_rect(img_rect, &edit.crop).center();
                    CropDrag::Rotate {
                        base: edit.crop,
                        start_ptr: crop::pointer_angle(center, p),
                    }
                } else {
                    // Empty/dimmed space, or the crop interior off the
                    // move-anchor: pans the (possibly zoomed) view instead of
                    // moving the rect.
                    CropDrag::Pan
                }
            });
        }
        // A pan drags the view, not the crop-edit state, so it's applied
        // outside `edit`'s borrow.
        let mut pan_delta = None;
        if resp.dragged() {
            match edit.active {
                Some(CropDrag::Resize(h)) => {
                    let d = resp.drag_delta();
                    let mut dx = d.x / img_rect.width();
                    let mut dy = d.y / img_rect.height();
                    if edit.locked {
                        // A locked corner tracks the absolute pointer, not the
                        // per-frame delta: the ratio projection discards the
                        // pointer's off-axis component each frame, so accumulated
                        // deltas let the corner drift away from the cursor — and
                        // the flip test below would never see the pointer actually
                        // cross the diagonal.
                        if h.is_corner() {
                            if let Some(p) = resp.interact_pointer_pos() {
                                let (mx, my) = h.anchor(&edit.crop);
                                dx = (p.x - img_rect.left()) / img_rect.width() - mx;
                                dy = (p.y - img_rect.top()) / img_rect.height() - my;
                            }
                        }
                        // Drag-to-flip: crossing the square diagonal on a corner
                        // swaps the ratio to its reciprocal, matching Lightroom.
                        if edit.ratio.is_flippable()
                            && crop::flip_crossed(
                                &edit.crop,
                                h,
                                dx,
                                dy,
                                aspect,
                                edit.ratio.pixel_ratio(aspect),
                            )
                        {
                            edit.ratio = edit.ratio.flipped();
                        }
                    }
                    let k = edit.locked.then(|| edit.ratio.normalized(aspect));
                    edit.crop = crop::drag(edit.crop, h, dx, dy, k, aspect);
                }
                Some(CropDrag::Rotate { base, start_ptr }) => {
                    if let Some(p) = resp.interact_pointer_pos() {
                        // The image follows the pointer: its sweep about the crop
                        // center reads directly as the angle change.
                        let center = crop::crop_screen_rect(img_rect, &base).center();
                        let sweep = crop::angle_delta(start_ptr, crop::pointer_angle(center, p));
                        let angle =
                            (base.angle + sweep).clamp(-crop::MAX_STRAIGHTEN, crop::MAX_STRAIGHTEN);
                        edit.crop = crop::fit_angle(base, angle, aspect);
                    }
                }
                Some(CropDrag::Ruler { start, .. }) => {
                    if let Some(p) = resp.interact_pointer_pos() {
                        edit.active = Some(CropDrag::Ruler { start, current: p });
                    }
                }
                Some(CropDrag::Pan) => pan_delta = Some(resp.drag_delta()),
                None => {}
            }
        }
        if let Some(delta) = pan_delta {
            self.zoom.pan(delta);
        }
        if resp.drag_stopped() {
            if let Some(CropDrag::Ruler { start, current }) = edit.active {
                if let Some(correction) = crop::ruler_correction(start, current) {
                    let angle = (edit.crop.angle + correction)
                        .clamp(-crop::MAX_STRAIGHTEN, crop::MAX_STRAIGHTEN);
                    edit.crop = crop::fit_angle(edit.crop, angle, aspect);
                }
            }
            edit.active = None;
        }
        // Cursor affordance for whatever a press would grab. Rotation has no
        // OS cursor, so in a rotate zone (and mid-rotation) the pointer is
        // hidden and the arc glyph painted below stands in for it. Elsewhere
        // in the dimmed margin or unclaimed interior, a pan is on offer —
        // matching the ordinary (non-crop) develop view's grab cursor.
        let rotating = matches!(edit.active, Some(CropDrag::Rotate { .. }));
        let panning = matches!(edit.active, Some(CropDrag::Pan));
        let mut rotate_glyph_at = rotating.then(|| resp.interact_pointer_pos()).flatten();
        if let Some(p) = resp.hover_pos() {
            let icon = if rotating {
                Some(egui::CursorIcon::None)
            } else if ruler_armed && img_rect.contains(p) {
                Some(egui::CursorIcon::Crosshair)
            } else if let Some(h) = crop::pick_handle(img_rect, &edit.crop, p) {
                Some(crop::cursor_for(h))
            } else if crop::pick_rotate(img_rect, &edit.crop, p) {
                rotate_glyph_at = Some(p);
                Some(egui::CursorIcon::None)
            } else if panning {
                Some(egui::CursorIcon::Grabbing)
            } else {
                Some(egui::CursorIcon::Grab)
            };
            if let Some(icon) = icon {
                ui.output_mut(|o| o.cursor_icon = icon);
            }
        }

        let straightening = matches!(
            edit.active,
            Some(CropDrag::Rotate { .. } | CropDrag::Ruler { .. })
        );
        crop::paint(ui.painter(), img_rect, &edit.crop, bounds, straightening);
        if let Some(CropDrag::Ruler { start, current }) = edit.active {
            ui.painter().line_segment(
                [start, current],
                egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
            );
        }
        if let Some(p) = rotate_glyph_at {
            let center = crop::crop_screen_rect(img_rect, &edit.crop).center();
            crop::paint_rotate_cursor(ui.painter(), center, p);
        }

        // Only advertise flip when the active ratio can actually flip; append
        // the live angle readout while straightened.
        let mut hint = String::from(
            "Crop  ·  drag to adjust  ·  rotate outside corners  ·  modifier-drag to straighten",
        );
        if edit.ratio.is_flippable() {
            hint.push_str("  ·  flip available");
        }
        hint.push_str("  ·  apply or cancel from the crop controls");
        if edit.crop.angle != 0.0 {
            hint.push_str(&format!("  ·  {:+.2}°", edit.crop.angle));
        }
        egui::Area::new(egui::Id::new("crop_hint"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(hint);
                });
            });
    }

    /// Enter crop mode, seeding the editable rect from the active crop (or the
    /// full frame if there is none). No-op if already cropping.
    /// Masking mode's pointer + overlay pass over the fitted/zoomed preview,
    /// analogous to [`Self::crop_interact_and_paint`]. A primary drag paints
    /// the active mask; the coverage overlay and a brush-size cursor ring are
    /// drawn on top. Called from [`Self::preview_image`] once the image rect is
    /// known, so painting maps screen → normalized frame under any zoom/pan.
    fn mask_interact_and_paint(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        area: egui::Rect,
    ) {
        if self.mask_edit.is_none() {
            return;
        }
        let id = ui.id().with("mask_paint");
        let resp = ui.interact(area, id, egui::Sense::click_and_drag());

        // The active component's geometry decides the interaction: brushes
        // paint, gradients drag handles.
        let gradient = self
            .active_mask_component()
            .and_then(|(mi, ci)| self.working.masks[mi].components.get(ci))
            .is_some_and(|c| !matches!(c.geometry, MaskGeometry::Brush { .. }));

        if gradient {
            self.gradient_interact(ui, &resp, img_rect, area);
        } else {
            self.brush_interact(ui, &resp, img_rect);
        }

        // Coverage overlay (red tint), clipped to the preview area so a zoomed
        // image can't paint it over neighboring panels.
        ui.scope(|ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            self.draw_coverage_overlay(ui, ctx, img_rect);
        });

        if gradient {
            self.draw_gradient_handles(ui, img_rect, area);
        } else {
            self.draw_brush_cursor(ui, &resp, img_rect, area);
        }
    }

    /// Brush painting over the preview: a primary press/drag paints the active
    /// mask; releasing ends the stroke (its undo step is committed by
    /// `record_history` once no pointer is down).
    fn brush_interact(&mut self, ui: &egui::Ui, resp: &egui::Response, img_rect: egui::Rect) {
        let primary_down =
            resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if primary_down {
            if let Some(pos) = resp.interact_pointer_pos() {
                let painting = self.mask_edit.as_ref().is_some_and(|e| e.painting);
                if painting {
                    self.brush_extend(img_rect, pos);
                } else {
                    self.brush_begin(img_rect, pos);
                }
            }
        } else if let Some(edit) = self.mask_edit.as_mut() {
            edit.painting = false;
        }
    }

    /// The brush-size cursor ring at the pointer (radius = size × the frame's
    /// long edge, in screen points).
    fn draw_brush_cursor(
        &self,
        ui: &egui::Ui,
        resp: &egui::Response,
        img_rect: egui::Rect,
        area: egui::Rect,
    ) {
        if let Some(pos) = resp.hover_pos().or_else(|| resp.interact_pointer_pos()) {
            if area.contains(pos) {
                if let Some(edit) = self.mask_edit.as_ref() {
                    let long_edge = img_rect.width().max(img_rect.height());
                    let r = (edit.brush.size * long_edge).max(1.0);
                    let color = if edit.brush.erase {
                        egui::Color32::from_rgb(120, 180, 255)
                    } else {
                        egui::Color32::WHITE
                    };
                    let painter = ui.painter_at(area);
                    painter.circle_stroke(pos, r, egui::Stroke::new(1.5_f32, color));
                    painter.circle_stroke(
                        pos,
                        r,
                        egui::Stroke::new(0.5_f32, egui::Color32::from_black_alpha(160)),
                    );
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    }

    /// Gradient handle manipulation: a primary press near a handle grabs it, a
    /// drag moves it (translating a radial from its center, resizing from an
    /// edge). Failing that, a press inside a radial's ellipse body grabs the
    /// whole mask to move it (Lightroom's "click anywhere inside to move").
    /// One settled drag is one undo step, like a brush stroke.
    fn gradient_interact(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        img_rect: egui::Rect,
        area: egui::Rect,
    ) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let full = img_rect.size();
        let to_screen = |uv: [f32; 2]| {
            img_rect.min + egui::vec2(uv[0] * img_rect.width(), uv[1] * img_rect.height())
        };
        let primary_down =
            resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if primary_down {
            if let Some(pos) = resp.interact_pointer_pos() {
                // Keep dragging the grabbed handle; otherwise grab the nearest
                // one within reach on this press. `mask_handles` returns
                // anchor-space uv (#270), so hit-testing against the screen
                // position goes through `to_display_uv` first.
                let held = self.mask_edit.as_ref().and_then(|e| e.handle_drag);
                let handle = held.or_else(|| {
                    const GRAB: f32 = 12.0;
                    let handles = mask_handles(&self.working.masks[mi].components[ci].geometry);
                    handles
                        .into_iter()
                        .map(|(h, uv)| {
                            (h, (to_screen(self.to_display_uv(uv, full)) - pos).length())
                        })
                        .filter(|(_, d)| *d <= GRAB)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(h, _)| h)
                });
                if let Some(h) = handle {
                    if let Some(e) = self.mask_edit.as_mut() {
                        e.handle_drag = Some(h);
                        e.body_drag = None;
                    }
                    let uv = self.to_anchor_uv(img_uv(img_rect, pos), full);
                    self.drag_mask_handle(h, uv);
                } else {
                    // No named handle in reach: keep dragging a body grab
                    // already in progress, otherwise start one if the press
                    // landed inside the ellipse. Mapped through the anchor
                    // (#270) so both the hit-test and the drag delta operate
                    // in the same space as the stored geometry.
                    let uv = self.to_anchor_uv(img_uv(img_rect, pos), full);
                    let held_body = self.mask_edit.as_ref().and_then(|e| e.body_drag);
                    let body = held_body.or_else(|| {
                        radial_body_origin(&self.working.masks[mi].components[ci].geometry, uv).map(
                            |origin| BodyDrag {
                                anchor_uv: uv,
                                origin,
                            },
                        )
                    });
                    if let Some(bd) = body {
                        if let Some(e) = self.mask_edit.as_mut() {
                            e.body_drag = Some(bd);
                        }
                        self.drag_mask_body(bd, uv);
                    }
                }
            }
        } else if let Some(edit) = self.mask_edit.as_mut() {
            edit.handle_drag = None;
            edit.body_drag = None;
        }
        if area.contains(resp.hover_pos().unwrap_or(area.min)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }

    /// Move `handle` of the active mask component to normalized `uv` (loosely
    /// clamped so it can sit just off-frame), then persist for the live render.
    fn drag_mask_handle(&mut self, handle: MaskHandle, uv: [f32; 2]) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let c = |x: f32| x.clamp(-0.5, 1.5);
        {
            let geometry = &mut self.working.masks[mi].components[ci].geometry;
            match (geometry, handle) {
                (MaskGeometry::Linear { start, .. }, MaskHandle::LinearStart) => {
                    *start = [c(uv[0]), c(uv[1])];
                }
                (MaskGeometry::Linear { end, .. }, MaskHandle::LinearEnd) => {
                    *end = [c(uv[0]), c(uv[1])];
                }
                (MaskGeometry::Linear { start, end }, MaskHandle::LinearMove) => {
                    // Translate both endpoints by the same delta so the
                    // gradient's direction and length are unchanged.
                    let mid = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
                    let delta = [uv[0] - mid[0], uv[1] - mid[1]];
                    *start = [c(start[0] + delta[0]), c(start[1] + delta[1])];
                    *end = [c(end[0] + delta[0]), c(end[1] + delta[1])];
                }
                (MaskGeometry::Radial { center, .. }, MaskHandle::RadialCenter) => {
                    *center = [c(uv[0]), c(uv[1])];
                }
                (
                    MaskGeometry::Radial {
                        center,
                        radius,
                        angle,
                        feather,
                    },
                    MaskHandle::RadialFeather,
                ) => {
                    *feather = radial_feather_at(uv, *center, *radius, *angle);
                }
                (
                    MaskGeometry::Radial {
                        center,
                        radius,
                        angle,
                        ..
                    },
                    MaskHandle::RadialEdgeX,
                ) => {
                    // Project the drag onto the rotated x-axis so resizing works
                    // at any tilt (axis unit dir is R(angle)·[1,0]).
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let dx = uv[0] - center[0];
                    let dy = uv[1] - center[1];
                    radius[0] = (dx * cos + dy * sin).abs().max(0.01);
                }
                (
                    MaskGeometry::Radial {
                        center,
                        radius,
                        angle,
                        ..
                    },
                    MaskHandle::RadialEdgeY,
                ) => {
                    // Rotated y-axis unit dir is R(angle)·[0,1] = [-sin, cos].
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let dx = uv[0] - center[0];
                    let dy = uv[1] - center[1];
                    radius[1] = (-dx * sin + dy * cos).abs().max(0.01);
                }
                (MaskGeometry::Radial { center, angle, .. }, MaskHandle::RadialRotate) => {
                    // The rotate handle starts straight up ([0,-1]) at angle 0;
                    // point it at the cursor. atan2(dx, -dy) gives the CCW tilt
                    // that aligns R(angle)·[0,-1] with (dx, dy).
                    let dx = uv[0] - center[0];
                    let dy = uv[1] - center[1];
                    if dx.abs() > 1e-6 || dy.abs() > 1e-6 {
                        *angle = dx.atan2(-dy).to_degrees();
                    }
                }
                (MaskGeometry::Rect { min, .. }, MaskHandle::RectMin) => {
                    *min = [c(uv[0]), c(uv[1])];
                }
                (MaskGeometry::Rect { max, .. }, MaskHandle::RectMax) => {
                    *max = [c(uv[0]), c(uv[1])];
                }
                _ => {}
            }
        }
        self.finish_mask_geometry_edit();
    }

    /// Translate the active radial's `center` by the drag from `drag.anchor_uv`
    /// to `uv`, applied on top of `drag.origin` (the center at grab time) —
    /// the exact-delta counterpart of [`Self::drag_mask_handle`] used for
    /// dragging a radial's body instead of a named handle.
    fn drag_mask_body(&mut self, drag: BodyDrag, uv: [f32; 2]) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let c = |x: f32| x.clamp(-0.5, 1.5);
        if let MaskGeometry::Radial { center, .. } =
            &mut self.working.masks[mi].components[ci].geometry
        {
            let delta = [uv[0] - drag.anchor_uv[0], uv[1] - drag.anchor_uv[1]];
            *center = [c(drag.origin[0] + delta[0]), c(drag.origin[1] + delta[1])];
        }
        self.finish_mask_geometry_edit();
    }

    /// Invalidate the active mask's overlay cache and stage the edit for the
    /// live render/undo — the common tail of every gradient geometry drag.
    fn finish_mask_geometry_edit(&mut self) {
        if let Some(edit) = self.mask_edit.as_mut() {
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Draw the active gradient's guide lines/ellipse and its handles.
    fn draw_gradient_handles(&self, ui: &egui::Ui, img_rect: egui::Rect, area: egui::Rect) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let geometry = &self.working.masks[mi].components[ci].geometry;
        let painter = ui.painter_at(area);
        let full = img_rect.size();
        // The geometry's own coordinates are anchor-space (#270); map through
        // the anchor before converting to screen, so a component that
        // outlived a crop change still draws at its correct content position.
        let to_screen = |uv: [f32; 2]| {
            let uv = self.to_display_uv(uv, full);
            img_rect.min + egui::vec2(uv[0] * img_rect.width(), uv[1] * img_rect.height())
        };
        let line = egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(200));
        match geometry {
            // No handles: brushes are painted, rasters are baked.
            MaskGeometry::Brush { .. } | MaskGeometry::Raster { .. } => return,
            MaskGeometry::Linear { start, end } => {
                let (a, b) = (to_screen(*start), to_screen(*end));
                // The gradient axis, plus a perpendicular tick at each endpoint.
                painter.line_segment([a, b], line);
                let dir = (b - a).normalized();
                let perp = egui::vec2(-dir.y, dir.x) * 24.0;
                painter.line_segment([a - perp, a + perp], line);
                painter.line_segment([b - perp, b + perp], line);
            }
            MaskGeometry::Radial {
                center,
                radius,
                angle,
                feather,
            } => {
                // Approximate the (rotated) ellipse with a polyline in screen
                // space: each boundary point is the ellipse-frame point rotated
                // forward by `angle`, matching the coverage exactly.
                let ellipse_point = |scale: f32, t: f32| {
                    let r = rotate_uv(
                        [radius[0] * scale * t.cos(), radius[1] * scale * t.sin()],
                        *angle,
                    );
                    to_screen([center[0] + r[0], center[1] + r[1]])
                };
                let c = to_screen(*center);
                let mut prev = None;
                for k in 0..=48 {
                    let t = k as f32 / 48.0 * std::f32::consts::TAU;
                    let p = ellipse_point(1.0, t);
                    if let Some(pp) = prev {
                        painter.line_segment([pp, p], line);
                    }
                    prev = Some(p);
                }
                // The feather boundary — where the falloff begins, at
                // `1 - feather` of the way to the edge — as a dashed ring
                // (Lightroom's draggable inner feather ellipse). Hidden once
                // it coincides with the outer edge (feather ~ 0).
                let inner = 1.0 - feather.clamp(0.0, 1.0);
                if inner < 0.995 {
                    let dash = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(255, 190, 60));
                    for k in (0..48).step_by(2) {
                        let t0 = k as f32 / 48.0 * std::f32::consts::TAU;
                        let t1 = (k + 1) as f32 / 48.0 * std::f32::consts::TAU;
                        painter.line_segment(
                            [ellipse_point(inner, t0), ellipse_point(inner, t1)],
                            dash,
                        );
                    }
                }
                // A stem from the center to the rotation handle so the tilt reads
                // at a glance.
                let stem = rotate_uv([0.0, -(radius[1] + RADIAL_ROTATE_GAP)], *angle);
                painter.line_segment(
                    [c, to_screen([center[0] + stem[0], center[1] + stem[1]])],
                    line,
                );
            }
            MaskGeometry::Rect { min, max, .. } => {
                // Outline the axis-aligned box through its four corners.
                let tl = to_screen([min[0], min[1]]);
                let br = to_screen([max[0], max[1]]);
                painter.rect_stroke(
                    egui::Rect::from_two_pos(tl, br),
                    0.0,
                    line,
                    egui::StrokeKind::Middle,
                );
            }
        }
        for (handle, uv) in mask_handles(geometry) {
            let p = to_screen(uv);
            // Move handles (translate the whole mask) get a distinct accent
            // color, and the feather handle matches its dashed ring, so the
            // handle set doesn't read as one undifferentiated blob of dots.
            let fill = match handle {
                MaskHandle::LinearMove | MaskHandle::RadialCenter => {
                    egui::Color32::from_rgb(80, 160, 255)
                }
                MaskHandle::RadialFeather => egui::Color32::from_rgb(255, 190, 60),
                _ => egui::Color32::from_black_alpha(160),
            };
            painter.circle_filled(p, 5.0, fill);
            painter.circle_stroke(p, 5.0, egui::Stroke::new(2.0_f32, egui::Color32::WHITE));
        }
    }

    /// Build (or reuse) and paint the active mask's exact render-derived
    /// coverage over `img_rect`. Coverage already includes mask opacity and all
    /// pixel gates; this layer only applies the red visualization tint.
    fn draw_coverage_overlay(&mut self, ui: &egui::Ui, ctx: &egui::Context, img_rect: egui::Rect) {
        let show = self.mask_edit.as_ref().is_some_and(|e| e.show_overlay);
        let Some(idx) = self.mask_edit.as_ref().and_then(|e| e.active) else {
            return;
        };
        if !show || idx >= self.working.masks.len() {
            return;
        }
        let Some(id) = self.session.active_id() else {
            return;
        };
        let Some(path) = self.asset(id).map(|asset| asset.path.clone()) else {
            return;
        };
        // Keyed on `working_version` too (see the `develop_view` render call
        // for the full rationale) so a mask coverage overlay from a different
        // Develop version of this same photo never bleeds through (#276).
        let version = self.working_version.unwrap_or(-1);
        let generation = self.preview.shown_generation();
        let Some(coverage) = self.preview.mask_coverage_for(id, version, &path, idx) else {
            // A newer photo/settings generation is still rendering. Do not
            // flash the old geometric or pixel-aware coverage over it.
            return;
        };
        let (w, h) = (coverage.width, coverage.height);
        let view = self.working.crop.unwrap_or_default();

        let stale = self
            .mask_edit
            .as_ref()
            .and_then(|e| e.overlay.as_ref())
            .is_none_or(|overlay| {
                overlay.generation != generation
                    || overlay.mask_index != idx
                    || overlay.dims != (w, h)
                    || overlay.view != view
            });
        if stale {
            let image = mask_overlay_image(coverage);
            let tex = ctx.load_texture("mask_overlay", image, egui::TextureOptions::LINEAR);
            let cache = OverlayCache {
                generation,
                mask_index: idx,
                dims: (w, h),
                view,
                tex,
            };
            if let Some(edit) = self.mask_edit.as_mut() {
                edit.overlay = Some(cache);
            }
        }

        if let Some(o) = self.mask_edit.as_ref().and_then(|e| e.overlay.as_ref()) {
            egui::Image::new(SizedTexture::new(o.tex.id(), img_rect.size())).paint_at(ui, img_rect);
        }
    }

    /// Build (or reuse) and paint the highlight/shadow clipping overlay over
    /// `img_rect`, classified at the source RGBA's own resolution (not a
    /// coarse grid like the mask coverage overlay — clip boundaries are
    /// per-pixel exact, and the source is already preview-downsampled).
    /// Cached by `(shown_generation, modes, flash_step)`, so a static overlay
    /// (flash off) rebuilds only when the underlying render or the visible
    /// ends change, not every frame.
    #[allow(clippy::too_many_arguments)]
    fn draw_clip_overlay(
        &mut self,
        ui: &egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        w: usize,
        h: usize,
        rgba: Vec<u8>,
        generation: u64,
        show_high: bool,
        show_low: bool,
    ) {
        let modes = ClipModes {
            highlight: show_high,
            shadow: show_low,
        };

        // Flash: discretize wall-clock time into steps so the texture rebuilds
        // once per step rather than continuously, while still animating.
        let flashing = self.settings.clip_overlay_flash;
        let flash_step = flashing.then(|| {
            // Stay in f64 through the multiply (egui's `i.time` already is)
            // so the step count doesn't lose precision in long-running
            // sessions — an f32 accumulator would start rounding wall-clock
            // seconds after a few hours, making the flash phase jittery.
            let t = ctx.input(|i| i.time);
            (t * CLIP_FLASH_RATE_HZ as f64 * 32.0) as u32 // 32 steps/cycle: smooth, not continuous
        });
        if flashing {
            // Keep animating while an overlay is visible; otherwise the preview
            // stays purely event-driven, per the accessibility setting's intent.
            ctx.request_repaint();
        }

        let stale = self.clip_overlay_cache.as_ref().is_none_or(|c| {
            c.generation != generation || c.modes != modes || c.flash_step != flash_step
        });
        if stale {
            // `rgba` is already an owned buffer (cloned once at the call site
            // to sidestep a same-frame borrow of `self.preview`) — moved in
            // directly rather than cloned again just to build this value.
            let source = RenderedImage {
                width: w,
                height: h,
                rgba,
            };
            let overlay = source.clipping_overlay(modes);
            let flash_mul = match flash_step {
                Some(step) => {
                    let phase = (step as f32 / 32.0) * std::f32::consts::TAU;
                    0.5 + 0.5 * phase.sin()
                }
                None => 1.0,
            };
            let pixels: Vec<egui::Color32> = overlay
                .rgba
                .chunks_exact(4)
                .map(|px| {
                    let a = (px[3] as f32 * flash_mul).round().clamp(0.0, 255.0) as u8;
                    egui::Color32::from_rgba_unmultiplied(px[0], px[1], px[2], a)
                })
                .collect();
            let image = egui::ColorImage::new([w, h], pixels);
            let tex = ctx.load_texture("clip_overlay", image, egui::TextureOptions::LINEAR);
            self.clip_overlay_cache = Some(ClipOverlayCache {
                generation,
                modes,
                flash_step,
                tex,
            });
        }

        if let Some(cache) = &self.clip_overlay_cache {
            egui::Image::new(SizedTexture::new(cache.tex.id(), img_rect.size()))
                .paint_at(ui, img_rect);
        }
    }

    fn enter_crop_mode(&mut self) {
        if self.crop_edit.is_some() {
            return;
        }
        // Crop and masking are mutually exclusive tools; entering crop leaves
        // masking.
        self.mask_edit = None;
        self.crop_edit = Some(CropEdit {
            crop: self.working.crop.unwrap_or_default(),
            entered: self.working.crop,
            active: None,
            ratio: crop::AspectRatio::Original,
            locked: false,
            img_aspect: 1.0,
        });
    }

    /// Confirm crop mode: make sure the final rect is in `working` and exit.
    /// Edits write through at the *end* of each develop frame while keys are
    /// handled at the *start*, so this final write is a safeguard for any
    /// same-frame mutation the write-through hasn't seen yet.
    fn confirm_crop(&mut self) {
        let Some(edit) = self.crop_edit.take() else {
            return;
        };
        self.working.crop = settings_crop(edit.crop);
        self.stage_working(DevelopAction::Crop);
        self.commit_edit();
    }

    /// Cancel crop mode, reverting to the crop active when the mode was
    /// entered. Crop-mode edits write through to `working` live, so the
    /// revert is a real edit — itself undoable, like Lightroom.
    fn cancel_crop(&mut self) {
        if let Some(edit) = self.crop_edit.take() {
            self.working.crop = edit.entered;
            self.stage_working(DevelopAction::Crop);
            self.commit_edit();
        }
    }

    /// Reset the in-progress crop back to the full frame (crop mode only). The
    /// change only lands in `working` on Apply, like any other crop-mode edit.
    fn reset_crop_edit(&mut self) {
        if let Some(edit) = self.crop_edit.as_mut() {
            edit.crop = Crop::default();
        }
    }

    /// Lock the crop to `ratio` and snap the current rect to it. Selecting a
    /// preset always engages the lock (Lightroom behavior).
    fn set_crop_ratio(&mut self, ratio: crop::AspectRatio) {
        if let Some(edit) = self.crop_edit.as_mut() {
            edit.ratio = ratio;
            edit.locked = true;
            edit.snap_to_ratio();
        }
    }

    /// Drop the ratio lock (the picker's "Free" entry), leaving the rect as-is.
    fn unlock_crop(&mut self) {
        if let Some(edit) = self.crop_edit.as_mut() {
            edit.locked = false;
        }
    }

    /// Toggle the ratio padlock. Engaging it snaps the rect to the active ratio;
    /// releasing it leaves the rect as-is for free-form resizing.
    fn toggle_crop_lock(&mut self) {
        if let Some(edit) = self.crop_edit.as_mut() {
            edit.locked = !edit.locked;
            if edit.locked {
                edit.snap_to_ratio();
            }
        }
    }

    /// Flip the active ratio to its reciprocal (`X`), `Original` included
    /// (Lightroom flips it too). When locked, the rect's pixel extents swap
    /// about its center (shrunk only if the frame forces it), so flip/unflip
    /// round-trips instead of ratcheting the crop smaller. A no-op for square
    /// ratios, which flip to themselves.
    fn flip_crop_ratio(&mut self) {
        if let Some(edit) = self.crop_edit.as_mut() {
            if !edit.ratio.is_flippable() {
                return;
            }
            edit.ratio = edit.ratio.flipped();
            if edit.locked {
                edit.crop = crop::flip_fit(edit.crop, edit.img_aspect);
                edit.refit_angle();
            }
        }
    }

    /// Draw the import dialog: a source row (picker + manual path), an options
    /// column (subfolders, roll handling, selection summary, Import/Cancel),
    /// and a checkable thumbnail grid of the scanned files.
    fn import_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ov) = self.import_overlay.take() else {
            return;
        };
        let mut keep_open = true;
        let mut do_import = false;
        let mut cancel = false;
        let mut rescan = false;
        let mut pick = false;
        let import_busy = self.importer.is_busy();
        egui::Window::new("Import")
            .collapsible(false)
            .resizable(true)
            .default_size(ctx.content_rect().size() * 0.85)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                // --- source row ---
                ui.horizontal(|ui| {
                    if ui.button("📂 Choose folder…").clicked() {
                        pick = true;
                    }
                    // Manual entry stays as the universal fallback (headless/
                    // SSH, or platforms without a native picker).
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut ov.dir)
                            .hint_text("…or type a folder path")
                            .desired_width(320.0),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        rescan = true;
                    }
                    if ui.button("Scan").clicked() {
                        rescan = true;
                    }
                });
                ui.separator();

                // --- options column ---
                egui::Panel::right("import_options")
                    .resizable(false)
                    .default_size(230.0)
                    .show_inside(ui, |ui| {
                        let before = ov.recursive;
                        ui.checkbox(&mut ov.recursive, "Include subfolders");
                        if ov.recursive != before {
                            rescan = true;
                        }
                        ui.separator();

                        ui.label("Roll bursts (multi-frame files)");
                        {
                            use rpe_catalog::RollPolicy;
                            let label = match ov.rolls {
                                RollPolicy::Unpack => "unpack every frame",
                                RollPolicy::First => "first frame only",
                                RollPolicy::Skip => "skip roll files",
                            };
                            egui::ComboBox::from_id_salt("import_rolls")
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut ov.rolls,
                                        RollPolicy::Unpack,
                                        "unpack every frame",
                                    );
                                    ui.selectable_value(
                                        &mut ov.rolls,
                                        RollPolicy::First,
                                        "first frame only",
                                    );
                                    ui.selectable_value(
                                        &mut ov.rolls,
                                        RollPolicy::Skip,
                                        "skip roll files",
                                    );
                                })
                                .response
                                .on_hover_text(
                                    "How to import RAW-burst rolls (e.g. Canon burst CR3s): \
                                     every frame as its own photo, just the first, or not at all",
                                );

                            // Extraction only makes sense when unpacking every
                            // frame — First/Skip keep the container, so there's
                            // nothing to split.
                            let can_extract = ov.rolls == RollPolicy::Unpack;
                            ui.add_enabled_ui(can_extract, |ui| {
                                ui.checkbox(
                                    &mut ov.extract_frames,
                                    "Extract each frame to its own file",
                                )
                                .on_hover_text(
                                    "Write every burst frame as its own standalone DNG so a \
                                     single frame can be deleted without touching the others. \
                                     Costs ~N× the storage. When adding in place, the original \
                                     burst file is moved to the Trash once all frames are \
                                     verified; when copying, the source is left untouched.",
                                );
                            });
                            if !can_extract {
                                ov.extract_frames = false;
                            }
                        }
                        ui.separator();

                        // --- file handling (Add vs Copy) ---
                        ui.label("File handling");
                        egui::ComboBox::from_id_salt("import_handling")
                            .selected_text(if ov.copy {
                                "copy to a folder"
                            } else {
                                "add in place"
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut ov.copy, false, "add in place");
                                ui.selectable_value(&mut ov.copy, true, "copy to a folder");
                            })
                            .response
                            .on_hover_text(
                                "Add references photos where they are; Copy first copies \
                                 them into a destination folder (e.g. off an SD card) and \
                                 catalogues the copies. Sources are never modified.",
                            );
                        if ov.copy {
                            ui.horizontal(|ui| {
                                if ui.button("📁 Destination…").clicked() {
                                    if let Some(dir) = platform::pick_folder() {
                                        ov.copy_dest = dir.display().to_string();
                                    }
                                }
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut ov.copy_dest)
                                    .hint_text("copy destination folder"),
                            );
                            ui.checkbox(&mut ov.dated, "Dated subfolders")
                                .on_hover_text(
                                    "Lay copies out as YYYY/YYYY-MM-DD/ by capture date",
                                );
                        }
                        ui.separator();

                        // --- selection summary + bulk toggles ---
                        let total = ov.rows.len();
                        let selected = ov.rows.iter().filter(|(_, c)| *c).count();
                        let bytes: u64 = ov
                            .rows
                            .iter()
                            .filter(|(_, c)| *c)
                            .map(|(s, _)| s.file_size)
                            .sum();
                        let dups = ov.rows.iter().filter(|(c, _)| c.already_imported).count();
                        ui.label(format!(
                            "{selected} of {total} selected ({})",
                            fmt_bytes(bytes)
                        ));
                        if dups > 0 {
                            ui.label(format!("{dups} already in catalog"));
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Check all").clicked() {
                                for (c, checked) in &mut ov.rows {
                                    *checked = !c.already_imported;
                                }
                            }
                            if ui.button("Uncheck all").clicked() {
                                for (_, checked) in &mut ov.rows {
                                    *checked = false;
                                }
                            }
                        });
                        ui.separator();

                        ui.horizontal(|ui| {
                            let needs_dest = ov.copy && ov.copy_dest.trim().is_empty();
                            if ui
                                .add_enabled(
                                    selected > 0 && !import_busy && !needs_dest,
                                    egui::Button::new("Import"),
                                )
                                .on_hover_text(if import_busy {
                                    "An import is already running"
                                } else if needs_dest {
                                    "Pick a copy destination first"
                                } else {
                                    "Import the checked photos in the background"
                                })
                                .clicked()
                            {
                                do_import = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                            }
                        });
                    });

                // --- thumbnail grid ---
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    if let Some(e) = &ov.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, format!("scan failed: {e}"));
                        return;
                    }
                    if ov.rows.is_empty() {
                        ui.centered_and_justified(|ui| {
                            ui.label(if ov.scanned {
                                "No supported photos found in this folder."
                            } else {
                                "Choose a folder to scan for photos."
                            })
                        });
                        return;
                    }
                    // Budget fresh thumbnail decodes per frame so a big folder
                    // fills in progressively instead of stalling the UI.
                    let mut budget = IMPORT_THUMB_BUDGET;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (cand, checked) in &mut ov.rows {
                                import_cell(ui, ctx, &mut self.images, cand, checked, &mut budget);
                            }
                        });
                    });
                    if budget == 0 {
                        // More thumbs may still be pending — keep painting.
                        ctx.request_repaint();
                    }
                });
            });

        if pick {
            if let Some(dir) = platform::pick_folder() {
                ov.dir = dir.display().to_string();
                rescan = true;
            }
        }
        if rescan {
            self.scan_overlay(&mut ov);
        }
        if do_import {
            self.import_checked(ctx, &ov);
        } else if keep_open && !cancel {
            self.import_overlay = Some(ov);
        }
    }

    /// Open the export overlay for `id`, seeded with default options.
    /// The photos an export acts on: the whole multi-selection, or the active
    /// photo alone when nothing else is selected (mirrors [`Self::delete_targets`]).
    fn export_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if !sel.is_empty() {
            sel.to_vec()
        } else {
            self.session.active_id().into_iter().collect()
        }
    }

    fn open_export_dialog(&mut self) {
        self.open_export_dialog_for(self.export_targets());
    }

    /// Open the export dialog for an explicit set of ids (the right-click
    /// menu's resolved target — #322) rather than reading the live selection
    /// via [`export_targets`]. This keeps a context-menu Export on an
    /// unselected photo from clobbering an existing multi-selection the way
    /// selecting `ids` first would; [`export_settings_for`] still resolves
    /// live-vs-saved settings correctly either way since it keys off
    /// `active_id`, which this never touches.
    fn open_export_dialog_for(&mut self, ids: Vec<AssetId>) {
        if ids.is_empty() {
            return;
        }
        self.export_dialog = Some(ExportDialog {
            assets: ids,
            quality: DEFAULT_JPEG_QUALITY,
        });
    }

    /// Draw the export-configuration overlay (File → Export): a modal window of
    /// tunable options plus Export/Cancel. New export options are added here.
    fn export_overlay(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.export_dialog.clone() else {
            return;
        };
        let busy = self.exporter.is_busy();
        // What the "Images" row shows: the single filename, or "N images".
        let subject = match dialog.assets.as_slice() {
            [only] => self
                .asset(*only)
                .map(|a| truncate(&a.filename, 32))
                .unwrap_or_default(),
            many => format!("{} images", many.len()),
        };

        let mut keep_open = true;
        let mut do_export = false;
        let mut cancel = false;
        egui::Window::new("Export")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                egui::Grid::new("export_options")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Images");
                        ui.label(subject);
                        ui.end_row();

                        ui.label("Format");
                        ui.label("JPEG");
                        ui.end_row();

                        ui.label("Quality");
                        ui.add(egui::Slider::new(&mut dialog.quality, 1..=100));
                        ui.end_row();
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Export…"))
                        .on_hover_text("Choose a destination and render the full-resolution file")
                        .clicked()
                    {
                        do_export = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if busy {
                        ui.spinner();
                        ui.label("exporting…");
                    }
                });
            });

        if do_export {
            // Hand the jobs to the exporter; keep the overlay open if the user
            // backs out of the destination picker so their options survive.
            let ctx = ctx.clone();
            if self.start_export(&ctx, &dialog.assets, dialog.format()) {
                self.export_dialog = None;
            } else {
                self.export_dialog = Some(dialog);
            }
        } else if keep_open && !cancel {
            self.export_dialog = Some(dialog);
        } else {
            self.export_dialog = None;
        }
    }

    /// The develop settings to export `id` with: the live in-editor edits for
    /// the active photo (so a single export renders exactly what's on screen),
    /// otherwise the asset's saved settings (batch exports apply each photo's
    /// own recipe).
    fn export_settings_for(&self, id: AssetId) -> Option<DevelopSettings> {
        if self.session.active_id() == Some(id) {
            Some(self.working.clone())
        } else {
            self.asset(id).map(|a| a.develop.clone())
        }
    }

    /// Prompt for a destination and kick off a full-res export of `ids` in
    /// `format`. A single image prompts for a save-as path; several prompt for a
    /// destination folder and land as `<stem>.jpg` (uniquified so nothing is
    /// overwritten). Returns whether a job was actually started (false if the
    /// user cancelled the picker or nothing resolved).
    fn start_export(&mut self, ctx: &egui::Context, ids: &[AssetId], format: ExportFormat) -> bool {
        let jobs = match ids {
            [] => return false,
            [only] => {
                let Some((src, settings, default_name)) = self.asset(*only).map(|a| {
                    (
                        a.path.clone(),
                        self.export_settings_for(*only).unwrap_or_default(),
                        export_filename(&a.filename, format),
                    )
                }) else {
                    return false;
                };
                let Some(dest) = platform::pick_save_file(&default_name) else {
                    return false; // cancelled
                };
                vec![ExportJob {
                    src,
                    settings,
                    dest,
                }]
            }
            many => {
                let Some(dir) = platform::pick_folder() else {
                    return false; // cancelled
                };
                let mut used = std::collections::HashSet::new();
                many.iter()
                    .filter_map(|&id| {
                        let a = self.asset(id)?;
                        let settings = self.export_settings_for(id)?;
                        let dest = unique_export_path(
                            &dir,
                            &export_filename(&a.filename, format),
                            &mut used,
                        );
                        Some(ExportJob {
                            src: a.path.clone(),
                            settings,
                            dest,
                        })
                    })
                    .collect()
            }
        };
        if jobs.is_empty() {
            return false;
        }
        self.status = format!("exporting {} image(s)…", jobs.len());
        self.exporter.start(ctx, jobs, format);
        true
    }

    fn open_settings_overlay(&mut self) {
        self.settings_overlay = Some(SettingsOverlay::from_state(&self.keymap, &self.settings));
    }

    /// Passive, non-modal "update available" notice (#181's acceptance
    /// criterion: never a modal on launch). Shown top-right whenever the last
    /// finished check found a newer release that hasn't been dismissed —
    /// whether that check was the silent startup auto-check or a manual one,
    /// so a manual "Check now" that finds an update also gets the same
    /// link-out affordance instead of only living in the Updates tab.
    fn update_toast_ui(&mut self, ctx: &egui::Context) {
        let Some(UpdateCheckOutcome::Available { version, release }) = &self.last_update_check
        else {
            return;
        };
        if settings::is_dismissed(version, self.update_state.skipped_version.as_deref()) {
            return;
        }
        let version = *version;
        let html_url = release.html_url.clone();

        let mut open_release_page = false;
        let mut dismiss = false;
        egui::Area::new(egui::Id::new("update_toast"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(280.0);
                    ui.horizontal(|ui| {
                        ui.label(format!("Update available: v{version}"));
                        if ui.small_button("✕").on_hover_text("Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                    if ui.button("View release on GitHub").clicked() {
                        open_release_page = true;
                    }
                });
            });

        if open_release_page {
            if let Err(e) = platform::open_url(&html_url) {
                self.status = format!("Couldn't open release page: {e}");
            }
        }
        if dismiss {
            self.dismiss_update(&version);
        }
    }

    fn settings_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(mut overlay) = self.settings_overlay.clone() else {
            return;
        };

        let mut keep_open = true;
        let mut apply = false;
        let mut done = false;
        let mut cancel = false;
        let mut reset = false;
        let mut toggle_debug: Option<bool> = None;
        let mut check_for_updates = false;
        // The release to install, set by the Updates tab's "Install update"
        // button. Acted on after the Settings window closure so it isn't
        // borrowing `self.last_update_check` immutably at the same time.
        let mut install_update: Option<rpe_update::Release> = None;
        let binding_width = (overlay.max_binding_chars() as f32 * 8.0).max(150.0);

        egui::Window::new("Settings")
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(860.0, 560.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(overlay.tab == SettingsTab::Keybindings, "Keybindings")
                        .clicked()
                    {
                        overlay.tab = SettingsTab::Keybindings;
                    }
                    if ui
                        .selectable_label(overlay.tab == SettingsTab::Updates, "Updates")
                        .clicked()
                    {
                        overlay.tab = SettingsTab::Updates;
                    }
                    if ui
                        .selectable_label(overlay.tab == SettingsTab::Developer, "Developer")
                        .clicked()
                    {
                        overlay.tab = SettingsTab::Developer;
                    }
                });
                ui.separator();

                match overlay.tab {
                    SettingsTab::Keybindings => {
                        let scroll_height = (ui.available_height() - 78.0).max(180.0);
                        egui::ScrollArea::vertical()
                            .max_height(scroll_height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for context in overlay.contexts() {
                                    ui.add_space(4.0);
                                    ui.heading(context);
                                    ui.separator();
                                    egui::Grid::new(format!("settings_keybindings_{context}"))
                                        .num_columns(5)
                                        .striped(true)
                                        .spacing([14.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.strong("Action");
                                            ui.strong("Binding");
                                            ui.strong("Alternate");
                                            ui.strong("Default");
                                            ui.strong("Id");
                                            ui.end_row();

                                            let mut i = 0;
                                            while i < overlay.rows.len() {
                                                if overlay.rows[i].context != context
                                                    || overlay.rows[i].is_alternate
                                                {
                                                    i += 1;
                                                    continue;
                                                }

                                                let alt_idx = overlay
                                                    .rows
                                                    .iter()
                                                    .enumerate()
                                                    .skip(i + 1)
                                                    .find_map(|(idx, row)| {
                                                        (row.context == context
                                                            && row.action == overlay.rows[i].action
                                                            && row.is_alternate)
                                                            .then_some(idx)
                                                    });

                                                if let Some(alt_idx) = alt_idx {
                                                    let (left, right) =
                                                        overlay.rows.split_at_mut(alt_idx);
                                                    let primary = &mut left[i];
                                                    let alternate = &mut right[0];
                                                    ui.label(&primary.action);
                                                    settings_binding_cell(
                                                        ui,
                                                        primary,
                                                        binding_width,
                                                    );
                                                    settings_binding_cell(
                                                        ui,
                                                        alternate,
                                                        binding_width,
                                                    );
                                                    ui.monospace(&primary.default_chord);
                                                    ui.monospace(&primary.id);
                                                    ui.end_row();
                                                } else {
                                                    let row = &mut overlay.rows[i];
                                                    ui.label(&row.action);
                                                    settings_binding_cell(ui, row, binding_width);
                                                    ui.label("");
                                                    ui.monospace(&row.default_chord);
                                                    ui.monospace(&row.id);
                                                    ui.end_row();
                                                }

                                                i += 1;
                                            }
                                        });
                                }
                            });
                    }
                    SettingsTab::Updates => {
                        ui.checkbox(
                            &mut overlay.auto_check_updates,
                            "Automatically check for updates",
                        );
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.checkbox(
                            &mut overlay.clip_overlay_flash,
                            "Flash Develop clipping overlay",
                        )
                        .on_hover_text(
                            "Pulses the highlight/shadow clipping warning instead of a static tint.",
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label("Channel:");
                            // Read-only: only one channel exists today, so a
                            // working switcher has nothing to switch between.
                            // Revisit once a second channel (e.g. nightly, #185)
                            // actually ships.
                            ui.add_enabled_ui(false, |ui| {
                                egui::ComboBox::new("settings_update_channel", "")
                                    .selected_text(overlay.channel.label())
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut overlay.channel,
                                            settings::Channel::Stable,
                                            settings::Channel::Stable.label(),
                                        );
                                    });
                            });
                        });
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !self.update_checker.is_busy(),
                                    egui::Button::new("Check now"),
                                )
                                .clicked()
                            {
                                check_for_updates = true;
                            }
                            if self.update_checker.is_busy() {
                                ui.spinner();
                                ui.label("Checking…");
                            }
                        });
                        match self.update_state.last_check.as_deref() {
                            Some(when) => ui.label(format!("Last checked: {when}")),
                            None => ui.label("Last checked: never"),
                        };
                        if let Some(outcome) = &self.last_update_check {
                            ui.add_space(4.0);
                            match outcome {
                                UpdateCheckOutcome::UpToDate => {
                                    ui.label("RawPhotoEditor is up to date.");
                                }
                                UpdateCheckOutcome::Available { version, release } => {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_GREEN,
                                        format!("Update available: v{version}"),
                                    );
                                    if let Some(summary) = &self.last_update_notes_summary {
                                        ui.label(summary);
                                    }
                                    ui.horizontal(|ui| {
                                        // One-click install is implemented on
                                        // Windows (#183) and macOS (#184). On
                                        // other platforms we still offer the
                                        // manual path via the release page, so
                                        // the button is present but disabled
                                        // with a reason.
                                        let can_install =
                                            update_install::install_supported()
                                                && !self.update_installer.is_busy();
                                        let install_btn = ui.add_enabled(
                                            can_install,
                                            egui::Button::new("Install update"),
                                        );
                                        let install_btn = if update_install::install_supported() {
                                            install_btn.on_hover_text(
                                                "Download, verify, and install the update, then restart",
                                            )
                                        } else {
                                            install_btn.on_disabled_hover_text(
                                                "One-click install isn't available on this \
                                                 platform yet — use the release page",
                                            )
                                        };
                                        if install_btn.clicked() {
                                            install_update = Some(release.clone());
                                        }
                                        if ui.button("View release page").clicked() {
                                            if let Err(e) = platform::open_url(&release.html_url) {
                                                overlay.error = Some(e);
                                            }
                                        }
                                    });
                                    self.update_installer.render_status(ui);
                                }
                                UpdateCheckOutcome::Failed(e) => {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        format!("Check failed: {e}"),
                                    );
                                }
                            }
                        }
                    }
                    SettingsTab::Developer => {
                        let mut show_debug = self.debug_overlay;
                        if ui.checkbox(&mut show_debug, "Show debug overlay").changed() {
                            toggle_debug = Some(show_debug);
                        }
                    }
                }

                if let Some(error) = &overlay.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                } else if let Some(message) = &overlay.message {
                    ui.label(message);
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if overlay.tab == SettingsTab::Keybindings
                        && ui.button("Reset Defaults").clicked()
                    {
                        reset = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                        if ui.button("Done").clicked() {
                            done = true;
                        }
                        if ui.button("Apply").clicked() {
                            apply = true;
                        }
                    });
                });
            });

        if let Some(show) = toggle_debug {
            self.debug_overlay = show;
        }
        if check_for_updates {
            self.start_update_check(ctx, false);
        }
        if let Some(release) = install_update {
            self.start_update_install(ctx, release);
        }

        let mut close_overlay = false;
        if reset {
            overlay.confirm = Some(SettingsConfirm::ResetDefaults);
        } else if apply || done {
            if self.apply_settings_overlay(&mut overlay) {
                overlay.mark_saved();
                if done {
                    close_overlay = true;
                }
            }
        } else if cancel || !keep_open {
            if overlay.is_dirty() {
                overlay.confirm = Some(SettingsConfirm::DiscardChanges);
            } else {
                close_overlay = true;
            }
        }

        if let Some(confirm) = overlay.confirm {
            let (title, message, action) = match confirm {
                SettingsConfirm::ResetDefaults => (
                    "Reset keybindings?",
                    "Restore every binding in the editor to its default value? Choose Apply or Done afterwards to save.",
                    "Reset Defaults",
                ),
                SettingsConfirm::DiscardChanges => (
                    "Discard changes?",
                    "Close Settings and discard unapplied keybinding changes?",
                    "Discard",
                ),
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(message);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Keep Editing").clicked() {
                            overlay.confirm = None;
                        }
                        if ui.button(action).clicked() {
                            match confirm {
                                SettingsConfirm::ResetDefaults => {
                                    overlay.reset_defaults();
                                    overlay.confirm = None;
                                }
                                SettingsConfirm::DiscardChanges => {
                                    close_overlay = true;
                                }
                            }
                        }
                    });
                });
        }

        if close_overlay {
            self.settings_overlay = None;
        } else {
            self.settings_overlay = Some(overlay);
        }
    }

    /// Runs the deep integrity check (on-demand — not the quick check that
    /// already ran at open) and opens the results as a modal.
    fn open_integrity_overlay(&mut self) {
        let report = match self.session.catalog.check_deep() {
            Ok(report) => report,
            Err(e) => {
                self.status = format!("integrity check failed: {e}");
                return;
            }
        };
        self.integrity_overlay = Some(report);
    }

    fn integrity_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(report) = &self.integrity_overlay else {
            return;
        };

        let mut keep_open = true;
        egui::Window::new("Catalog Integrity")
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(640.0, 420.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                if report.is_clean() {
                    ui.label("No integrity issues found.");
                } else {
                    ui.label(format!("{} finding(s):", report.findings.len()));
                    ui.separator();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for f in &report.findings {
                            let color = match f.severity {
                                Severity::Error => egui::Color32::LIGHT_RED,
                                Severity::Warning => egui::Color32::YELLOW,
                            };
                            let text = match f.asset_id {
                                Some(id) => format!("asset {id}: {}", f.message),
                                None => f.message.clone(),
                            };
                            ui.colored_label(color, text);
                        }
                    });
                }
            });

        if !keep_open {
            self.integrity_overlay = None;
        }
    }

    /// Opens "Manage tags…" (#300), seeded with the catalog's current tags.
    fn open_manage_tags_overlay(&mut self) {
        self.manage_tags_overlay = Some(ManageTagsOverlay::from_catalog(&self.session.catalog));
    }

    /// "Manage tags" window (#300): every catalog tag with its asset count,
    /// with inline rename and confirmed delete. Mirrors `delete_overlay_ui`'s
    /// confirm-before-destroy pattern since deleting a tag here is
    /// catalog-wide, not scoped to a selection.
    fn manage_tags_overlay_ui(&mut self, ctx: &egui::Context) {
        if self.manage_tags_overlay.is_none() {
            return;
        }

        let mut keep_open = true;
        let mut rename_commit: Option<(String, String)> = None;
        let mut rename_cancel = false;
        let mut delete_request: Option<String> = None;
        egui::Window::new("Manage tags")
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(420.0, 360.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                let overlay = self.manage_tags_overlay.as_mut().unwrap();
                if let Some(err) = &overlay.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, err);
                    ui.add_space(4.0);
                }
                if overlay.rows.is_empty() {
                    ui.weak("No tags yet.");
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (name, count) in overlay.rows.clone() {
                        ui.horizontal(|ui| {
                            let is_renaming = overlay
                                .renaming
                                .as_ref()
                                .is_some_and(|(old, _)| old == &name);
                            if is_renaming {
                                let (_, text) = overlay.renaming.as_mut().unwrap();
                                let resp = ui.text_edit_singleline(text);
                                if resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    rename_commit = Some((name.clone(), text.clone()));
                                }
                                if ui.small_button("Save").clicked() {
                                    rename_commit = Some((name.clone(), text.clone()));
                                }
                                if ui.small_button("Cancel").clicked() {
                                    rename_cancel = true;
                                }
                            } else {
                                ui.label(format!(
                                    "{name} ({count} photo{})",
                                    if count == 1 { "" } else { "s" }
                                ));
                                if ui.small_button("Rename").clicked() {
                                    overlay.renaming = Some((name.clone(), name.clone()));
                                }
                                if ui.small_button("Delete").clicked() {
                                    delete_request = Some(name.clone());
                                }
                            }
                        });
                    }
                });
            });

        if rename_cancel {
            if let Some(overlay) = &mut self.manage_tags_overlay {
                overlay.renaming = None;
                overlay.error = None;
            }
        }
        if let Some((old, new)) = rename_commit {
            match self.rename_tag_globally(&old, &new) {
                Ok(()) => {
                    if let Some(overlay) = &mut self.manage_tags_overlay {
                        overlay.rows = self.session.catalog.list_tags().unwrap_or_default();
                        overlay.renaming = None;
                        overlay.error = None;
                    }
                }
                Err(e) => {
                    if let Some(overlay) = &mut self.manage_tags_overlay {
                        overlay.error = Some(e);
                    }
                }
            }
        }
        if let Some(name) = delete_request {
            if let Some(overlay) = &mut self.manage_tags_overlay {
                overlay.confirm_delete = Some(name);
            }
        }

        let escape_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if escape_pressed
            && self
                .manage_tags_overlay
                .as_ref()
                .is_some_and(|o| o.renaming.is_some())
        {
            // Esc while a rename is in progress cancels just the rename, not
            // the whole window - otherwise it's a jarring, easily-triggered
            // way to lose the window entirely when the user only meant to
            // back out of the inline edit (the row's own Cancel button
            // implies that's the expected Esc scope).
            if let Some(overlay) = &mut self.manage_tags_overlay {
                overlay.renaming = None;
                overlay.error = None;
            }
            return;
        }

        // Esc or the window's close button dismisses (a pending delete
        // confirmation is its own nested modal, handled below).
        if !keep_open || escape_pressed {
            self.manage_tags_overlay = None;
            return;
        }

        self.manage_tags_delete_confirm_ui(ctx);
    }

    /// Nested confirmation for deleting a tag catalog-wide - separated from
    /// [`Self::manage_tags_overlay_ui`] so the destructive click always goes
    /// through an explicit second step, matching [`Self::delete_overlay_ui`].
    fn manage_tags_delete_confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(name) = self
            .manage_tags_overlay
            .as_ref()
            .and_then(|o| o.confirm_delete.clone())
        else {
            return;
        };

        let mut choice: Option<bool> = None;
        let mut keep_open = true;
        egui::Window::new("Delete tag")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Delete the tag \"{name}\" from every photo that has it?"
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
                        choice = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(false);
                    }
                });
            });

        if !keep_open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            choice = choice.or(Some(false));
        }

        if let Some(confirmed) = choice {
            if confirmed {
                if let Err(e) = self.delete_tag_globally(&name) {
                    if let Some(overlay) = &mut self.manage_tags_overlay {
                        overlay.error = Some(e);
                    }
                } else if let Some(overlay) = &mut self.manage_tags_overlay {
                    overlay.rows = self.session.catalog.list_tags().unwrap_or_default();
                    overlay.error = None;
                }
            }
            if let Some(overlay) = &mut self.manage_tags_overlay {
                overlay.confirm_delete = None;
            }
        }
    }

    /// Spawns a background check against the GitLab releases mirror feed for
    /// `self.settings.channel` (File > Check for Updates, the Updates tab's
    /// "Check now" button, or the throttled startup auto-check). A no-op
    /// while one is already running. `silent` marks a startup auto-check
    /// (#181): `pump_update_check` keeps a `Failed` outcome out of the status
    /// bar and Updates tab for these, since only manual checks should ever
    /// surface an error to the user.
    fn start_update_check(&mut self, ctx: &egui::Context, silent: bool) {
        if self.update_checker.is_busy() {
            // A manual click racing an in-flight silent auto-check must still
            // surface that check's outcome (including a failure) once it
            // lands — never silently drop the click's intent.
            if !silent {
                self.update_check_silent = false;
            }
            return;
        }
        self.update_check_silent = silent;
        if !silent {
            self.status = "Checking for updates…".into();
        }
        #[cfg(test)]
        let feed = self
            .update_feed_base_url
            .as_deref()
            .map(|base_url| {
                rpe_update::GitLabReleaseFeed::new(base_url, rpe_update::gitlab::DEFAULT_PROJECT_ID)
            })
            .unwrap_or_else(rpe_update::GitLabReleaseFeed::from_env);
        #[cfg(not(test))]
        let feed = rpe_update::GitLabReleaseFeed::from_env();
        self.update_checker
            .start(ctx, feed, rpe_update::Channel::Stable);
    }

    /// Runs once per launch, on the first frame: starts the throttled,
    /// silent startup auto-check (#181) if `auto_check_updates` is on and the
    /// last successful check was more than 24h ago (or never happened).
    fn maybe_start_auto_check(&mut self, ctx: &egui::Context) {
        if self.auto_check_started {
            return;
        }
        self.auto_check_started = true;
        if settings::should_auto_check(
            self.settings.auto_check_updates,
            self.update_state.last_check.as_deref(),
            chrono::Utc::now(),
        ) {
            self.start_update_check(ctx, true);
        }
    }

    /// Absorbs a finished update check (if any) into `last_update_check`,
    /// updates the status bar, and persists the result to `update_state.json`.
    /// A silent (auto-check) failure updates neither — only manual checks show
    /// errors, and a failed check shouldn't clobber the last successful
    /// timestamp used for throttling.
    fn pump_update_check(&mut self) {
        let Some(outcome) = self.update_checker.poll() else {
            return;
        };
        let silent = self.update_check_silent;
        if silent && matches!(outcome, UpdateCheckOutcome::Failed(_)) {
            return;
        }
        self.status = match &outcome {
            UpdateCheckOutcome::UpToDate => "RawPhotoEditor is up to date".to_string(),
            UpdateCheckOutcome::Available { version, .. } => {
                format!("Update available: v{version}")
            }
            UpdateCheckOutcome::Failed(e) => format!("Update check failed: {e}"),
        };
        // Only a successful check (up to date or a newer version found) counts
        // as a "last check" for the Updates tab; a failed check leaves the
        // previous successful timestamp in place rather than overwriting it
        // with a check that told us nothing.
        if !matches!(outcome, UpdateCheckOutcome::Failed(_)) {
            self.update_state.last_check = Some(chrono::Utc::now().to_rfc3339());
            let _ = self.update_state.save();
        }
        self.last_update_notes_summary = match &outcome {
            UpdateCheckOutcome::Available { release, .. } if !release.body.is_empty() => {
                Some(notes_summary(&release.body))
            }
            _ => None,
        };
        self.last_update_check = Some(outcome);
    }

    /// Spawns the one-click install download for `release` (the Updates tab's
    /// "Install update" button). Downloads the platform installer asset into a
    /// temp dir and verifies it; [`pump_update_install`] then hands off and
    /// exits. A no-op while a download is already running.
    ///
    /// [`pump_update_install`]: RpeApp::pump_update_install
    fn start_update_install(&mut self, ctx: &egui::Context, release: rpe_update::Release) {
        if self.update_installer.is_busy() {
            return;
        }
        // Same repo/owner and feed base-URL override the check uses, so the
        // manual two-MSI QA (a stub feed via RPE_UPDATE_FEED_BASE_URL) drives
        // the download from the same server it served the release from.
        let feed = rpe_update::GitHubReleaseFeed::from_env("asheptunov", "raw-photo-editor");
        let dest_dir = app_paths::data_dir().join("updates");
        if let Err(e) = std::fs::create_dir_all(&dest_dir) {
            self.status = format!("Update install failed: couldn't create download dir: {e}");
            return;
        }
        self.status = "Downloading update…".into();
        self.update_installer.start(ctx, feed, release, dest_dir);
    }

    /// Absorbs a finished install download: on success, flushes state and hands
    /// off to the OS installer, then requests the app to exit; on failure,
    /// reports the error and leaves the current install untouched.
    fn pump_update_install(&mut self, ctx: &egui::Context) {
        let Some(outcome) = self.update_installer.poll() else {
            return;
        };
        let path = match outcome {
            InstallOutcome::Verified(path) => path,
            InstallOutcome::Failed(e) => {
                self.status = format!("Update install failed: {e}");
                return;
            }
        };

        // Build the installer command before we start tearing down: if the
        // platform can't be handed off to, report it and keep the app open
        // rather than exiting with nothing launched.
        let command = match rpe_update::InstallCommand::for_current_platform(&path) {
            Ok(command) => command,
            Err(e) => {
                self.status = format!("Update install failed: {e}");
                return;
            }
        };

        // Clean exit before hand-off: flush settings/update-state to disk and
        // let the catalog's SQLite connection close (dropped on app exit,
        // checkpointing the WAL) so the installer never races an open handle
        // to the app's own files. Edits already commit to the catalog
        // synchronously as they're made, so there's nothing else to flush.
        let _ = self.persist_settings();
        let _ = self.update_state.save();

        if let Err(e) = command.spawn_detached() {
            // The installer never started, so the current install is intact —
            // surface the error and stay open instead of exiting into nothing.
            self.status = format!("Update install failed: {e}");
            return;
        }

        self.status = "Update installer launched — closing RawPhotoEditor…".into();
        logging::log_line(format!(
            "handed off to installer {}; exiting for update",
            path.display()
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Persists `version` as the dismissed/skipped version so the passive
    /// toast stops nagging about it (#181) — a later check that finds a newer
    /// version still notifies, per `settings::is_dismissed`.
    fn dismiss_update(&mut self, version: &rpe_update::Version) {
        self.update_state.skipped_version = Some(version.to_string());
        let _ = self.update_state.save();
    }

    /// Applies and saves every dirty part of the Settings overlay (keybinding
    /// edits, general settings). Mirrors keybindings' own save-error surfacing:
    /// a failure sets `overlay.error`, shown in red under the active tab.
    fn apply_settings_overlay(&mut self, overlay: &mut SettingsOverlay) -> bool {
        overlay.error = None;
        overlay.message = None;

        let keymap = match overlay.to_keymap() {
            Ok(keymap) => keymap,
            Err(e) => {
                overlay.error = Some(e);
                return false;
            }
        };

        let mut messages = Vec::new();

        #[cfg(test)]
        let save_keymap = self.keymap_path.as_deref().map_or_else(
            || keymap.save(),
            |path| keymap.save_to_path(path).map(|()| path.to_path_buf()),
        );
        #[cfg(not(test))]
        let save_keymap = keymap.save();

        match save_keymap {
            Ok(path) => {
                self.keymap = keymap;
                messages.push(format!("Saved keybindings to {}", path.display()));
            }
            Err(e) => {
                overlay.error = Some(e);
                return false;
            }
        }

        if overlay.auto_check_updates != self.settings.auto_check_updates
            || overlay.clip_overlay_flash != self.settings.clip_overlay_flash
        {
            let mut settings = self.settings.clone();
            settings.auto_check_updates = overlay.auto_check_updates;
            settings.clip_overlay_flash = overlay.clip_overlay_flash;
            let previous = std::mem::replace(&mut self.settings, settings);
            match self.persist_settings() {
                Ok(path) => {
                    messages.push(format!("Saved settings to {}", path.display()));
                }
                Err(e) => {
                    self.settings = previous;
                    overlay.error = Some(e);
                    return false;
                }
            }
        }

        let message = messages.join("; ");
        self.status = message.clone();
        overlay.message = Some(message);
        true
    }
    /// Writes the app's settings to its construction-time destination.
    fn persist_settings(&self) -> Result<PathBuf, String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or_else(|| "No config directory is available".to_string())?;
        self.settings.save_to(path)
    }

    /// Renders `id`'s tags as removable chips plus an add field with
    /// autocomplete, shared by the Develop sidebar and the Library metadata
    /// panel (#299) so the two placements can't drift out of sync. Adds/
    /// removes apply to the whole multi-selection via
    /// [`Self::add_tag_to_targets`]/[`Self::remove_tag_from_targets`], which
    /// both target [`Self::cull_targets`] rather than `id` directly -
    /// `id` **must** be the active photo, or the displayed chips and the
    /// photos actually mutated by Add/Remove would silently disagree.
    fn tag_editor(&mut self, ui: &mut egui::Ui, id: AssetId) {
        debug_assert_eq!(
            Some(id),
            self.session.active_id(),
            "tag_editor's chips must reflect the same photo cull_targets() mutates"
        );
        // Unsubmitted text belongs to whichever photo it was typed for -
        // switching photos (Develop nav, a different Library selection) must
        // not carry it over and silently tag the wrong photo.
        if self.tag_input_owner != Some(id) {
            self.tag_input.clear();
            self.tag_input_owner = Some(id);
            self.tag_suggestion_index = None;
        }

        ui.label(egui::RichText::new("Tags").strong());

        let tags = self
            .asset(id)
            .map(|a| a.cull.tags.clone())
            .unwrap_or_default();
        let mut to_remove = None;
        ui.horizontal_wrapped(|ui| {
            for tag in &tags {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.label(tag);
                    // Plain ASCII, not "✕" - the default egui font has no
                    // glyph for it and renders a blank box (matches the
                    // proven-working "x" idiom in settings_binding_cell).
                    if ui.small_button("x").on_hover_text("Remove tag").clicked() {
                        to_remove = Some(tag.clone());
                    }
                });
            }
        });
        if let Some(tag) = to_remove {
            self.remove_tag_from_targets(&tag);
        }

        // Autocomplete candidates: existing tags matching the typed text
        // (case-insensitive substring), excluding ones `id` already has.
        // Computed up front so both the text field (arrow-key highlight,
        // Enter) and the suggestion row below share one list and one
        // highlighted index.
        let needle = self.tag_input.trim().to_ascii_lowercase();
        let suggestions: Vec<String> = if needle.is_empty() {
            Vec::new()
        } else {
            self.distinct_tags()
                .into_iter()
                .filter(|t| {
                    t.to_ascii_lowercase().contains(&needle)
                        && !tags.iter().any(|owned| owned.eq_ignore_ascii_case(t))
                })
                .take(8)
                .collect()
        };
        if self
            .tag_suggestion_index
            .is_some_and(|i| i >= suggestions.len())
        {
            self.tag_suggestion_index = None;
        }

        ui.horizontal(|ui| {
            // A fixed literal is safe only because Library and Develop are
            // rendered by mutually-exclusive top-level branches, so this
            // function's two call sites never both run in the same frame -
            // if that ever changes, this needs to become per-module/per-asset
            // scoped or the two TextEdits will collide on one Id.
            let field_id = egui::Id::new("tag_add_field");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.tag_input)
                    .id(field_id)
                    .hint_text("Add tag…")
                    .desired_width(160.0),
            );
            if std::mem::take(&mut self.want_focus_tag_field) {
                resp.request_focus();
            }
            if resp.changed() {
                self.tag_suggestion_index = None;
            }
            // `TextEdit` claims Up/Down itself (single-line cursor move, a
            // no-op here) before egui's own focus-navigation ever sees them,
            // so reaching the suggestion list needs its own highlight index
            // rather than relying on real keyboard focus moving there. This
            // is in addition to Tab/Shift+Tab, which DO reach the suggestion
            // buttons via egui's normal focus order.
            if resp.has_focus() && !suggestions.is_empty() {
                if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.tag_suggestion_index = Some(match self.tag_suggestion_index {
                        Some(i) if i + 1 < suggestions.len() => i + 1,
                        _ => 0,
                    });
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.tag_suggestion_index = Some(match self.tag_suggestion_index {
                        Some(0) | None => suggestions.len() - 1,
                        Some(i) => i - 1,
                    });
                }
            }
            let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let add_clicked = ui.button("Add").clicked();
            if submitted {
                if let Some(i) = self.tag_suggestion_index {
                    let s = suggestions[i].clone();
                    self.tag_input.clear();
                    self.tag_suggestion_index = None;
                    self.add_tag_to_targets(&s);
                } else {
                    let raw = std::mem::take(&mut self.tag_input);
                    self.add_tag_to_targets(&raw);
                }
            } else if add_clicked {
                let raw = std::mem::take(&mut self.tag_input);
                self.tag_suggestion_index = None;
                self.add_tag_to_targets(&raw);
            }
        });

        // Suggestion row: each is also a plain click target, and the
        // arrow-highlighted one (if any) is drawn selected.
        if !suggestions.is_empty() {
            let mut picked = None;
            ui.horizontal_wrapped(|ui| {
                for (i, s) in suggestions.iter().enumerate() {
                    let highlighted = self.tag_suggestion_index == Some(i);
                    if ui.selectable_label(highlighted, s).clicked() {
                        picked = Some(s.clone());
                    }
                }
            });
            if let Some(s) = picked {
                self.tag_input.clear();
                self.tag_suggestion_index = None;
                self.add_tag_to_targets(&s);
            }
        }
    }

    /// Apply one explicitly scoped preset as a single durable, undoable edit.
    fn apply_develop_preset(&mut self, preset: &DevelopPreset) {
        let previous = self.working.clone();
        preset.payload.apply_to(&mut self.working);
        if self.working == previous {
            self.status = format!("{} already matches this photo.", preset.name);
            return;
        }
        self.stage_working(DevelopAction::ApplyPreset);
        self.commit_edit();
        self.sync_crop_edit();
        self.sync_mask_edit();
        if self.history.settled == self.working {
            self.status = format!("Applied preset “{}”.", preset.name);
        }
    }

    fn save_current_preset(&mut self) {
        match self
            .presets
            .save_current(&self.preset_name_input, &self.working)
        {
            Ok(name) => {
                self.preset_name_input.clear();
                self.status = format!("Saved user preset “{name}”.");
            }
            Err(error) => {
                self.status = format!("Couldn't save Develop preset: {error}.");
            }
        }
    }

    fn rename_user_preset(&mut self, index: usize) {
        match self.presets.rename(index, &self.preset_rename_input) {
            Ok(name) => {
                self.preset_rename_index = None;
                self.preset_rename_input.clear();
                self.status = format!("Renamed user preset to “{name}”.");
            }
            Err(error) => {
                self.status = format!("Couldn't rename Develop preset: {error}.");
            }
        }
    }

    fn delete_user_preset(&mut self, index: usize) {
        match self.presets.delete(index) {
            Ok(name) => {
                self.preset_rename_index = None;
                self.preset_rename_input.clear();
                self.status = format!("Deleted user preset “{name}”.");
            }
            Err(error) => {
                self.status = format!("Couldn't delete Develop preset: {error}.");
            }
        }
    }

    /// Preset apply/save/rename/delete UI. Built-ins are immutable and expose
    /// their source/license in hover text; user presets share the same apply
    /// menu and get inline lifecycle actions.
    fn preset_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Presets").strong());

        let built_ins = self.presets.built_ins().to_vec();
        let users = self.presets.users().to_vec();
        let mut chosen = None;
        egui::ComboBox::from_id_salt("develop_preset_apply")
            .selected_text("Apply preset…")
            .show_ui(ui, |ui| {
                ui.label(egui::RichText::new("Built-in").strong());
                for preset in &built_ins {
                    let provenance = &preset.provenance;
                    if ui
                        .selectable_label(false, &preset.name)
                        .on_hover_text(format!(
                            "{} · {} · {}",
                            provenance.author,
                            provenance.source.as_deref().unwrap_or("No source"),
                            provenance.license
                        ))
                        .clicked()
                    {
                        chosen = Some(preset.clone());
                    }
                }
                if !users.is_empty() {
                    ui.separator();
                    ui.label(egui::RichText::new("User").strong());
                    for preset in &users {
                        if ui.selectable_label(false, &preset.name).clicked() {
                            chosen = Some(preset.clone());
                        }
                    }
                }
            });
        if let Some(preset) = chosen {
            self.apply_develop_preset(&preset);
        }

        let mut save = false;
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.preset_name_input)
                    .hint_text("Preset name")
                    .desired_width(130.0),
            );
            save = ui.button("Save current").clicked()
                || (response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)));
        });
        if save {
            self.save_current_preset();
        }

        if !users.is_empty() {
            egui::CollapsingHeader::new("Manage user presets")
                .id_salt("manage_user_presets")
                .show(ui, |ui| {
                    let mut rename = None;
                    let mut delete = None;
                    for (index, preset) in users.iter().enumerate() {
                        if self.preset_rename_index == Some(index) {
                            ui.horizontal(|ui| {
                                let response = ui.add(
                                    egui::TextEdit::singleline(&mut self.preset_rename_input)
                                        .desired_width(120.0),
                                );
                                if ui.button("Save").clicked()
                                    || (response.lost_focus()
                                        && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                                {
                                    rename = Some(index);
                                }
                                if ui.button("Cancel").clicked() {
                                    self.preset_rename_index = None;
                                    self.preset_rename_input.clear();
                                }
                            });
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(&preset.name);
                                if ui.small_button("Rename").clicked() {
                                    self.preset_rename_index = Some(index);
                                    self.preset_rename_input = preset.name.clone();
                                }
                                if ui.small_button("Delete").clicked() {
                                    delete = Some(index);
                                }
                            });
                        }
                    }
                    if let Some(index) = rename {
                        self.rename_user_preset(index);
                    }
                    if let Some(index) = delete {
                        self.delete_user_preset(index);
                    }
                });
        }
    }

    fn develop_controls(&mut self, ui: &mut egui::Ui, id: AssetId) {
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
                    .selectable_label(self.develop_tool_mode == mode, label)
                    .clicked()
                {
                    self.set_develop_tool_mode(mode);
                }
            }
        });
        ui.small("Edits live-render immediately and save when each action settles.");

        if self.develop_tool_mode == DevelopToolMode::Versions {
            self.versions_controls(ui);
            return;
        }

        ui.separator();
        let comparison_enabled = self.develop_tool_mode == DevelopToolMode::Edit;
        ui.add_enabled_ui(comparison_enabled, |ui| {
            ui.label(egui::RichText::new("Compare").strong());
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.before_after.shell == ComparisonShell::Single, "Single")
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Single);
                }
                if ui
                    .selectable_label(self.before_after.shell == ComparisonShell::Wipe, "Wipe")
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Wipe);
                }
                if ui
                    .selectable_label(self.before_after.shell == ComparisonShell::Split, "Split")
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Split);
                }
            });
            if self.before_after.shell == ComparisonShell::Single {
                let label = if self.before_after.toggled_before {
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
            } else if self.before_after.toggled_before {
                self.before_after.toggled_before = false;
            }
            if self.before_after.shell == ComparisonShell::Wipe {
                ui.add(egui::Slider::new(&mut self.before_after.wipe, 0.0..=1.0).show_value(false));
            }
        });

        // --- Crop workspace ---
        if self.develop_tool_mode == DevelopToolMode::Crop {
            ui.horizontal(|ui| {
                ui.label("Crop");
                if self.crop_edit.is_some() {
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
            if let Some((ratio, locked)) = self.crop_edit.as_ref().map(|e| (e.ratio, e.locked)) {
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

        if self.develop_tool_mode != DevelopToolMode::Edit {
            if self.develop_tool_mode == DevelopToolMode::Mask {
                self.masking_controls(ui);
            }
            return;
        }

        ui.separator();
        self.preset_controls(ui);

        // --- Histogram (of the live render, so it reflects every edit) ---
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Histogram");
            ui.selectable_value(&mut self.hist_view, HistogramView::Luma, "Luma");
            ui.selectable_value(&mut self.hist_view, HistogramView::Rgb, "RGB");
        });
        // Keyed on the active Develop version too, so the histogram never
        // shows a stale read from the previously-active version (#276).
        let version = self.working_version.unwrap_or(-1);
        let hist = self
            .asset(id)
            .and_then(|a| self.preview.histogram(id, version, &a.path));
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
            if let Some(end) = draw_histogram(ui, hist, self.hist_view, summary) {
                match end {
                    ClipEnd::High => self.clip_sticky_high = !self.clip_sticky_high,
                    ClipEnd::Low => self.clip_sticky_low = !self.clip_sticky_low,
                }
            }
        } else {
            // No render yet — keep the layout stable with an empty frame.
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 4.0, egui::Color32::from_gray(20));
        }

        // Holding Shift slows every slider for fine adjustment; double-clicking
        // a slider resets it to its default.
        let fine = ui.input(|i| {
            self.keymap
                .gesture_active(MouseGesture::FineAdjust, i.modifiers)
        });

        // Make slider rails fill the (resizable) pane, leaving room for the value
        // box and label that egui lays out to their right.
        ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE).max(80.0);

        // --- Profile (the base look everything else sits on) ---
        let profile_label = |p: Profile| match p {
            Profile::Camera => "Camera default",
            Profile::Monochrome => "Monochrome (B&W)",
            Profile::Linear => "Linear (none)",
        };
        let before = self.working.profile;
        let working = &mut self.working;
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
        if self.working.profile != before {
            self.stage_working(DevelopAction::Auto);
        }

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
        let (mut is_custom, mut temp, mut tint) = match self.working.white_balance {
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
            self.working.white_balance = if is_custom {
                WhiteBalance::Custom {
                    temperature: temp,
                    tint,
                }
            } else {
                WhiteBalance::AsShot
            };
            self.stage_working(DevelopAction::Auto);
        }

        // --- Tone / color sliders ---
        // Defaults drive double-click-to-reset; every adjustment defaults to 0.
        let d = DevelopSettings::default();
        let w = &mut self.working;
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
        // every frame this panel runs - stored in `clip_alt_high`/`clip_alt_low`
        // (not resolved into final visibility here) because this panel is
        // skipped entirely in Develop fullscreen mode (no sidebar), while the
        // hold hotkey and sticky toggle must still work there; the final
        // `resolve_clip_visibility` call happens unconditionally in
        // `develop_view` instead, reading these as inputs.
        let clip_gesture = ui.input(|i| {
            self.keymap
                .gesture_active(MouseGesture::ClippingPreview, i.modifiers)
        });
        let exposure_dragging = clip_gesture && exposure_resp.is_pointer_button_down_on();
        self.clip_alt_high =
            (clip_gesture && whites_resp.is_pointer_button_down_on()) || exposure_dragging;
        self.clip_alt_low =
            (clip_gesture && blacks_resp.is_pointer_button_down_on()) || exposure_dragging;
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
        edited |= color_grading_controls(ui, &mut w.color_grade, &mut self.grade_band, fine);

        // --- Detail (sharpening) ---
        // Lightroom's Detail panel, with its raw-file defaults pre-applied
        // (capture sharpening). Holding the mask-preview modifier (Alt) while
        // dragging Masking swaps the preview for the edge-mask overlay:
        // white = sharpened, black = suppressed.
        ui.separator();
        ui.label("Detail");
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
            self.keymap
                .gesture_active(MouseGesture::SharpenMaskPreview, i.modifiers)
        });
        self.sharpen_mask_view = mask_gesture && masking_resp.is_pointer_button_down_on();

        edited |= slider(ui, "Color", &mut w.color_nr, 0.0..=100.0, d.color_nr, fine);
        edited |= slider(
            ui,
            "Luminance",
            &mut w.luma_nr,
            0.0..=100.0,
            d.luma_nr,
            fine,
        );

        if edited {
            self.stage_working(DevelopAction::Auto);
        }

        ui.separator();
        if ui.button("Reset develop").clicked() {
            self.working = DevelopSettings::default();
            self.stage_working(DevelopAction::Reset);
            self.commit_edit();
            self.sync_crop_edit();
            self.sync_mask_edit();
        }
    }

    /// The version picker (Primary + alternatives, #276) followed by the
    /// active version's durable History or named Snapshots.
    fn versions_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        self.version_picker_controls(ui);

        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.versions_view == VersionsView::History, "History")
                .clicked()
            {
                self.versions_view = VersionsView::History;
            }
            if ui
                .selectable_label(self.versions_view == VersionsView::Snapshots, "Snapshots")
                .clicked()
            {
                self.versions_view = VersionsView::Snapshots;
            }
        });

        match self.versions_view {
            VersionsView::History => self.history_versions_controls(ui),
            VersionsView::Snapshots => self.snapshot_versions_controls(ui),
        }
    }

    /// Draw the Primary + alternatives list: name, a Primary/alternative role
    /// indicator kept separate from the (editable) name, which one is active,
    /// and Create/Rename/Delete actions (#276). Selecting a non-active row,
    /// creating, or deleting all resolve Crop/Mask and re-sync the same way a
    /// photo switch does — see [`Self::select_version`]/[`Self::
    /// create_version`]/[`Self::delete_version`].
    fn version_picker_controls(&mut self, ui: &mut egui::Ui) {
        // Only the small per-row bits the loop actually needs are cloned —
        // not the full `Vec<DevelopVersion>` (each carrying a complete
        // `DevelopSettings` payload), which a plain `.clone()` here would
        // copy every frame the Versions panel is open for no reason: nothing
        // in the loop body reads `version.develop`. `active_name` is
        // collected from the same single pass instead of a separate `.find`
        // scan over the list beforehand.
        let mut active_name = None;
        let rows: Vec<(DevelopVersionId, String, bool)> = self
            .develop_versions
            .iter()
            .map(|v| {
                if Some(v.id) == self.working_version {
                    active_name = Some(v.name.clone());
                }
                (v.id, v.name.clone(), v.is_primary)
            })
            .collect();
        ui.heading(active_name.as_deref().unwrap_or("Develop version"));

        let mut select = None;
        let mut delete = None;
        let mut begin_rename = None;
        let mut save_rename = None;
        let mut cancel_rename = None;
        for (version_id, name, is_primary) in &rows {
            let version_id = *version_id;
            let is_primary = *is_primary;
            let is_active = self.working_version == Some(version_id);
            let role = if is_primary { "Primary" } else { "Alternative" };
            ui.horizontal(|ui| {
                if self.version_rename_id == Some(version_id) {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.version_rename_input)
                            .id(egui::Id::new(("version-rename", version_id))),
                    );
                    if ui.button("Save").clicked() {
                        save_rename = Some(version_id);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_rename = Some(());
                    }
                } else {
                    if ui
                        .selectable_label(is_active, name)
                        .on_hover_text("Select this Develop version")
                        .clicked()
                        && !is_active
                    {
                        select = Some(version_id);
                    }
                    // The role indicator is a separate label from the
                    // (editable) name — renaming an alternative never makes
                    // it look Primary, and vice versa.
                    ui.small(role);
                    if is_active {
                        ui.small("Active");
                    }
                    if ui.button(format!("Rename  ({name})")).clicked() {
                        begin_rename = Some((version_id, name.clone()));
                    }
                    let delete_enabled = !is_primary;
                    if ui
                        .add_enabled(
                            delete_enabled,
                            egui::Button::new(format!("Delete  ({name})")),
                        )
                        .on_hover_text(if delete_enabled {
                            "Delete this Develop version"
                        } else {
                            "The Primary Develop version can't be deleted"
                        })
                        .clicked()
                    {
                        delete = Some(version_id);
                    }
                }
            });
        }

        if ui.button("Create version").clicked() {
            self.create_version();
        }
        ui.small(format!("{} version(s) total", rows.len()));

        if let Some(version_id) = select {
            self.select_version(version_id);
        }
        if let Some((version_id, name)) = begin_rename {
            self.begin_rename_version(version_id, &name);
        }
        if let Some(version_id) = save_rename {
            self.rename_version(version_id);
        }
        if cancel_rename.is_some() {
            self.version_rename_id = None;
            self.version_rename_input.clear();
        }
        if let Some(version_id) = delete {
            self.delete_version(version_id);
        }
    }

    fn snapshot_create_controls(&mut self, ui: &mut egui::Ui, source: SnapshotSource) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.snapshot_name_input)
                    .hint_text("Snapshot name"),
            );
            if ui.button("Create snapshot").clicked() {
                self.create_develop_snapshot(source);
            }
        });
    }

    fn history_versions_controls(&mut self, ui: &mut egui::Ui) {
        self.snapshot_create_controls(ui, SnapshotSource::Current);
        let create_selected =
            self.selected_history.is_some() && ui.button("Create from selected History").clicked();

        let mut restore = None;
        let history = self.develop_history.clone();
        for (index, entry) in history.iter().enumerate() {
            let timestamp = chrono::DateTime::parse_from_rfc3339(&entry.created_at)
                .map(|value| {
                    value
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_else(|_| entry.created_at.clone());
            let current = index == 0;
            let label = if current {
                format!("{}  ·  {timestamp}  ·  Current", entry.label)
            } else {
                format!("{}  ·  {timestamp}", entry.label)
            };
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.selected_history == Some(entry.id), &label)
                    .on_hover_text("Select this History state")
                    .clicked()
                {
                    self.selected_history = Some(entry.id);
                }
                if ui
                    .button(format!("Restore  ({label})"))
                    .on_hover_text("Restore this complete Develop state")
                    .clicked()
                {
                    restore = Some(entry.id);
                }
            });
        }

        if history.is_empty() {
            ui.small("No History is available for this Develop version.");
        }
        if let Some(history_id) = self.pending_restore {
            if ui.button("Retry restore").clicked() {
                restore = Some(history_id);
            }
        }
        if create_selected {
            if let Some(history_id) = self.selected_history {
                self.create_develop_snapshot(SnapshotSource::History(history_id));
            }
        }
        if let Some(history_id) = restore {
            self.restore_history_entry(history_id);
        }
    }

    fn snapshot_versions_controls(&mut self, ui: &mut egui::Ui) {
        self.snapshot_create_controls(ui, SnapshotSource::Current);
        let mut restore = None;
        let mut delete = None;
        let mut begin_rename = None;
        let snapshots = self.develop_snapshots.clone();
        for snapshot in &snapshots {
            let timestamp = chrono::DateTime::parse_from_rfc3339(&snapshot.created_at)
                .map(|value| {
                    value
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_else(|_| snapshot.created_at.clone());
            ui.horizontal(|ui| {
                if self.snapshot_rename_id == Some(snapshot.id) {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.snapshot_rename_input)
                            .id(egui::Id::new(("snapshot-rename", snapshot.id))),
                    );
                    if ui.button("Save").clicked() {
                        self.rename_develop_snapshot(snapshot.id);
                    }
                    if ui.button("Cancel").clicked() {
                        self.snapshot_rename_id = None;
                        self.snapshot_rename_input.clear();
                    }
                } else {
                    ui.label(&snapshot.name);
                    ui.small(timestamp);
                    if ui.button(format!("Rename  ({})", snapshot.name)).clicked() {
                        begin_rename = Some((snapshot.id, snapshot.name.clone()));
                    }
                }
                if ui.button(format!("Restore  ({})", snapshot.name)).clicked() {
                    restore = Some(snapshot.id);
                }
                if ui.button(format!("Delete  ({})", snapshot.name)).clicked() {
                    delete = Some(snapshot.id);
                }
            });
        }

        if snapshots.is_empty() {
            ui.small("No Snapshots are available for this Develop version.");
        }
        if let Some((snapshot_id, name)) = begin_rename {
            self.snapshot_rename_id = Some(snapshot_id);
            self.snapshot_rename_input = name;
        }
        if let Some(snapshot_id) = restore {
            self.restore_snapshot_entry(snapshot_id);
        }
        if let Some(snapshot_id) = delete {
            self.delete_develop_snapshot(snapshot_id);
        }
    }

    /// The Masking panel section: enter/leave the tool, pick/add/delete masks,
    /// tune the brush, and edit the active mask's local adjustments. Painting
    /// itself happens over the preview (see [`Self::mask_interact_and_paint`]).
    fn masking_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Masking").strong());
            if self.mask_edit.is_some() {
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
                let crop_free = self.crop_edit.is_none();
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
        if self.mask_edit.is_none() {
            return;
        }
        ui.small("Brush masks paint on drag; gradient masks drag their handles. Ctrl+wheel zooms.");

        let has_active_mask = self
            .mask_edit
            .as_ref()
            .and_then(|edit| edit.active)
            .is_some_and(|index| index < self.working.masks.len());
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
        let count = self.working.masks.len();
        let active = self.mask_edit.as_ref().and_then(|e| e.active);
        let mut mask_action: Option<MaskAction> = None;
        if count > 1 {
            ui.small("Masks apply top-to-bottom; a lower row paints over the ones above it where they overlap.");
        }
        for i in 0..count {
            ui.horizontal(|ui| {
                let kind = mask_kind_label(&self.working.masks[i]);
                if ui
                    .selectable_label(active == Some(i), format!("{} · {kind}", i + 1))
                    .clicked()
                {
                    mask_action = Some(MaskAction::Select(i));
                }
                // Reorder controls: ▲ moves a mask earlier (painted under), ▼
                // later (painted on top). Disabled at the ends.
                if ui
                    .add_enabled(i > 0, egui::Button::new("▲").small())
                    .on_hover_text("Move up (apply earlier / under)")
                    .clicked()
                {
                    mask_action = Some(MaskAction::Move(i, i - 1));
                }
                if ui
                    .add_enabled(i + 1 < count, egui::Button::new("▼").small())
                    .on_hover_text("Move down (apply later / on top)")
                    .clicked()
                {
                    mask_action = Some(MaskAction::Move(i, i + 1));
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
                mask_action = Some(MaskAction::Add);
            }
            if ui
                .button("Linear")
                .on_hover_text("A linear gradient — drag its handles on the photo")
                .clicked()
            {
                mask_action = Some(MaskAction::AddGeometry(default_linear_geometry()));
            }
            if ui
                .button("Radial")
                .on_hover_text("A radial (elliptical) gradient — drag its handles on the photo")
                .clicked()
            {
                mask_action = Some(MaskAction::AddGeometry(default_radial_geometry()));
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
                                self.working.clone(),
                                subject_select::SubjectTarget {
                                    asset: *id,
                                    kind: subject_select::SubjectTargetKind::NewMask,
                                    // A new mask's single component is the base; op is ignored.
                                    op: CombineOp::Add,
                                    ai,
                                    anchor: self.working.crop.unwrap_or_default(),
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
        let mut show_overlay = self.mask_edit.as_ref().is_some_and(|e| e.show_overlay);
        if ui
            .checkbox(&mut show_overlay, "Show coverage overlay")
            .changed()
        {
            if let Some(edit) = self.mask_edit.as_mut() {
                edit.show_overlay = show_overlay;
            }
        }

        // --- active-mask editor ---
        if let Some(idx) = active.filter(|&i| i < count) {
            ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE).max(80.0);
            let fine = ui.input(|i| {
                self.keymap
                    .gesture_active(MouseGesture::FineAdjust, i.modifiers)
            });
            let mut changed = false;
            let mut comp_action: Option<ComponentAction> = None;

            ui.horizontal(|ui| {
                if ui.button("Delete mask").clicked() {
                    mask_action = Some(MaskAction::Delete);
                }
                let m = &mut self.working.masks[idx];
                changed |= ui
                    .checkbox(&mut m.invert, "Invert")
                    .on_hover_text("Adjust everywhere the mask does not cover")
                    .changed();
            });

            changed |= slider(
                ui,
                "Opacity",
                &mut self.working.masks[idx].opacity,
                0.0..=1.0,
                1.0,
                fine,
            );

            // --- component list (Lightroom's combine model) ---
            ui.separator();
            ui.label(egui::RichText::new("Components").strong());
            let ncomp = self.working.masks[idx].components.len();
            let ci = self
                .mask_edit
                .as_ref()
                .map_or(0, |e| e.active_component)
                .min(ncomp.saturating_sub(1));
            ui.horizontal_wrapped(|ui| {
                for c in 0..ncomp {
                    let comp = &self.working.masks[idx].components[c];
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
            if ci < ncomp {
                if ci > 0 {
                    let mut op = self.working.masks[idx].components[ci].op;
                    egui::ComboBox::from_label("Combine")
                        .selected_text(combine_op_label(op))
                        .show_ui(ui, |ui| {
                            for o in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
                                ui.selectable_value(&mut op, o, combine_op_label(o));
                            }
                        });
                    if op != self.working.masks[idx].components[ci].op {
                        self.working.masks[idx].components[ci].op = op;
                        changed = true;
                    }
                }
                changed |= ui
                    .checkbox(
                        &mut self.working.masks[idx].components[ci].invert,
                        "Invert this component",
                    )
                    .changed();

                let is_brush = matches!(
                    self.working.masks[idx].components[ci].geometry,
                    MaskGeometry::Brush { .. }
                );
                if is_brush {
                    ui.label("Brush");
                    let bd = BrushParams::default();
                    // `brush` (mask_edit) and the masks Vec are disjoint fields.
                    let brush = &mut self.mask_edit.as_mut().expect("masking").brush;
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
                    match &mut self.working.masks[idx].components[ci].geometry {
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
                let mut has_range = self.working.masks[idx].components[ci].range.is_some();
                if ui
                    .checkbox(&mut has_range, "Range")
                    .on_hover_text(
                        "Keep coverage only where the pixel's luminance/color is in range",
                    )
                    .changed()
                {
                    self.working.masks[idx].components[ci].range =
                        has_range.then(RangeMask::default);
                    changed = true;
                }
                if let Some(range) = &mut self.working.masks[idx].components[ci].range {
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

            // --- local adjustments (reuse the develop slider widgets) ---
            ui.separator();
            ui.label("Adjustments");
            let d = LocalAdjustments::default();
            let a = &mut self.working.masks[idx].adjustments;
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
            changed |= color_grading_controls(ui, &mut a.color_grade, &mut self.grade_band, fine);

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

            if changed {
                self.stage_working(DevelopAction::Mask);
            }

            match comp_action {
                Some(ComponentAction::Select(c)) => {
                    if let Some(edit) = self.mask_edit.as_mut() {
                        edit.active_component = c;
                        edit.handle_drag = None;
                        edit.overlay = None;
                    }
                }
                Some(ComponentAction::Add(g, op)) => self.add_component(g, op),
                Some(ComponentAction::Delete) => self.delete_active_component(),
                None => {}
            }
        } else {
            ui.small("No mask yet — add a Brush, Linear, or Radial mask above.");
        }

        match mask_action {
            Some(MaskAction::Select(i)) => {
                if let Some(edit) = self.mask_edit.as_mut() {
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

    /// Reorder a mask within `working.masks`, changing which mask paints on top
    /// where masks overlap (the render tail applies them in Vec order). The
    /// active-mask selection follows the moved mask so the editor stays on it,
    /// and the change rides the normal settle → undo path (`commit_edit`).
    fn move_mask(&mut self, from: usize, to: usize) {
        let n = self.working.masks.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let mask = self.working.masks.remove(from);
        self.working.masks.insert(to, mask);
        // Keep `active` pointing at the mask the user moved (Lightroom keeps the
        // grabbed layer selected), and drop any stale overlay/handle drag.
        if let Some(edit) = self.mask_edit.as_mut() {
            if edit.active == Some(from) {
                edit.active = Some(to);
            }
            edit.active_component = 0;
            edit.handle_drag = None;
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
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
            self.before_after.holding_before = false;
            return;
        }

        for action in ctx.input(|i| self.keymap.actions(InputContext::App, i)) {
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
                self.want_focus_tag_field = true;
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

        let context = if self.crop_edit.is_some() {
            InputContext::Crop
        } else {
            InputContext::Develop
        };
        self.before_after.holding_before =
            ctx.input(|i| self.keymap.action_active(context, i, Action::HoldBefore));
        let actions = ctx.input(|i| self.keymap.actions(context, i));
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
                    let target = if self.develop_tool_mode == DevelopToolMode::Crop {
                        DevelopToolMode::Edit
                    } else {
                        DevelopToolMode::Crop
                    };
                    self.set_develop_tool_mode(target);
                }
                Action::ToggleMaskMode => self.toggle_mask_mode(),
                Action::NavigatePrevious => self.navigate(-1),
                Action::NavigateNext => self.navigate(1),
                Action::ZoomIn => self.zoom.zoom_by(zoom::KEY_STEP, None),
                Action::ZoomOut => self.zoom.zoom_by(1.0 / zoom::KEY_STEP, None),
                Action::ToggleZoom => self.zoom.toggle(pointer),
                Action::ToggleBeforeAfter => self.toggle_before(),
                Action::HoldBefore => {}
                Action::ClipToggle => self.toggle_clip_sticky(),
                Action::ClipHold => {}
                Action::Rate(stars) => self.rate_selection(stars),
                Action::Flag(flag) => self.flag_selection(flag),
                Action::ToggleFullscreen => {
                    self.develop_fullscreen = !self.develop_fullscreen;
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
        if self.develop_fullscreen && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.develop_fullscreen = false;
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
            match self.preview.last_render_ms() {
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
mod smoke {
    //! Headless smoke test of the app's state layer: no window, no GPU. Exercises
    //! the same Session-driven transitions the UI triggers and asserts they
    //! persist through the catalog, plus `egui_kittest` interaction tests that
    //! drive real pointer input through the actual widgets.
    use super::*;
    use rpe_catalog::{Catalog, GroupBy, Module, NewAsset};
    use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

    #[test]
    fn mask_overlay_tints_effective_coverage_without_reapplying_opacity() {
        let image = mask_overlay_image(&RenderedMaskCoverage {
            width: 3,
            height: 1,
            coverage: vec![0.0, 0.5, 1.0],
        });
        assert_eq!(image.pixels[0].a(), 0);
        assert_eq!(image.pixels[1].a(), 63);
        assert_eq!(image.pixels[2].a(), 127);
    }

    #[test]
    fn ensure_catalog_parent_creates_missing_directory() {
        let root = tempfile::tempdir().unwrap();
        let catalog = root.path().join("missing").join("catalog.rpedb");
        ensure_catalog_parent(&catalog).unwrap();
        assert!(catalog.parent().unwrap().is_dir());
    }

    // Actually exercises the OS Trash, so it only runs on macOS (where the
    // NsFileManager backend matters for #166); hosted CI is Linux-only and its
    // trash backend needs an XDG trash dir that may not exist in the sandbox.
    #[cfg(target_os = "macos")]
    #[test]
    fn move_to_trash_removes_the_file_from_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rpe166_trash_me.bin");
        std::fs::write(&file, b"delete me").unwrap();
        assert!(file.exists());
        move_to_trash(&file).expect("NsFileManager trash succeeds");
        // The file was moved to the Trash (recoverable), so it's gone from here.
        assert!(!file.exists());
    }

    #[test]
    fn before_compare_carries_crop_and_orientation_but_resets_edits() {
        // The working state: a crop + orientation plus some tonal/color edits.
        let working = DevelopSettings {
            crop: Some(Crop {
                x: 0.1,
                y: 0.2,
                width: 0.5,
                height: 0.4,
                angle: 3.0,
            }),
            orientation: Some(Orientation::Rotate90),
            exposure: 1.5,
            contrast: 40.0,
            saturation: -20.0,
            ..DevelopSettings::default()
        };

        let before = before_compare_settings(&working);

        // Framing is shared, so before/after line up.
        assert_eq!(before.crop, working.crop);
        assert_eq!(before.orientation, working.orientation);
        // ...but the tonal/color look is reset to the as-shot baseline.
        let baseline = DevelopSettings::default();
        assert_eq!(before.exposure, baseline.exposure);
        assert_eq!(before.contrast, baseline.contrast);
        assert_eq!(before.saturation, baseline.saturation);
    }

    #[test]
    fn mask_before_compare_omits_only_the_active_mask() {
        let first = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.2, 0.5],
            end: [0.8, 0.5],
        });
        let second = Mask::from_geometry(MaskGeometry::Radial {
            center: [0.5, 0.5],
            radius: [0.3, 0.2],
            feather: 0.5,
            angle: 12.0,
        });
        let working = DevelopSettings {
            crop: Some(Crop {
                x: 0.1,
                y: 0.2,
                width: 0.7,
                height: 0.6,
                angle: 2.0,
            }),
            orientation: Some(Orientation::Rotate90),
            exposure: 1.25,
            contrast: 30.0,
            masks: vec![first.clone(), second],
            ..DevelopSettings::default()
        };

        let before = mask_before_compare_settings(&working, 1).unwrap();
        assert_eq!(before.crop, working.crop);
        assert_eq!(before.orientation, working.orientation);
        assert_eq!(before.exposure, working.exposure);
        assert_eq!(before.contrast, working.contrast);
        assert_eq!(before.masks, vec![first]);
        assert!(mask_before_compare_settings(&working, 2).is_none());
    }

    #[test]
    fn mask_before_hold_switches_rendered_output_without_mutating_the_session() {
        use rpe_core::{CpuRenderer, DecodedRaw, ImageMetadata, RenderParams, Renderer};

        let (mut app, _) = app_in_develop();
        let mut active = Mask::from_geometry(MaskGeometry::Raster {
            width: 1,
            height: 1,
            data: vec![255],
            source: None,
        });
        active.adjustments.exposure = 2.0;
        app.working.exposure = 0.5;
        app.working.masks.push(active);
        app.enter_mask_mode();
        let settings_json = app.working.to_json().unwrap();

        let raw = DecodedRaw {
            metadata: ImageMetadata {
                make: "synth".into(),
                model: "mask-before".into(),
                lens: None,
                iso: None,
                shutter_speed: None,
                aperture: None,
                focal_length: None,
                captured_at: None,
                orientation: Orientation::Normal,
                width: 16,
                height: 16,
                cfa_pattern: "RGGB".into(),
                cpp: 1,
                bits_per_sample: 16,
                white_level: 4095,
                black_levels: vec![0.0; 4],
                wb_coeffs: [1.0; 4],
                color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                active_area: None,
                crop_area: None,
                gps: None,
                copyright: None,
                artist: None,
            },
            width: 16,
            height: 16,
            samples: vec![1000; 16 * 16],
            as_shot_estimate: Default::default(),
        };
        let render = |settings: &DevelopSettings| {
            CpuRenderer::default()
                .render(&raw, settings, &RenderParams::full())
                .unwrap()
                .image
                .rgba
        };
        let after = render(&app.working);

        // Drive the real configurable semantic binding: key down selects the
        // active-mask-omitted recipe, key up returns to the exact edited output.
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.handle_keys(ui.ctx()),
            app,
        );
        harness.key_down(egui::Key::Backslash);
        harness.step();
        let before_settings = harness
            .state()
            .mask_before_settings()
            .expect("holding before in Mask mode resolves a comparison recipe");
        let before = render(&before_settings);
        assert_ne!(before, after, "omitting the active mask changes pixels");

        harness.key_up(egui::Key::Backslash);
        harness.step();
        assert!(
            harness.state().mask_before_settings().is_none(),
            "release restores the edited recipe"
        );
        assert_eq!(render(&harness.state().working), after);
        assert_eq!(harness.state().working.to_json().unwrap(), settings_json);
        let edit = harness.state().mask_edit.as_ref().expect("still masking");
        assert_eq!(edit.active, Some(0));
        assert!(edit.show_overlay, "coverage-overlay preference survives");
    }

    // resolve_clip_visibility: only clip_sticky_high/low persist across
    // frames; alt_high/alt_low/hold are transient and OR'd in fresh each call.

    #[test]
    fn resolve_clip_visibility_all_off_shows_nothing() {
        assert_eq!(
            resolve_clip_visibility(false, false, false, false, false),
            (false, false)
        );
    }

    #[test]
    fn resolve_clip_visibility_alt_drag_only() {
        // Whites alt-drag: high only.
        assert_eq!(
            resolve_clip_visibility(true, false, false, false, false),
            (true, false)
        );
        // Blacks alt-drag: low only.
        assert_eq!(
            resolve_clip_visibility(false, true, false, false, false),
            (false, true)
        );
        // Exposure alt-drag: both.
        assert_eq!(
            resolve_clip_visibility(true, true, false, false, false),
            (true, true)
        );
    }

    #[test]
    fn resolve_clip_visibility_hold_only_shows_both() {
        assert_eq!(
            resolve_clip_visibility(false, false, true, false, false),
            (true, true)
        );
    }

    #[test]
    fn resolve_clip_visibility_sticky_high_via_triangle_then_hold_also_pressed() {
        // Sticky high alone: only high shows.
        assert_eq!(
            resolve_clip_visibility(false, false, false, true, false),
            (true, false)
        );
        // Hold pressed on top of that: both paths to show_high are true, low
        // now shows too (from hold), high still shows (sticky OR hold).
        assert_eq!(
            resolve_clip_visibility(false, false, true, true, false),
            (true, true)
        );
    }

    #[test]
    fn resolve_clip_visibility_ignores_transient_state_for_stickiness() {
        // Sticky bits alone (no transient triggers) still show - this is what
        // makes the toggle hotkey and triangle clicks "sticky" across frames.
        assert_eq!(
            resolve_clip_visibility(false, false, false, true, true),
            (true, true)
        );
    }

    #[test]
    fn toggle_clip_sticky_after_only_one_triangle_was_on_turns_both_off() {
        // Walk through the exact scenario from the design doc: a triangle
        // click set sticky_high=true, sticky_low=false (independent single-end
        // flip). The toggle hotkey then computes `!(high || low)` = false and
        // sets BOTH to false - it does not simply flip each bit independently.
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        app.clip_sticky_high = true;
        app.clip_sticky_low = false;
        app.toggle_clip_sticky();
        assert!(!app.clip_sticky_high, "toggle must turn sticky_high off");
        assert!(!app.clip_sticky_low, "toggle must leave sticky_low off");

        // Pressing again with both off turns both on.
        app.toggle_clip_sticky();
        assert!(app.clip_sticky_high);
        assert!(app.clip_sticky_low);
    }

    #[test]
    fn sticky_clip_overlay_still_resolves_in_develop_fullscreen() {
        // Regression: `clip_overlay_visible` used to only be recomputed inside
        // `develop_controls` (the Basic tone panel), which is skipped entirely
        // in Develop fullscreen mode (no sidebar). A sticky overlay toggled on
        // before or during fullscreen would then stay frozen at whatever
        // `clip_overlay_visible` last was, since nothing re-ran
        // `resolve_clip_visibility`. `develop_view` now resolves it
        // unconditionally every frame regardless of fullscreen.
        let (mut app, ids) = app_with_photos(1);
        app.session.set_active(ids[0]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.develop_fullscreen = true;
        // Sticky-on before `develop_view` ever ran with this state — if
        // visibility were only resolved inside the (skipped) Basic panel,
        // `clip_overlay_visible` would still read its stale default (false).
        app.clip_sticky_high = true;
        app.clip_sticky_low = true;

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.develop_view(ui, &ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(1100.0, 720.0));
        harness.run();

        assert!(
            harness.state().develop_fullscreen,
            "fullscreen must still be active for this to be a meaningful check"
        );
        assert_eq!(
            harness.state().clip_overlay_visible,
            (true, true),
            "sticky overlay must resolve to visible even while the Basic panel is hidden"
        );
    }

    /// A histogram with some pixels clipping in every channel at both ends, so
    /// the corner triangles paint a visible (non-dim) color regardless of
    /// which end the geometry test targets.
    fn clipped_histogram() -> RgbHistogram {
        let bins = 32;
        let mut r = vec![0u32; bins];
        let mut g = vec![0u32; bins];
        let mut b = vec![0u32; bins];
        r[0] = 3;
        r[bins - 1] = 3;
        g[0] = 3;
        g[bins - 1] = 3;
        b[0] = 3;
        b[bins - 1] = 3;
        RgbHistogram {
            r,
            g,
            b,
            luma: vec![1; bins],
        }
    }

    /// Clicking the histogram's bottom-left triangle reports `ClipEnd::Low`
    /// and the top-right triangle reports `ClipEnd::High` — the geometry
    /// `draw_histogram` uses to map a click position to an end. Driven through
    /// a real `egui_kittest` harness with synthetic pointer events (the
    /// triangles are painter shapes, not labeled widgets, so there's no
    /// accessible-role query to click through instead).
    #[test]
    fn histogram_triangle_click_geometry_maps_to_the_correct_end() {
        use egui::{Event, Modifiers, PointerButton};

        let hist = clipped_histogram();
        let summary = ClipSummary {
            high_channels: 0b111,
            low_channels: 0b111,
        };

        // (clicked end, histogram rect) — the rect is captured from the real
        // layout pass rather than assumed at (0,0), since the harness's
        // default panel margins would otherwise throw off the click position.
        let click_and_get_end = |pos_frac: (f32, f32)| -> Option<ClipEnd> {
            let hist = hist.clone();
            let mut harness = egui_kittest::Harness::new_ui_state(
                move |ui, state: &mut (Option<ClipEnd>, egui::Rect)| {
                    let top_left = ui.cursor().min;
                    let width = ui.available_width();
                    state.0 = draw_histogram(ui, &hist, HistogramView::Rgb, summary);
                    state.1 = egui::Rect::from_min_size(top_left, egui::vec2(width, 96.0));
                },
                (None::<ClipEnd>, egui::Rect::NOTHING),
            );
            // +16 accounts for egui_kittest's default 8px outer margin on top
            // and bottom, so the full 96px-tall histogram rect stays inside
            // the harness's clip rect (otherwise the bottom triangle's pointer
            // events land outside the clipped-out region and never hit it).
            harness.set_size(egui::vec2(300.0, 96.0 + 16.0));
            harness.run();
            let rect = harness.state().1;
            let pos = egui::pos2(
                rect.left() + rect.width() * pos_frac.0,
                rect.top() + rect.height() * pos_frac.1,
            );
            let press = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            };
            harness.event(Event::PointerMoved(pos));
            harness.step();
            harness.event(press(true));
            harness.step();
            harness.event(press(false));
            harness.step();
            harness.state().0
        };

        // Bottom-left corner (shadow/low triangle): a point well inside its
        // small hit rect, near the bottom-left of the histogram strip.
        assert_eq!(click_and_get_end((0.01, 0.98)), Some(ClipEnd::Low));
        // Top-right corner (highlight/high triangle).
        assert_eq!(click_and_get_end((0.99, 0.02)), Some(ClipEnd::High));
        // Dead center: neither triangle, no toggle.
        assert_eq!(click_and_get_end((0.5, 0.5)), None);
    }

    #[test]
    fn recovery_screen_lists_known_backups_and_keeps_the_open_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.rpedb");
        let cat = Catalog::open(&db).unwrap();
        let info = cat.backup(BackupReason::Manual).unwrap();
        drop(cat);

        let screen = RecoveryScreen::new(db, "file is not a database".to_string());
        assert_eq!(screen.error, "file is not a database");
        // Opening a fresh catalog also takes a scheduled backup (none existed
        // yet), so the manual one from above isn't the only one on disk.
        assert!(screen.backups.iter().any(|b| b.path == info.path));
    }

    #[test]
    fn new_with_report_surfaces_a_migration_banner() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.rpedb");
        let cat = Catalog::open(&db).unwrap();
        let backup_info = cat.backup(BackupReason::Manual).unwrap();
        drop(cat);
        let restored = Catalog::open_in_memory().unwrap();

        let report = OpenReport {
            migrated_from: Some(0),
            premigration_backup: Some(backup_info.clone()),
            scheduled_backup: None,
        };
        let app = RpeApp::new_with_report(restored, report);
        assert!(app.status.contains("upgraded from v0"), "{}", app.status);
        assert!(
            app.status.contains(&backup_info.path.display().to_string()),
            "{}",
            app.status
        );
    }

    #[test]
    fn debug_overlay_rows_report_sections_and_version() {
        let (app, _ids) = app_with_photos(1);
        let ctx = egui::Context::default();
        let rows = app.debug_overlay_rows(&ctx);

        let headers: Vec<&str> = rows
            .iter()
            .filter(|(_, value)| value.is_empty())
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(headers, ["Timing", "Build", "Memory"]);

        let version = rows
            .iter()
            .find(|(label, _)| label == "version")
            .map(|(_, value)| value.as_str());
        assert_eq!(version, Some(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn debug_overlay_rows_git_sha_is_real() {
        let (app, _ids) = app_with_photos(1);
        let ctx = egui::Context::default();
        let rows = app.debug_overlay_rows(&ctx);

        let git_sha = rows
            .iter()
            .find(|(label, _)| label == "git")
            .map(|(_, value)| value.as_str())
            .expect("git row present");

        assert_ne!(
            git_sha, "unknown",
            "test runs always execute from a git checkout"
        );
        let is_short_hex_sha = (7..=40).contains(&git_sha.len())
            && git_sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        assert!(is_short_hex_sha, "git row {git_sha:?} is not a hex SHA");
    }

    #[test]
    fn debug_overlay_only_paints_while_enabled() {
        use egui_kittest::kittest::Queryable;

        let harness_for = |debug_overlay: bool| {
            let (mut app, _ids) = app_with_photos(1);
            app.debug_overlay = debug_overlay;
            let mut harness = egui_kittest::Harness::new_ui_state(
                |ui, app: &mut RpeApp| {
                    let ctx = ui.ctx().clone();
                    app.debug_overlay_ui(&ctx);
                },
                app,
            );
            // The overlay requests continuous repaint while visible (so
            // FPS/memory stay live), which trips `run`'s runaway-repaint
            // guard; a single `step` is enough to render one frame.
            harness.step();
            harness
        };

        let disabled = harness_for(false);
        assert!(
            disabled.query_by_label(env!("CARGO_PKG_VERSION")).is_none(),
            "overlay must not render while disabled"
        );

        let enabled = harness_for(true);
        assert!(
            enabled.query_by_label(env!("CARGO_PKG_VERSION")).is_some(),
            "overlay must render once enabled"
        );
    }

    #[test]
    fn middle_drag_pans_the_zoomed_preview_while_masking() {
        // End-to-end through the real preview gesture path: while masking owns
        // the primary pointer, a middle-button drag still pans the zoomed image
        // and paints no stroke.
        let (mut app, ids) = app_with_photos(1);
        app.session.set_active(ids[0]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                let tex = ctx.load_texture(
                    "test-preview",
                    egui::ColorImage::filled([64, 64], egui::Color32::GRAY),
                    egui::TextureOptions::default(),
                );
                let compare = app.before_after;
                app.preview_image(
                    ui,
                    &ctx,
                    // A large logical image so the zoomed view is bigger than the
                    // viewport on both axes and the pan can't be clamped away.
                    PreviewFrame {
                        full: egui::vec2(4000.0, 3000.0),
                        after_tex: &tex,
                        before_tex: None,
                        compare,
                        clip_source: None,
                        clip_generation: 0,
                    },
                );
            },
            app,
        );
        harness.set_size(egui::vec2(600.0, 500.0));
        harness.run();

        // Zoom in so panning has an effect (pan is a no-op while fit).
        harness.state_mut().zoom.zoom_by(3.0, None);
        harness.run();
        assert!(!harness.state().zoom.is_fit(), "zoomed in");
        let before = harness.state().zoom.center();

        // Establish the pointer over the preview and let it settle so the drag
        // frame has a well-defined previous position (so `pointer.delta()` is the
        // p0->p1 move, not a spurious first-frame jump).
        let p0 = egui::pos2(300.0, 250.0);
        let p1 = egui::pos2(360.0, 300.0);
        harness.event(egui::Event::PointerMoved(p0));
        harness.run();

        // Press the middle button and drag to p1 in one frame batch.
        {
            let events = &mut harness.input_mut().events;
            events.push(egui::Event::PointerButton {
                pos: p0,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            });
            events.push(egui::Event::PointerMoved(p1));
        }
        harness.run();

        let after = harness.state().zoom.center();
        assert_ne!(after, before, "middle-drag panned the view");
        // Dragging right/down pins the image's center further left/up (the image
        // follows the cursor), so `center` decreases on both axes.
        assert!(after.x < before.x && after.y < before.y, "pan direction");

        // Masking stayed active and the middle-drag painted no stroke.
        assert!(harness.state().mask_edit.is_some(), "still masking");
        assert!(
            harness.state().working.masks.is_empty(),
            "middle-drag painted no stroke"
        );
    }

    #[test]
    fn f_toggles_develop_fullscreen_and_esc_exits() {
        let (mut app, ids) = app_with_photos(1);
        app.session.set_active(ids[0]);
        app.session.enter_module(Module::Develop);
        assert!(!app.develop_fullscreen);

        // Drive the real key-handling path so the keymap binding, dispatch, and
        // state flip are all exercised end to end.
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.handle_keys(&ctx);
            },
            app,
        );

        // F enters fullscreen; pressing it again exits.
        harness.key_press(egui::Key::F);
        harness.step();
        assert!(harness.state().develop_fullscreen, "F enters fullscreen");
        harness.key_press(egui::Key::F);
        harness.step();
        assert!(
            !harness.state().develop_fullscreen,
            "F again exits fullscreen"
        );

        // Esc dismisses fullscreen too.
        harness.key_press(egui::Key::F);
        harness.step();
        assert!(harness.state().develop_fullscreen);
        harness.key_press(egui::Key::Escape);
        harness.step();
        assert!(!harness.state().develop_fullscreen, "Esc exits fullscreen");
    }

    #[test]
    fn fine_adjust_scales_cursor_travel() {
        let range = 0.0..=100.0;
        // Cursor travelled +50 value-units from anchor 50; at FINE_ADJUST_SCALE
        // (0.2) that's +10, so 60.
        assert_eq!(fine_adjust(50.0, 50.0, &range), 60.0);
        // Travel the other way, and the result clamps to the range.
        assert_eq!(fine_adjust(5.0, -500.0, &range), 0.0);
        assert_eq!(fine_adjust(95.0, 500.0, &range), 100.0);
    }

    /// Drive a horizontal pointer drag across the real [`slider`] widget and
    /// return the resulting value. Each queued event is its own frame, so the
    /// per-frame `pointer.delta()` the fine-adjust path reads is realistic.
    /// `dx == 0.0` performs a press with no movement (no drag).
    fn drag_slider(
        harness: &mut egui_kittest::Harness<f32>,
        rail: egui::Rect,
        start: f32,
        dx: f32,
        shift: bool,
    ) -> f32 {
        use egui::{Event, Modifiers, PointerButton};
        *harness.state_mut() = start;
        harness.input_mut().modifiers = Modifiers {
            shift,
            ..Default::default()
        };
        let y = rail.center().y;
        let x0 = rail.left() + rail.width() * 0.35;
        let press = |pressed, x: f32| Event::PointerButton {
            pos: egui::pos2(x, y),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers {
                shift,
                ..Default::default()
            },
        };
        harness.event(press(true, x0));
        let steps = 8;
        for i in 1..=steps {
            harness.event(Event::PointerMoved(egui::pos2(
                x0 + dx * (i as f32 / steps as f32),
                y,
            )));
        }
        harness.event(press(false, x0 + dx));
        harness.step();
        harness.input_mut().modifiers = Modifiers::default();
        *harness.state()
    }

    /// A headless harness rendering a single [`slider`] over `range` with a fixed
    /// 200px rail, so drag geometry is predictable. `fine` follows the Shift
    /// modifier just like the real develop pane.
    fn slider_harness(range: std::ops::RangeInclusive<f32>) -> egui_kittest::Harness<'static, f32> {
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, value: &mut f32| {
                ui.spacing_mut().slider_width = 200.0;
                let keymap = Keymap::default();
                let fine =
                    ui.input(|i| keymap.gesture_active(MouseGesture::FineAdjust, i.modifiers));
                slider(ui, "Test", value, range.clone(), 0.0, fine);
            },
            0.0f32,
        );
        harness.set_size(egui::vec2(360.0, 60.0));
        harness.run();
        harness
    }

    /// The draggable rail's screen rect. A Slider exposes two nodes labelled
    /// "Test" (the rail and the value spinbox); the rail has role `Slider`.
    fn slider_rail(harness: &egui_kittest::Harness<f32>) -> egui::Rect {
        use egui_kittest::kittest::Queryable;
        harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Test")
            .rect()
    }

    #[test]
    fn shift_drag_moves_the_slider_less_than_a_coarse_drag() {
        let mut harness = slider_harness(0.0..=100.0);
        let rail = slider_rail(&harness);

        // A press with no movement lands at the same spot regardless of Shift; use
        // it as the baseline so we measure only the drag, not the initial jump.
        let press_only = drag_slider(&mut harness, rail, 50.0, 0.0, false);
        let coarse = drag_slider(&mut harness, rail, 50.0, 60.0, false);
        let fine = drag_slider(&mut harness, rail, 50.0, 60.0, true);

        let coarse_move = coarse - press_only;
        let fine_move = fine - press_only;
        assert!(coarse_move > 1.0, "coarse drag should move: {coarse_move}");
        assert!(fine_move > 0.0, "fine drag should still move: {fine_move}");
        assert!(
            fine_move < coarse_move * 0.5,
            "Shift should slow the drag: fine={fine_move} coarse={coarse_move}"
        );
    }

    #[test]
    fn fine_drag_paints_the_scaled_value_live_not_only_on_release() {
        use egui::{Event, Modifiers, PointerButton};
        use egui_kittest::kittest::Queryable;
        let mut harness = slider_harness(0.0..=100.0);
        let rail = slider_rail(&harness);
        let y = rail.center().y;
        let x0 = rail.left() + rail.width() * 0.35;
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };

        // Settle the pointer on the rail first so the press frame sees no delta,
        // then start from a known value and drag right by 60px *without releasing*.
        harness.event(Event::PointerMoved(egui::pos2(x0, y)));
        harness.step();
        *harness.state_mut() = 50.0;
        harness.input_mut().modifiers = shift;
        harness.event(Event::PointerButton {
            pos: egui::pos2(x0, y),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: shift,
        });
        for i in 1..=8 {
            harness.event(Event::PointerMoved(egui::pos2(
                x0 + 60.0 * (i as f32 / 8.0),
                y,
            )));
        }
        harness.step(); // mid-drag: button still held, no release

        // What egui paints (the accessibility value drives both handle and number)
        // must equal the stored, scaled value — the old code diverged here and only
        // reconciled on release (the visible "snap-back").
        // The numeric readout (a SpinButton, role distinct from the rail) renders
        // from the same `get_value()` as the handle, so its text is what the user
        // sees painted.
        let shown: f32 = harness
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Test")
            .value()
            .expect("slider exposes a value")
            .trim_start_matches('+')
            .parse()
            .expect("numeric slider value");
        let stored = *harness.state();
        assert!(
            (shown - stored).abs() <= 1.0,
            "painted value {shown} should track stored {stored} mid-drag"
        );
        // ...and it's the *scaled* value (~+6 for a 0.2x 60px drag), nowhere near
        // the +30 the cursor travelled in absolute terms.
        assert!(
            stored < 60.0,
            "fine drag should stay slow mid-drag, got {stored}"
        );
    }

    #[test]
    fn positive_values_show_a_plus_sign_on_bipolar_sliders_only() {
        use egui_kittest::kittest::Queryable;
        let readout = |h: &egui_kittest::Harness<f32>| {
            h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Test")
                .value()
                .expect("slider exposes a value")
        };

        // Bipolar slider (±100): '+' on positives, '-' on negatives, neither at 0.
        let mut bipolar = slider_harness(-100.0..=100.0);
        *bipolar.state_mut() = 40.0;
        bipolar.run();
        assert!(
            readout(&bipolar).starts_with('+'),
            "bipolar positive should show '+': {}",
            readout(&bipolar)
        );
        *bipolar.state_mut() = -40.0;
        bipolar.run();
        assert!(
            readout(&bipolar).starts_with('-'),
            "negative should show '-'"
        );
        *bipolar.state_mut() = 0.0;
        bipolar.run();
        let zero = readout(&bipolar);
        assert!(
            !zero.starts_with('+') && !zero.starts_with('-'),
            "zero should be unsigned: {zero}"
        );

        // Unipolar slider (e.g. Temp in Kelvin): no '+' even when positive.
        let mut unipolar = slider_harness(2000.0..=12000.0);
        *unipolar.state_mut() = 5500.0;
        unipolar.run();
        assert!(
            !readout(&unipolar).starts_with('+'),
            "unipolar should not show '+': {}",
            readout(&unipolar)
        );
    }

    fn fake_asset() -> NewAsset {
        let md = ImageMetadata {
            make: "Sony".into(),
            model: "ILCE-1M2".into(),
            lens: None,
            iso: Some(125),
            shutter_speed: Some(1.0 / 250.0),
            aperture: Some(4.0),
            focal_length: Some(600.0),
            captured_at: Some("2026-06-13T08:05:25".into()),
            orientation: Orientation::Normal,
            width: 8672,
            height: 5784,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 16,
            white_level: 15360,
            black_levels: vec![512.0; 4],
            wb_coeffs: [2.0, 1.0, 1.7, 1.0],
            color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        };
        NewAsset {
            path: "/photos/a.arw".into(),
            filename: "a.arw".into(),
            content_hash: "hash-a".into(),
            file_size: 54_000_000,
            captured_at: md.captured_at.clone(),
            metadata: md,
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        }
    }

    #[test]
    fn incremental_import_merge_matches_all_assets_ordering() {
        // Capture-time order (with some missing) deliberately disagrees with
        // filename order, and two rows tie on capture time so filename breaks
        // the tie — a naive append would misorder these.
        let rows: &[(&str, Option<&str>)] = &[
            ("zebra.arw", Some("2026-06-13T08:00:00")),
            ("alpha.arw", Some("2026-06-13T09:30:00")),
            ("mike.arw", None),
            ("bravo.arw", Some("2026-06-13T08:00:00")),
            ("delta.arw", None),
            ("echo.arw", Some("2026-06-13T07:00:00")),
        ];
        let cat = Catalog::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for (name, cap) in rows {
            let mut a = fake_asset();
            a.path = format!("/photos/{name}").into();
            a.filename = (*name).to_string();
            a.content_hash = format!("hash-{name}");
            a.captured_at = cap.map(str::to_string);
            a.metadata.captured_at = a.captured_at.clone();
            ids.push(cat.insert_asset(&a).unwrap());
        }

        let canonical: Vec<AssetId> = cat.all_assets().unwrap().iter().map(|a| a.id).collect();

        // Simulate the live import fill: rows arrive in INSERTION order (not
        // sorted), and pump_import merges each with insert_asset_sorted.
        let mut merged: Vec<Asset> = Vec::new();
        for id in &ids {
            insert_asset_sorted(&mut merged, cat.get(*id).unwrap().unwrap());
        }
        let merged_ids: Vec<AssetId> = merged.iter().map(|a| a.id).collect();

        assert_eq!(
            merged_ids, canonical,
            "incremental import merge must match Catalog::all_assets() ordering"
        );
    }

    #[test]
    fn select_develop_edit_and_cull_persist() {
        let cat = Catalog::open_in_memory().unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();

        let mut app = RpeApp::new(cat);
        assert_eq!(app.assets.len(), 1, "app loads the catalog");

        // Library -> select -> Develop (what a thumbnail click does).
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        assert_eq!(app.session.module(), Module::Develop);

        // Edit a slider value and save (what a slider drag does).
        app.working.exposure = 0.75;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        assert_eq!(
            app.session
                .catalog
                .get(id)
                .unwrap()
                .unwrap()
                .develop
                .exposure,
            0.75
        );

        // Cull actions persist.
        app.set_rating(id, 4);
        app.set_flag(id, rpe_catalog::Flag::Pick);
        let a = app.session.catalog.get(id).unwrap().unwrap();
        assert_eq!(a.cull.rating, 4);
        assert_eq!(a.cull.flag, rpe_catalog::Flag::Pick);

        // In-memory snapshot stays in sync with the catalog.
        assert!(app.asset(id).unwrap().is_edited());
    }

    #[test]
    fn rating_toggles_off_when_repeating_the_current_value() {
        let cat = Catalog::open_in_memory().unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();
        let mut app = RpeApp::new(cat);

        // First press sets the rating.
        app.toggle_rating(id, 3);
        assert_eq!(app.asset(id).unwrap().cull.rating, 3);

        // Pressing the same value again clears it (toggle off).
        app.toggle_rating(id, 3);
        assert_eq!(app.asset(id).unwrap().cull.rating, 0);

        // A different value replaces rather than toggles.
        app.toggle_rating(id, 3);
        app.toggle_rating(id, 5);
        assert_eq!(app.asset(id).unwrap().cull.rating, 5);

        // Rate(0) always clears, regardless of the current value.
        app.toggle_rating(id, 0);
        assert_eq!(app.asset(id).unwrap().cull.rating, 0);
    }

    #[test]
    fn detail_edits_persist_with_sharpening_and_nr_defaults() {
        let cat = Catalog::open_in_memory().unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();
        let mut app = RpeApp::new(cat);
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        app.sync_working();

        // A fresh photo carries Lightroom's raw Detail defaults, not zeros.
        assert_eq!(app.working.sharpen, rpe_core::Sharpen::default());
        assert_eq!(app.working.sharpen.amount, 40.0);
        assert_eq!((app.working.color_nr, app.working.luma_nr), (25.0, 0.0));

        // A Detail slider edit persists like any other develop adjustment.
        app.working.sharpen.masking = 55.0;
        app.working.color_nr = 60.0;
        app.working.luma_nr = 35.0;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        let saved = app.session.catalog.get(id).unwrap().unwrap().develop;
        assert_eq!(saved.sharpen.masking, 55.0);
        assert_eq!((saved.color_nr, saved.luma_nr), (60.0, 35.0));
    }

    fn detail_harness(
        mut app: RpeApp,
        id: rpe_catalog::AssetId,
    ) -> egui_kittest::Harness<'static, RpeApp> {
        app.history.settled = app.working.clone();
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                ui.spacing_mut().slider_width = 260.0;
                app.develop_controls(ui, id);
                let ctx = ui.ctx().clone();
                app.record_history(&ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(520.0, 1600.0));
        harness.run();
        harness
    }

    fn primary_clicks(
        harness: &mut egui_kittest::Harness<'static, RpeApp>,
        pos: egui::Pos2,
        count: usize,
    ) {
        let events = &mut harness.input_mut().events;
        events.push(egui::Event::PointerMoved(pos));
        for _ in 0..count {
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
        }
        harness.run();
    }

    #[test]
    fn develop_tool_modes_show_only_the_selected_workspace() {
        use egui_kittest::kittest::Queryable;
        let (app, id) = app_in_develop();
        let mut harness = detail_harness(app, id);
        let _ = harness.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure");
        assert!(harness.query_by_label("Brush").is_none());

        harness
            .state_mut()
            .set_develop_tool_mode(DevelopToolMode::Crop);
        harness.run();
        assert!(harness.query_by_label("Exposure").is_none());
        assert!(harness.query_by_label("Apply").is_some());
        assert_eq!(harness.state().develop_tool_mode, DevelopToolMode::Crop);

        harness
            .state_mut()
            .set_develop_tool_mode(DevelopToolMode::Mask);
        harness.run();
        assert!(harness.query_by_label("Exposure").is_none());
        assert!(harness.query_by_label("Show coverage overlay").is_some());
        assert_eq!(harness.state().develop_tool_mode, DevelopToolMode::Mask);

        harness
            .state_mut()
            .set_develop_tool_mode(DevelopToolMode::Versions);
        harness.run();
        assert!(harness.query_by_label("Exposure").is_none());
        assert!(harness.query_by_label("Show coverage overlay").is_none());
        // "Primary" now legitimately appears more than once (the active
        // version's name heading, its role indicator, and the picker row's
        // selectable name all read "Primary" for a fresh asset) - assert
        // presence via a count instead of the single-match query.
        assert!(harness.get_all_by_label("Primary").count() >= 2);
        assert!(harness.query_by_label("History").is_some());
        assert!(harness.state().crop_edit.is_none());
        assert!(harness.state().mask_edit.is_none());
        assert_eq!(harness.state().develop_tool_mode, DevelopToolMode::Versions);
    }

    /// Every slider actually rendered by the develop and masking panels must
    /// have a hover description (issue #228) — a new slider that forgets to
    /// add one to `slider_description` fails this test instead of shipping
    /// silently.
    #[test]
    fn slider_description_is_complete() {
        use egui_kittest::kittest::{NodeT, Queryable};

        fn slider_labels(harness: &egui_kittest::Harness<'_, RpeApp>) -> Vec<String> {
            harness
                .query_all_by_role(egui::accesskit::Role::Slider)
                .filter_map(|n| n.accesskit_node().label())
                .collect()
        }

        // Edit mode: white balance, tone, presence, and detail sliders.
        let (app, id) = app_in_develop();
        let harness = detail_harness(app, id);
        let mut labels = slider_labels(&harness);

        // Mask mode with a brush component (Size/Feather/Flow/Density) and a
        // range refinement (Low/High/Range feather) enabled, plus the local
        // adjustment sliders.
        let (mut app, id) = app_in_develop();
        app.set_develop_tool_mode(DevelopToolMode::Mask);
        app.add_brush_mask();
        app.working.masks[0].components[0].range = Some(RangeMask::default());
        let harness = detail_harness(app, id);
        labels.extend(slider_labels(&harness));

        labels.sort();
        labels.dedup();
        assert!(!labels.is_empty(), "expected to find rendered sliders");
        for label in &labels {
            assert!(
                slider_description(label).is_some(),
                "slider {label:?} has no hover description in slider_description()"
            );
        }
    }

    #[test]
    fn color_grading_band_selector_routes_the_wheel_to_the_selected_band() {
        use egui_kittest::kittest::Queryable;

        #[derive(Default)]
        struct State {
            grade: ColorGrade,
            band: GradeBand,
        }

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, state: &mut State| {
                color_grading_controls(ui, &mut state.grade, &mut state.band, false);
            },
            State::default(),
        );
        harness.set_size(egui::vec2(420.0, 520.0));
        harness.run();
        harness.get_by_label("Highlights").click();
        harness.run();
        assert_eq!(harness.state().band, GradeBand::Highlights);

        let wheel = harness.get_by_label("Color wheel").rect();
        let start = wheel.center();
        let end = egui::pos2(wheel.right() - 3.0, wheel.center().y);
        for event in [
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerMoved(end),
            egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ] {
            harness.event(event);
            harness.step();
        }
        assert!(harness.state().grade.highlights.sat > 90.0);
        assert_eq!(harness.state().grade.shadows.sat, 0.0);
    }

    #[test]
    fn mask_operation_menus_create_the_selected_component_kind_and_op() {
        use egui_kittest::kittest::{NodeT, Queryable};

        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.masking_controls(ui),
            app,
        );
        harness.set_size(egui::vec2(520.0, 1600.0));
        harness.run();

        // The three operation entry points are compact menus, not three
        // permanently expanded rows of geometry buttons.
        for label in ["Add", "Subtract", "Intersect with"] {
            assert!(
                harness.query_by_label(label).is_some(),
                "missing {label} menu"
            );
        }
        assert!(harness.query_by_label("Rectangle").is_none());

        // Add → Rectangle.
        harness.get_by_label("Add").click();
        harness.run();
        assert!(harness.query_by_label("Rectangle").is_some());
        harness.get_by_label("Rectangle").click();
        harness.run();
        assert!(matches!(
            harness.state().working.masks[0].components[1].geometry,
            MaskGeometry::Rect { .. }
        ));
        assert_eq!(
            harness.state().working.masks[0].components[1].op,
            CombineOp::Add
        );

        // Subtract → Brush.
        harness.get_by_label("Subtract").click();
        harness.run();
        let brush_options: Vec<_> = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .filter(|node| node.accesskit_node().label().as_deref() == Some("Brush"))
            .collect();
        assert_eq!(
            brush_options.len(),
            2,
            "the menu and top-level brush are visible"
        );
        brush_options
            .last()
            .expect("subtract menu brush option")
            .click();
        harness.run();
        let subtract = harness.state().working.masks[0].components.last().unwrap();
        assert!(matches!(subtract.geometry, MaskGeometry::Brush { .. }));
        assert_eq!(subtract.op, CombineOp::Subtract);

        // Intersect with → Rectangle uses the same menu affordance and the
        // existing Lightroom-style per-pixel combine operation.
        harness.get_by_label("Intersect with").click();
        harness.run();
        harness.get_by_label("Rectangle").click();
        harness.run();
        let intersect = harness.state().working.masks[0].components.last().unwrap();
        assert!(matches!(intersect.geometry, MaskGeometry::Rect { .. }));
        assert_eq!(intersect.op, CombineOp::Intersect);
    }

    #[test]
    fn versions_mode_switches_between_history_and_snapshots() {
        use egui_kittest::kittest::Queryable;
        let (mut app, id) = app_in_develop();
        app.set_develop_tool_mode(DevelopToolMode::Versions);
        let mut harness = detail_harness(app, id);
        assert!(harness.query_by_label("History").is_some());
        assert!(harness.query_by_label("Snapshots").is_some());
        harness.get_by_label("Snapshots").click();
        harness.run();
        assert!(harness
            .query_by_label("No Snapshots are available for this Develop version.")
            .is_some());
        assert!(harness.query_by_label("Create snapshot").is_some());

        harness.state_mut().snapshot_name_input = "Checkpoint".to_string();
        harness
            .state_mut()
            .create_develop_snapshot(SnapshotSource::Current);
        harness.state_mut().snapshot_name_input = "Second checkpoint".to_string();
        harness
            .state_mut()
            .create_develop_snapshot(SnapshotSource::Current);
        harness.run();
        assert!(harness.query_by_label("Checkpoint").is_some());
        assert!(harness.query_by_label("Second checkpoint").is_some());
        harness.get_by_label("Rename  (Checkpoint)");
        harness.get_by_label("Restore  (Checkpoint)");
        harness.get_by_label("Delete  (Checkpoint)");
        harness.get_by_label("Rename  (Second checkpoint)");
    }

    #[test]
    fn renaming_a_snapshot_to_its_own_key_reports_no_change() {
        let (mut app, id) = app_in_develop();
        app.set_develop_tool_mode(DevelopToolMode::Versions);
        let mut harness = detail_harness(app, id);
        harness.state_mut().snapshot_name_input = "Checkpoint".to_string();
        harness
            .state_mut()
            .create_develop_snapshot(SnapshotSource::Current);
        let snapshot_id = harness.state().develop_snapshots[0].id;

        harness.state_mut().snapshot_rename_input = " checkpoint ".to_string();
        harness.state_mut().rename_develop_snapshot(snapshot_id);
        assert_eq!(
            harness.state().develop_snapshots[0].name,
            "Checkpoint",
            "case/whitespace-only rename is a no-op"
        );
        assert_eq!(harness.state().status, "Develop snapshot name unchanged.");

        harness.state_mut().snapshot_rename_input = "Renamed".to_string();
        harness.state_mut().rename_develop_snapshot(snapshot_id);
        assert_eq!(harness.state().develop_snapshots[0].name, "Renamed");
        assert_eq!(harness.state().status, "Develop snapshot renamed.");
    }

    /// Creating an alternative from a fully-loaded, non-default source (crop +
    /// mask + tone edits already applied) must select the new version AND
    /// leave the source version's own persisted state completely untouched
    /// (#276) — re-selecting the source afterward must show its original
    /// state, not something the copy or the switch mutated.
    #[test]
    fn create_version_copies_full_state_and_leaves_source_untouched() {
        let (mut app, _id) = app_in_develop();
        app.working.exposure = 1.3;
        app.working.crop = Some(Crop {
            x: 0.1,
            y: 0.05,
            width: 0.8,
            height: 0.7,
            angle: 2.0,
        });
        app.working
            .masks
            .push(Mask::from_geometry(default_linear_geometry()));
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        // Every catalog read resolves through `DevelopSettings::from_json`,
        // which back-fills any unset mask-component `anchor` to the settings'
        // own crop (#270) — a documented, render-equivalent normalization,
        // not a mutation `create_version`/`select_version` introduce. Compare
        // against the same round-tripped shape so this test tracks "is the
        // copy a faithful one" rather than "did anchor stay literally unset."
        let source_settings = DevelopSettings::from_json(&app.working.to_json().unwrap()).unwrap();
        let source_version_id = app.working_version.unwrap();

        app.create_version();

        assert_ne!(
            app.working_version,
            Some(source_version_id),
            "create_version switches to the new alternative"
        );
        assert_eq!(
            app.working, source_settings,
            "the new version's working state is a full copy of the source's"
        );
        assert_eq!(app.develop_versions.len(), 2);
        assert!(
            app.status.starts_with("Created Develop version"),
            "status: {}",
            app.status
        );

        // Re-select the source and confirm its own persisted state is
        // unchanged by the create.
        app.select_version(source_version_id);
        assert_eq!(
            app.working, source_settings,
            "the source version's state must be untouched by creating an alternative from it"
        );
    }

    /// Create must commit an uncommitted-but-settled working edit before
    /// copying, so the new alternative includes the user's latest tweak
    /// rather than a stale persisted state (#276) — the same "resolve and
    /// commit" precondition `set_develop_tool_mode` uses before entering
    /// Versions mode.
    #[test]
    fn create_version_includes_uncommitted_settled_edit() {
        let (mut app, _id) = app_in_develop();
        // Settled (pointer released) but never explicitly committed by the
        // test - `create_version` must commit it via `resolve_for_version_change`.
        app.working.exposure = 2.0;
        app.stage_working(DevelopAction::Auto);

        app.create_version();

        assert_eq!(
            app.working.exposure, 2.0,
            "the uncommitted edit survives into the new version"
        );
    }

    /// Switching between Develop versions with distinct crop/mask/tone state
    /// must not leak any of the previous version's preview, histogram,
    /// History, Snapshots, or undo/redo into the newly-active version (#276).
    #[test]
    fn switching_versions_leaks_no_state_from_the_previous_version() {
        let (mut app, id) = app_in_develop();
        app.working.exposure = 1.0;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        let primary_id = app.working_version.unwrap();
        let primary_settings = app.working.clone();

        app.create_version();
        let alt_id = app.working_version.unwrap();
        assert_ne!(alt_id, primary_id);

        // Make the alternative's own distinct edit and commit it.
        app.working.exposure = -1.5;
        app.working.contrast = 20.0;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        let alt_settings = app.working.clone();
        assert_ne!(alt_settings, primary_settings);

        // Undo/redo on the alternative must be its own, non-empty stack now.
        assert!(!app.history.undo.is_empty());

        app.select_version(primary_id);
        assert_eq!(
            app.working, primary_settings,
            "switching back to Primary restores exactly its own state"
        );
        assert!(
            app.history.undo.is_empty(),
            "undo/redo must not carry the alternative's history across a version switch"
        );
        assert_eq!(
            app.working_version,
            Some(primary_id),
            "working_version follows the switch"
        );

        // An undo right after switching must never undo the *other*
        // version's last change - there's nothing to undo on a freshly
        // switched-to version with no session-local edits yet.
        app.undo();
        assert_eq!(
            app.working, primary_settings,
            "undo immediately after a version switch is a no-op, not a reach into the other version's history"
        );

        app.select_version(alt_id);
        assert_eq!(app.working, alt_settings);
        assert_eq!(app.working_id, Some(id));
    }

    /// A version action (create/select/delete) must refresh the in-memory
    /// asset cache (`self.assets`) for its own asset immediately, not leave it
    /// to whatever unrelated action next calls `reload_assets` - otherwise
    /// `export_settings_for` for that photo (once it's no longer the active
    /// one) and the Library/filmstrip's `×N` version-count indicator would
    /// read stale pre-mutation data (#276).
    #[test]
    fn version_actions_refresh_the_asset_cache_for_their_own_photo() {
        let (mut app, id) = app_in_develop();
        assert_eq!(app.asset(id).unwrap().versions.version_count, 1);

        app.create_version();
        app.working.exposure = 0.9;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        assert_eq!(
            app.asset(id).unwrap().versions.version_count,
            2,
            "the asset cache reflects the new version count immediately after create, \
             with no separate reload_assets() call needed"
        );
        assert_eq!(
            app.asset(id).unwrap().develop.exposure,
            0.9,
            "the asset cache's develop settings reflect the new active version's edits"
        );

        // Now switch the session to a different photo entirely (as a batch
        // export that doesn't include `id` would see it) and confirm the
        // stale-until-active-photo-changes risk doesn't apply either: `id`'s
        // cached row must already be fresh, independent of which photo is
        // active when a later read (e.g. an export) happens.
        let other_id = app.session.catalog.insert_asset(&fake_asset_n(99)).unwrap();
        app.reload_assets();
        app.session.set_active(other_id);
        app.sync_working();

        assert_eq!(
            app.export_settings_for(id).unwrap().exposure,
            0.9,
            "a batch export reading this photo after the session moved on still sees the version's own edits"
        );
        assert_eq!(app.asset(id).unwrap().versions.version_count, 2);
    }

    /// A rename collision must be visible in the UI via the returned
    /// (deterministically suffixed) name, surfaced through the status line
    /// when it differs from what the user typed (#276).
    #[test]
    fn rename_version_surfaces_collision_suffix_in_status() {
        let (mut app, _id) = app_in_develop();
        app.create_version(); // "Version 2" (or similar) alongside Primary
        let alt_id = app.working_version.unwrap();

        app.version_rename_input = "Primary".to_string();
        app.rename_version(alt_id);

        let renamed = app
            .develop_versions
            .iter()
            .find(|v| v.id == alt_id)
            .unwrap();
        assert_ne!(
            renamed.name, "Primary",
            "a colliding name gets a deterministic suffix rather than clashing"
        );
        assert!(
            app.status.contains(&renamed.name) && app.status.contains("Primary"),
            "status surfaces the actual (suffixed) name when it differs from the request: {}",
            app.status
        );
    }

    /// A rename that doesn't collide is applied as-is with a plain
    /// confirmation, and Primary can be renamed too (only its role is fixed).
    #[test]
    fn rename_version_applies_cleanly_when_no_collision() {
        let (mut app, _id) = app_in_develop();
        let primary_id = app.working_version.unwrap();

        app.version_rename_input = "My Primary Edit".to_string();
        app.rename_version(primary_id);

        assert_eq!(app.develop_versions[0].name, "My Primary Edit");
        assert!(
            app.develop_versions[0].is_primary,
            "role is unaffected by rename"
        );
        assert_eq!(app.status, "Develop version renamed.");
    }

    /// A case-only (or whitespace-only) rename request that resolves to the
    /// version's own current name must NOT be reported as a collision with
    /// "was already in use" - the catalog's no-op path returns the version's
    /// existing name unchanged, which is not a naming collision with anyone,
    /// let alone a different version (#276). Mirrors the equivalent snapshot
    /// rename no-op test.
    #[test]
    fn rename_version_to_its_own_key_reports_no_change_not_a_collision() {
        let (mut app, _id) = app_in_develop();
        let primary_id = app.working_version.unwrap();

        // "Primary" already is this version's name - a case-only request
        // must be a no-op, not a report of colliding with itself.
        app.version_rename_input = " primary ".to_string();
        app.rename_version(primary_id);

        assert_eq!(
            app.develop_versions[0].name, "Primary",
            "case/whitespace-only rename is a no-op"
        );
        assert_eq!(app.status, "Develop version name unchanged.");
    }

    /// Deleting the active alternative version returns the selection to
    /// Primary (the catalog's own contract) and the app must re-sync to it;
    /// deleting a non-active alternative leaves the current selection
    /// untouched but still refreshes the version list/count (#276).
    #[test]
    fn delete_version_resyncs_when_active_else_only_refreshes_list() {
        let (mut app, _id) = app_in_develop();
        let primary_id = app.working_version.unwrap();

        app.create_version();
        let alt_id = app.working_version.unwrap();
        app.working.exposure = 0.5;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        assert_eq!(app.develop_versions.len(), 2);

        // Delete the active (alt) version: must re-sync back to Primary.
        app.delete_version(alt_id);
        assert_eq!(
            app.working_version,
            Some(primary_id),
            "deleting the active version returns to Primary"
        );
        assert_eq!(app.develop_versions.len(), 1);
        assert!(app.develop_versions[0].is_primary);

        // Create a fresh alternative, then delete it while a *different*
        // version (Primary) is active - selection must stay put.
        app.create_version();
        let alt2_id = app.working_version.unwrap();
        app.select_version(primary_id);
        assert_eq!(app.working_version, Some(primary_id));
        app.delete_version(alt2_id);
        assert_eq!(
            app.working_version,
            Some(primary_id),
            "deleting a non-active version doesn't disturb the current selection"
        );
        assert_eq!(
            app.develop_versions.len(),
            1,
            "the version list refreshes even without a re-sync"
        );
    }

    /// Primary can never be deleted: the app rejects the action locally
    /// before it would reach the catalog, with a clear status message rather
    /// than a raw propagated error (#276).
    #[test]
    fn delete_version_rejects_primary_without_a_raw_error() {
        let (mut app, _id) = app_in_develop();
        let primary_id = app.working_version.unwrap();

        app.delete_version(primary_id);

        assert_eq!(app.develop_versions.len(), 1, "Primary is still present");
        assert_eq!(
            app.working_version,
            Some(primary_id),
            "the active version is unchanged"
        );
        assert_eq!(app.status, "The Primary Develop version can't be deleted.");
    }

    /// A photo switch restores each photo's own previously-selected Develop
    /// version - not always Primary (#276) - and the same holds after a
    /// simulated file-backed catalog reopen, since selection is a plain
    /// persisted read (`active_develop_version`), not session-local state.
    #[test]
    fn photo_switch_and_file_backed_reopen_restore_selected_version_per_photo() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("versions.sqlite");
        let (first_id, second_id, first_alt_id);
        {
            let catalog = Catalog::open(&db).unwrap();
            first_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
            second_id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
            let mut app = RpeApp::new(catalog);

            // Photo 0: create and select an alternative.
            app.session.set_active(first_id);
            app.session.enter_module(Module::Develop);
            app.sync_working();
            app.create_version();
            first_alt_id = app.working_version.unwrap();

            // Photo 1: stays on Primary.
            app.session.set_active(second_id);
            app.sync_working();
            let second_primary_id = app.working_version.unwrap();

            // Switching back to photo 0 restores its alternative, not Primary.
            app.session.set_active(first_id);
            app.sync_working();
            assert_eq!(
                app.working_version,
                Some(first_alt_id),
                "photo switch restores this photo's own selected version"
            );

            app.session.set_active(second_id);
            app.sync_working();
            assert_eq!(app.working_version, Some(second_primary_id));
        }

        // Reopen the same catalog file entirely fresh and confirm the
        // per-photo selection survived (a plain persisted read, per
        // `active_develop_version`'s contract).
        {
            let catalog = Catalog::open(&db).unwrap();
            let mut app = RpeApp::new(catalog);
            app.session.set_active(first_id);
            app.session.enter_module(Module::Develop);
            app.sync_working();
            assert_eq!(
                app.working_version,
                Some(first_alt_id),
                "the selected alternative survives a file-backed reopen"
            );
            assert!(!app
                .develop_versions
                .iter()
                .any(|v| v.id == first_alt_id && v.is_primary));
        }
    }

    #[test]
    fn detail_nr_controls_have_tooltips_and_double_click_defaults() {
        use egui_kittest::kittest::Queryable;
        let (mut app, id) = app_in_develop();
        app.working.color_nr = 80.0;
        app.working.luma_nr = 70.0;
        app.stage_working(DevelopAction::Auto);
        let mut harness = detail_harness(app, id);

        let color = harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
            .rect();
        let luma = harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Luminance")
            .rect();

        harness.event(egui::Event::PointerMoved(color.center()));
        for _ in 0..4 {
            harness.step();
        }
        assert!(harness
            .query_by_label(
                "Color — reduces colored speckle; 25 matches the automatic default. Best judged at 100% zoom."
            )
            .is_some());

        harness.event(egui::Event::PointerMoved(luma.center()));
        for _ in 0..4 {
            harness.step();
        }
        assert!(harness
            .query_by_label(
                "Luminance — smooths brightness grain; 0 preserves original detail. Best judged at 100% zoom."
            )
            .is_some());

        primary_clicks(&mut harness, color.center(), 2);
        assert_eq!(harness.state().working.color_nr, 25.0);
        primary_clicks(&mut harness, luma.center(), 2);
        assert_eq!(harness.state().working.luma_nr, 0.0);
    }

    #[test]
    fn settled_color_nr_drag_is_exactly_one_undo_step() {
        use egui_kittest::kittest::Queryable;
        let (app, id) = app_in_develop();
        let mut harness = detail_harness(app, id);
        let initial_rows = harness.state().develop_history.len();
        let rail = harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
            .rect();
        let start = egui::pos2(rail.left() + rail.width() * 0.25, rail.center().y);
        let end = egui::pos2(rail.left() + rail.width() * 0.8, rail.center().y);
        harness.event(egui::Event::PointerMoved(start));
        harness.step();
        harness.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        harness.step();
        assert_eq!(harness.state().develop_history.len(), initial_rows);
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            harness.event(egui::Event::PointerMoved(start.lerp(end, t)));
            harness.step();
            assert_eq!(harness.state().develop_history.len(), initial_rows);
        }
        harness.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        harness.step();

        assert_ne!(harness.state().working.color_nr, 25.0);
        assert_eq!(harness.state().history.undo.len(), 1);
        assert_eq!(harness.state().develop_history.len(), initial_rows + 1);
        assert_eq!(
            harness.state().develop_history[0].action_key,
            "color_noise_reduction"
        );
        harness.state_mut().undo();
        assert_eq!(harness.state().working.color_nr, 25.0);
    }

    #[test]
    fn settled_grade_hue_drag_is_exactly_one_undo_step() {
        use egui_kittest::kittest::Queryable;
        let (app, id) = app_in_develop();
        let mut harness = detail_harness(app, id);
        let initial_rows = harness.state().develop_history.len();
        let rail = harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Grade Hue")
            .rect();
        let start = egui::pos2(rail.left() + rail.width() * 0.1, rail.center().y);
        let end = egui::pos2(rail.left() + rail.width() * 0.65, rail.center().y);
        harness.event(egui::Event::PointerMoved(start));
        harness.step();
        harness.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        harness.step();
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            harness.event(egui::Event::PointerMoved(start.lerp(end, t)));
            harness.step();
            assert_eq!(harness.state().develop_history.len(), initial_rows);
        }
        harness.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        harness.step();

        assert!(harness.state().working.color_grade.shadows.hue > 0.0);
        assert_eq!(harness.state().history.undo.len(), 1);
        assert_eq!(harness.state().develop_history.len(), initial_rows + 1);
        assert_eq!(
            harness.state().develop_history[0].action_key,
            "grade_shadows_hue"
        );
        harness.state_mut().undo();
        assert_eq!(harness.state().working.color_grade.shadows.hue, 0.0);
    }

    fn app_in_develop() -> (RpeApp, rpe_catalog::AssetId) {
        let cat = Catalog::open_in_memory().unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();
        let mut app = RpeApp::new(cat);
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        (app, id)
    }

    #[test]
    fn develop_tool_transition_keeps_exactly_one_canvas_session() {
        let (mut app, _) = app_in_develop();
        for target in [
            DevelopToolMode::Edit,
            DevelopToolMode::Crop,
            DevelopToolMode::Mask,
            DevelopToolMode::Edit,
        ] {
            app.set_develop_tool_mode(target);
            assert!(matches!(
                (target, app.crop_edit.is_some(), app.mask_edit.is_some()),
                (DevelopToolMode::Edit, false, false)
                    | (DevelopToolMode::Crop, true, false)
                    | (DevelopToolMode::Mask, false, true)
            ));
        }
    }

    #[test]
    fn crop_to_mask_confirms_crop_and_mask_to_edit_clears_session() {
        let (mut app, _) = app_in_develop();
        app.set_develop_tool_mode(DevelopToolMode::Crop);
        app.crop_edit.as_mut().unwrap().crop.width = 0.5;
        app.set_develop_tool_mode(DevelopToolMode::Mask);
        assert_eq!(app.working.crop.unwrap().width, 0.5);
        assert!(app.mask_edit.is_some());
        app.set_develop_tool_mode(DevelopToolMode::Edit);
        assert!(app.mask_edit.is_none());
    }

    #[test]
    fn crop_mode_edits_are_undoable_live() {
        let (mut app, _id) = app_in_develop();
        app.enter_crop_mode();

        // A settled crop gesture writes through and lands one undo step.
        app.crop_edit.as_mut().unwrap().crop = Crop {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.5,
            angle: 0.0,
        };
        app.write_through_crop();
        app.commit_edit();
        assert_eq!(app.working.crop.unwrap().width, 0.5);

        // A straighten gesture on top: a second step.
        let c = app.crop_edit.as_ref().unwrap().crop;
        app.crop_edit.as_mut().unwrap().crop = crop::fit_angle(c, 5.0, 1.5);
        app.write_through_crop();
        app.commit_edit();
        assert_eq!(app.working.crop.unwrap().angle, 5.0);

        // Undo inside crop mode peels the straighten off, and the overlay
        // rect follows the undone state.
        app.undo();
        assert_eq!(app.working.crop.unwrap().angle, 0.0);
        assert_eq!(app.crop_edit.as_ref().unwrap().crop.angle, 0.0);
        // …and again back to no crop at all (full-frame overlay).
        app.undo();
        assert_eq!(app.working.crop, None);
        assert!(app.crop_edit.as_ref().unwrap().crop.is_full_frame());

        // Redo replays and the overlay follows forward too.
        app.redo();
        assert_eq!(app.crop_edit.as_ref().unwrap().crop.width, 0.5);

        // Esc reverts to the crop from entry (none), as a real edit.
        app.cancel_crop();
        assert_eq!(app.working.crop, None);
    }

    #[test]
    fn rotate_composes_and_normalizes_to_none_after_a_full_turn() {
        let (mut app, _id) = app_in_develop();

        app.apply_orientation_delta(Orientation::Rotate90);
        app.apply_orientation_delta(Orientation::Rotate90);
        assert_eq!(app.working.orientation, Some(Orientation::Rotate180));

        app.apply_orientation_delta(Orientation::Rotate90);
        app.apply_orientation_delta(Orientation::Rotate90);
        assert_eq!(app.working.orientation, None);
    }

    #[test]
    fn rotate_is_one_undo_step_atomic_with_crop() {
        let (mut app, _id) = app_in_develop();
        app.working.crop = Some(Crop {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        });
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        let steps_before = app.history.undo.len();

        app.apply_orientation_delta(Orientation::Rotate90);
        app.commit_edit();
        assert_eq!(
            app.history.undo.len(),
            steps_before + 1,
            "one press = one undo step"
        );
        assert_eq!(app.working.orientation, Some(Orientation::Rotate90));
        assert_eq!(
            app.working.crop,
            Some(Crop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 0.5,
                angle: 0.0,
            })
        );

        app.undo();
        assert_eq!(app.working.orientation, None);
        assert_eq!(app.working.crop.unwrap().width, 0.5);

        app.redo();
        assert_eq!(app.working.orientation, Some(Orientation::Rotate90));
        assert_eq!(app.working.crop.unwrap().width, 1.0);
    }

    #[test]
    fn rotate_remaps_the_crop_left_half_to_top_half() {
        let (mut app, _id) = app_in_develop();
        app.working.crop = Some(Crop {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        });
        app.stage_working(DevelopAction::Auto);

        app.apply_orientation_delta(Orientation::Rotate90);

        assert_eq!(
            app.working.crop,
            Some(Crop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 0.5,
                angle: 0.0,
            })
        );
    }

    #[test]
    fn rotate_during_crop_mode_remaps_live_without_write_through_clobber() {
        let (mut app, _id) = app_in_develop();
        // A crop already exists when crop mode is entered, so `entered` (the
        // Esc target) captures a real pre-rotate rect rather than `None`.
        // Asymmetric (x != y, w != h) and binary-exact so the remap is exact
        // in f32, not just approximate.
        let pre_mode_crop = Crop {
            x: 0.125,
            y: 0.25,
            width: 0.25,
            height: 0.5,
            angle: 0.0,
        };
        app.working.crop = Some(pre_mode_crop);
        app.stage_working(DevelopAction::Auto);
        app.enter_crop_mode();
        assert_eq!(app.crop_edit.as_ref().unwrap().entered, Some(pre_mode_crop));

        app.crop_edit.as_mut().unwrap().crop = Crop {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        };
        app.crop_edit.as_mut().unwrap().ratio = crop::AspectRatio::Ratio(4, 3);
        app.crop_edit.as_mut().unwrap().locked = true;
        app.write_through_crop();
        app.commit_edit();

        app.apply_orientation_delta(Orientation::Rotate90);

        let edit = app.crop_edit.as_ref().unwrap();
        assert_eq!(
            edit.crop,
            Crop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 0.5,
                angle: 0.0,
            }
        );
        assert_eq!(edit.ratio, crop::AspectRatio::Ratio(3, 4));
        assert!(edit.active.is_none());

        // The end-of-frame write-through must be a no-op: working.crop and
        // edit.crop were remapped identically, so nothing clobbers.
        let before = app.working.crop;
        app.write_through_crop();
        assert_eq!(app.working.crop, before);
        assert_eq!(
            app.working.crop,
            settings_crop(app.crop_edit.as_ref().unwrap().crop)
        );

        // Cancel restores the remapped entry rect, not the stale pre-rotate one.
        app.cancel_crop();
        assert_eq!(
            app.working.crop,
            Some(Crop {
                x: 0.25,
                y: 0.125,
                width: 0.5,
                height: 0.25,
                angle: 0.0,
            })
        );
    }

    #[test]
    fn mirror_flips_the_straighten_angle_sign() {
        let (mut app, _id) = app_in_develop();
        app.working.crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.5,
            angle: 5.0,
        });
        app.stage_working(DevelopAction::Auto);

        app.apply_orientation_delta(Orientation::MirrorHorizontal);

        assert_eq!(app.working.crop.unwrap().angle, -5.0);
    }

    #[test]
    fn before_after_state_models_hold_toggle_and_shells_separately() {
        let mut state = BeforeAfter::default();
        assert_eq!(state.display(), DisplayImage::After);
        assert!(!state.needs_before());

        state.holding_before = true;
        assert_eq!(state.display(), DisplayImage::Before);
        assert!(state.needs_before());

        state.holding_before = false;
        state.toggled_before = true;
        assert_eq!(state.display(), DisplayImage::Before);

        state.set_shell(ComparisonShell::Wipe);
        assert_eq!(state.display(), DisplayImage::After);
        assert!(state.needs_before());

        state.set_shell(ComparisonShell::Split);
        assert!(state.needs_before());
    }

    #[test]
    fn undo_redo_roundtrips_adjustments() {
        let (mut app, id) = app_in_develop();

        // Two settled edits (each a finished "drag").
        app.working.exposure = 1.0;
        app.commit_edit();
        app.working.contrast = 50.0;
        app.commit_edit();

        // Undo peels them back in order.
        app.undo();
        assert_eq!(app.working.contrast, 0.0);
        assert_eq!(app.working.exposure, 1.0);
        app.undo();
        assert_eq!(app.working.exposure, 0.0);

        // Redo re-applies, and the result persists to the catalog.
        app.redo();
        app.redo();
        assert_eq!(app.working.contrast, 50.0);
        assert_eq!(
            app.session
                .catalog
                .get(id)
                .unwrap()
                .unwrap()
                .develop
                .contrast,
            50.0
        );

        // A fresh edit after an undo discards the redo stack.
        app.undo();
        app.working.whites = 20.0;
        app.commit_edit();
        assert!(app.history.redo.is_empty());
    }

    #[test]
    fn drag_coalesces_into_one_undo_step() {
        let (mut app, _id) = app_in_develop();

        // Several mid-drag changes with no settle between them...
        app.working.exposure = 0.2;
        app.working.exposure = 0.5;
        app.working.exposure = 0.9;
        // ...then the drag is released.
        app.commit_edit();

        assert_eq!(app.history.undo.len(), 1, "one drag = one undo step");
        app.undo();
        assert_eq!(app.working.exposure, 0.0);
    }

    #[test]
    fn explicit_develop_actions_each_append_one_truthful_event() {
        let (mut app, _) = app_in_develop();
        let baseline = app.develop_history.len();

        app.working.crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
            angle: 0.0,
        });
        app.stage_working(DevelopAction::Crop);
        app.commit_edit();
        app.apply_orientation_delta(Orientation::Rotate90);
        app.working
            .masks
            .push(Mask::from_geometry(default_linear_geometry()));
        app.stage_working(DevelopAction::Mask);
        app.commit_edit();
        app.working = DevelopSettings::default();
        app.stage_working(DevelopAction::Reset);
        app.commit_edit();
        app.undo();
        app.redo();

        let keys: Vec<_> = app
            .develop_history
            .iter()
            .take(6)
            .map(|entry| entry.action_key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["redo", "undo", "reset", "mask", "rotate_right", "crop"]
        );
        assert_eq!(app.develop_history.len(), baseline + 6);
        assert_eq!(app.working, DevelopSettings::default());
        // This test never switches Develop versions, so Primary is still the
        // active version — asserting through `active_develop_version` (what
        // the real app now reads via `sync_working`/`persist_working`, #276)
        // rather than `primary_version` keeps this test honest about the
        // actual code path instead of a coincidentally-equal fallback.
        assert_eq!(
            app.session
                .catalog
                .active_develop_version(app.working_id.unwrap())
                .unwrap()
                .develop,
            app.working
        );
    }

    #[test]
    fn history_survives_photo_switch_and_file_backed_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("history.sqlite");
        let first_id;
        {
            let catalog = Catalog::open(&db).unwrap();
            first_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
            let second_id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
            let mut app = RpeApp::new(catalog);
            app.session.set_active(first_id);
            app.session.enter_module(Module::Develop);
            app.sync_working();
            app.working.exposure = 1.25;
            app.stage_working(DevelopAction::Auto);
            app.commit_edit();
            assert_eq!(app.develop_history.len(), 2);

            app.session.set_active(second_id);
            app.sync_working();
            assert_eq!(app.working.exposure, 0.0);
            app.session.set_active(first_id);
            app.sync_working();
            assert_eq!(app.working.exposure, 1.25);
            assert_eq!(app.develop_history.len(), 2);
        }

        let catalog = Catalog::open(&db).unwrap();
        let mut reopened = RpeApp::new(catalog);
        reopened.session.set_active(first_id);
        reopened.session.enter_module(Module::Develop);
        reopened.sync_working();
        assert_eq!(reopened.working.exposure, 1.25);
        assert_eq!(reopened.develop_history.len(), 2);
        assert_eq!(reopened.develop_history[0].label, "Exposure +1.25");
        assert!(reopened.history.undo.is_empty(), "redo is session-only");
    }

    #[test]
    fn restoring_older_history_appends_and_restores_the_complete_state() {
        let (mut app, _) = app_in_develop();
        let crop = Crop {
            x: 0.125,
            y: 0.25,
            width: 0.5,
            height: 0.5,
            angle: 4.0,
        };
        app.working.crop = Some(crop);
        app.working.orientation = Some(Orientation::Rotate90);
        app.working
            .masks
            .push(Mask::from_geometry(default_radial_geometry()));
        app.stage_working(DevelopAction::Mask);
        app.commit_edit();
        let source_id = app.develop_history[0].id;

        app.working = DevelopSettings::default();
        app.stage_working(DevelopAction::Reset);
        app.commit_edit();
        let later_id = app.develop_history[0].id;
        let before = app.develop_history.len();

        app.restore_history_entry(source_id);
        assert_eq!(app.develop_history.len(), before + 1);
        assert_eq!(app.develop_history[0].action_key, "restore_history");
        assert_eq!(app.develop_history[0].source_history_id, Some(source_id));
        assert!(app.develop_history.iter().any(|entry| entry.id == later_id));
        assert_eq!(app.working.crop, Some(crop));
        assert_eq!(app.working.orientation, Some(Orientation::Rotate90));
        assert_eq!(app.working.masks.len(), 1);
        assert_eq!(app.history.settled, app.working);
    }

    #[test]
    fn catalog_error_is_visible_and_does_not_advance_settled_or_cache() {
        let (mut app, id) = app_in_develop();
        let settled = app.history.settled.clone();
        let history_len = app.develop_history.len();
        app.working.exposure = 2.0;
        app.stage_working(DevelopAction::Auto);
        assert_eq!(app.asset(id).unwrap().develop.exposure, 2.0);

        app.session.catalog.remove_asset(id).unwrap();
        app.commit_edit();

        assert_eq!(app.working.exposure, 2.0, "working remains retryable");
        assert_eq!(app.history.settled, settled);
        assert!(app.history.undo.is_empty());
        assert_eq!(app.develop_history.len(), history_len);
        assert_eq!(app.asset(id).unwrap().develop, settled);
        assert!(app.status.contains("Couldn't save Develop edit"));
        assert!(app.status.contains("retry"));
    }
    /// A [`fake_asset`] variant at a distinct path/hash so several can coexist
    /// in one catalog (import dedups on both).
    fn fake_asset_n(n: usize) -> NewAsset {
        let mut a = fake_asset();
        a.path = format!("/photos/{n}.arw").into();
        a.filename = format!("{n}.arw");
        a.content_hash = format!("hash-{n}");
        a
    }

    fn app_with_asset_path(path: &Path) -> (RpeApp, rpe_catalog::AssetId) {
        let cat = Catalog::open_in_memory().unwrap();
        let mut asset = fake_asset();
        asset.path = path.to_path_buf();
        asset.filename = path.file_name().unwrap().to_string_lossy().into_owned();
        asset.content_hash = "path-specific-hash".into();
        let id = cat.insert_asset(&asset).unwrap();
        let mut app = RpeApp::new(cat);
        app.session.set_active(id);
        app.sync_working();
        (app, id)
    }

    /// An app in Develop with `n` photos, active on the first.
    fn app_with_photos(n: usize) -> (RpeApp, Vec<rpe_catalog::AssetId>) {
        let cat = Catalog::open_in_memory().unwrap();
        let ids: Vec<_> = (0..n)
            .map(|i| cat.insert_asset(&fake_asset_n(i)).unwrap())
            .collect();
        let mut app = RpeApp::new(cat);
        app.session.set_active(ids[0]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        (app, ids)
    }

    #[test]
    fn preset_apply_is_scoped_undoable_and_persists_through_catalog_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let catalog_path = temp.path().join("catalog.rpedb");
        let settings_path = temp.path().join("config").join("settings.json");
        let asset_id;
        let before;

        {
            let catalog = Catalog::open(&catalog_path).unwrap();
            asset_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
            let mut app = RpeApp::new_with_settings_path(catalog, Some(settings_path.clone()));
            app.session.set_active(asset_id);
            app.session.enter_module(Module::Develop);
            app.sync_working();

            app.working.exposure = 3.0;
            app.working.contrast = 70.0;
            app.working.crop = Some(Crop::default());
            app.working.orientation = Some(Orientation::Rotate90);
            app.working.masks = vec![Mask::from_geometry(MaskGeometry::Brush {
                strokes: Vec::new(),
            })];
            app.stage_working(DevelopAction::Auto);
            app.commit_edit();
            before = app.working.clone();
            app.history.undo.clear();

            let preset = DevelopPreset::built_ins()
                .into_iter()
                .find(|preset| preset.name == "Vivid Color")
                .unwrap();
            app.apply_develop_preset(&preset);

            assert_eq!(app.working.contrast, 15.0);
            assert_eq!(app.working.vibrance, 25.0);
            assert_eq!(
                app.working.exposure, 0.0,
                "applying replaces/resets every field in the declared scope"
            );
            assert_eq!(app.working.crop, before.crop);
            assert_eq!(app.working.orientation, before.orientation);
            assert_eq!(app.working.masks, before.masks);
            assert_eq!(app.history.undo, vec![before.clone()]);
            assert_eq!(app.develop_history[0].action_key, "apply_preset");
            assert_eq!(app.develop_history[0].label, "Develop preset applied");

            app.undo();
            assert_eq!(
                app.working, before,
                "one undo restores the complete prior state"
            );
            app.redo();
            assert_eq!(app.working.contrast, 15.0);
        }

        let catalog = Catalog::open(&catalog_path).unwrap();
        let mut reopened = RpeApp::new_with_settings_path(catalog, Some(settings_path));
        reopened.session.set_active(asset_id);
        reopened.session.enter_module(Module::Develop);
        reopened.sync_working();
        assert_eq!(reopened.working.contrast, 15.0);
        assert_eq!(reopened.working.vibrance, 25.0);
        assert_eq!(reopened.working.crop, before.crop);
        assert_eq!(reopened.working.masks.len(), before.masks.len());
        assert_eq!(
            reopened.working.masks[0].adjustments,
            before.masks[0].adjustments,
            "catalog reopen may add the existing crop anchor, but the preset must preserve mask adjustments"
        );
    }

    #[test]
    fn preset_ui_exposes_apply_save_rename_and_delete_lifecycle() {
        use egui_kittest::kittest::Queryable;

        let temp = tempfile::tempdir().unwrap();
        let settings_path = temp.path().join("config").join("settings.json");
        let catalog = Catalog::open_in_memory().unwrap();
        let asset_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
        let mut app = RpeApp::new_with_settings_path(catalog, Some(settings_path.clone()));
        app.session.set_active(asset_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.working.exposure = 1.25;
        app.preset_name_input = "UI Look".to_string();

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.preset_controls(ui),
            app,
        );
        harness.set_size(egui::vec2(520.0, 500.0));
        harness.run();

        harness.get_by_label("Save current").click();
        harness.run();
        assert_eq!(harness.state().presets.users()[0].name, "UI Look");
        assert_eq!(
            harness.state().presets.users()[0].payload.settings.exposure,
            1.25
        );

        harness.get_by_role(egui::accesskit::Role::ComboBox).click();
        harness.run();
        harness.get_by_label("Vivid Color").click();
        harness.run();
        assert_eq!(harness.state().working.contrast, 15.0);
        assert_eq!(harness.state().working.vibrance, 25.0);
        assert_eq!(
            harness.state().develop_history[0].action_key,
            "apply_preset"
        );

        harness.get_by_label("Manage user presets").click();
        harness.run();
        harness.get_by_label("Rename").click();
        harness.run();
        harness.state_mut().preset_rename_input = "Renamed Look".to_string();
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(harness.state().presets.users()[0].name, "Renamed Look");

        harness.get_by_label("Delete").click();
        harness.run();
        assert!(harness.state().presets.users().is_empty());

        let (reloaded, warning) = PresetLibrary::load(Some(&settings_path));
        assert_eq!(warning, None);
        assert!(reloaded.users().is_empty(), "delete persists to disk");
    }

    #[test]
    fn preset_file_validation_error_is_visible_in_app_status() {
        let temp = tempfile::tempdir().unwrap();
        let settings_path = temp.path().join("config").join("settings.json");
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        std::fs::write(
            settings_path.parent().unwrap().join("develop-presets.json"),
            r#"{"schema_version":999,"presets":[]}"#,
        )
        .unwrap();

        let app =
            RpeApp::new_with_settings_path(Catalog::open_in_memory().unwrap(), Some(settings_path));
        assert!(app.status.contains("Couldn't load Develop presets"));
        assert!(app.status.contains("unsupported preset library schema"));
        assert_eq!(
            app.presets.built_ins().len(),
            3,
            "bad user data must not take away safe built-ins"
        );
    }

    #[test]
    fn the_ai_select_menu_offers_every_target_in_the_new_mask_row() {
        // The menu is the only way to reach an AI selection now that the
        // Subject/Background buttons are gone (#236), so pin that opening it
        // really lists all eight entries. Deliberately does not *click* one: a
        // click starts the real worker, which would fetch a 187 MB model before
        // it could fail on the fake asset's path.
        use egui_kittest::kittest::Queryable;
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.masking_controls(ui),
            app,
        );
        harness.set_size(egui::vec2(400.0, 700.0));
        harness.run();

        // The entries live in a popup, so the menu must be opened first.
        harness.get_by_label("AI Select ⏷").click();
        harness.run();

        for ai in subject_select::AiTarget::ALL {
            harness.get_by_label(ai.label());
        }
        assert!(
            !harness.state().subject.is_busy(),
            "opening the menu must not start a job"
        );
    }

    #[test]
    fn a_labeled_raster_shows_its_target_in_the_mask_list() {
        // The mask list used to hardcode "Subject" for every raster; now it
        // names the selection that baked it, and still says "Subject" for
        // pre-#236 catalogs that carry no source.
        let cov = [1.0f32, 0.0];
        assert_eq!(
            geometry_label(&MaskGeometry::raster_from_coverage_with_source(
                2,
                1,
                &cov,
                Some(rpe_core::RasterSource::Sky),
            )),
            "Sky"
        );
        assert_eq!(
            geometry_label(&MaskGeometry::raster_from_coverage_with_source(
                2,
                1,
                &cov,
                Some(rpe_core::RasterSource::Building),
            )),
            "Building"
        );
        assert_eq!(
            geometry_label(&MaskGeometry::raster_from_coverage(2, 1, &cov)),
            "Subject",
            "a sourceless raster predates targets and was a Subject selection"
        );
    }

    #[test]
    fn img_uv_inverts_the_image_rect() {
        // Screen point -> normalized frame coord, the inverse of the image
        // rect the preview paints under (any) zoom/pan.
        let r = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
        assert_eq!(img_uv(r, egui::pos2(10.0, 20.0)), [0.0, 0.0]);
        assert_eq!(img_uv(r, egui::pos2(210.0, 120.0)), [1.0, 1.0]);
        assert_eq!(img_uv(r, egui::pos2(110.0, 70.0)), [0.5, 0.5]);
        // Off-image is allowed (a stroke may spill past the frame edge).
        let uv = img_uv(r, egui::pos2(0.0, 0.0));
        assert!(uv[0] < 0.0 && uv[1] < 0.0);
    }

    #[test]
    fn oriented_from_view_inverts_the_view_crop() {
        // #270: `view.final_dims(ow, oh)` must recover the displayed `full`
        // size `oriented_from_view` was derived from — the self-consistency
        // the mask-anchor mapping relies on.
        let view = Crop {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.3,
            angle: 0.0,
        };
        let full = egui::vec2(320.0, 240.0);
        let (ow, oh) = oriented_from_view(full, view);
        let recovered = view.final_dims(ow, oh);
        assert!(
            (recovered.0 - full.x).abs() < 1e-3 && (recovered.1 - full.y).abs() < 1e-3,
            "recovered {recovered:?}, expected {full:?}"
        );
    }

    #[test]
    fn new_components_are_anchored_to_the_current_crop() {
        // #270: every authoring site anchors a fresh component to the crop
        // active right now, so a mask created and re-cropped in the same
        // session (before any save) is fixed too, not just a loaded catalog.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        let crop = Crop {
            x: 0.1,
            y: 0.05,
            width: 0.7,
            height: 0.6,
            angle: 3.0,
        };
        app.working.crop = Some(crop);

        app.add_geometry_mask(default_linear_geometry());
        assert_eq!(
            app.working.masks[0].components[0].anchor,
            Some(crop),
            "add_geometry_mask must anchor to the current crop"
        );

        app.add_component(default_radial_geometry(), CombineOp::Add);
        let ci = app.working.masks[0].components.len() - 1;
        assert_eq!(
            app.working.masks[0].components[ci].anchor,
            Some(crop),
            "add_component must anchor to the current crop"
        );
    }

    #[test]
    fn handle_drag_lands_on_content_for_a_component_anchored_under_an_older_crop() {
        // #270: a component authored under crop A must still take a handle
        // drag onto the correct *content* position after the current crop
        // moves to B — the drag's display-space uv maps through the anchor,
        // not straight into the geometry.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        let anchor = app.working.masks[0].components[0]
            .anchor
            .expect("just-authored component is anchored");
        assert_eq!(anchor, Crop::default(), "authored at the full-frame crop");

        // Re-crop after authoring: tighter and aspect-changed vs. the anchor.
        let view = Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 0.5,
            angle: 0.0,
        };
        app.working.crop = Some(view);

        let full = egui::vec2(400.0, 300.0);
        let display_uv = [0.5, 0.5]; // the point the user actually clicked
        let anchor_uv = app.to_anchor_uv(display_uv, full);
        app.drag_mask_handle(MaskHandle::LinearStart, anchor_uv);

        let MaskGeometry::Linear { start, .. } = app.working.masks[0].components[0].geometry else {
            panic!("expected Linear geometry");
        };
        assert_eq!(start, anchor_uv, "drag writes the anchor-space coordinate");

        // That anchor-space coordinate must map back to the exact content
        // point the user clicked, through the current view.
        let (ow, oh) = oriented_from_view(full, view);
        let back_to_display = anchor.remap_uv(&view, start, ow, oh);
        assert!(
            (back_to_display[0] - display_uv[0]).abs() < 1e-4
                && (back_to_display[1] - display_uv[1]).abs() < 1e-4,
            "handle must land on the clicked content point: {back_to_display:?}"
        );
    }

    #[test]
    fn overlay_cache_invalidates_when_the_crop_changes() {
        // #270: the overlay's coverage now depends on the view crop, so a
        // crop change alone — the mask value itself unchanged — must still
        // invalidate the cached texture rather than serving a stale one.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_radial_geometry());
        let id = app.session.active_id().expect("active test asset");
        let path = app.asset(id).expect("test asset").path.clone();
        let version = app.working_version.expect("sync_working loaded a version");
        app.preview.seed_mask_coverage_for_test(
            id,
            version,
            &path,
            0,
            RenderedMaskCoverage {
                width: 2,
                height: 2,
                coverage: vec![1.0; 4],
            },
        );

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 150.0));
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.mask_interact_and_paint(ui, &ctx, rect, rect);
            },
            app,
        );
        harness.step();

        let view_a = harness
            .state()
            .mask_edit
            .as_ref()
            .and_then(|e| e.overlay.as_ref())
            .map(|o| o.view)
            .expect("overlay must build on the first frame");
        assert_eq!(view_a, Crop::default(), "starts at the identity crop");

        // Change the crop; the mask itself is untouched.
        let new_crop = Crop {
            x: 0.1,
            y: 0.1,
            width: 0.6,
            height: 0.5,
            angle: 0.0,
        };
        harness.state_mut().working.crop = Some(new_crop);
        harness.step();

        let view_b = harness
            .state()
            .mask_edit
            .as_ref()
            .and_then(|e| e.overlay.as_ref())
            .map(|o| o.view)
            .expect("overlay must still exist");
        assert_eq!(
            view_b, new_crop,
            "overlay cache must rebuild against the new view crop"
        );
    }

    #[test]
    fn middle_drag_delta_pans_only_with_middle_down_over_the_preview() {
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 150.0));
        let inside = egui::pos2(100.0, 75.0);
        let outside = egui::pos2(400.0, 75.0);
        let delta = egui::vec2(12.0, -8.0);

        // Middle held, pointer over the preview -> pans by the frame delta.
        assert_eq!(
            middle_drag_delta(true, Some(inside), area, delta),
            delta,
            "middle-drag over the preview pans"
        );
        // No middle button -> no pan (so a primary paint drag never pans).
        assert_eq!(
            middle_drag_delta(false, Some(inside), area, delta),
            egui::Vec2::ZERO,
            "primary/no-button drag does not pan"
        );
        // Pointer off the preview -> no pan.
        assert_eq!(
            middle_drag_delta(true, Some(outside), area, delta),
            egui::Vec2::ZERO,
            "middle-drag off the preview does not pan"
        );
        // No pointer position -> no pan.
        assert_eq!(middle_drag_delta(true, None, area, delta), egui::Vec2::ZERO);
    }

    #[test]
    fn painting_after_zoom_and_pan_maps_to_the_panned_frame() {
        // The AC's core: with the view zoomed in and then panned (as a middle
        // drag does), a brush press at a fixed screen point must map to the
        // normalized frame coord under the *panned* image rect — and panning
        // must actually move that mapping.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();

        let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
        let full = egui::vec2(400.0, 300.0);
        let ppp = 1.0;
        let screen = egui::pos2(200.0, 150.0); // viewport center

        // Fit first (caches the frame so zoom_by/pan have geometry to work with),
        // then zoom to 200%.
        app.zoom.image_rect(viewport, full, ppp);
        app.zoom.zoom_by(2.0, None);
        let zoomed_rect = app.zoom.image_rect(viewport, full, ppp);
        assert!(!app.zoom.is_fit(), "zoomed in");
        let before_center = app.zoom.center();
        let uv_before = img_uv(zoomed_rect, screen);

        // Pan right/down by (40, 30) points — the same call the middle-drag makes.
        app.zoom.pan(egui::vec2(40.0, 30.0));
        let panned_rect = app.zoom.image_rect(viewport, full, ppp);

        // The pan shifted the pinned center and moved the image rect on screen.
        assert_ne!(app.zoom.center(), before_center, "pan moved the view");
        assert!(
            (panned_rect.left() - zoomed_rect.left() - 40.0).abs() < 0.5
                && (panned_rect.top() - zoomed_rect.top() - 30.0).abs() < 0.5,
            "image rect tracked the pan delta"
        );

        // A brush press at the same screen point now lands at a different, and
        // correct, normalized coord — proving painting tracks the pan.
        app.brush_begin(panned_rect, screen);
        let landed = brush_strokes(&app, 0)[0].points[0].pos;
        assert_eq!(landed, img_uv(panned_rect, screen));
        assert_ne!(
            landed, uv_before,
            "the same screen point maps differently after panning"
        );
    }

    /// The first component's strokes, or a panic if it isn't a brush.
    fn brush_strokes(app: &RpeApp, idx: usize) -> &[BrushStroke] {
        match &app.working.masks[idx].components[0].geometry {
            MaskGeometry::Brush { strokes } => strokes,
            _ => panic!("expected a brush component"),
        }
    }

    #[test]
    fn a_brush_stroke_creates_the_mask_and_lands_as_one_undo_step() {
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());
        assert!(
            app.working.masks.is_empty(),
            "no mask until the first stroke"
        );

        // A press+drag over a 100x100 image, then release.
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        app.brush_begin(r, egui::pos2(50.0, 50.0));
        app.brush_extend(r, egui::pos2(60.0, 50.0));
        app.brush_extend(r, egui::pos2(70.0, 50.0));

        // One mask, one stroke, three samples mapped to normalized coords.
        assert_eq!(
            app.working.masks.len(),
            1,
            "the first stroke created a mask"
        );
        assert_eq!(app.mask_edit.as_ref().unwrap().active, Some(0));
        let strokes = brush_strokes(&app, 0);
        assert_eq!(strokes.len(), 1, "one stroke");
        assert_eq!(strokes[0].points.len(), 3, "three samples");
        assert_eq!(strokes[0].points[0].pos, [0.5, 0.5]);
        assert_eq!(strokes[0].points[2].pos, [0.7, 0.5]);
        // Brush params were captured onto the stroke.
        assert_eq!(strokes[0].size, BrushParams::default().size);

        // Releasing the pointer commits the whole stroke as a single undo step.
        app.commit_edit();
        assert_eq!(app.history.undo.len(), 1, "the stroke is one undo step");

        // Undo removes the stroke (and the mask created with it); the session
        // re-points to "no active mask".
        app.undo();
        assert!(app.working.masks.is_empty(), "undo removed the stroke+mask");
        assert_eq!(app.mask_edit.as_ref().unwrap().active, None);

        // A local-adjustment edit on a mask is its own undo step.
        app.redo();
        assert_eq!(app.working.masks.len(), 1);
        app.working.masks[0].adjustments.exposure = 1.0;
        app.commit_edit();
        assert_eq!(
            app.history.undo.len(),
            2,
            "the slider edit is a second step"
        );
    }

    #[test]
    fn mask_color_and_effects_sliders_are_present() {
        // The masking panel must expose Lightroom's mask Color group and
        // Dehaze, not just tone. `slider_description_is_complete` separately
        // guarantees each of them carries a tooltip.
        use egui_kittest::kittest::{NodeT, Queryable};
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        // The adjustments block only renders once a mask exists.
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        app.brush_begin(r, egui::pos2(50.0, 50.0));
        app.brush_extend(r, egui::pos2(55.0, 50.0));

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.masking_controls(ui),
            app,
        );
        harness.set_size(egui::vec2(400.0, 1200.0));
        harness.run();
        let labels: Vec<String> = harness
            .query_all_by_role(egui::accesskit::Role::Slider)
            .filter_map(|n| n.accesskit_node().label())
            .collect();
        for want in ["Temp", "Tint", "Hue", "Dehaze"] {
            assert!(
                labels.iter().any(|l| l == want),
                "masking panel is missing the {want} slider; found {labels:?}"
            );
        }
    }

    #[test]
    fn mask_color_slider_edit_is_one_undo_step() {
        // Same settle-per-step contract the tone sliders already have: the
        // panel's shared `changed` flag routes every new slider through one
        // `stage_working(DevelopAction::Mask)`.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        app.brush_begin(r, egui::pos2(50.0, 50.0));
        app.brush_extend(r, egui::pos2(55.0, 50.0));
        app.commit_edit();
        let before = app.history.undo.len();

        app.working.masks[0].adjustments.dehaze = 40.0;
        app.working.masks[0].adjustments.temp = -25.0;
        app.commit_edit();
        assert_eq!(
            app.history.undo.len(),
            before + 1,
            "one settle of the color/effects sliders is one undo step"
        );
    }

    #[test]
    fn auto_mask_checkbox_applies_to_subsequent_strokes_only() {
        // AC4: ticking "Auto Mask" mid-session must not retroactively re-gate
        // strokes already painted — only strokes painted after the click carry
        // it.
        use egui_kittest::kittest::Queryable;
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();

        // First stroke, painted with the brush's default (Auto Mask off)
        // params, directly — `masking_controls` only shows the brush block
        // once a brush component exists, so this must come before the
        // harness renders it.
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        app.brush_begin(r, egui::pos2(50.0, 50.0));
        app.brush_extend(r, egui::pos2(55.0, 50.0));

        // Drive the real checkbox through kittest.
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.masking_controls(ui),
            app,
        );
        harness.set_size(egui::vec2(400.0, 600.0));
        harness.run();
        harness.get_by_label("Auto Mask").click();
        harness.run();
        assert!(
            harness.state().mask_edit.as_ref().unwrap().brush.auto_mask,
            "the checkbox click must flip the session-remembered brush param"
        );

        // Second stroke, painted after the click, through the harness's owned
        // app state.
        harness.state_mut().brush_begin(r, egui::pos2(70.0, 50.0));
        harness.state_mut().brush_extend(r, egui::pos2(75.0, 50.0));

        let strokes = brush_strokes(harness.state(), 0);
        assert_eq!(strokes.len(), 2, "two strokes painted");
        assert!(
            !strokes[0].auto_mask,
            "the first stroke predates the checkbox click"
        );
        assert!(
            strokes[1].auto_mask,
            "the second stroke was painted after ticking Auto Mask"
        );
    }

    #[test]
    fn one_click_starts_a_linear_mask_without_a_brush_detour() {
        // From a cold develop panel (no mask session), the Linear entry enters
        // masking AND creates the gradient in a single action — no Brush click.
        let (mut app, _ids) = app_with_photos(1);
        assert!(app.mask_edit.is_none(), "cold panel: not masking");
        assert!(app.working.masks.is_empty());

        app.start_geometry_mask(default_linear_geometry());

        assert!(app.mask_edit.is_some(), "entered masking");
        assert_eq!(app.working.masks.len(), 1, "one mask created");
        assert!(
            matches!(
                app.working.masks[0].components[0].geometry,
                MaskGeometry::Linear { .. }
            ),
            "it is a linear gradient"
        );
        assert_eq!(
            app.mask_edit.as_ref().unwrap().active,
            Some(0),
            "the new mask is selected, handles ready to drag"
        );
    }

    #[test]
    fn one_click_starts_a_radial_mask_without_a_brush_detour() {
        let (mut app, _ids) = app_with_photos(1);
        app.start_geometry_mask(default_radial_geometry());
        assert!(app.mask_edit.is_some());
        assert_eq!(app.working.masks.len(), 1);
        assert!(matches!(
            app.working.masks[0].components[0].geometry,
            MaskGeometry::Radial { .. }
        ));
        assert_eq!(app.mask_edit.as_ref().unwrap().active, Some(0));
    }

    #[test]
    fn brush_entry_still_starts_an_empty_paintable_session() {
        // Brush entry keeps its old behavior: enter masking, but create no mask
        // until the first stroke.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some(), "entered masking");
        assert!(
            app.working.masks.is_empty(),
            "no mask until the first brush stroke"
        );
    }

    #[test]
    fn one_click_gradient_entry_is_a_noop_while_cropping() {
        // Crop owns the pointer and is mutually exclusive with masking, so the
        // gradient entry must not open masking or create a mask mid-crop.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_crop_mode();
        assert!(app.crop_edit.is_some());
        app.start_geometry_mask(default_linear_geometry());
        assert!(app.mask_edit.is_none(), "still cropping, not masking");
        assert!(app.working.masks.is_empty(), "no mask created mid-crop");
    }

    /// A tiny baked raster standing in for a real inference result.
    fn subject_raster() -> MaskGeometry {
        MaskGeometry::raster_from_coverage(2, 2, &[1.0, 0.0, 0.0, 1.0])
    }

    fn subject_target(
        asset: rpe_catalog::AssetId,
        kind: subject_select::SubjectTargetKind,
    ) -> subject_select::SubjectTarget {
        subject_select::SubjectTarget {
            asset,
            kind,
            op: CombineOp::Add,
            ai: subject_select::AiTarget::Subject,
            anchor: Crop::default(),
        }
    }

    #[test]
    fn select_subject_result_lands_as_a_new_mask_and_one_undo_step() {
        let (mut app, ids) = app_with_photos(1);
        app.enter_mask_mode();

        // Hand-driven worker: the test injects the outcome, no thread/model.
        let (selector, tx) = subject_select::hand_driven(subject_target(
            ids[0],
            subject_select::SubjectTargetKind::NewMask,
        ));
        app.subject = selector;
        tx.send(subject_select::SubjectMsg::Done(subject_raster()))
            .unwrap();
        app.pump_subject_select();

        assert_eq!(app.working.masks.len(), 1, "the raster landed as a mask");
        assert!(matches!(
            app.working.masks[0].components[0].geometry,
            MaskGeometry::Raster { .. }
        ));
        assert_eq!(
            app.mask_edit.as_ref().unwrap().active,
            Some(0),
            "the new mask is selected"
        );
        app.commit_edit();
        assert_eq!(app.history.undo.len(), 1, "one undo step");
        app.undo();
        assert!(
            app.working.masks.is_empty(),
            "undo removes the subject mask"
        );
    }

    #[test]
    fn select_subject_attaches_to_the_target_mask_even_when_not_active() {
        let (mut app, ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_brush_mask(); // mask 0 — the subject target
        app.add_brush_mask(); // mask 1 — becomes active
        assert_eq!(app.mask_edit.as_ref().unwrap().active, Some(1));

        let (selector, tx) = subject_select::hand_driven(subject_target(
            ids[0],
            subject_select::SubjectTargetKind::AddToMask(0),
        ));
        app.subject = selector;
        tx.send(subject_select::SubjectMsg::Done(subject_raster()))
            .unwrap();
        app.pump_subject_select();

        assert_eq!(
            app.working.masks[0].components.len(),
            2,
            "the raster joined mask 0"
        );
        assert!(matches!(
            app.working.masks[0].components[1].geometry,
            MaskGeometry::Raster { .. }
        ));
        assert_eq!(app.working.masks[1].components.len(), 1, "mask 1 untouched");
        assert_eq!(
            app.mask_edit.as_ref().unwrap().active,
            Some(1),
            "selection stays where the user is"
        );
    }

    #[test]
    fn select_subject_for_a_left_photo_is_discarded() {
        let (mut app, ids) = app_with_photos(2);
        app.enter_mask_mode();

        let (selector, tx) = subject_select::hand_driven(subject_target(
            ids[0],
            subject_select::SubjectTargetKind::NewMask,
        ));
        app.subject = selector;
        // The user moves to another photo while inference runs.
        app.session.set_active(ids[1]);
        app.sync_working();

        tx.send(subject_select::SubjectMsg::Done(subject_raster()))
            .unwrap();
        app.pump_subject_select();

        assert!(
            app.working.masks.is_empty(),
            "a stale result must not attach to the wrong photo"
        );
        assert!(app.status.contains("discarded"), "the drop is surfaced");
    }

    #[test]
    fn select_subject_falls_back_to_a_new_mask_when_the_target_mask_is_gone() {
        let (mut app, ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_brush_mask();

        let (selector, tx) = subject_select::hand_driven(subject_target(
            ids[0],
            subject_select::SubjectTargetKind::AddToMask(0),
        ));
        app.subject = selector;
        app.delete_active_mask(); // target vanishes mid-flight

        tx.send(subject_select::SubjectMsg::Done(subject_raster()))
            .unwrap();
        app.pump_subject_select();

        assert_eq!(
            app.working.masks.len(),
            1,
            "the result lands as a fresh mask instead of being dropped"
        );
        assert!(matches!(
            app.working.masks[0].components[0].geometry,
            MaskGeometry::Raster { .. }
        ));
    }

    #[test]
    fn select_subject_failure_surfaces_in_the_panel() {
        let (mut app, ids) = app_with_photos(1);
        let (selector, tx) = subject_select::hand_driven(subject_target(
            ids[0],
            subject_select::SubjectTargetKind::NewMask,
        ));
        app.subject = selector;
        tx.send(subject_select::SubjectMsg::Failed("download failed".into()))
            .unwrap();
        app.pump_subject_select();
        assert_eq!(app.subject_error.as_deref(), Some("download failed"));
        assert!(app.working.masks.is_empty());
    }

    #[test]
    fn entering_crop_cancels_masking() {
        // Locks the existing exclusivity (enter_crop_mode clears mask_edit) so a
        // refactor can't silently regress it.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());
        app.enter_crop_mode();
        assert!(app.mask_edit.is_none(), "entering crop leaves masking");
        assert!(app.crop_edit.is_some());
    }

    #[test]
    fn switching_to_before_after_cancels_masking() {
        // Any comparison that leaves the plain after-view exits masking: the
        // Single "show before" toggle and the Wipe/Split shells.
        let (mut app, _ids) = app_with_photos(1);

        // Single-shell "show before" toggle.
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());
        app.toggle_before();
        assert!(app.mask_edit.is_none(), "showing before exits masking");
        assert!(app.before_after.toggled_before);
        // Toggling back to after does not re-enter masking.
        app.toggle_before();
        assert!(
            app.mask_edit.is_none(),
            "toggling after stays out of masking"
        );

        // Wipe shell.
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());
        app.set_comparison_shell(ComparisonShell::Wipe);
        assert!(app.mask_edit.is_none(), "wipe exits masking");
        assert_eq!(app.before_after.shell, ComparisonShell::Wipe);

        // Split shell.
        app.set_comparison_shell(ComparisonShell::Single);
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());
        app.set_comparison_shell(ComparisonShell::Split);
        assert!(app.mask_edit.is_none(), "split exits masking");
    }

    #[test]
    fn entering_masking_resets_the_comparison_to_after() {
        // The inverse exclusivity: entering masking from any compare state snaps
        // back to the plain edited view, so the mask overlay isn't drawn over a
        // before/compare image.
        let (mut app, _ids) = app_with_photos(1);

        app.before_after.set_shell(ComparisonShell::Wipe);
        app.enter_mask_mode();
        assert!(app.mask_edit.is_some());
        assert_eq!(
            app.before_after.shell,
            ComparisonShell::Single,
            "masking resets to Single shell"
        );

        app.exit_mask_mode();
        app.before_after.toggled_before = true;
        app.enter_mask_mode();
        assert!(
            !app.before_after.toggled_before,
            "masking resets to the after-view"
        );
    }

    #[test]
    fn toggle_before_is_a_noop_outside_the_single_shell() {
        // Wipe/Split have no "show before" toggle; the keymap action must not
        // flip a hidden toggled_before while a compare shell is active.
        let (mut app, _ids) = app_with_photos(1);
        app.before_after.set_shell(ComparisonShell::Wipe);
        app.toggle_before();
        assert!(!app.before_after.toggled_before, "no toggle outside Single");
        assert_eq!(app.before_after.shell, ComparisonShell::Wipe);
    }

    #[test]
    fn brush_extend_skips_near_duplicate_samples() {
        // A held-still pointer must not bloat the stroke: samples closer than
        // MIN_STROKE_STEP to the last one are dropped.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 1000.0));
        app.brush_begin(r, egui::pos2(500.0, 500.0));
        app.brush_extend(r, egui::pos2(500.5, 500.0)); // 0.0005 normalized: dropped
        assert_eq!(
            brush_strokes(&app, 0)[0].points.len(),
            1,
            "duplicate dropped"
        );
        app.brush_extend(r, egui::pos2(560.0, 500.0)); // 0.06 normalized: kept
        assert_eq!(brush_strokes(&app, 0)[0].points.len(), 2, "real move kept");
    }

    #[test]
    fn a_pointer_drag_over_the_preview_paints_the_active_mask() {
        // Drive real egui pointer events through the actual masking-mode
        // interaction (screen -> uv, drag_started/extend wiring), the outermost
        // headlessly drivable surface for the brush.
        use egui::{Event, PointerButton};
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.mask_interact_and_paint(ui, &ctx, rect, rect);
            },
            app,
        );

        // Press and hold, then drag across, then release — one event group per
        // frame so the button-down state persists across steps (egui remembers
        // it until the release), exercising begin -> extend -> stop.
        let press = |pressed, p: egui::Pos2| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        harness.event(press(true, egui::pos2(40.0, 100.0)));
        harness.step();
        harness.event(Event::PointerMoved(egui::pos2(90.0, 100.0)));
        harness.step();
        harness.event(Event::PointerMoved(egui::pos2(140.0, 100.0)));
        harness.step();
        harness.event(press(false, egui::pos2(140.0, 100.0)));
        harness.step();

        let app = harness.state();
        assert_eq!(app.working.masks.len(), 1, "the drag created a mask");
        let strokes = brush_strokes(app, 0);
        assert_eq!(strokes.len(), 1, "one stroke for the drag");
        assert!(
            strokes[0].points.len() >= 2,
            "begin + at least one extend, got {}",
            strokes[0].points.len()
        );
        // First sample maps (40,100) on the 200x200 rect to (0.2, 0.5).
        assert!((strokes[0].points[0].pos[0] - 0.2).abs() < 1e-4);
        assert!((strokes[0].points[0].pos[1] - 0.5).abs() < 1e-4);
        // The pointer is up again, so painting stopped.
        assert!(!app.mask_edit.as_ref().unwrap().painting);
    }

    #[test]
    fn gradient_handle_drags_move_the_geometry() {
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();

        // Linear: dragging an endpoint moves only it (the new mask is active).
        app.add_geometry_mask(default_linear_geometry());
        app.drag_mask_handle(MaskHandle::LinearEnd, [0.8, 0.9]);
        match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Linear { start, end } => {
                assert_eq!(*start, [0.5, 0.35], "start untouched");
                assert_eq!(*end, [0.8, 0.9], "end followed the handle");
            }
            _ => panic!("expected a linear component"),
        }

        // Radial: center translates; an edge handle resizes that axis' radius.
        app.add_geometry_mask(default_radial_geometry());
        app.drag_mask_handle(MaskHandle::RadialCenter, [0.3, 0.4]);
        app.drag_mask_handle(MaskHandle::RadialEdgeX, [0.55, 0.4]);
        match &app.working.masks[1].components[0].geometry {
            MaskGeometry::Radial { center, radius, .. } => {
                assert_eq!(*center, [0.3, 0.4]);
                assert!((radius[0] - 0.25).abs() < 1e-6, "rx = |0.55-0.30|");
                assert!((radius[1] - 0.3).abs() < 1e-6, "ry untouched");
            }
            _ => panic!("expected a radial component"),
        }

        // Combine: add a subtract component to mask 1 and confirm it lands with
        // the op preset (issue #267).
        app.add_component(empty_brush_geometry(), CombineOp::Subtract);
        assert_eq!(app.working.masks[1].components.len(), 2);
        assert_eq!(app.mask_edit.as_ref().unwrap().active_component, 1);
        assert_eq!(
            app.working.masks[1].components[1].op,
            CombineOp::Subtract,
            "the tool row's op preset lands on the component"
        );
    }

    #[test]
    fn linear_move_handle_translates_both_endpoints() {
        // The midpoint pin (issue: better "move entire mask" for gradients):
        // dragging it shifts start and end by the same delta, so the
        // gradient's direction and length are unchanged.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry()); // start [0.5,0.35], end [0.5,0.65]

        let handles = mask_handles(&app.working.masks[0].components[0].geometry);
        let mid = handles
            .iter()
            .find(|(h, _)| *h == MaskHandle::LinearMove)
            .map(|(_, uv)| *uv)
            .expect("linear gradient exposes a move handle");
        assert_eq!(mid, [0.5, 0.5], "move handle starts at the midpoint");

        // Drag the move handle by (0.2, -0.1): both endpoints follow by the
        // same delta.
        app.drag_mask_handle(MaskHandle::LinearMove, [mid[0] + 0.2, mid[1] - 0.1]);
        match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Linear { start, end } => {
                assert!((start[0] - 0.7).abs() < 1e-6 && (start[1] - 0.25).abs() < 1e-6);
                assert!((end[0] - 0.7).abs() < 1e-6 && (end[1] - 0.55).abs() < 1e-6);
                // The vector between them (direction + length) is unchanged.
                assert!((end[0] - start[0]).abs() < 1e-6);
                assert!((end[1] - start[1] - 0.3).abs() < 1e-6);
            }
            _ => panic!("expected a linear component"),
        }
    }

    #[test]
    fn radial_feather_handle_sets_feather_from_drop_position() {
        // The feather handle (issue: draggable feathering like Lightroom):
        // dropping it at the center maxes feather out, dropping it past the
        // outer edge zeroes it, and a mid-ring drop lands in between —
        // regardless of where on the handle you actually grabbed.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3], feather 0.5

        app.drag_mask_handle(MaskHandle::RadialFeather, [0.5, 0.5]);
        let feather = |app: &RpeApp| match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Radial { feather, .. } => *feather,
            _ => panic!("expected a radial component"),
        };
        assert!(
            (feather(&app) - 1.0).abs() < 1e-6,
            "dropped at center: full feather"
        );

        app.drag_mask_handle(MaskHandle::RadialFeather, [0.8, 0.5]); // exactly on the outer edge (d=1)
        assert!(
            feather(&app).abs() < 1e-6,
            "dropped on the outer edge: no feather"
        );

        app.drag_mask_handle(MaskHandle::RadialFeather, [0.65, 0.5]); // halfway to the edge (d=0.5)
        assert!(
            (feather(&app) - 0.5).abs() < 1e-3,
            "dropped halfway: feather ~0.5, got {}",
            feather(&app)
        );
    }

    #[test]
    fn dragging_inside_a_radial_body_moves_the_whole_mask() {
        // Grabbing anywhere inside the ellipse — not just the tiny center
        // dot — moves the whole mask (issue: better "move entire mask"),
        // and it translates by the exact pointer delta rather than
        // recentering under wherever was first clicked.
        use egui::{Event, PointerButton};
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3]

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.mask_interact_and_paint(ui, &ctx, rect, rect);
            },
            app,
        );
        let press = |pressed, p: egui::Pos2| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        // Grab off-center at uv (0.6, 0.5) = screen (120, 100) — inside the
        // ellipse (center (100,100), rx=ry=60px) but nowhere near any named
        // handle — and drag by (20, 10) px = uv (0.1, 0.05).
        harness.event(press(true, egui::pos2(120.0, 100.0)));
        harness.step();
        harness.event(Event::PointerMoved(egui::pos2(140.0, 110.0)));
        harness.step();
        harness.event(press(false, egui::pos2(140.0, 110.0)));
        harness.step();

        let app = harness.state();
        match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Radial { center, .. } => {
                assert!(
                    (center[0] - 0.6).abs() < 0.02 && (center[1] - 0.55).abs() < 0.02,
                    "center translated by the drag delta (0.1, 0.05), got {center:?}"
                );
            }
            _ => panic!("expected a radial mask"),
        }
        assert!(
            app.mask_edit.as_ref().unwrap().body_drag.is_none(),
            "body drag released"
        );
    }

    #[test]
    fn rotating_the_radial_handle_tilts_the_ellipse_and_moves_its_handles() {
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3]

        // Drag the rotation handle straight right of center: that points the
        // handle (which starts straight up) 90° clockwise in normalized space.
        app.drag_mask_handle(MaskHandle::RadialRotate, [0.8, 0.5]);
        let angle = match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Radial { angle, .. } => *angle,
            _ => panic!("expected a radial component"),
        };
        assert!(
            (angle - 90.0).abs() < 1e-3,
            "cursor to the right ⇒ 90°, got {angle}"
        );

        // The edge/rotate handles track the tilt: RadialEdgeX (unrotated at
        // [cx+rx, cy]) rotates to [cx, cy+rx] once the ellipse turns 90°.
        let handles = mask_handles(&app.working.masks[0].components[0].geometry);
        let edge_x = handles
            .iter()
            .find(|(h, _)| *h == MaskHandle::RadialEdgeX)
            .map(|(_, uv)| *uv)
            .expect("radial has an X edge handle");
        assert!(
            (edge_x[0] - 0.5).abs() < 1e-3 && (edge_x[1] - 0.8).abs() < 1e-3,
            "rotated X edge handle sits at [0.5, 0.8], got {edge_x:?}"
        );

        // Resizing still works at a tilt: dragging the (now vertical) X edge
        // handle sets rx from the projection onto the rotated x-axis.
        app.drag_mask_handle(MaskHandle::RadialEdgeX, [0.5, 0.9]);
        match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Radial { radius, .. } => {
                assert!(
                    (radius[0] - 0.4).abs() < 1e-3,
                    "rx = |0.9-0.5| along tilted axis"
                );
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn components_add_select_and_delete() {
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry()); // mask 0, component 0
        app.add_component(default_radial_geometry(), CombineOp::Add); // component 1 (active)
        app.add_component(empty_brush_geometry(), CombineOp::Add); // component 2 (active)
        assert_eq!(app.working.masks[0].components.len(), 3);
        assert_eq!(app.mask_edit.as_ref().unwrap().active_component, 2);
        assert_eq!(app.active_mask_component(), Some((0, 2)));

        // Deleting the active component falls back to the previous one.
        app.delete_active_component();
        assert_eq!(app.working.masks[0].components.len(), 2);
        assert_eq!(app.mask_edit.as_ref().unwrap().active_component, 1);

        // A mask always keeps at least one component.
        app.delete_active_component();
        app.delete_active_component();
        assert_eq!(app.working.masks[0].components.len(), 1);
    }

    #[test]
    fn intersect_rectangle_lands_as_an_intersect_component_and_its_corners_drag() {
        // The "Intersect with: Rectangle" workflow (#267): a rectangle lands as
        // an Intersect component in one step, and its two corner handles drag.
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry()); // base component
        app.add_component(default_rect_geometry(), CombineOp::Intersect);

        let comp = &app.working.masks[0].components[1];
        assert_eq!(
            comp.op,
            CombineOp::Intersect,
            "op preset lands on the component"
        );
        assert!(
            matches!(comp.geometry, MaskGeometry::Rect { .. }),
            "the rectangle tool creates a Rect geometry"
        );

        // Dragging each corner moves only that corner (the rect component is
        // active after the add).
        app.drag_mask_handle(MaskHandle::RectMin, [0.1, 0.15]);
        app.drag_mask_handle(MaskHandle::RectMax, [0.9, 0.85]);
        match &app.working.masks[0].components[1].geometry {
            MaskGeometry::Rect { min, max, .. } => {
                assert_eq!(*min, [0.1, 0.15], "min corner followed its handle");
                assert_eq!(*max, [0.9, 0.85], "max corner followed its handle");
            }
            _ => panic!("expected a rect component"),
        }
        // Two corner handles, at the two corners.
        let handles = mask_handles(&app.working.masks[0].components[1].geometry);
        assert_eq!(handles.len(), 2, "rect exposes exactly two corner handles");
    }

    #[test]
    fn a_pointer_drag_on_a_gradient_handle_moves_it() {
        // The gradient counterpart of the brush paint test: grab a linear
        // endpoint on the preview and drag it, through the real interaction.
        use egui::{Event, PointerButton};
        let (mut app, _ids) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry()); // end at [0.5, 0.65]

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.mask_interact_and_paint(ui, &ctx, rect, rect);
            },
            app,
        );
        let press = |pressed, p: egui::Pos2| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        // The end handle sits at (0.5, 0.65)·200 = (100, 130). Grab and drag it
        // to (150, 40) = uv (0.75, 0.2).
        harness.event(press(true, egui::pos2(100.0, 130.0)));
        harness.step();
        harness.event(Event::PointerMoved(egui::pos2(150.0, 40.0)));
        harness.step();
        harness.event(press(false, egui::pos2(150.0, 40.0)));
        harness.step();

        let app = harness.state();
        match &app.working.masks[0].components[0].geometry {
            MaskGeometry::Linear { start, end } => {
                assert_eq!(*start, [0.5, 0.35], "start untouched");
                assert!(
                    (end[0] - 0.75).abs() < 0.02 && (end[1] - 0.2).abs() < 0.02,
                    "end dragged to ~(0.75, 0.2), got {end:?}"
                );
            }
            _ => panic!("expected a linear mask"),
        }
        assert!(
            app.mask_edit.as_ref().unwrap().handle_drag.is_none(),
            "handle released"
        );
    }

    #[test]
    fn remove_from_catalog_drops_rows_and_repoints_selection() {
        let (mut app, ids) = app_with_photos(4);
        app.session.select(vec![ids[0], ids[1]]);
        app.remove_from_catalog(&[ids[0], ids[1]]);

        assert_eq!(app.assets.len(), 2, "two rows dropped");
        assert!(app.asset(ids[0]).is_none());
        assert!(app.asset(ids[1]).is_none());
        let active = app.session.active_id().unwrap();
        assert!(
            app.assets.iter().any(|a| a.id == active),
            "active repoints to a surviving asset"
        );
        assert!(app.status.contains("Removed 2"));
    }

    #[test]
    fn delete_from_disk_skips_files_on_an_unavailable_location() {
        // fake_asset_n paths (/photos/*.arw) don't exist on disk — standing in
        // for an unplugged external drive. Delete from Disk must not drop the
        // catalog rows for files it can't reach.
        let (mut app, ids) = app_with_photos(2);
        app.session.select(ids.clone());
        app.delete_from_disk(&ids);

        assert_eq!(app.assets.len(), 2, "unreachable files are never removed");
        assert!(app.status.contains("skipped"));
    }

    #[test]
    fn export_targets_the_whole_selection_or_the_active_photo() {
        let (mut app, ids) = app_with_photos(4);

        // Multi-selection: export acts on every selected photo, snapshotted.
        app.session.select(vec![ids[1], ids[2]]);
        app.open_export_dialog();
        let dialog = app.export_dialog.clone().expect("dialog opens");
        assert_eq!(dialog.assets, vec![ids[1], ids[2]]);

        // No selection: falls back to the active photo alone.
        app.export_dialog = None;
        app.session.clear_selection();
        app.session.set_active(ids[3]);
        app.open_export_dialog();
        assert_eq!(
            app.export_dialog.expect("dialog opens").assets,
            vec![ids[3]]
        );
    }

    #[test]
    fn export_settings_use_working_for_active_and_saved_for_the_rest() {
        let (mut app, ids) = app_with_photos(2);
        app.session.set_active(ids[0]);
        // Live, unsaved edit on the active photo.
        app.working.exposure = 1.5;
        // A different saved recipe on the other photo.
        let other = DevelopSettings {
            contrast: 40.0,
            ..DevelopSettings::default()
        };
        app.session.catalog.update_develop(ids[1], &other).unwrap();
        app.reload_assets();

        assert_eq!(
            app.export_settings_for(ids[0]).unwrap().exposure,
            1.5,
            "active photo exports its live working edits"
        );
        assert_eq!(
            app.export_settings_for(ids[1]).unwrap().contrast,
            40.0,
            "other photos export their saved settings"
        );
    }

    /// A batch export must resolve *each* photo's own selected Develop version
    /// (#276), not one global version or every photo's Primary — the real
    /// risk this test targets is a batch path that accidentally reads a
    /// shared/default version instead of the per-asset active selection.
    /// `Asset.develop` is populated from the active version by the retargeted
    /// catalog join (PR A / #276), so this also verifies `export_settings_for`
    /// needs no version-aware code of its own — it's already correct by
    /// construction as long as it reads `a.develop`.
    #[test]
    fn batch_export_resolves_each_photos_own_active_version() {
        let (mut app, ids) = app_with_photos(4);

        // Photo 0: create an alternative with distinct settings and select it.
        let alt0 = app.session.catalog.create_develop_version(ids[0]).unwrap();
        let alt0_settings = DevelopSettings {
            exposure: 0.7,
            ..DevelopSettings::default()
        };
        app.session
            .catalog
            .commit_develop(alt0.id, &alt0_settings, DevelopAction::Auto)
            .unwrap();

        // Photo 1: create two alternatives, select the second (non-default,
        // non-first-alternative) so this isn't accidentally passing just
        // because "the first alternative" happens to be selected.
        let _alt1_a = app.session.catalog.create_develop_version(ids[1]).unwrap();
        let alt1_b = app.session.catalog.create_develop_version(ids[1]).unwrap();
        let alt1_settings = DevelopSettings {
            contrast: 33.0,
            ..DevelopSettings::default()
        };
        app.session
            .catalog
            .commit_develop(alt1_b.id, &alt1_settings, DevelopAction::Auto)
            .unwrap();

        // Photo 2: left on Primary with its own distinct settings, to prove
        // the batch path doesn't force every photo onto an alternative either.
        let primary2_settings = DevelopSettings {
            vibrance: 12.0,
            ..DevelopSettings::default()
        };
        app.session
            .catalog
            .update_develop(ids[2], &primary2_settings)
            .unwrap();

        // The session's active photo is a distinct fourth photo, so none of
        // the three targets above is `working`-backed - this exercises the
        // batch/multi-photo export path, which reads each asset's own saved
        // `develop` (populated from its active version by PR A's join)
        // rather than the live edit buffer.
        app.session.set_active(ids[3]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.reload_assets();

        assert_eq!(
            app.export_settings_for(ids[0]).unwrap().exposure,
            0.7,
            "photo 0 exports its own selected alternative, not Primary"
        );
        assert_eq!(
            app.export_settings_for(ids[1]).unwrap().contrast,
            33.0,
            "photo 1 exports its second alternative specifically, not the first or Primary"
        );
        assert_eq!(
            app.export_settings_for(ids[2]).unwrap().vibrance,
            12.0,
            "photo 2 (still on Primary) exports its own Primary settings"
        );
    }

    /// #322: the filmstrip's context-menu Export must seed the dialog with
    /// the resolved right-click target — not necessarily the live selection —
    /// and must not disturb an existing multi-selection the way selecting
    /// `ids` first (then calling `open_export_dialog`) would.
    #[test]
    fn open_export_dialog_for_seeds_the_dialog_without_touching_selection() {
        let (mut app, ids) = app_with_photos(3);
        app.session.select(vec![ids[0], ids[1]]);

        // Right-click an *unselected* photo: Export should act on it alone,
        // and the existing two-photo selection must survive untouched.
        let targets = app.context_menu_targets(ids[2]);
        assert_eq!(targets, vec![ids[2]]);
        app.open_export_dialog_for(targets);

        assert_eq!(
            app.export_dialog.clone().expect("dialog opens").assets,
            vec![ids[2]]
        );
        assert_eq!(
            app.session.selection(),
            &[ids[0], ids[1]],
            "context-menu Export must not clobber the live selection"
        );

        // `export_settings_for` still keys off `active_id`, which
        // `open_export_dialog_for` never touches, so active-vs-saved
        // semantics hold regardless of which path opened the dialog.
        app.session.set_active(ids[2]);
        app.working.exposure = 2.0;
        assert_eq!(app.export_settings_for(ids[2]).unwrap().exposure, 2.0);
    }

    #[test]
    fn unique_export_path_suffixes_collisions_and_existing_files() {
        use std::collections::HashSet;
        let dir = tempfile::tempdir().unwrap();
        let mut used = HashSet::new();

        // First claim takes the name as-is.
        let a = unique_export_path(dir.path(), "IMG.jpg", &mut used);
        assert_eq!(a, dir.path().join("IMG.jpg"));

        // A second job with the same stem (e.g. same filename from two folders)
        // is suffixed rather than overwriting the first.
        let b = unique_export_path(dir.path(), "IMG.jpg", &mut used);
        assert_eq!(b, dir.path().join("IMG-1.jpg"));

        // An existing file on disk is also avoided.
        std::fs::write(dir.path().join("PIC.jpg"), b"x").unwrap();
        let c = unique_export_path(dir.path(), "PIC.jpg", &mut used);
        assert_eq!(c, dir.path().join("PIC-1.jpg"));
    }

    #[test]
    fn delete_from_disk_keeps_a_file_that_other_roll_frames_share() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("roll.cr3");
        std::fs::File::create(&file)
            .unwrap()
            .write_all(b"raw")
            .unwrap();

        let cat = Catalog::open_in_memory().unwrap();
        // Two frames of one roll, both pointing at the real shared file.
        let mut ids = Vec::new();
        for f in 0..2u32 {
            let mut a = fake_asset_n(f as usize);
            a.path = file.clone();
            a.frame_index = f;
            ids.push(cat.insert_asset(&a).unwrap());
        }
        let mut app = RpeApp::new(cat);

        // Delete just the first frame: its row goes, but the shared file must
        // stay because the second frame still references it (so no trashing
        // happens and the OS Trash is never touched in this test).
        app.session.select(vec![ids[0]]);
        app.delete_from_disk(&[ids[0]]);

        assert!(app.asset(ids[0]).is_none(), "frame removed from catalog");
        assert!(app.asset(ids[1]).is_some(), "other frame kept");
        assert!(
            file.exists(),
            "shared file preserved while a frame still references it"
        );
        assert!(app.status.contains("Removed 1"));
    }

    #[test]
    fn context_menu_targets_the_selection_or_just_the_clicked_photo() {
        // `app_with_photos` starts the app in Develop, so this already
        // exercises `context_menu_targets` the way the filmstrip's right-click
        // calls it (#322); `thumb_context_menu` is the one call site both the
        // Library grid and the Develop filmstrip share, so a single test on
        // the module-agnostic resolver here covers both menus.
        let (mut app, ids) = app_with_photos(3);
        assert_eq!(app.session.module(), Module::Develop);
        // Right-clicking a tile that's part of the selection targets all of it.
        app.session.select(vec![ids[0], ids[1]]);
        assert_eq!(app.context_menu_targets(ids[0]), vec![ids[0], ids[1]]);
        // Right-clicking a tile outside the selection targets only that tile
        // and leaves the existing selection untouched.
        assert_eq!(app.context_menu_targets(ids[2]), vec![ids[2]]);
        assert_eq!(app.session.selection(), &[ids[0], ids[1]]);
    }

    #[test]
    fn right_click_delete_opens_the_shared_prompt_from_library_or_develop() {
        // #322: the filmstrip's right-click Delete needs the same guard the
        // Library grid's already relies on to work from Develop too, without
        // widening the separate File-menu / Delete-key entry point.
        let (mut app, ids) = app_with_photos(2);
        assert_eq!(app.session.module(), Module::Develop);
        app.open_delete_prompt();
        assert!(
            app.delete_prompt.is_none(),
            "selection-based File/key delete stays Library-only"
        );
        app.open_delete_prompt_for(vec![ids[0], ids[1]]);
        assert_eq!(
            app.delete_prompt.as_ref().map(|p| p.ids.clone()),
            Some(vec![ids[0], ids[1]]),
            "opens from Develop, targeting exactly the ids passed in"
        );

        // A second call while the prompt is already open is a no-op, so a
        // stray menu invocation can't spawn a second destructive prompt.
        app.open_delete_prompt_for(vec![ids[0]]);
        assert_eq!(
            app.delete_prompt.as_ref().map(|p| p.ids.clone()),
            Some(vec![ids[0], ids[1]]),
            "already-open guard leaves the first prompt untouched"
        );

        app.delete_prompt = None;
        app.session.enter_module(Module::Library);
        app.open_delete_prompt_for(vec![ids[0], ids[1]]);
        assert_eq!(
            app.delete_prompt.as_ref().map(|p| p.ids.clone()),
            Some(vec![ids[0], ids[1]]),
            "still opens from Library, the same confirmation the keybinding uses"
        );
    }

    /// #322: deleting the active photo from Develop must leave `active_id`
    /// and the filmstrip's selection pointed at a surviving photo rather than
    /// a dangling id — mirrors what Library-triggered delete already does
    /// via the shared `fixup_selection_after_delete`.
    #[test]
    fn delete_from_develop_repoints_the_active_photo_to_a_survivor() {
        let (mut app, ids) = app_with_photos(3);
        assert_eq!(app.session.active_id(), Some(ids[0]));

        app.session.select(vec![ids[0]]);
        app.remove_from_catalog(&[ids[0]]);

        let active = app.session.active_id().expect("a survivor becomes active");
        assert!(active == ids[1] || active == ids[2]);
        assert!(app.asset(active).is_some());
        assert!(app.delete_prompt.is_none());
    }

    /// #322: deleting every photo from Develop must clear the active photo
    /// rather than leave a dangling id — `develop_view` falls back to Library
    /// when `active_id()` is `None`.
    #[test]
    fn delete_from_develop_clears_active_id_when_nothing_survives() {
        let (mut app, ids) = app_with_photos(1);
        app.session.select(vec![ids[0]]);
        app.remove_from_catalog(&[ids[0]]);

        assert_eq!(app.session.active_id(), None);
        assert!(app.session.selection().is_empty());
    }

    #[test]
    fn copy_to_folder_suffixes_collisions_and_skips_unreachable() {
        use std::io::Write;
        let src_a = tempfile::tempdir().unwrap();
        let src_b = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();

        let write_img = |dir: &std::path::Path| {
            let p = dir.join("IMG.arw");
            std::fs::File::create(&p)
                .unwrap()
                .write_all(b"raw")
                .unwrap();
            p
        };
        // Two real files sharing a filename from different folders, plus one
        // asset on an unreachable path (fake_asset_n's /photos/*.arw never
        // exists — stands in for an unplugged external drive).
        let sources = [
            Some(write_img(src_a.path())),
            Some(write_img(src_b.path())),
            None,
        ];

        let cat = Catalog::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for (i, src) in sources.into_iter().enumerate() {
            let mut a = fake_asset_n(i);
            if let Some(p) = src {
                a.path = p;
                a.filename = "IMG.arw".into();
            }
            ids.push(cat.insert_asset(&a).unwrap());
        }
        let mut app = RpeApp::new(cat);

        app.copy_assets_to_folder(&ids, dest.path());

        // Both real files land, the collision suffixed so neither overwrites.
        assert!(dest.path().join("IMG.arw").is_file());
        assert!(dest.path().join("IMG-1.arw").is_file());
        // The unreachable source is skipped, never dropped silently.
        assert!(
            app.status.contains("skipped 1"),
            "status was: {}",
            app.status
        );
    }

    #[test]
    fn preview_wheel_navigation_uses_one_step_per_line_wheel_event() {
        assert_eq!(wheel_step_from_lines(-3.0), 1);
        assert_eq!(wheel_step_from_lines(3.0), -1);
        assert_eq!(wheel_step_from_lines(0.0), 0);
    }

    #[test]
    fn point_wheel_steps_accumulate_until_a_photo_boundary() {
        let mut points = 60.0;
        assert_eq!(consume_point_wheel_steps(&mut points), 0);
        assert_eq!(points, 60.0);

        points += 60.0;
        assert_eq!(consume_point_wheel_steps(&mut points), 1);
        assert_eq!(points, 0.0);

        points = -240.0;
        assert_eq!(consume_point_wheel_steps(&mut points), -2);
        assert_eq!(points, 0.0);
    }

    #[test]
    fn asset_preview_full_size_respects_orientation() {
        let (app, ids) = app_with_photos(1);
        let mut asset = app.asset(ids[0]).unwrap().clone();
        asset.metadata.width = 6000;
        asset.metadata.height = 4000;
        asset.metadata.orientation = rpe_core::Orientation::Rotate90;
        assert_eq!(asset_preview_full_size(&asset), egui::vec2(4000.0, 6000.0));
    }
    #[test]
    fn navigation_walks_library_order_and_stops_at_the_ends() {
        let (mut app, ids) = app_with_photos(3);

        app.navigate(1);
        assert_eq!(app.session.active_id(), Some(ids[1]));
        app.navigate(1);
        assert_eq!(app.session.active_id(), Some(ids[2]));
        app.navigate(1); // last photo: stay put, don't wrap
        assert_eq!(app.session.active_id(), Some(ids[2]));

        app.navigate(-1);
        app.navigate(-1);
        assert_eq!(app.session.active_id(), Some(ids[0]));
        app.navigate(-1); // first photo: stay put
        assert_eq!(app.session.active_id(), Some(ids[0]));
    }

    #[test]
    fn folder_filter_limits_visible_assets_and_navigation() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut bird0 = fake_asset_n(0);
        bird0.path = "/library/birds/0.arw".into();
        let id0 = cat.insert_asset(&bird0).unwrap();
        let mut mammal = fake_asset_n(1);
        mammal.path = "/library/mammals/1.arw".into();
        let id1 = cat.insert_asset(&mammal).unwrap();
        let mut bird2 = fake_asset_n(2);
        bird2.path = "/library/birds/2.arw".into();
        let id2 = cat.insert_asset(&bird2).unwrap();

        let mut app = RpeApp::new(cat);
        app.session.set_active(id1);
        app.session.enter_module(Module::Develop);
        app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
            "/library/birds",
        ))));

        assert_eq!(app.visible_asset_ids(), vec![id0, id2]);
        assert_eq!(app.session.active_id(), Some(id0));
        app.navigate(1);
        assert_eq!(app.session.active_id(), Some(id2));
        app.navigate(1);
        assert_eq!(app.session.active_id(), Some(id2));
        app.navigate(-1);
        assert_eq!(app.session.active_id(), Some(id0));
    }

    #[test]
    fn import_row_label_formats_datetime_folder_and_count() {
        let info = |source: Option<&str>| ImportInfo {
            id: 1,
            started_at: "2026-06-13T08:05:25+00:00".to_string(),
            source: source.map(str::to_string),
            asset_count: 3,
        };
        assert_eq!(
            import_row_label(&info(Some("/cards/2026-trip"))),
            "2026-06-13 08:05 — 2026-trip (3)"
        );
        // No source recorded: the "— <folder>" part is omitted entirely.
        assert_eq!(import_row_label(&info(None)), "2026-06-13 08:05 (3)");
        // A root path has no `file_name()`: fall back to the full string.
        assert_eq!(
            import_row_label(&info(Some("/"))),
            "2026-06-13 08:05 — / (3)"
        );
    }

    #[test]
    fn import_filter_limits_visible_assets_to_one_import() {
        let cat = Catalog::open_in_memory().unwrap();
        let tracked = cat.begin_import(None).unwrap();
        let other = cat.begin_import(None).unwrap();

        let mut a = fake_asset_n(0);
        a.import_id = Some(tracked);
        let id0 = cat.insert_asset(&a).unwrap();
        let mut b = fake_asset_n(1);
        b.import_id = Some(other);
        cat.insert_asset(&b).unwrap();
        let mut c = fake_asset_n(2);
        c.import_id = Some(tracked);
        let id2 = cat.insert_asset(&c).unwrap();

        let mut app = RpeApp::new(cat);
        app.set_library_filter(Some(LibraryFilter::Import(
            rpe_catalog::ImportFilter::Known(tracked),
        )));
        assert_eq!(app.visible_asset_ids(), vec![id0, id2]);
    }

    #[test]
    fn untracked_filter_shows_only_assets_with_no_import_event() {
        let cat = Catalog::open_in_memory().unwrap();
        let tracked = cat.begin_import(None).unwrap();

        let mut a = fake_asset_n(0);
        a.import_id = Some(tracked);
        cat.insert_asset(&a).unwrap();
        let untracked_asset = fake_asset_n(1); // import_id: None
        let id1 = cat.insert_asset(&untracked_asset).unwrap();

        let mut app = RpeApp::new(cat);
        app.set_library_filter(Some(LibraryFilter::Import(
            rpe_catalog::ImportFilter::Untracked,
        )));
        assert_eq!(app.visible_asset_ids(), vec![id1]);
    }

    #[test]
    fn import_and_folder_filters_are_mutually_exclusive() {
        let cat = Catalog::open_in_memory().unwrap();
        let tracked = cat.begin_import(None).unwrap();
        let mut a = fake_asset_n(0);
        a.path = "/library/birds/0.arw".into();
        a.import_id = Some(tracked);
        let id0 = cat.insert_asset(&a).unwrap();
        let mut b = fake_asset_n(1);
        b.path = "/library/mammals/1.arw".into();
        let id1 = cat.insert_asset(&b).unwrap();

        let mut app = RpeApp::new(cat);

        // A folder filter, then an import filter: the import filter replaces
        // it outright — a single `library_filter` slot, not two independent
        // toggles.
        app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
            "/library/mammals",
        ))));
        assert_eq!(app.visible_asset_ids(), vec![id1]);
        app.set_library_filter(Some(LibraryFilter::Import(
            rpe_catalog::ImportFilter::Known(tracked),
        )));
        assert_eq!(app.visible_asset_ids(), vec![id0]);

        // And the reverse: an import filter replaced by a folder filter.
        app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
            "/library/mammals",
        ))));
        assert_eq!(app.visible_asset_ids(), vec![id1]);

        // "All Photos" clears either.
        app.set_library_filter(None);
        assert_eq!(app.visible_asset_ids(), vec![id0, id1]);
    }

    #[test]
    fn import_filter_selection_fixup_repoints_active_asset_outside_the_filter() {
        let cat = Catalog::open_in_memory().unwrap();
        let tracked = cat.begin_import(None).unwrap();
        let mut a = fake_asset_n(0);
        a.import_id = Some(tracked);
        let id0 = cat.insert_asset(&a).unwrap();
        let untracked_asset = fake_asset_n(1);
        let id1 = cat.insert_asset(&untracked_asset).unwrap();

        let mut app = RpeApp::new(cat);
        app.session.set_active(id1);
        app.set_library_filter(Some(LibraryFilter::Import(
            rpe_catalog::ImportFilter::Known(tracked),
        )));
        // The active asset (id1) is outside the new filter, so selection
        // fixes up to the first visible asset — mirrors the folder-filter
        // fixup this generalizes.
        assert_eq!(app.session.active_id(), Some(id0));
    }

    #[test]
    fn cull_filter_narrows_by_stars_flag_and_composes_with_the_sidebar() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut bird = fake_asset_n(0);
        bird.path = "/library/birds/0.arw".into();
        let bird = cat.insert_asset(&bird).unwrap();
        let mut mammal = fake_asset_n(1);
        mammal.path = "/library/mammals/1.arw".into();
        let mammal = cat.insert_asset(&mammal).unwrap();
        let mut bird2 = fake_asset_n(2);
        bird2.path = "/library/birds/2.arw".into();
        let bird2 = cat.insert_asset(&bird2).unwrap();

        let mut app = RpeApp::new(cat);
        app.set_rating(bird, 2);
        app.set_rating(mammal, 4);
        app.set_flag(bird2, Flag::Reject);

        // A star click defaults to "at least N" (Lightroom's ≥).
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtLeast(2)),
            flag: None,
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![bird, mammal]);

        // The = comparator keeps only that exact star count, ≤ the ceiling.
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::Exactly(2)),
            flag: None,
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![bird]);
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtMost(2)),
            flag: None,
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![bird, bird2]);

        // Unrated is exactly zero stars, not "≥ 0" (which would match all).
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::Unrated),
            flag: None,
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![bird2]);

        // The flag filter matches the exact state, Unflagged included.
        app.set_cull_filter(CullFilter {
            rating: None,
            flag: Some(Flag::Reject),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![bird2]);
        app.set_cull_filter(CullFilter {
            rating: None,
            flag: Some(Flag::Unflagged),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![bird, mammal]);

        // Stars AND flag AND the sidebar folder selection all compose.
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtLeast(1)),
            flag: Some(Flag::Unflagged),
            ..Default::default()
        });
        app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
            "/library/birds",
        ))));
        assert_eq!(app.visible_asset_ids(), vec![bird]);
    }

    #[test]
    fn rating_op_cycles_like_lightroom_and_maps_to_the_filter() {
        // Default and cycle order mirror Lightroom's comparator: ≥ → = → ≤.
        assert_eq!(RatingOp::default(), RatingOp::AtLeast);
        assert_eq!(RatingOp::AtLeast.cycle(), RatingOp::Exactly);
        assert_eq!(RatingOp::Exactly.cycle(), RatingOp::AtMost);
        assert_eq!(RatingOp::AtMost.cycle(), RatingOp::AtLeast);

        assert_eq!(RatingOp::AtLeast.apply(3), RatingFilter::AtLeast(3));
        assert_eq!(RatingOp::Exactly.apply(3), RatingFilter::Exactly(3));
        assert_eq!(RatingOp::AtMost.apply(3), RatingFilter::AtMost(3));

        assert_eq!(RatingOp::AtLeast.symbol(), "≥");
        assert_eq!(RatingOp::Exactly.symbol(), "=");
        assert_eq!(RatingOp::AtMost.symbol(), "≤");
    }

    #[test]
    fn cull_filter_label_matches_exact() {
        let (mut app, ids) = app_with_photos(3);
        app.set_label(ids[0], ColorLabel::Red);
        app.set_label(ids[1], ColorLabel::Blue);
        // ids[2] stays ColorLabel::None (unlabeled).

        app.set_cull_filter(CullFilter {
            label: Some(ColorLabel::Red),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![ids[0]]);

        app.set_cull_filter(CullFilter {
            label: Some(ColorLabel::Blue),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![ids[1]]);
    }

    #[test]
    fn cull_filter_unlabeled_only() {
        // ColorLabel::None is a real, selectable filter value: "show only
        // unlabeled photos" (mirrors the existing "Unrated" rating chip).
        let (mut app, ids) = app_with_photos(3);
        app.set_label(ids[0], ColorLabel::Red);
        app.set_label(ids[1], ColorLabel::Blue);

        app.set_cull_filter(CullFilter {
            label: Some(ColorLabel::None),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![ids[2]]);
    }

    #[test]
    fn cull_filter_tag_matches_case_insensitively() {
        let (mut app, ids) = app_with_photos(2);
        app.session.catalog.add_tag(ids[0], "Portrait").unwrap();
        app.reload_assets();

        app.set_cull_filter(CullFilter {
            tag: Some("portrait".to_string()),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![ids[0]]);
    }

    #[test]
    fn canonical_tag_trims_and_reuses_existing_case_variant() {
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("Portrait");

        // A differently-cased, differently-spaced retype resolves to the
        // spelling already stored, not the newly typed casing.
        assert_eq!(
            app.canonical_tag("  portrait  "),
            Some("Portrait".to_string())
        );
        assert_eq!(app.canonical_tag("PORTRAIT"), Some("Portrait".to_string()));
        // A genuinely new tag keeps its typed spelling (first-seen case).
        assert_eq!(app.canonical_tag("Beach"), Some("Beach".to_string()));
        assert_eq!(app.canonical_tag("   "), None);
        assert_eq!(app.canonical_tag(""), None);
        let _ = ids;
    }

    #[test]
    fn add_tag_persists_and_updates_memory() {
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("portrait");

        assert_eq!(
            app.session.catalog.tags_for(ids[0]).unwrap(),
            vec!["portrait".to_string()]
        );
        assert_eq!(app.asset(ids[0]).unwrap().cull.tags, vec!["portrait"]);
    }

    #[test]
    fn remove_tag_persists_and_updates_memory() {
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("portrait");
        app.remove_tag_from_targets("portrait");

        assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
        assert!(app.asset(ids[0]).unwrap().cull.tags.is_empty());
    }

    #[test]
    fn add_tag_reuses_existing_case_variant() {
        // The anti-dupe hazard: adding "portrait" after "Portrait" already
        // exists must not create a second `tags` row — the stored/in-memory
        // tag must stay "Portrait" with exactly one entry.
        let (mut app, ids) = app_with_photos(2);
        app.add_tag_to_targets("Portrait");
        app.session.set_active(ids[1]);
        app.add_tag_to_targets("PORTRAIT");

        assert_eq!(
            app.session.catalog.tags_for(ids[1]).unwrap(),
            vec!["Portrait".to_string()],
            "the existing spelling is reused, not the newly typed casing"
        );
        assert_eq!(app.asset(ids[1]).unwrap().cull.tags, vec!["Portrait"]);
        assert_eq!(
            app.distinct_tags(),
            vec!["Portrait".to_string()],
            "exactly one distinct tag across the catalog"
        );
    }

    #[test]
    fn add_empty_tag_is_noop() {
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("   ");

        assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
        assert!(app.asset(ids[0]).unwrap().cull.tags.is_empty());
    }

    #[test]
    fn add_tag_applies_to_whole_selection() {
        let (mut app, ids) = app_with_photos(3);
        app.session.select([ids[0], ids[1]]);
        app.add_tag_to_targets("beach");

        assert_eq!(
            app.session.catalog.tags_for(ids[0]).unwrap(),
            vec!["beach".to_string()]
        );
        assert_eq!(
            app.session.catalog.tags_for(ids[1]).unwrap(),
            vec!["beach".to_string()]
        );
        assert!(
            app.session.catalog.tags_for(ids[2]).unwrap().is_empty(),
            "photo outside the selection is untouched"
        );

        // With only the active photo selected, the tag applies to it alone.
        app.session.select_single(ids[2]);
        app.add_tag_to_targets("solo");
        assert_eq!(
            app.session.catalog.tags_for(ids[2]).unwrap(),
            vec!["solo".to_string()]
        );
        assert!(app.session.catalog.tags_for(ids[0]).unwrap().len() == 1);
    }

    #[test]
    fn remove_tag_applies_to_whole_selection() {
        let (mut app, ids) = app_with_photos(2);
        app.session.select([ids[0], ids[1]]);
        app.add_tag_to_targets("beach");
        app.remove_tag_from_targets("beach");

        assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
        assert!(app.session.catalog.tags_for(ids[1]).unwrap().is_empty());
    }

    #[test]
    fn assigned_tag_appears_in_group_and_filter_without_reload() {
        let (mut app, ids) = app_with_photos(2);
        app.add_tag_to_targets("portrait");

        // Group-by-tag sees the new tag immediately (no `reload_assets` call).
        app.set_group_by(Some(GroupBy::Tag));
        let sections = app.visible_sections();
        assert!(
            sections
                .iter()
                .any(|(k, ids_in)| k == "portrait" && ids_in.contains(&ids[0])),
            "tag section should include the just-tagged photo"
        );
        app.set_group_by(None);

        // Filter-by-tag also sees it immediately.
        app.set_cull_filter(CullFilter {
            tag: Some("portrait".to_string()),
            ..Default::default()
        });
        assert_eq!(app.visible_asset_ids(), vec![ids[0]]);
    }

    #[test]
    fn tag_editor_renders_chips_and_removes_via_x_click() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("portrait");

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.tag_editor(ui, ids[0]),
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        assert!(harness.query_by_label("portrait").is_some());

        harness.get_by_label("x").click();
        harness.run();

        assert!(harness.state().asset(ids[0]).unwrap().cull.tags.is_empty());
        assert!(harness.query_by_label("portrait").is_none());
    }

    #[test]
    fn tag_editor_add_field_and_button_add_a_tag() {
        use egui_kittest::kittest::Queryable;
        let (app, ids) = app_with_photos(1);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.tag_editor(ui, ids[0]),
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .type_text("sunset");
        harness.run();
        harness.get_by_label("Add").click();
        harness.run();

        assert_eq!(
            harness.state().asset(ids[0]).unwrap().cull.tags,
            vec!["sunset".to_string()]
        );
        assert_eq!(
            harness.state().tag_input,
            "",
            "the add field clears after adding"
        );
    }

    #[test]
    fn tag_editor_suggests_and_adds_from_distinct_tags() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.add_tag_to_targets("portrait");
        app.session.set_active(ids[1]);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.tag_editor(ui, ids[1]),
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .type_text("port");
        harness.run();

        // The suggestion for the catalog-wide "portrait" tag appears and can
        // be clicked directly, adding it without typing the rest.
        harness.get_by_label("portrait").click();
        harness.run();

        assert_eq!(
            harness.state().asset(ids[1]).unwrap().cull.tags,
            vec!["portrait".to_string()]
        );
    }

    #[test]
    fn tag_editor_arrow_down_highlights_a_suggestion_and_enter_picks_it() {
        // `TextEdit` claims Up/Down itself for cursor movement, so reaching
        // the suggestion list by arrow key needs the editor's own highlight
        // index (Tab/Shift+Tab separately reach it via egui's normal focus
        // order, covered by `tag_editor_suggests_and_adds_from_distinct_tags`
        // clicking a suggestion directly).
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.add_tag_to_targets("beach");
        app.session.set_active(ids[1]);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.tag_editor(ui, ids[1]),
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .type_text("bea");
        harness.run();

        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(harness.state().tag_suggestion_index, Some(0));

        harness.key_press(egui::Key::Enter);
        harness.run();

        assert_eq!(
            harness.state().asset(ids[1]).unwrap().cull.tags,
            vec!["beach".to_string()],
            "Enter should add the arrow-highlighted suggestion, not the raw typed text"
        );
        assert_eq!(harness.state().tag_input, "");
        assert_eq!(harness.state().tag_suggestion_index, None);
    }

    #[test]
    fn tag_editor_clears_unsubmitted_text_when_the_photo_changes() {
        // Typing a tag for photo A, then switching to photo B without
        // submitting, must not carry the typed text over to B - otherwise a
        // later Enter/Add would tag the wrong photo.
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.session.set_active(ids[0]);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let id = app.session.active_id().unwrap();
                app.tag_editor(ui, id);
            },
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .type_text("sunset");
        harness.run();
        assert_eq!(harness.state().tag_input, "sunset");

        harness.state_mut().session.set_active(ids[1]);
        harness.run();

        assert_eq!(
            harness.state().tag_input,
            "",
            "switching photos must clear unsubmitted tag text"
        );
        assert!(
            harness.state().asset(ids[1]).unwrap().cull.tags.is_empty(),
            "the abandoned text must not have been applied to the new photo"
        );
    }

    #[test]
    fn library_metadata_panel_hosts_the_tag_editor() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("portrait");
        app.session.enter_module(Module::Library);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
            app,
        );
        harness.set_size(egui::vec2(320.0, 400.0));
        harness.run();

        assert!(harness.query_by_label("Tags").is_some());
        assert!(harness.query_by_label("portrait").is_some());
        let _ = ids;
    }

    #[test]
    fn library_metadata_panel_shows_placeholder_with_no_active_photo() {
        use egui_kittest::kittest::Queryable;
        let (mut app, _ids) = app_with_photos(1);
        app.session.select(std::iter::empty());
        assert_eq!(app.session.active_id(), None);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
            app,
        );
        harness.set_size(egui::vec2(320.0, 400.0));
        harness.run();

        assert!(harness.query_by_label("Tags").is_none());
        assert!(harness
            .query_by_label("Select a photo to view and edit its tags.")
            .is_some());
    }

    #[test]
    fn library_metadata_panel_shows_placeholder_for_a_stale_active_id() {
        // active_id() can point at an id no longer present in `self.assets`
        // (e.g. a removed/culled photo whose selection wasn't repointed) -
        // the panel must fall back to the placeholder rather than rendering
        // a tag editor for a nonexistent asset.
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(1);
        app.session.set_active(ids[0]);
        app.assets.clear();

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
            app,
        );
        harness.set_size(egui::vec2(320.0, 400.0));
        harness.run();

        assert!(harness.query_by_label("Tags").is_none());
        assert!(harness
            .query_by_label("Select a photo to view and edit its tags.")
            .is_some());
    }

    #[test]
    fn library_view_reserves_no_metadata_panel_width_with_nothing_selected() {
        // The right panel must not permanently cost the grid width when
        // there's no photo to show metadata for.
        use egui_kittest::kittest::Queryable;
        let (mut app, _ids) = app_with_photos(3);
        app.session.select(std::iter::empty());
        assert_eq!(app.session.active_id(), None);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.library_view(ui, &ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(1100.0, 720.0));
        harness.run();

        assert!(
            harness
                .query_by_label("Select a photo to view and edit its tags.")
                .is_none(),
            "the metadata panel should not render at all with no selection"
        );
    }

    #[test]
    fn rename_tag_wrapper_refreshes_memory() {
        let (mut app, ids) = app_with_photos(2);
        app.session.select([ids[0], ids[1]]);
        app.add_tag_to_targets("wip");
        app.session.select_single(ids[0]);

        app.rename_tag_globally("wip", "final").unwrap();

        assert_eq!(
            app.asset(ids[0]).unwrap().cull.tags,
            vec!["final".to_string()],
            "in-memory tags must reflect the rename without a reload"
        );
        assert_eq!(
            app.asset(ids[1]).unwrap().cull.tags,
            vec!["final".to_string()]
        );
        assert_eq!(app.distinct_tags(), vec!["final".to_string()]);

        // Group/filter-by-tag also see the new name immediately.
        app.set_cull_filter(CullFilter {
            tag: Some("final".to_string()),
            ..Default::default()
        });
        let mut visible = app.visible_asset_ids();
        visible.sort();
        let mut expected = vec![ids[0], ids[1]];
        expected.sort();
        assert_eq!(visible, expected);
    }

    #[test]
    fn rename_tag_wrapper_into_existing_merges_in_memory() {
        let (mut app, ids) = app_with_photos(2);
        app.session.select_single(ids[0]);
        app.add_tag_to_targets("old");
        app.session.select_single(ids[1]);
        app.add_tag_to_targets("target");

        app.rename_tag_globally("old", "target").unwrap();

        assert_eq!(
            app.asset(ids[0]).unwrap().cull.tags,
            vec!["target".to_string()]
        );
        assert_eq!(app.distinct_tags(), vec!["target".to_string()]);
    }

    #[test]
    fn delete_tag_wrapper_refreshes_memory() {
        let (mut app, ids) = app_with_photos(2);
        app.session.select([ids[0], ids[1]]);
        app.add_tag_to_targets("temp");
        app.session.select_single(ids[0]);
        app.add_tag_to_targets("keep");

        app.delete_tag_globally("temp").unwrap();

        assert!(app
            .asset(ids[0])
            .unwrap()
            .cull
            .tags
            .contains(&"keep".to_string()));
        assert!(!app
            .asset(ids[0])
            .unwrap()
            .cull
            .tags
            .contains(&"temp".to_string()));
        assert!(app.asset(ids[1]).unwrap().cull.tags.is_empty());
        assert!(!app.distinct_tags().contains(&"temp".to_string()));
    }

    #[test]
    fn manage_tags_overlay_lists_tags_with_counts() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.session.select([ids[0], ids[1]]);
        app.add_tag_to_targets("beach");
        app.session.select_single(ids[0]);
        app.add_tag_to_targets("sunset");
        app.open_manage_tags_overlay();

        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.manage_tags_overlay_ui(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(500.0, 400.0));
        harness.run();

        assert!(harness.query_by_label("beach (2 photos)").is_some());
        assert!(harness.query_by_label("sunset (1 photo)").is_some());
    }

    #[test]
    fn manage_tags_overlay_rename_merges_and_refreshes_list() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.session.select_single(ids[0]);
        app.add_tag_to_targets("old");
        app.session.select_single(ids[1]);
        app.add_tag_to_targets("target");
        app.open_manage_tags_overlay();

        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.manage_tags_overlay_ui(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(500.0, 400.0));
        harness.run();

        // Rows are sorted by name ("old" < "target"), so the first Rename
        // button belongs to "old".
        let rename_buttons: Vec<_> = harness.get_all_by_label("Rename").collect();
        assert_eq!(rename_buttons.len(), 2);
        rename_buttons[0].click();
        harness.run();

        // The field starts pre-filled with "old" (the row's current name);
        // drive the edit through the actual widget rather than injecting
        // state, so this exercises the real Save-click commit path.
        harness
            .state_mut()
            .manage_tags_overlay
            .as_mut()
            .unwrap()
            .renaming
            .as_mut()
            .unwrap()
            .1
            .clear();
        harness.run();
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .type_text("target");
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();

        assert_eq!(
            harness.state().asset(ids[0]).unwrap().cull.tags,
            vec!["target".to_string()],
            "rename-into-existing must merge, not error"
        );
        assert!(harness.query_by_label("old (1 photo)").is_none());
        assert!(harness.query_by_label("target (2 photos)").is_some());
    }

    #[test]
    fn manage_tags_overlay_delete_requires_confirmation() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(1);
        app.add_tag_to_targets("temp");
        app.open_manage_tags_overlay();

        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.manage_tags_overlay_ui(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(500.0, 400.0));
        harness.run();

        harness.get_by_label("Delete").click();
        harness.run();

        // Clicking Delete only opens the confirmation - the tag must still
        // be present until the confirm dialog's own Delete is clicked.
        assert!(
            harness
                .state()
                .asset(ids[0])
                .unwrap()
                .cull
                .tags
                .contains(&"temp".to_string()),
            "tag must survive the first click; only the confirm commits the delete"
        );
        assert!(harness
            .query_by_label("Delete the tag \"temp\" from every photo that has it?")
            .is_some());

        let delete_buttons: Vec<_> = harness.get_all_by_label("Delete").collect();
        assert_eq!(
            delete_buttons.len(),
            2,
            "row Delete + confirm dialog Delete"
        );
        delete_buttons[1].click();
        harness.run();

        assert!(harness.state().asset(ids[0]).unwrap().cull.tags.is_empty());
        assert!(harness.query_by_label("temp (1 photo)").is_none());
    }

    #[test]
    fn manage_tags_overlay_escape_cancels_rename_without_closing_window() {
        // Esc while a row is mid-rename must cancel just that edit, not the
        // whole window - otherwise it's a surprising way to lose the dialog
        // when the user only meant to back out of the inline edit (the row's
        // own Cancel button implies that's the expected Esc scope).
        use egui_kittest::kittest::Queryable;
        let (mut app, _ids) = app_with_photos(1);
        app.add_tag_to_targets("wip");
        app.open_manage_tags_overlay();

        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.manage_tags_overlay_ui(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(500.0, 400.0));
        harness.run();

        harness.get_by_label("Rename").click();
        harness.run();
        assert!(harness
            .state()
            .manage_tags_overlay
            .as_ref()
            .unwrap()
            .renaming
            .is_some());

        harness.key_press(egui::Key::Escape);
        harness.run();

        assert!(
            harness.state().manage_tags_overlay.is_some(),
            "Esc must not close the whole window while a rename is in progress"
        );
        assert!(
            harness
                .state()
                .manage_tags_overlay
                .as_ref()
                .unwrap()
                .renaming
                .is_none(),
            "Esc must cancel the in-progress rename"
        );

        // A second Esc, with no rename in progress, does close the window.
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().manage_tags_overlay.is_none());
    }

    #[test]
    fn focus_tag_field_key_press_focuses_the_add_field() {
        // End-to-end: pressing the default T binding must flow through
        // handle_keys (App-context dispatch) into tag_editor's
        // want_focus_tag_field consumption, actually moving keyboard focus.
        use egui_kittest::kittest::Queryable;
        let (app, ids) = app_with_photos(1);

        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.handle_keys(&ctx);
                app.tag_editor(ui, ids[0]);
            },
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        assert!(
            !harness
                .get_by_role(egui::accesskit::Role::TextInput)
                .is_focused(),
            "the field must start unfocused"
        );

        harness.key_press(egui::Key::T);
        harness.run();

        assert!(
            harness
                .get_by_role(egui::accesskit::Role::TextInput)
                .is_focused(),
            "the default T binding must focus the tag add field"
        );
        assert!(
            !harness.state().want_focus_tag_field,
            "the one-shot flag must be consumed after focusing"
        );
    }

    #[test]
    fn focus_tag_field_key_press_is_a_noop_when_no_tag_editor_will_render() {
        // If want_focus_tag_field were set unconditionally whenever T fires,
        // it would sit stale until some later frame's tag_editor finally
        // consumes it - stealing focus with no corresponding keypress, on
        // whatever photo happens to be active by then. Guard: Library with no
        // active photo (library_metadata_panel never calls tag_editor) must
        // not set the flag at all.
        let (mut app, _ids) = app_with_photos(1);
        app.session.enter_module(Module::Library);
        app.session.select(std::iter::empty());
        assert_eq!(app.session.active_id(), None);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.handle_keys(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        harness.key_press(egui::Key::T);
        harness.run();

        assert!(
            !harness.state().want_focus_tag_field,
            "no tag editor will render this frame, so the flag must not be set"
        );
    }

    #[test]
    fn focus_tag_field_key_press_is_a_noop_in_develop_fullscreen() {
        // Same hazard as the Library case, but for Develop: the develop_panel
        // hosting tag_editor is skipped entirely while fullscreen, so T must
        // not arm a focus request that would otherwise fire later - possibly
        // on a different photo - after the user exits fullscreen or navigates.
        let (mut app, _ids) = app_with_photos(1);
        app.develop_fullscreen = true;

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.handle_keys(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(400.0, 300.0));
        harness.run();

        harness.key_press(egui::Key::T);
        harness.run();

        assert!(
            !harness.state().want_focus_tag_field,
            "the develop panel (and its tag_editor) is hidden in fullscreen, \
             so the flag must not be set"
        );
    }

    #[test]
    fn cull_filter_label_and_tag_and_with_rating() {
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[0], 4);
        app.set_label(ids[0], ColorLabel::Red);
        app.session.catalog.add_tag(ids[0], "portrait").unwrap();

        app.set_rating(ids[1], 4);
        app.set_label(ids[1], ColorLabel::Red);
        // ids[1] has no "portrait" tag, so it must drop out below.

        app.set_rating(ids[2], 4);
        app.session.catalog.add_tag(ids[2], "portrait").unwrap();
        // ids[2] has no Red label, so it must drop out below.
        app.reload_assets();

        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtLeast(4)),
            label: Some(ColorLabel::Red),
            tag: Some("portrait".to_string()),
            ..Default::default()
        });
        assert_eq!(
            app.visible_asset_ids(),
            vec![ids[0]],
            "only the photo matching rating AND label AND tag is visible"
        );
    }

    #[test]
    fn cull_filter_is_active_includes_label_and_tag() {
        assert!(CullFilter {
            label: Some(ColorLabel::Red),
            ..Default::default()
        }
        .is_active());
        assert!(CullFilter {
            tag: Some("portrait".to_string()),
            ..Default::default()
        }
        .is_active());
        assert!(!CullFilter::default().is_active());
    }

    #[test]
    fn clear_resets_label_and_tag() {
        let (mut app, ids) = app_with_photos(1);
        app.set_label(ids[0], ColorLabel::Red);
        app.session.catalog.add_tag(ids[0], "portrait").unwrap();
        app.reload_assets();

        app.set_cull_filter(CullFilter {
            label: Some(ColorLabel::Red),
            tag: Some("portrait".to_string()),
            ..Default::default()
        });
        assert!(app.cull_filter.is_active());

        app.set_cull_filter(CullFilter::default());
        assert_eq!(app.cull_filter, CullFilter::default());
    }

    #[test]
    fn cull_filter_repoints_selection_and_clears_it_when_nothing_matches() {
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[2], 5);
        app.session.set_active(ids[0]);

        // The active photo drops out of the filter: selection re-anchors to
        // the first visible one, same as a sidebar folder/import switch.
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtLeast(5)),
            flag: None,
            ..Default::default()
        });
        assert_eq!(app.session.active_id(), Some(ids[2]));

        // Nothing matches: the selection clears rather than pointing at a
        // hidden photo.
        app.set_cull_filter(CullFilter {
            rating: None,
            flag: Some(Flag::Pick),
            ..Default::default()
        });
        assert!(app.visible_asset_ids().is_empty());
        assert!(app.session.selection().is_empty());
    }

    #[test]
    fn filter_bar_stars_flags_and_clear_drive_the_cull_filter() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[1], 3);
        app.set_flag(ids[2], Flag::Pick);
        let mut harness =
            egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.filter_bar(ui), app);
        harness.set_size(egui::vec2(1100.0, 60.0));
        harness.run();

        // Click the third star: "3 stars or more" (the default ≥ comparator).
        harness.get_all_by_label("★").nth(2).unwrap().click();
        harness.run();
        assert_eq!(
            harness.state().cull_filter.rating,
            Some(RatingFilter::AtLeast(3))
        );
        assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);

        // The comparator toggle re-reads the active stars: ≥3 → =3 → ≤3.
        harness.get_by_label("≥").click();
        harness.run();
        assert_eq!(
            harness.state().cull_filter.rating,
            Some(RatingFilter::Exactly(3))
        );
        assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);
        harness.get_by_label("=").click();
        harness.run();
        assert_eq!(
            harness.state().cull_filter.rating,
            Some(RatingFilter::AtMost(3))
        );
        assert_eq!(harness.state().visible_asset_ids().len(), 3);

        // Clicking the active star again toggles the rating filter off; the
        // comparator choice itself sticks around for the next click.
        harness.get_all_by_label("★").nth(2).unwrap().click();
        harness.run();
        assert_eq!(harness.state().cull_filter, CullFilter::default());
        assert_eq!(harness.state().rating_op, RatingOp::AtMost);

        // "Picked" narrows to the flagged photo; "Clear" resets the bar.
        harness.get_by_label("Picked").click();
        harness.run();
        assert_eq!(harness.state().cull_filter.flag, Some(Flag::Pick));
        assert_eq!(harness.state().visible_asset_ids(), vec![ids[2]]);
        harness.get_by_label("Clear").click();
        harness.run();
        assert!(!harness.state().cull_filter.is_active());
        assert_eq!(harness.state().visible_asset_ids().len(), 3);
    }

    #[test]
    fn filter_bar_label_chip_and_tag_combo_drive_the_cull_filter() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(3);
        app.set_label(ids[0], ColorLabel::Red);
        app.session.catalog.add_tag(ids[1], "portrait").unwrap();
        app.reload_assets();

        let mut harness =
            egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.filter_bar(ui), app);
        harness.set_size(egui::vec2(900.0, 60.0));
        harness.run();

        // Clicking the "Red" label chip narrows to the labeled photo.
        harness.get_by_label("Red").click();
        harness.run();
        assert_eq!(harness.state().cull_filter.label, Some(ColorLabel::Red));
        assert_eq!(harness.state().visible_asset_ids(), vec![ids[0]]);

        // Clicking the active chip again clears it (toggle semantics).
        harness.get_by_label("Red").click();
        harness.run();
        assert_eq!(harness.state().cull_filter.label, None);
        assert_eq!(harness.state().visible_asset_ids().len(), 3);

        // The tag combo offers only tags that exist in the catalog; picking
        // one narrows to the tagged photo.
        harness.get_by_role(egui::accesskit::Role::ComboBox).click();
        harness.run();
        harness.get_by_label("portrait").click();
        harness.run();
        assert_eq!(harness.state().cull_filter.tag.as_deref(), Some("portrait"));
        assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);
    }

    #[test]
    fn sort_default_is_capture_time_ascending() {
        // Deliberately insert out of capture-time order; the default sort
        // (CaptureTime/Asc) must reproduce Catalog::all_assets()' order (#8
        // decision 1), so the default Library view is unchanged.
        let rows: &[(&str, &str)] = &[
            ("zebra.arw", "2026-06-13T09:00:00"),
            ("alpha.arw", "2026-06-13T07:00:00"),
            ("mike.arw", "2026-06-13T08:00:00"),
        ];
        let cat = Catalog::open_in_memory().unwrap();
        for (name, cap) in rows {
            let mut a = fake_asset();
            a.path = format!("/photos/{name}").into();
            a.filename = (*name).to_string();
            a.content_hash = format!("hash-{name}");
            a.captured_at = Some((*cap).to_string());
            a.metadata.captured_at = a.captured_at.clone();
            cat.insert_asset(&a).unwrap();
        }
        let canonical: Vec<AssetId> = cat.all_assets().unwrap().iter().map(|a| a.id).collect();

        let app = RpeApp::new(cat);
        assert_eq!(app.sort_key, SortKey::CaptureTime);
        assert_eq!(app.sort_order, SortOrder::Asc);
        assert_eq!(app.visible_asset_ids(), canonical);
    }

    #[test]
    fn sort_by_rating_desc_orders_grid() {
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[0], 2);
        app.set_rating(ids[1], 5);
        app.set_rating(ids[2], 3);

        app.set_sort(SortKey::Rating, SortOrder::Desc);
        assert_eq!(app.visible_asset_ids(), vec![ids[1], ids[2], ids[0]]);

        app.set_sort(SortKey::Rating, SortOrder::Asc);
        assert_eq!(app.visible_asset_ids(), vec![ids[0], ids[2], ids[1]]);
    }

    #[test]
    fn sort_by_filename_asc_is_alphabetical() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut names = ["charlie.arw", "alpha.arw", "bravo.arw"]
            .into_iter()
            .map(|name| {
                let mut a = fake_asset();
                a.path = format!("/photos/{name}").into();
                a.filename = name.to_string();
                a.content_hash = format!("hash-{name}");
                (name, cat.insert_asset(&a).unwrap())
            })
            .collect::<Vec<_>>();
        names.sort_by_key(|(name, _)| *name);
        let expected: Vec<AssetId> = names.into_iter().map(|(_, id)| id).collect();

        let mut app = RpeApp::new(cat);
        app.set_sort(SortKey::Filename, SortOrder::Asc);
        assert_eq!(app.visible_asset_ids(), expected);
    }

    #[test]
    fn thumb_border_matches_label_color_and_skips_none() {
        assert_eq!(thumb_border(ColorLabel::None), None);
        for label in [
            ColorLabel::Red,
            ColorLabel::Yellow,
            ColorLabel::Green,
            ColorLabel::Blue,
            ColorLabel::Purple,
        ] {
            let stroke = thumb_border(label).expect("labeled thumbnail must have a border");
            assert_eq!(stroke.color, label_color(label));
        }
    }

    #[test]
    fn thumb_tint_dims_only_rejects() {
        assert_eq!(
            thumb_tint(Flag::Reject),
            Some(egui::Color32::from_gray(100))
        );
        assert_eq!(thumb_tint(Flag::Pick), None);
        assert_eq!(thumb_tint(Flag::Unflagged), None);
    }

    #[test]
    fn color_rename_strings() {
        assert_eq!(group_by_label(Some(GroupBy::Label)), "Color");
    }

    #[test]
    fn filmstrip_shows_star_rating() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.set_rating(ids[0], 3);
        app.set_rating(ids[1], 0);

        let harness = filmstrip_harness(app);
        assert!(
            harness.query_by_label(&stars(3)).is_some(),
            "the rated photo's star count must always be visible in the filmstrip"
        );
        assert!(
            harness.query_by_label(&stars(0)).is_some(),
            "an unrated photo still shows its (empty) star row"
        );
    }

    #[test]
    fn filmstrip_shows_flag_indicator() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.set_flag(ids[0], Flag::Pick);
        app.set_flag(ids[1], Flag::Reject);

        let harness = filmstrip_harness(app);
        assert!(
            harness.query_by_label(flag_glyph(Flag::Pick)).is_some(),
            "a picked photo's flag glyph must be visible in the filmstrip"
        );
        assert!(
            harness.query_by_label(flag_glyph(Flag::Reject)).is_some(),
            "a rejected photo's flag glyph must be visible in the filmstrip"
        );
    }

    /// A photo with more than one Develop version shows a compact `×N` count
    /// in the filmstrip; a single-version photo shows nothing extra (#276).
    /// The filmstrip must stay exactly one item per photo regardless.
    #[test]
    fn filmstrip_shows_version_count_indicator() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.session.set_active(ids[0]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.create_version();
        app.reload_assets();

        let harness = filmstrip_harness(app);
        assert!(
            harness.query_by_label("×2").is_some(),
            "the two-version photo shows a ×2 indicator in the filmstrip"
        );
        assert!(
            harness.query_by_label("×1").is_none(),
            "a single-version photo shows no version-count indicator at all"
        );
    }

    #[test]
    fn sort_grid_filmstrip_and_select_all_order_agree() {
        // Capture-time order deliberately disagrees with rating order, so a
        // materializer that forgets to sort (or sorts inconsistently) shows
        // up as a mismatch between the grid, filmstrip, and select-all order.
        let rows: &[(&str, &str, u8)] = &[
            ("zebra.arw", "2026-06-13T07:00:00", 1),
            ("alpha.arw", "2026-06-13T08:00:00", 5),
            ("mike.arw", "2026-06-13T09:00:00", 3),
        ];
        let cat = Catalog::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for (name, cap, rating) in rows {
            let mut a = fake_asset();
            a.path = format!("/photos/{name}").into();
            a.filename = (*name).to_string();
            a.content_hash = format!("hash-{name}");
            a.captured_at = Some((*cap).to_string());
            a.metadata.captured_at = a.captured_at.clone();
            let id = cat.insert_asset(&a).unwrap();
            cat.set_rating(id, *rating).unwrap();
            ids.push(id);
        }

        let mut app = RpeApp::new(cat);
        app.reload_assets();
        app.session.enter_module(Module::Develop);
        app.set_sort(SortKey::Rating, SortOrder::Desc);

        let grid_order = app.visible_asset_ids();
        let items_order: Vec<AssetId> = app.visible_items().into_iter().map(|(id, _)| id).collect();

        let mut harness = filmstrip_harness(app);
        harness.run();
        let filmstrip_order: Vec<AssetId> = harness
            .state()
            .visible_assets_ordered()
            .into_iter()
            .map(|a| a.id)
            .collect();

        assert_eq!(grid_order, items_order, "grid ids vs grid items disagree");
        assert_eq!(
            grid_order, filmstrip_order,
            "grid and filmstrip order disagree"
        );
        assert_ne!(
            grid_order, ids,
            "sanity: rating order must differ from capture-time insertion order"
        );
    }

    #[test]
    fn selection_order_agrees_with_grid_sections_when_grouped() {
        // The grid, the Develop filmstrip, and Action::SelectAll must all
        // resolve shift-click/select-all against the same flat order (#8). A
        // regression here (e.g. one call site reading the flat sort order
        // while another reads the grouped/deduped order) would silently
        // desync range-select between views whenever grouping reorders assets
        // relative to the flat sort.
        // Filename-ascending interleaves the two ratings (alpha, bravo,
        // charlie, delta); rating-grouped order pulls the two 2-stars
        // (bravo, delta) together ahead of the two 5-stars (alpha, charlie),
        // so grouping genuinely reshuffles relative to the flat sort.
        let rows: &[(&str, u8)] = &[
            ("alpha.arw", 5),
            ("bravo.arw", 2),
            ("charlie.arw", 5),
            ("delta.arw", 2),
        ];
        let cat = Catalog::open_in_memory().unwrap();
        let mut by_name = std::collections::HashMap::new();
        for (name, rating) in rows {
            let mut a = fake_asset();
            a.path = format!("/photos/{name}").into();
            a.filename = (*name).to_string();
            a.content_hash = format!("hash-{name}");
            let id = cat.insert_asset(&a).unwrap();
            cat.set_rating(id, *rating).unwrap();
            by_name.insert(*name, id);
        }

        let mut app = RpeApp::new(cat);
        app.reload_assets();
        app.set_sort(SortKey::Filename, SortOrder::Asc);
        app.set_group_by(Some(GroupBy::Rating));

        let sections = app.visible_sections();
        let expected_order = RpeApp::dedup_section_order(&sections);
        // Sanity: grouping really did reorder relative to the flat sort.
        assert_ne!(expected_order, app.visible_asset_ids());
        assert_eq!(
            app.selection_order(),
            expected_order,
            "selection_order must match the grid's grouped/deduped section order"
        );

        // A shift-click range from bravo to alpha (spanning the rating
        // section boundary) — exercised via `Session::select_range`, the same
        // logic `on_thumb_click`'s shift-click branch calls in both the grid
        // and the filmstrip — must select the grouped-order slice, not the
        // flat filename-order slice.
        let order = app.selection_order();
        app.session.select_single(by_name["bravo.arw"]);
        app.session.select_range(&order, by_name["alpha.arw"]);

        let bravo_pos = order
            .iter()
            .position(|id| *id == by_name["bravo.arw"])
            .unwrap();
        let alpha_pos = order
            .iter()
            .position(|id| *id == by_name["alpha.arw"])
            .unwrap();
        let (lo, hi) = if bravo_pos <= alpha_pos {
            (bravo_pos, alpha_pos)
        } else {
            (alpha_pos, bravo_pos)
        };
        assert_eq!(app.session.selection(), &order[lo..=hi]);
    }

    #[test]
    fn sort_tie_break_is_stable_filename() {
        // Two assets tie on rating; the engine's filename tie-break must
        // decide the order deterministically, not insertion order.
        let cat = Catalog::open_in_memory().unwrap();
        let mut zebra = fake_asset();
        zebra.path = "/photos/zebra.arw".into();
        zebra.filename = "zebra.arw".into();
        zebra.content_hash = "hash-zebra".into();
        let zebra_id = cat.insert_asset(&zebra).unwrap();
        cat.set_rating(zebra_id, 3).unwrap();

        let mut alpha = fake_asset();
        alpha.path = "/photos/alpha.arw".into();
        alpha.filename = "alpha.arw".into();
        alpha.content_hash = "hash-alpha".into();
        let alpha_id = cat.insert_asset(&alpha).unwrap();
        cat.set_rating(alpha_id, 3).unwrap();

        let mut app = RpeApp::new(cat);
        app.set_sort(SortKey::Rating, SortOrder::Asc);
        assert_eq!(app.visible_asset_ids(), vec![alpha_id, zebra_id]);

        app.set_sort(SortKey::Rating, SortOrder::Desc);
        assert_eq!(app.visible_asset_ids(), vec![zebra_id, alpha_id]);
    }

    #[test]
    fn sort_bar_combo_and_direction_toggle_update_state() {
        use egui_kittest::kittest::{By, Queryable};
        let (app, _ids) = app_with_photos(3);
        assert_eq!(app.sort_key, SortKey::CaptureTime);
        assert_eq!(app.sort_order, SortOrder::Asc);

        let mut harness =
            egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.sort_bar(ui), app);
        harness.set_size(egui::vec2(720.0, 60.0));
        harness.run();

        // Direction toggle flips Asc -> Desc.
        harness.get_by_label("⏫").click();
        harness.run();
        assert_eq!(harness.state().sort_order, SortOrder::Desc);

        // Opening the combo (identified by its currently selected value, since
        // it has no separate accessible label) and picking a key updates
        // sort_key.
        harness
            .get(
                By::new()
                    .role(egui::accesskit::Role::ComboBox)
                    .value("Capture time"),
            )
            .click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Rating")
            .click();
        harness.run();
        assert_eq!(harness.state().sort_key, SortKey::Rating);
    }

    #[test]
    fn group_none_renders_flat_order() {
        // `group_by == None` must produce exactly one section whose id order
        // equals `visible_asset_ids()` — the pre-grouping flat grid (#8).
        let (app, ids) = app_with_photos(3);
        assert_eq!(app.group_by, None);
        let sections = app.visible_sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].1, app.visible_asset_ids());
        assert_eq!(sections[0].1, ids);
    }

    #[test]
    fn group_by_rating_sections_in_key_order() {
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[0], 2);
        app.set_rating(ids[1], 5);
        app.set_rating(ids[2], 2);

        app.set_group_by(Some(GroupBy::Rating));
        let sections = app.visible_sections();

        // Keys are "N star" strings in BTreeMap (lexical) order, matching
        // `rpe_catalog::group` (#8) — single digits sort correctly lexically.
        let keys: Vec<&str> = sections.iter().map(|(k, _)| k.as_str()).collect();
        let mut sorted_keys = keys.clone();
        sorted_keys.sort();
        assert_eq!(keys, sorted_keys, "sections must be in key-sorted order");

        let two_star = sections
            .iter()
            .find(|(k, _)| k == "2 star")
            .expect("2 star section");
        assert_eq!(two_star.1, vec![ids[0], ids[2]]);
        let five_star = sections
            .iter()
            .find(|(k, _)| k == "5 star")
            .expect("5 star section");
        assert_eq!(five_star.1, vec![ids[1]]);
    }

    #[test]
    fn group_within_section_respects_active_sort() {
        // Rating-group two photos that tie on rating but differ in filename;
        // sort by filename descending and confirm the section preserves that
        // order rather than insertion order (#8, decision 3: group over the
        // already-sorted visible list, no per-section re-sort).
        let cat = Catalog::open_in_memory().unwrap();
        let mut zebra = fake_asset();
        zebra.path = "/photos/zebra.arw".into();
        zebra.filename = "zebra.arw".into();
        zebra.content_hash = "hash-zebra".into();
        let zebra_id = cat.insert_asset(&zebra).unwrap();
        cat.set_rating(zebra_id, 3).unwrap();

        let mut alpha = fake_asset();
        alpha.path = "/photos/alpha.arw".into();
        alpha.filename = "alpha.arw".into();
        alpha.content_hash = "hash-alpha".into();
        let alpha_id = cat.insert_asset(&alpha).unwrap();
        cat.set_rating(alpha_id, 3).unwrap();

        let mut app = RpeApp::new(cat);
        app.set_sort(SortKey::Filename, SortOrder::Desc);
        app.set_group_by(Some(GroupBy::Rating));

        let sections = app.visible_sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].1, vec![zebra_id, alpha_id]);
    }

    #[test]
    fn group_keys_match_engine() {
        // Guards GUI/engine keying drift (#8, decision 2): for every asset and
        // dimension, `visible_sections`'s bucket membership must agree with
        // `GroupBy::keys_for`, the same function `rpe_catalog::group` uses.
        let cat = Catalog::open_in_memory().unwrap();
        let mut a = fake_asset_n(0);
        a.filename = "a.arw".into();
        let a_id = cat.insert_asset(&a).unwrap();
        cat.set_rating(a_id, 4).unwrap();
        cat.add_tag(a_id, "birds").unwrap();
        cat.add_tag(a_id, "wildlife").unwrap();

        let mut b = fake_asset_n(1);
        b.filename = "b.arw".into();
        let b_id = cat.insert_asset(&b).unwrap();

        let mut app = RpeApp::new(cat);
        app.reload_assets();

        for by in GroupBy::ALL {
            app.set_group_by(Some(by));
            let sections = app.visible_sections();
            for (id, asset) in [
                (a_id, app.asset(a_id).unwrap().clone()),
                (b_id, app.asset(b_id).unwrap().clone()),
            ] {
                let expected_keys = by.keys_for(&asset);
                for k in &expected_keys {
                    let (_, ids) = sections
                        .iter()
                        .find(|(key, _)| key == k)
                        .unwrap_or_else(|| panic!("missing section {k:?} for {by:?}"));
                    assert!(ids.contains(&id), "section {k:?} missing asset {id}");
                }
            }
        }
    }

    #[test]
    fn group_by_tag_multitag_asset_in_multiple_sections() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut a = fake_asset_n(0);
        a.filename = "a.arw".into();
        let id = cat.insert_asset(&a).unwrap();
        cat.add_tag(id, "birds").unwrap();
        cat.add_tag(id, "wildlife").unwrap();

        let mut app = RpeApp::new(cat);
        app.reload_assets();
        app.set_group_by(Some(GroupBy::Tag));

        let sections = app.visible_sections();
        let membership = sections.iter().filter(|(_, ids)| ids.contains(&id)).count();
        assert_eq!(membership, 2, "multi-tag asset must join both tag sections");
    }

    #[test]
    fn group_tag_selection_order_dedupes_first_occurrence() {
        // The flat `order` passed to `on_thumb_click`/`select_range` must
        // dedupe an id that appears in multiple Tag sections, keeping its
        // first occurrence's position — otherwise shift-range math double
        // counts it (#8, decision 6, the load-bearing hazard).
        let cat = Catalog::open_in_memory().unwrap();
        let mut multi = fake_asset_n(0);
        multi.filename = "a.arw".into();
        let multi_id = cat.insert_asset(&multi).unwrap();
        cat.add_tag(multi_id, "birds").unwrap();
        cat.add_tag(multi_id, "wildlife").unwrap();

        let mut single = fake_asset_n(1);
        single.filename = "b.arw".into();
        let single_id = cat.insert_asset(&single).unwrap();
        cat.add_tag(single_id, "birds").unwrap();

        let mut app = RpeApp::new(cat);
        app.reload_assets();
        app.set_group_by(Some(GroupBy::Tag));

        let sections = app.visible_sections();
        // Reproduce library_view's flat-order construction.
        let mut order: Vec<AssetId> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (_, ids) in &sections {
            for id in ids {
                if seen.insert(*id) {
                    order.push(*id);
                }
            }
        }

        let occurrences = order.iter().filter(|id| **id == multi_id).count();
        assert_eq!(occurrences, 1, "deduped order must list each id once");
        assert!(order.contains(&single_id));
    }

    #[test]
    fn group_partitions_filtered_set_only() {
        // Grouping must partition the already-filtered visible list, never the
        // full catalog (#8, decision 8).
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[0], 5);
        app.set_rating(ids[1], 2);
        app.set_rating(ids[2], 5);

        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtLeast(5)),
            ..Default::default()
        });
        app.set_group_by(Some(GroupBy::Rating));

        let sections = app.visible_sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].0, "5 star");
        let all_ids: Vec<AssetId> = sections.iter().flat_map(|(_, ids)| ids.clone()).collect();
        assert!(
            !all_ids.contains(&ids[1]),
            "filtered-out asset must not appear"
        );
    }

    #[test]
    fn group_bar_combo_updates_state() {
        use egui_kittest::kittest::{By, Queryable};
        let (app, _ids) = app_with_photos(3);
        assert_eq!(app.group_by, None);

        let mut harness =
            egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.group_bar(ui), app);
        harness.set_size(egui::vec2(720.0, 60.0));
        harness.run();

        harness
            .get(
                By::new()
                    .role(egui::accesskit::Role::ComboBox)
                    .value("None"),
            )
            .click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Date")
            .click();
        harness.run();
        assert_eq!(harness.state().group_by, Some(GroupBy::Date));

        harness
            .get(
                By::new()
                    .role(egui::accesskit::Role::ComboBox)
                    .value("Date"),
            )
            .click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "None")
            .click();
        harness.run();
        assert_eq!(harness.state().group_by, None);
    }

    #[test]
    fn collapsed_group_hides_thumbnails_but_keeps_selection_order() {
        // Decision 4 (#8 follow-up): collapsing a section is view-only. The
        // flat `selection_order()` that shift-range/arrow-nav resolve
        // positions against must still include the collapsed section's ids
        // in their normal position, even though `library_view` skips
        // rendering that section's thumbnails.
        let (mut app, ids) = app_with_photos(3);
        app.set_rating(ids[0], 5);
        app.set_rating(ids[1], 2);
        app.set_rating(ids[2], 5);
        app.set_group_by(Some(GroupBy::Rating));

        let before = app.selection_order();
        app.collapsed_groups.insert("5 star".to_string());
        let after = app.selection_order();

        assert_eq!(
            before, after,
            "collapsing a section must not change selection order"
        );
        assert!(after.contains(&ids[0]));
        assert!(after.contains(&ids[2]));

        // The rendering hazard: `library_view` checks
        // `collapsed_groups.contains(key)` per section before drawing its
        // thumbnails, so the collapsed "5 star" section's ids are absent from
        // what actually gets rendered even though they remain in
        // `selection_order()`.
        let sections = app.visible_sections();
        let rendered: Vec<AssetId> = sections
            .iter()
            .filter(|(key, _)| !app.collapsed_groups.contains(key))
            .flat_map(|(_, ids)| ids.clone())
            .collect();
        assert!(!rendered.contains(&ids[0]));
        assert!(!rendered.contains(&ids[2]));
        assert!(rendered.contains(&ids[1]));
    }

    #[test]
    fn switching_group_by_clears_collapsed_state() {
        // `collapsed_groups` is keyed by the bare display-key string, which
        // isn't namespaced by dimension — e.g. a Tag named "reject" would
        // collide with Flag's "reject" section. Switching dimensions clears
        // collapse state so a section can't render pre-collapsed under a
        // dimension the user never touched.
        let (mut app, ids) = app_with_photos(2);
        app.set_flag(ids[0], Flag::Reject);
        app.set_group_by(Some(GroupBy::Flag));
        app.collapsed_groups.insert("reject".to_string());
        assert!(!app.collapsed_groups.is_empty());

        app.set_group_by(Some(GroupBy::Tag));
        assert!(
            app.collapsed_groups.is_empty(),
            "collapse state must not survive a group-by dimension switch"
        );
    }

    #[test]
    fn toggle_collapse_via_header() {
        use egui_kittest::kittest::{By, Queryable};
        let (mut app, ids) = app_with_photos(2);
        app.set_rating(ids[0], 3);
        app.set_rating(ids[1], 3);
        app.set_group_by(Some(GroupBy::Rating));
        assert!(app.collapsed_groups.is_empty());

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let caret = if app.collapsed_groups.contains("3 star") {
                    "▶"
                } else {
                    "▼"
                };
                if ui
                    .add(
                        egui::Label::new(format!("{caret} 3 star (2)")).sense(egui::Sense::click()),
                    )
                    .clicked()
                {
                    if app.collapsed_groups.contains("3 star") {
                        app.collapsed_groups.remove("3 star");
                    } else {
                        app.collapsed_groups.insert("3 star".to_string());
                    }
                }
            },
            app,
        );
        harness.set_size(egui::vec2(720.0, 60.0));
        harness.run();

        harness.get(By::new().label("▼ 3 star (2)")).click();
        harness.run();
        assert!(harness.state().collapsed_groups.contains("3 star"));

        harness.get(By::new().label("▶ 3 star (2)")).click();
        harness.run();
        assert!(!harness.state().collapsed_groups.contains("3 star"));
    }

    #[test]
    fn group_order_flip_reverses_sections() {
        let (mut app, ids) = app_with_photos(3);
        app.set_label(ids[0], ColorLabel::Blue);
        app.set_label(ids[1], ColorLabel::Red);
        app.set_label(ids[2], ColorLabel::Green);
        app.set_group_by(Some(GroupBy::Label));

        assert_eq!(app.group_order, SortOrder::Asc);
        let asc_keys: Vec<String> = app.visible_sections().into_iter().map(|(k, _)| k).collect();

        app.set_group_order(SortOrder::Desc);
        let desc_keys: Vec<String> = app.visible_sections().into_iter().map(|(k, _)| k).collect();

        let mut reversed = desc_keys.clone();
        reversed.reverse();
        assert_eq!(asc_keys, reversed);
        assert_ne!(asc_keys, desc_keys, "labels aren't a palindrome order");
    }

    #[test]
    fn group_order_flip_does_not_change_within_section_order() {
        // Decision 5 (#8 follow-up): the group-order flip reorders which
        // section heads the list, but must not touch photo order within any
        // one section — that's `sort_order`'s job, not `group_order`'s.
        let cat = Catalog::open_in_memory().unwrap();
        let mut zebra = fake_asset_n(0);
        zebra.path = "/photos/zebra.arw".into();
        zebra.filename = "zebra.arw".into();
        zebra.content_hash = "hash-zebra".into();
        let zebra_id = cat.insert_asset(&zebra).unwrap();
        cat.set_rating(zebra_id, 3).unwrap();

        let mut alpha = fake_asset_n(1);
        alpha.path = "/photos/alpha.arw".into();
        alpha.filename = "alpha.arw".into();
        alpha.content_hash = "hash-alpha".into();
        let alpha_id = cat.insert_asset(&alpha).unwrap();
        cat.set_rating(alpha_id, 3).unwrap();

        let mut app = RpeApp::new(cat);
        app.set_sort(SortKey::Filename, SortOrder::Desc);
        app.set_group_by(Some(GroupBy::Rating));

        let asc_section = app
            .visible_sections()
            .into_iter()
            .find(|(k, _)| k == "3 star")
            .unwrap();
        app.set_group_order(SortOrder::Desc);
        let desc_section = app
            .visible_sections()
            .into_iter()
            .find(|(k, _)| k == "3 star")
            .unwrap();

        assert_eq!(asc_section.1, vec![zebra_id, alpha_id]);
        assert_eq!(
            asc_section.1, desc_section.1,
            "within-section order must be identical regardless of group_order"
        );
    }

    #[test]
    fn group_flip_toggle_updates_state() {
        use egui_kittest::kittest::Queryable;
        let (mut app, _ids) = app_with_photos(2);
        app.set_group_by(Some(GroupBy::Date));
        assert_eq!(app.group_order, SortOrder::Asc);

        let mut harness =
            egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.group_bar(ui), app);
        harness.set_size(egui::vec2(720.0, 60.0));
        harness.run();

        harness.get_by_label("⏫").click();
        harness.run();
        assert_eq!(harness.state().group_order, SortOrder::Desc);

        harness.get_by_label("⏬").click();
        harness.run();
        assert_eq!(harness.state().group_order, SortOrder::Asc);
    }

    #[test]
    fn relink_report_reloads_repaired_paths_and_status() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut asset = fake_asset_n(0);
        asset.path = "/missing/a.arw".into();
        asset.filename = "a.arw".into();
        let id = cat.insert_asset(&asset).unwrap();
        cat.set_missing(id, true).unwrap();

        let mut app = RpeApp::new(cat);
        let repaired = PathBuf::from("/recovered/a.arw");
        app.session.catalog.relink_path(id, &repaired).unwrap();
        app.apply_relink_report(RelinkReport {
            relinked: vec![(id, repaired.clone())],
            still_missing: Vec::new(),
            not_searched: 0,
            candidates_hashed: 1,
        });

        let asset = app.asset(id).unwrap();
        assert_eq!(asset.path, repaired);
        assert!(!asset.missing);
        assert!(app.status.contains("relinked 1"));
        assert!(app.status.contains("0 still missing"));
    }

    #[test]
    fn relink_report_preserves_folder_filter_after_reload() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut bird = fake_asset_n(0);
        bird.path = "/library/birds/a.arw".into();
        let bird_id = cat.insert_asset(&bird).unwrap();
        cat.set_missing(bird_id, true).unwrap();
        let mut mammal = fake_asset_n(1);
        mammal.path = "/library/mammals/b.arw".into();
        let mammal_id = cat.insert_asset(&mammal).unwrap();

        let mut app = RpeApp::new(cat);
        app.session.set_active(mammal_id);
        app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
            "/library/birds",
        ))));
        assert_eq!(app.session.active_id(), Some(bird_id));

        let repaired = PathBuf::from("/library/birds/recovered-a.arw");
        app.session.catalog.relink_path(bird_id, &repaired).unwrap();
        app.apply_relink_report(RelinkReport {
            relinked: vec![(bird_id, repaired)],
            still_missing: Vec::new(),
            not_searched: 0,
            candidates_hashed: 1,
        });

        assert_eq!(app.visible_asset_ids(), vec![bird_id]);
        assert_eq!(app.session.active_id(), Some(bird_id));
        assert!(!app.asset(bird_id).unwrap().missing);
    }

    #[test]
    fn navigation_swaps_the_edit_buffer_and_resets_history() {
        let (mut app, ids) = app_with_photos(2);

        // Edit photo 0 (a settled slider drag) and enter crop mode.
        app.working.exposure = 1.25;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        app.enter_crop_mode();

        // Step to photo 1: fresh buffer, fresh history, crop mode dropped.
        app.navigate(1);
        app.sync_working();
        assert_eq!(app.working_id, Some(ids[1]));
        assert_eq!(app.working.exposure, 0.0);
        assert!(app.history.undo.is_empty());
        assert!(app.crop_edit.is_none());

        // ...and back: photo 0's persisted edit comes back with it.
        app.navigate(-1);
        app.sync_working();
        assert_eq!(app.working.exposure, 1.25);
    }

    fn library_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
        app.session.enter_module(Module::Library);
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.library_view(ui, &ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(1100.0, 720.0));
        harness.run();
        harness
    }

    #[test]
    fn library_grid_loads_only_visible_uncached_thumbnails() {
        let (app, ids) = app_with_photos(20);
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.library_view(ui, &ctx);
            },
            {
                let mut app = app;
                app.session.enter_module(Module::Library);
                app
            },
        );
        harness.set_size(egui::vec2(1100.0, 720.0));
        harness.step();

        let attempted = ids
            .iter()
            .filter(|id| {
                let path = &harness.state().asset(**id).unwrap().path;
                harness.state().images.thumb_cached(**id, path)
            })
            .count();
        assert!(
            attempted > 0,
            "the visible grid should start loading thumbnails"
        );
        assert!(
            attempted < ids.len(),
            "off-screen thumbnails should remain lazy: attempted={attempted} total={}",
            ids.len()
        );
    }

    fn secondary_click(harness: &mut egui_kittest::Harness<'static, RpeApp>, pos: egui::Pos2) {
        let events = &mut harness.input_mut().events;
        events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        harness.run();
    }

    #[test]
    fn grid_single_click_selects_and_double_click_opens_develop() {
        use egui::Modifiers;
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(3);
        app.session.enter_module(Module::Library);
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.library_view(ui, &ctx);
            },
            app,
        );
        // Wider than the other Library harnesses: this test locates cells by
        // position (`nth`), so the grid needs enough width past the folder
        // and tag-metadata side panels to keep 3 cells on one row.
        harness.set_size(egui::vec2(1400.0, 720.0));
        harness.run();

        // A single click on the second cell (fake paths have no preview, so
        // cells render as "(no preview)" buttons) selects it — and stays in
        // the Library, the point of #191.
        harness
            .get_all_by_label("(no preview)")
            .nth(1)
            .unwrap()
            .click();
        harness.run();
        assert_eq!(harness.state().session.active_id(), Some(ids[1]));
        assert_eq!(harness.state().session.module(), Module::Library);

        // A double-click selects and opens Develop. Both press/release pairs
        // go into a single frame's raw input: kittest's queue dispatches one
        // event per 0.25s step, which egui's 0.3s double-click window can
        // never span. (A different cell than above, so the single click
        // can't pair with these.)
        let pos = harness
            .get_all_by_label("(no preview)")
            .nth(2)
            .unwrap()
            .rect()
            .center();
        let events = &mut harness.input_mut().events;
        events.push(egui::Event::PointerMoved(pos));
        for _ in 0..2 {
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                });
            }
        }
        harness.run();
        assert_eq!(harness.state().session.active_id(), Some(ids[2]));
        assert_eq!(harness.state().session.module(), Module::Develop);
    }

    /// The Library grid shows the same compact `×N` version-count indicator
    /// as the filmstrip (#276), and stays exactly one item per photo — a
    /// two-version photo is still a single grid cell, just with the count
    /// visible on it.
    #[test]
    fn library_grid_shows_version_count_indicator() {
        use egui_kittest::kittest::Queryable;
        let (mut app, ids) = app_with_photos(2);
        app.session.set_active(ids[0]);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.create_version();
        app.reload_assets();

        let harness = library_harness(app);
        assert!(
            harness.query_by_label("×2").is_some(),
            "the two-version photo shows a ×2 indicator in the Library grid"
        );
        assert!(
            harness.query_by_label("×1").is_none(),
            "a single-version photo shows no version-count indicator at all"
        );
        // Still exactly 2 grid cells (one per photo), not 3 for the extra version.
        assert_eq!(harness.get_all_by_label("(no preview)").count(), 2);
    }

    #[test]
    fn library_offers_relink_for_an_absent_unflagged_original() {
        use egui_kittest::kittest::Queryable as _;
        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("moved/original.arw");
        let (app, id) = app_with_asset_path(&missing_path);
        assert!(!missing_path.exists());
        assert!(!app.asset(id).unwrap().missing);

        let mut harness = library_harness(app);
        let tile_center = harness.get_by_label("(no preview)").rect().center();
        secondary_click(&mut harness, tile_center);

        assert!(harness.query_by_label("Find missing photo...").is_some());
        assert!(harness.query_by_label("Find missing folder...").is_some());
    }

    #[test]
    fn library_does_not_treat_a_present_preview_failure_as_missing() {
        use egui_kittest::kittest::Queryable as _;
        let dir = tempfile::tempdir().unwrap();
        let present_path = dir.path().join("corrupt.arw");
        std::fs::write(&present_path, b"not a decodable raw").unwrap();
        let (app, id) = app_with_asset_path(&present_path);
        assert!(present_path.exists());
        assert!(!effective_missing(app.asset(id).unwrap()));

        let mut harness = library_harness(app);
        let tile_center = harness.get_by_label("(no preview)").rect().center();
        secondary_click(&mut harness, tile_center);

        assert!(harness.query_by_label("Find missing photo...").is_none());
        assert!(harness.query_by_label("Find missing folder...").is_none());
    }

    #[test]
    fn develop_offers_immediate_recovery_for_an_absent_unflagged_original() {
        use egui_kittest::kittest::Queryable as _;
        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("moved/original.arw");
        let (mut app, id) = app_with_asset_path(&missing_path);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        assert!(!app.asset(id).unwrap().missing);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.develop_view(ui, &ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(1100.0, 720.0));
        harness.run();

        assert!(harness.query_by_label("Original file not found").is_some());
        let path_label = missing_path.display().to_string();
        assert!(harness.query_by_label(&path_label).is_some());
        assert!(harness.query_by_label("Find missing photo...").is_some());
        assert!(harness.query_by_label("Find missing folder...").is_some());
        assert!(
            !harness.state().preview.is_rendering(),
            "known-absent originals should not start background rendering"
        );
    }

    #[test]
    fn absent_folder_row_exposes_folder_recovery_before_rescan() {
        use egui_kittest::kittest::Queryable as _;
        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("moved-folder/original.arw");
        let (app, _id) = app_with_asset_path(&missing_path);

        let mut harness = library_harness(app);
        let row_center = harness.get_by_label("moved-folder (1) !").rect().center();
        secondary_click(&mut harness, row_center);

        assert!(harness.query_by_label("Find missing folder...").is_some());
        assert!(harness.query_by_label("Find missing photo...").is_none());
    }

    /// An app whose catalog holds one asset per given path, so `folder_tree`
    /// builds a nested sidebar. Content hashes are made unique per row (the
    /// catalog dedups by hash).
    fn app_with_folder_paths(paths: &[&str], settings_path: PathBuf) -> RpeApp {
        let cat = Catalog::open_in_memory().unwrap();
        for (i, p) in paths.iter().enumerate() {
            let mut asset = fake_asset();
            asset.path = PathBuf::from(p);
            asset.filename = Path::new(p)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            asset.content_hash = format!("hash-{i}");
            cat.insert_asset(&asset).unwrap();
        }
        RpeApp::new_with_settings_path(cat, Some(settings_path))
    }

    /// Issue #231, full click-through: a folder's right-click "Remove from
    /// catalog..." hides its photos (grid + sidebar), the confirmation
    /// discloses the non-destructive behavior, "Hidden" lists it with a
    /// Restore action, and Restore brings it back exactly.
    #[test]
    fn removing_a_folder_hides_it_and_restore_brings_it_back() {
        use egui_kittest::kittest::Queryable as _;
        let cfg = tempfile::tempdir().unwrap();
        let settings_path = cfg.path().join("settings.json");
        let app = app_with_folder_paths(
            &[
                "/photos/tripA/a.arw",
                "/photos/tripA/b.arw",
                "/photos/tripB/c.arw",
            ],
            settings_path,
        );
        // `library_view` alone doesn't render the hide-folder confirmation —
        // like every modal overlay (delete, settings, import), it's rendered
        // at the top level alongside the active module — so this harness
        // renders both in one frame, matching `RpeApp::ui`'s real order.
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.library_view(ui, &ctx);
                app.hide_folder_overlay_ui(&ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(1100.0, 720.0));
        harness.run();
        assert_eq!(harness.state().assets.len(), 3);
        assert!(
            harness.query_by_label("Hidden").is_none(),
            "nothing hidden yet"
        );

        let row_center = harness.get_by_label("tripA (2) !").rect().center();
        secondary_click(&mut harness, row_center);
        assert!(harness.query_by_label("Remove from catalog...").is_some());
        harness.get_by_label("Remove from catalog...").click();
        harness.run();

        // The confirmation names the count and discloses non-destructive
        // behavior before anything is actually hidden.
        assert!(harness
            .query_by_label("Remove “tripA” (2 photos) from the catalog?")
            .is_some());
        assert_eq!(harness.state().assets.len(), 3, "not yet hidden");
        harness.get_by_label("Remove from Catalog").click();
        harness.run();

        // tripA's photos are gone from the grid and its sidebar row, but the
        // rows and their develop state are intact (not deleted).
        assert!(harness.query_by_label("tripA (2) !").is_none());
        assert_eq!(
            harness.state().assets.len(),
            1,
            "tripA's 2 photos are hidden"
        );
        let hidden_ids: Vec<_> = harness.state().hidden_assets.iter().map(|a| a.id).collect();
        assert_eq!(hidden_ids.len(), 2);
        for id in &hidden_ids {
            let hidden = harness.state().session.catalog.get(*id).unwrap().unwrap();
            assert!(hidden.hidden);
            assert!(
                hidden.develop.is_identity(),
                "row and develop state are intact, just not listed"
            );
        }

        // Restorable from the Hidden section. "photos" (the recursive parent
        // bucket) and "tripA" (the leaf) both get a Restore button here since
        // tripA is the only hidden folder — sorted parent-before-child, so
        // the leaf's is the second; either restores the same 2 photos.
        assert!(harness.query_by_label("Hidden").is_some());
        assert!(harness.query_by_label("tripA (2)").is_some());
        harness.get_all_by_label("Restore").nth(1).unwrap().click();
        harness.run();

        assert!(harness.query_by_label("tripA (2) !").is_some());
        assert_eq!(harness.state().assets.len(), 3);
        assert!(harness.state().hidden_assets.is_empty());
        assert!(harness.query_by_label("Hidden").is_none());
    }

    // Synthetic assets point at paths that don't exist on disk, so every folder
    // row carries the "!" missing-folder recovery marker (see
    // `folder_recovery_available`). That's orthogonal to collapse; these labels
    // just spell out the exact rendered text the harness queries.
    #[test]
    fn folder_tree_triangle_collapses_descendants_and_persists() {
        use egui_kittest::kittest::Queryable as _;
        let cfg = tempfile::tempdir().unwrap();
        let settings_path = cfg.path().join("settings.json");
        // Two photos in the same subfolder → "photos" is the only parent
        // (the sole triangle); "2024" is a leaf. Hermetic config dir means the
        // app starts with nothing collapsed regardless of the dev's profile.
        let app = app_with_folder_paths(
            &["/photos/2024/a.arw", "/photos/2024/b.arw"],
            settings_path.clone(),
        );
        let mut harness = library_harness(app);
        assert!(harness.state().settings.collapsed_folders.is_empty());

        // Both the parent and its descendant render initially.
        assert!(harness.query_by_label("photos (2) !").is_some());
        assert!(harness.query_by_label("2024 (2) !").is_some());

        // Clicking the collapse triangle hides the descendant and records the
        // collapse (keyed by the parent's own path) — without filtering.
        harness.get_by_label("▾").click();
        harness.run();
        assert!(
            harness
                .state()
                .settings
                .collapsed_folders
                .contains(&PathBuf::from("/photos")),
            "collapsing records the folder's own path"
        );
        assert!(
            harness.state().library_filter.is_none(),
            "triangle must not filter"
        );
        assert!(
            harness.query_by_label("2024 (2) !").is_none(),
            "descendant row is hidden while the parent is collapsed"
        );
        assert!(harness.query_by_label("photos (2) !").is_some());

        // The collapse persisted to the hermetic settings.json, so a fresh
        // load sees it — this is what survives a restart (#230).
        let reloaded = Settings::load_from(&settings_path);
        assert!(reloaded
            .collapsed_folders
            .contains(&PathBuf::from("/photos")));

        // Expanding restores the descendant.
        harness.get_by_label("▸").click();
        harness.run();
        assert!(harness.state().settings.collapsed_folders.is_empty());
        assert!(harness.query_by_label("2024 (2) !").is_some());
    }

    #[test]
    fn folder_label_click_filters_without_collapsing() {
        use egui_kittest::kittest::Queryable as _;
        let cfg = tempfile::tempdir().unwrap();
        let settings_path = cfg.path().join("settings.json");
        let app =
            app_with_folder_paths(&["/photos/2024/a.arw", "/photos/2024/b.arw"], settings_path);
        let mut harness = library_harness(app);

        // Clicking the label (not the triangle) filters the library and
        // leaves the collapse state untouched.
        harness.get_by_label("photos (2) !").click();
        harness.run();
        assert_eq!(
            harness.state().library_filter,
            Some(LibraryFilter::Folder(rpe_catalog::FolderFilter::Known(
                PathBuf::from("/photos")
            )))
        );
        assert!(
            harness.state().settings.collapsed_folders.is_empty(),
            "selecting a folder must not collapse it"
        );
        assert!(harness.query_by_label("2024 (2) !").is_some());
    }

    /// Collapsing a folder must hide *all* descendants, including ones that sort
    /// after a same-parent sibling whose name orders before the path separator
    /// ('-' < '/'), which would break a naive adjacency-based hide.
    #[test]
    fn collapsing_hides_non_adjacent_descendants() {
        use egui_kittest::kittest::Queryable as _;
        let cfg = tempfile::tempdir().unwrap();
        let settings_path = cfg.path().join("settings.json");
        // Sorted by path: "/trip", "/trip-notes", "/trip/raw" — the sibling
        // "/trip-notes" sorts between "/trip" and its child "/trip/raw".
        let app = app_with_folder_paths(
            &["/trip/raw/a.arw", "/trip-notes/b.arw", "/trip/c.arw"],
            settings_path,
        );
        let mut harness = library_harness(app);
        assert!(harness.query_by_label("raw (1) !").is_some());

        harness
            .state_mut()
            .settings
            .collapsed_folders
            .insert(PathBuf::from("/trip"));
        harness.run();
        assert!(
            harness.query_by_label("raw (1) !").is_none(),
            "the non-adjacent child of a collapsed folder must still hide"
        );
        assert!(
            harness.query_by_label("trip-notes (1) !").is_some(),
            "an unrelated sibling stays visible"
        );
    }

    /// Headless harness rendering the pieces photo navigation flows through —
    /// the Develop key handler, a text box (for the typing guard; the import
    /// dialog's path field is the real-world instance, but it lives in an
    /// overlay, so the harness renders a standalone one), and the filmstrip —
    /// with real pointer/keyboard input.
    fn filmstrip_harness(app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
        let mut typed = String::new();
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.sync_working();
                app.handle_keys(&ctx);
                ui.add(egui::TextEdit::singleline(&mut typed).hint_text("import path"));
                app.filmstrip(ui, &ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(640.0, 220.0));
        harness.run();
        harness
    }

    #[test]
    fn filmstrip_panel_drag_resizes_within_bounds_and_survives_view_changes() {
        // Drive the real resizable `egui::Panel::bottom("filmstrip")` from
        // `develop_view`, including pointer input on its top separator. This
        // is the outermost headlessly drivable #323 surface: it proves the
        // user gesture, live thumbnail sizing, bounds, photo switches, and
        // fullscreen round-trip together.
        use egui::{Event, PointerButton};
        use egui_kittest::kittest::Queryable;

        let (mut app, ids) = app_with_photos(2);
        app.session.set_active(ids[0]);
        // Set the viewport on the builder so the panel's persistent egui state
        // is initialized at the real test size, rather than at Harness's small
        // default and then carried over after `set_size`.
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .build_ui_state(
                |ui, app: &mut RpeApp| {
                    let ctx = ui.ctx().clone();
                    app.develop_view(ui, &ctx);
                },
                app,
            );
        harness.run();

        let initial = harness.state().filmstrip_height;
        assert_eq!(
            initial, FILMSTRIP_DEFAULT_HEIGHT,
            "the first frame must preserve the pre-#323 default height"
        );
        // The fallback thumbnail is an accessibility Button labelled with the
        // filename. Its top is one standard egui panel margin below the
        // separator hit target.
        let photo_rect = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "0.arw")
            .rect();
        let separator = egui::pos2(700.0, photo_rect.top() - 8.0);
        harness.event(Event::PointerMoved(separator));
        harness.step();
        harness.event(Event::PointerButton {
            pos: separator,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.event(Event::PointerMoved(separator - egui::vec2(0.0, 80.0)));
        harness.step();
        harness.event(Event::PointerButton {
            pos: separator - egui::vec2(0.0, 80.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();

        let resized = harness.state().filmstrip_height;
        assert!(
            resized > initial + 50.0,
            "dragging the top edge upward must make the filmstrip taller: {initial} -> {resized}; photo={photo_rect:?}, separator={separator:?}"
        );
        assert!(
            (FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT).contains(&resized),
            "the dragged height must remain bounded, got {resized}"
        );
        assert_eq!(
            harness.state().filmstrip_thumb_height(),
            resized - FILMSTRIP_METADATA_ROW_HEIGHT,
            "thumbnail cell height must derive from the live panel height"
        );

        // Switching photos does not rebuild the layout state.
        harness.state_mut().session.set_active(ids[1]);
        harness.run();
        assert_eq!(
            harness.state().filmstrip_height,
            resized,
            "photo switches must preserve the chosen height"
        );

        // Fullscreen temporarily omits the panel but must not reset it.
        harness.state_mut().develop_fullscreen = true;
        harness.run();
        assert_eq!(
            harness.state().filmstrip_height,
            resized,
            "fullscreen must retain the session-only height while the strip is hidden"
        );
        harness.state_mut().develop_fullscreen = false;
        harness.run();
        assert_eq!(
            harness.state().filmstrip_height,
            resized,
            "leaving fullscreen must restore the chosen height"
        );
    }

    #[test]
    fn filmstrip_panel_clamps_out_of_range_session_heights() {
        // Fresh panel state for each probe proves the `size_range` wiring
        // itself. The interaction test above proves a real separator drag;
        // these extremes pin the bounds without relying on egui accepting
        // several synthetic drags in one pointer session.
        for input in [
            FILMSTRIP_MIN_HEIGHT - 1_000.0,
            FILMSTRIP_MAX_HEIGHT + 1_000.0,
        ] {
            let (mut app, ids) = app_with_photos(1);
            app.session.set_active(ids[0]);
            app.filmstrip_height = input;
            let harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1400.0, 900.0))
                .build_ui_state(
                    |ui, app: &mut RpeApp| {
                        let ctx = ui.ctx().clone();
                        app.develop_view(ui, &ctx);
                    },
                    app,
                );
            let clamped = harness.state().filmstrip_height;
            assert!(
                (FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT).contains(&clamped),
                "the panel must clamp an out-of-range session height, got {clamped}"
            );
            if input < FILMSTRIP_MIN_HEIGHT {
                assert!(clamped <= FILMSTRIP_DEFAULT_HEIGHT);
            } else {
                assert!(clamped >= FILMSTRIP_DEFAULT_HEIGHT);
            }
        }
    }

    #[test]
    fn filmstrip_click_and_arrows_switch_photos_but_not_while_typing() {
        use egui_kittest::kittest::Queryable;
        let (app, ids) = app_with_photos(3);
        let mut harness = filmstrip_harness(app);

        // Click the third photo's cell. (Fake paths have no embedded preview,
        // so cells render as buttons labelled with the filename.)
        harness.get_by_label("2.arw").click();
        harness.run();
        assert_eq!(harness.state().session.active_id(), Some(ids[2]));

        // Arrow keys step through the strip.
        harness.key_press(egui::Key::ArrowLeft);
        harness.run();
        assert_eq!(harness.state().session.active_id(), Some(ids[1]));
        harness.key_press(egui::Key::ArrowRight);
        harness.run();
        assert_eq!(harness.state().session.active_id(), Some(ids[2]));

        // While a text box has focus, plain-key shortcuts must not fire:
        // arrows stay in the text box and digits don't rate the photo.
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness.key_press(egui::Key::ArrowLeft);
        harness.run();
        harness.key_press(egui::Key::Num3);
        harness.run();
        assert_eq!(
            harness.state().session.active_id(),
            Some(ids[2]),
            "typing must not navigate"
        );
        assert_eq!(
            harness.state().asset(ids[2]).unwrap().cull.rating,
            0,
            "typing must not rate"
        );
    }

    /// #322 acceptance: a filmstrip right-click exposes the same Copy /
    /// Reveal / Export / Delete rows as the Library grid, end to end through
    /// real pointer input (not just the underlying resolver functions).
    #[test]
    fn filmstrip_right_click_exposes_copy_export_and_delete() {
        use egui_kittest::kittest::Queryable as _;
        let (app, _ids) = app_with_photos(3);
        let mut harness = filmstrip_harness(app);

        let tile_center = harness.get_by_label("0.arw").rect().center();
        secondary_click(&mut harness, tile_center);

        assert!(harness.query_by_label("Copy to folder...").is_some());
        assert!(harness.query_by_label("Reveal in file browser").is_some());
        assert!(harness.query_by_label("Export...").is_some());
        assert!(harness.query_by_label("Delete...").is_some());
    }

    /// #322: right-clicking a filmstrip photo that's *not* part of the
    /// current selection acts only on that photo and leaves the existing
    /// selection alone — same semantics `context_menu_targets` already gives
    /// the Library grid.
    #[test]
    fn filmstrip_right_click_on_unselected_photo_targets_only_it() {
        use egui_kittest::kittest::Queryable as _;
        let (mut app, ids) = app_with_photos(3);
        app.session.select(vec![ids[0], ids[1]]);
        let mut harness = filmstrip_harness(app);

        // Right-click the third photo, which isn't part of the selection.
        let tile_center = harness.get_by_label("2.arw").rect().center();
        secondary_click(&mut harness, tile_center);
        harness.get_by_label("Delete...").click();
        harness.run();

        assert_eq!(
            harness
                .state()
                .delete_prompt
                .as_ref()
                .map(|p| p.ids.clone()),
            Some(vec![ids[2]]),
            "acts on only the clicked photo"
        );
        assert_eq!(
            harness.state().session.selection(),
            &[ids[0], ids[1]],
            "the existing selection must survive an unselected right-click"
        );
    }

    /// #322: the complementary selected-group path, driven through the actual
    /// filmstrip menu rather than only the target resolver.
    #[test]
    fn filmstrip_right_click_on_selected_photo_targets_the_selection() {
        use egui_kittest::kittest::Queryable as _;
        let (mut app, ids) = app_with_photos(3);
        app.session.select(vec![ids[0], ids[1]]);
        let mut harness = filmstrip_harness(app);

        let tile_center = harness.get_by_label("0.arw").rect().center();
        secondary_click(&mut harness, tile_center);
        harness.get_by_label("Delete...").click();
        harness.run();

        assert_eq!(
            harness
                .state()
                .delete_prompt
                .as_ref()
                .map(|prompt| prompt.ids.clone()),
            Some(vec![ids[0], ids[1]]),
            "a selected tile targets the whole selection"
        );
        assert_eq!(
            harness.state().session.selection(),
            &[ids[0], ids[1]],
            "right-clicking must not disturb the selection"
        );
    }

    #[test]
    fn batch_cull_targets_the_selection_and_collapses_on_clear() {
        let (mut app, ids) = app_with_photos(4);

        // Select every visible photo, then rate — all four get three stars.
        let order = app.visible_asset_ids();
        app.session.select_all(&order);
        assert_eq!(app.session.selection_len(), 4);
        app.rate_selection(3);
        for &id in &ids {
            assert_eq!(app.asset(id).unwrap().cull.rating, 3, "batch rate up");
        }

        // Pressing the same value toggles the whole selection back to zero,
        // with the direction decided by the active (primary) photo.
        app.rate_selection(3);
        for &id in &ids {
            assert_eq!(
                app.asset(id).unwrap().cull.rating,
                0,
                "batch rate toggles off"
            );
        }

        // Flagging is batched the same way.
        app.flag_selection(Flag::Pick);
        for &id in &ids {
            assert_eq!(app.asset(id).unwrap().cull.flag, Flag::Pick, "batch flag");
        }

        // Esc collapses to just the active photo; a rating then touches only it.
        app.session.clear_selection();
        assert_eq!(app.session.selection_len(), 1);
        let active = app.session.active_id().unwrap();
        app.rate_selection(5);
        assert_eq!(app.asset(active).unwrap().cull.rating, 5);
        for &id in &ids {
            if id != active {
                assert_eq!(
                    app.asset(id).unwrap().cull.rating,
                    0,
                    "only active re-rated"
                );
            }
        }
    }

    #[test]
    fn command_a_selects_all_and_a_rating_key_rates_the_whole_selection() {
        let (app, ids) = app_with_photos(4);
        let mut harness = filmstrip_harness(app);

        // Cmd/Ctrl+A selects every visible photo (App-context binding).
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run();
        assert_eq!(harness.state().session.selection_len(), 4);

        // One rating keystroke now rates the entire selection.
        harness.key_press(egui::Key::Num3);
        harness.run();
        for &id in &ids {
            assert_eq!(
                harness.state().asset(id).unwrap().cull.rating,
                3,
                "Cmd+A then a digit rates the whole selection"
            );
        }
    }

    #[test]
    fn import_chord_opens_overlay_except_while_typing() {
        use egui_kittest::kittest::Queryable;
        let (app, _ids) = app_with_photos(1);
        let mut harness = filmstrip_harness(app);
        let import_chord = egui::Modifiers {
            shift: true,
            command: true,
            ..Default::default()
        };

        harness.key_press_modifiers(import_chord, egui::Key::I);
        harness.run();
        assert!(
            harness.state().import_overlay.is_some(),
            "Ctrl/Cmd+Shift+I should open the import overlay"
        );

        // Close it, then focus the text box: the same chord must not reopen
        // it while typing (the typing guard covers App-context actions too).
        harness.state_mut().import_overlay = None;
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .focus();
        harness.run();
        harness.key_press_modifiers(import_chord, egui::Key::I);
        harness.run();
        assert!(
            harness.state().import_overlay.is_none(),
            "typing must suppress the import chord"
        );
    }

    /// A source folder with two files an import scan recognizes (garbage
    /// bytes — probing them fails, which is fine: these tests exercise the
    /// dialog's scan/select/import flow, not decoding).
    fn import_source() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.arw"), b"garbage a").unwrap();
        std::fs::write(tmp.path().join("b.arw"), b"garbage bb").unwrap();
        tmp
    }

    /// A fresh overlay scanned over `dir`, on an app with an empty catalog.
    fn scanned_overlay(app: &mut RpeApp, dir: &std::path::Path) -> ImportOverlay {
        let mut ov = ImportOverlay {
            dir: dir.display().to_string(),
            recursive: true,
            rolls: rpe_catalog::RollPolicy::Unpack,
            copy: false,
            copy_dest: String::new(),
            dated: true,
            extract_frames: false,
            rows: Vec::new(),
            scanned: false,
            error: None,
        };
        app.scan_overlay(&mut ov);
        ov
    }

    #[test]
    fn import_dialog_scans_and_imports_only_the_checked_subset() {
        let src = import_source();
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);

        let mut ov = scanned_overlay(&mut app, src.path());
        assert_eq!(ov.rows.len(), 2, "both supported files scanned");
        assert!(
            ov.rows
                .iter()
                .all(|(c, checked)| *checked && !c.already_imported),
            "new files scan in checked"
        );

        // Uncheck b.arw; only a.arw may be attempted (it fails probing —
        // that's the point: exactly one attempt).
        ov.rows[1].1 = false;
        app.import_checked(&egui::Context::default(), &ov);
        pump_import_until_done(&mut app);
        assert!(
            app.status.contains("1 failed"),
            "only the checked file was attempted: {}",
            app.status
        );
    }

    /// Drive a background import to completion — the test-side stand-in for
    /// the frame loop (probing is fast, but it still crosses a thread).
    fn pump_import_until_done(app: &mut RpeApp) {
        for _ in 0..1000 {
            app.pump_import();
            if !app.importer.is_busy() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("background import did not finish");
    }

    #[test]
    fn already_imported_files_scan_in_unchecked() {
        let src = import_source();
        let cat = Catalog::open_in_memory().unwrap();
        // Catalog an asset at a.arw's exact path (metadata is irrelevant).
        let mut fake = fake_asset();
        fake.path = src.path().join("a.arw");
        cat.insert_asset(&fake).unwrap();

        let mut app = RpeApp::new(cat);
        let ov = scanned_overlay(&mut app, src.path());
        let flags: Vec<(bool, bool)> = ov
            .rows
            .iter()
            .map(|(c, checked)| (c.already_imported, *checked))
            .collect();
        assert_eq!(
            flags,
            [(true, false), (false, true)],
            "the catalogued file is grayed out, the new one is checked"
        );
    }

    #[test]
    fn open_import_opens_a_blank_overlay_without_a_native_picker() {
        // Regression test for #75: opening import used to launch the native
        // folder picker (blocking, and unrunnable headless). It must now open
        // straight into a blank, unscanned overlay.
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        app.open_import_overlay();
        let ov = app.import_overlay.as_ref().expect("overlay should open");
        assert_eq!(ov.dir, "");
        assert!(!ov.scanned);
        assert!(ov.rows.is_empty());
    }

    #[test]
    fn open_import_defaults_to_unpacking_and_extracting_burst_frames() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        app.open_import_overlay();
        let ov = app.import_overlay.as_ref().expect("overlay should open");
        assert_eq!(ov.rolls, rpe_catalog::RollPolicy::Unpack);
        assert!(
            ov.extract_frames,
            "extract-to-standalone-DNG should default on"
        );
    }

    #[test]
    fn open_import_is_idempotent_while_overlay_is_open() {
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        app.import_overlay = Some(ImportOverlay {
            dir: "sentinel".into(),
            recursive: true,
            rolls: rpe_catalog::RollPolicy::Unpack,
            copy: false,
            copy_dest: String::new(),
            dated: true,
            extract_frames: false,
            rows: Vec::new(),
            scanned: true,
            error: None,
        });

        // Reopening (e.g. the keyboard chord fired again) must not reset the
        // in-progress scan/selection.
        app.open_import_overlay();
        let ov = app.import_overlay.as_ref().unwrap();
        assert_eq!(ov.dir, "sentinel", "existing overlay state must survive");
        assert!(ov.scanned);
    }

    #[test]
    fn import_dialog_ui_unchecks_and_imports_through_real_widgets() {
        use egui_kittest::kittest::Queryable;
        let src = import_source();
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        let ov = scanned_overlay(&mut app, src.path());
        app.import_overlay = Some(ov);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.import_overlay_ui(&ctx);
                app.pump_import();
            },
            app,
        );
        harness.set_size(egui::vec2(900.0, 600.0));
        harness.run();

        // Uncheck b.arw via its checkbox, then press the Import button.
        harness.get_by_label("b.arw").click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
            .click();
        // The import runs on a worker thread now: step (don't `run`, which
        // panics past max_steps while repaints stream in) until it lands.
        for _ in 0..1000 {
            harness.step();
            if !harness.state().importer.is_busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }

        assert!(
            harness.state().import_overlay.is_none(),
            "dialog closes on import"
        );
        assert!(
            harness.state().status.contains("1 failed"),
            "only a.arw was attempted: {}",
            harness.state().status
        );
    }

    #[test]
    fn import_button_is_disabled_while_an_import_runs() {
        use egui_kittest::kittest::Queryable;
        let src = import_source();
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        let ov = scanned_overlay(&mut app, src.path());
        app.import_overlay = Some(ov);
        // A hand-driven in-flight import (the sender stays open → busy).
        let (importer, _tx, _cancel) = import::hand_driven(5);
        app.importer = importer;

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.import_overlay_ui(&ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(900.0, 600.0));
        harness.step();

        // Everything is checked, but Import must stay disabled: clicking it
        // does nothing while another import is running.
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
            .click();
        harness.step();
        assert!(
            harness.state().import_overlay.is_some(),
            "dialog stays open; the click was ignored"
        );
    }

    /// Copy mode end-to-end through the real background pipeline: the copy
    /// lands under the destination, the catalog points at it (not the
    /// source), and the choice is remembered for the next dialog.
    #[test]
    fn copy_mode_imports_copies_through_the_background_pipeline() {
        let Some(roll) = rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"])
            .map(|mut v| v.remove(0))
        else {
            return;
        };
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        std::fs::copy(&roll, src.path().join("IMG_0001.CR3")).unwrap();

        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        let mut ov = scanned_overlay(&mut app, src.path());
        ov.rolls = rpe_catalog::RollPolicy::First;
        ov.copy = true;
        ov.copy_dest = dest.path().display().to_string();

        app.import_checked(&egui::Context::default(), &ov);
        pump_import_until_done(&mut app);

        assert!(
            app.status.contains("copied 1 file(s)"),
            "status reports the copy: {}",
            app.status
        );
        assert_eq!(app.assets.len(), 1);
        let path = &app.assets[0].path;
        assert!(
            path.starts_with(dest.path()) && path.is_file(),
            "catalog points at the landed copy: {}",
            path.display()
        );
        assert!(
            matches!(app.file_handling, rpe_catalog::FileHandling::Copy { .. }),
            "the choice is remembered for the next dialog"
        );
    }

    /// Choosing Copy without a destination disables Import; filling the
    /// destination re-enables it.
    #[test]
    fn copy_mode_ui_requires_a_destination() {
        use egui_kittest::kittest::Queryable;
        let src = import_source();
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        let mut ov = scanned_overlay(&mut app, src.path());
        ov.copy = true;
        ov.copy_dest = String::new();
        app.import_overlay = Some(ov);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.import_overlay_ui(&ctx);
                app.pump_import();
            },
            app,
        );
        harness.set_size(egui::vec2(900.0, 600.0));
        harness.run();

        // No destination: the Import click is ignored (button disabled).
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
            .click();
        harness.run();
        assert!(
            harness.state().import_overlay.is_some(),
            "dialog stays open without a copy destination"
        );

        // With a destination the same click goes through.
        let dest = tempfile::tempdir().unwrap();
        harness
            .state_mut()
            .import_overlay
            .as_mut()
            .unwrap()
            .copy_dest = dest.path().display().to_string();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
            .click();
        // Garbage files fail probing, but the import still runs and closes
        // the dialog — step until the worker finishes.
        for _ in 0..1000 {
            harness.step();
            if !harness.state().importer.is_busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            harness.state().import_overlay.is_none(),
            "dialog closes once a destination is set"
        );
        assert!(
            harness.state().status.contains("2 failed"),
            "garbage sources fail probing before any copy: {}",
            harness.state().status
        );
    }

    #[test]
    fn import_dialog_ui_uncheck_all_disables_import() {
        use egui_kittest::kittest::Queryable;
        let src = import_source();
        let cat = Catalog::open_in_memory().unwrap();
        let mut app = RpeApp::new(cat);
        let ov = scanned_overlay(&mut app, src.path());
        app.import_overlay = Some(ov);

        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.import_overlay_ui(&ctx);
            },
            app,
        );
        harness.set_size(egui::vec2(900.0, 600.0));
        harness.run();

        harness.get_by_label("Uncheck all").click();
        harness.run();
        // With nothing checked the Import button is disabled: clicking it
        // must not import or close the dialog.
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
            .click();
        harness.run();
        assert!(
            harness.state().import_overlay.is_some(),
            "dialog stays open; nothing was importable"
        );
        let checked = harness
            .state()
            .import_overlay
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .filter(|(_, c)| *c)
            .count();
        assert_eq!(checked, 0);

        // Check all restores the selection.
        harness.get_by_label("Check all").click();
        harness.run();
        let checked = harness
            .state()
            .import_overlay
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .filter(|(_, c)| *c)
            .count();
        assert_eq!(checked, 2);
    }

    /// Headless harness rendering just the Settings overlay, opened up front
    /// so tests can jump straight to driving its widgets.
    fn settings_overlay_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
        app.open_settings_overlay();
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.settings_overlay_ui(&ctx);
                let _ = ui;
            },
            app,
        );
        harness.set_size(egui::vec2(900.0, 600.0));
        harness.run();
        harness
    }

    #[test]
    fn updates_tab_toggle_applies_and_persists_on_done() {
        use egui_kittest::kittest::Queryable;
        let config = tempfile::tempdir().unwrap();
        let settings_path = config.path().join("settings.json");
        let keymap_path = config.path().join("keybindings.txt");
        let (mut app, _ids) = app_with_photos(1);
        app.settings = Settings::default();
        app.settings_path = Some(settings_path.clone());
        app.keymap_path = Some(keymap_path.clone());
        let starting = app.settings.auto_check_updates;
        let mut harness = settings_overlay_harness(app);

        harness.get_by_label("Updates").click();
        harness.run();

        // The current channel is shown read-only alongside the toggle.
        assert!(harness.query_by_label("Channel:").is_some());

        harness
            .get_by_label("Automatically check for updates")
            .click();
        harness.run();
        assert_eq!(
            harness
                .state()
                .settings_overlay
                .as_ref()
                .unwrap()
                .auto_check_updates,
            !starting,
            "checkbox click flips the editable copy"
        );
        // Not yet saved: the app's own settings are untouched until Apply/Done.
        assert_eq!(harness.state().settings.auto_check_updates, starting);

        harness.get_by_label("Done").click();
        harness.run();
        assert_eq!(
            harness.state().settings.auto_check_updates,
            !starting,
            "Done applies and saves the toggle"
        );
        assert!(
            harness.state().settings_overlay.is_none(),
            "Done closes the overlay"
        );
        assert_eq!(
            Settings::load_from(&settings_path).auto_check_updates,
            !starting,
            "Done persists the toggle to the injected settings path"
        );
        assert!(
            keymap_path.is_file(),
            "Done persists keybindings to the injected path"
        );
    }

    #[test]
    fn updates_tab_cancel_discards_the_toggle() {
        use egui_kittest::kittest::Queryable;
        let (app, _ids) = app_with_photos(1);
        let starting = app.settings.auto_check_updates;
        let mut harness = settings_overlay_harness(app);

        harness.get_by_label("Updates").click();
        harness.run();
        harness
            .get_by_label("Automatically check for updates")
            .click();
        harness.run();

        harness.get_by_label("Cancel").click();
        harness.run();
        // Dirty state prompts a discard confirmation instead of closing outright.
        harness.get_by_label("Discard").click();
        harness.run();

        assert_eq!(
            harness.state().settings.auto_check_updates,
            starting,
            "cancelling never saves"
        );
        assert!(harness.state().settings_overlay.is_none());
    }

    // ---- manual update check (#180) ---------------------------------------
    //
    // The Available/Failed cases only need to prove the Updates tab renders
    // each `UpdateCheckOutcome` correctly, so they drive `update_checker`
    // directly through `update_check::hand_driven` (no thread, no network) —
    // the worker plumbing itself is already covered end-to-end by
    // `update_check::tests`. One real click-through test (`check_now_reports_
    // up_to_date`, below) exercises the full path: click -> `start_update_
    // check` -> `GitLabReleaseFeed::from_env` -> real HTTP round-trip against
    // a throwaway local `TcpListener` (via `RPE_UPDATE_FEED_BASE_URL`, see
    // rpe-update::gitlab). The listener itself is
    // `rpe_update::test_support`, shared with that crate's own
    // `tests/gitlab_feed.rs` rather than reimplemented here.
    use rpe_update::test_support::{http_ok_json, serve_once};

    /// Processes a queued `Check now` click (which starts the background
    /// checker) and then runs `harness` until it finishes, or a generous cap
    /// of frames elapses — the same "keep pumping until the background worker
    /// reports back" idiom the import/export tests use for their own workers.
    /// The `settings_overlay_ui`-only render closure never calls
    /// `pump_update_check` (only the real `RpeApp::ui` frame loop does), so
    /// this drives it directly each iteration, standing in for that frame.
    fn run_until_check_finishes(harness: &mut egui_kittest::Harness<'static, RpeApp>) {
        // A bare `run()` panics once the spinner's repaint request pushes past
        // its max-steps guard, so every step below uses `run_steps(1)`.
        harness.run_steps(1); // processes the click, which calls start_update_check
        for _ in 0..200 {
            harness.state_mut().pump_update_check();
            if !harness.state().update_checker.is_busy() {
                harness.run_steps(1);
                return;
            }
            harness.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("update check did not finish in time");
    }

    fn release_json(tag: &str) -> String {
        format!(
            "[{{\"tag_name\":\"{tag}\",\"description\":\"Notes: something changed.\",\"assets\":{{\"links\":[]}}}}]"
        )
    }

    #[test]
    fn check_now_reports_up_to_date() {
        use egui_kittest::kittest::Queryable;
        let current_tag = format!("v{}", env!("CARGO_PKG_VERSION"));
        let body = http_ok_json(&release_json(&current_tag));
        let base_url = serve_once(Box::leak(body.into_boxed_str()));

        let (mut app, _ids) = app_with_photos(1);
        app.update_feed_base_url = Some(base_url);
        let mut harness = settings_overlay_harness(app);
        harness.get_by_label("Updates").click();
        harness.run();

        harness.get_by_label("Check now").click();
        run_until_check_finishes(&mut harness);

        assert!(matches!(
            harness.state().last_update_check,
            Some(UpdateCheckOutcome::UpToDate)
        ));
        assert!(harness.state().update_state.last_check.is_some());
        harness.run();
        assert!(harness
            .query_by_label("RawPhotoEditor is up to date.")
            .is_some());
    }

    /// Drives the Updates tab's `Available` rendering directly through the
    /// hand-driven `update_checker` seam — no thread or network, since only
    /// the render path (not the worker plumbing) is under test here.
    #[test]
    fn updates_tab_renders_an_available_outcome_with_a_release_link() {
        use egui_kittest::kittest::Queryable;
        let (app, _ids) = app_with_photos(1);
        let mut harness = settings_overlay_harness(app);
        harness.get_by_label("Updates").click();
        harness.run();

        let (checker, tx) = update_check::hand_driven();
        harness.state_mut().update_checker = checker;
        let release = rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://gitlab.com/asheptunov/spiteroom-releases/-/releases/v999.0.0".into(),
            body: "Notes: something changed.".into(),
            assets: vec![rpe_update::ReleaseAsset {
                name: "RawPhotoEditor-999.0.0-x64.msi".into(),
                browser_download_url: "https://example.invalid/msi".into(),
                size: 1,
            }],
        };
        tx.send(UpdateCheckOutcome::Available {
            version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
            release,
        })
        .unwrap();
        harness.state_mut().pump_update_check();
        harness.run();

        match &harness.state().last_update_check {
            Some(UpdateCheckOutcome::Available { version, release }) => {
                assert_eq!(version.to_string(), "999.0.0");
                assert!(release.html_url.ends_with("v999.0.0"));
            }
            _ => panic!("expected Available"),
        }
        assert!(harness
            .query_by_label("Update available: v999.0.0")
            .is_some());
        assert!(harness.query_by_label("View release page").is_some());
        // The one-click Install button renders alongside the release link.
        assert!(harness.query_by_label("Install update").is_some());
    }

    /// Drives the Updates tab's `Failed` rendering directly through the
    /// hand-driven `update_checker` seam, same rationale as the `Available`
    /// test above.
    #[test]
    fn updates_tab_renders_a_failed_outcome_explicitly() {
        use egui_kittest::kittest::Queryable as _;
        let (app, _ids) = app_with_photos(1);
        let mut harness = settings_overlay_harness(app);
        harness.get_by_label("Updates").click();
        harness.run();

        let (checker, tx) = update_check::hand_driven();
        harness.state_mut().update_checker = checker;
        tx.send(UpdateCheckOutcome::Failed("no network".into()))
            .unwrap();
        harness.state_mut().pump_update_check();
        harness.run();

        match &harness.state().last_update_check {
            Some(UpdateCheckOutcome::Failed(_)) => {}
            _ => panic!("expected Failed"),
        }
        // A failed check must not silently look like success in the tab: the
        // status bar names the failure explicitly (the exact wording is
        // exercised at the unit level in `update_check::tests`).
        assert!(harness.state().status.contains("Update check failed"));
    }

    // ---- startup auto-check (#181) -----------------------------------------
    //
    // The throttle/dismissal math itself is pure and unit-tested headlessly in
    // `settings::tests`; these drive `RpeApp`'s own state transitions —
    // `maybe_start_auto_check`'s once-per-launch gating, a silent failure
    // staying out of the status bar/`last_update_check`, and dismissal
    // suppressing the toast — directly against the app struct rather than
    // through a full `app.ui` frame (no existing harness drives that, and none
    // of this needs real rendering).

    #[test]
    fn auto_check_does_not_start_when_the_setting_is_off() {
        let (mut app, _ids) = app_with_photos(1);
        app.settings.auto_check_updates = false;
        let ctx = egui::Context::default();

        app.maybe_start_auto_check(&ctx);

        assert!(!app.update_checker.is_busy());
        assert!(app.auto_check_started);
    }

    #[test]
    fn auto_check_does_not_start_when_throttled_by_a_recent_check() {
        let (mut app, _ids) = app_with_photos(1);
        app.settings.auto_check_updates = true;
        app.update_state.last_check = Some(chrono::Utc::now().to_rfc3339());
        let ctx = egui::Context::default();

        app.maybe_start_auto_check(&ctx);

        assert!(!app.update_checker.is_busy());
    }

    #[test]
    fn auto_check_starts_once_when_due_and_never_again_this_launch() {
        let (mut app, _ids) = app_with_photos(1);
        app.settings.auto_check_updates = true;
        app.update_state.last_check = None;
        let ctx = egui::Context::default();

        app.maybe_start_auto_check(&ctx);
        assert!(app.update_checker.is_busy(), "a due check starts");
        assert!(app.update_check_silent, "the startup check is silent");

        // Finish the in-flight check so a second call isn't just a no-op
        // because `update_checker.is_busy()` — the real guard under test is
        // `auto_check_started`, not "checker happens to still be running".
        let (checker, tx) = update_check::hand_driven();
        app.update_checker = checker;
        tx.send(UpdateCheckOutcome::UpToDate).unwrap();
        app.pump_update_check();
        assert!(!app.update_checker.is_busy());

        app.maybe_start_auto_check(&ctx);
        assert!(
            !app.update_checker.is_busy(),
            "auto-check never fires twice in one launch"
        );
    }

    #[test]
    fn a_manual_check_racing_an_in_flight_silent_check_still_surfaces_its_failure() {
        // Regression: `start_update_check` used to return early on the
        // `is_busy()` guard *before* updating `update_check_silent`, so a
        // manual click that raced an in-flight silent auto-check inherited
        // the auto-check's silence — a user-requested check's failure would
        // vanish with no feedback that anything happened.
        let (mut app, _ids) = app_with_photos(1);
        app.settings.auto_check_updates = true;
        app.update_state.last_check = None;
        let ctx = egui::Context::default();

        app.maybe_start_auto_check(&ctx);
        assert!(app.update_checker.is_busy());
        assert!(app.update_check_silent);

        // The user clicks "Check now" while the silent auto-check is still
        // in flight; the click is a no-op on the busy checker, but it must
        // still flip the in-flight check over to non-silent.
        app.start_update_check(&ctx, false);
        assert!(
            !app.update_check_silent,
            "a manual click racing a silent check must un-silence it"
        );

        let (checker, tx) = update_check::hand_driven();
        app.update_checker = checker;
        tx.send(UpdateCheckOutcome::Failed("no network".into()))
            .unwrap();
        app.pump_update_check();

        assert!(
            matches!(app.last_update_check, Some(UpdateCheckOutcome::Failed(_))),
            "the race must not swallow the failure the user asked for"
        );
        assert!(app.status.contains("Update check failed"));
    }

    #[test]
    fn a_silent_auto_check_failure_stays_out_of_the_status_bar() {
        let (mut app, _ids) = app_with_photos(1);
        let starting_status = app.status.clone();
        // `update_state` loads real, machine-local state (other tests in this
        // suite may have already stamped a `last_check`), so assert the
        // failure leaves it exactly as loaded rather than assuming `None`.
        let starting_last_check = app.update_state.last_check.clone();
        let (checker, tx) = update_check::hand_driven();
        app.update_checker = checker;
        app.update_check_silent = true;
        tx.send(UpdateCheckOutcome::Failed("no network".into()))
            .unwrap();

        app.pump_update_check();

        assert!(
            app.last_update_check.is_none(),
            "a silent failure never becomes the shown outcome"
        );
        assert_eq!(
            app.status, starting_status,
            "a silent failure leaves the status bar untouched"
        );
        assert_eq!(
            app.update_state.last_check, starting_last_check,
            "a failed check never stamps a last-check time, silent or not"
        );
    }

    #[test]
    fn a_manual_check_failure_still_surfaces_to_the_status_bar() {
        let (mut app, _ids) = app_with_photos(1);
        let (checker, tx) = update_check::hand_driven();
        app.update_checker = checker;
        app.update_check_silent = false;
        tx.send(UpdateCheckOutcome::Failed("no network".into()))
            .unwrap();

        app.pump_update_check();

        assert!(matches!(
            app.last_update_check,
            Some(UpdateCheckOutcome::Failed(_))
        ));
        assert!(app.status.contains("Update check failed"));
    }

    #[test]
    fn a_silent_auto_check_that_finds_an_update_still_surfaces_it() {
        // Only failures stay silent — an `Available` result from the startup
        // check must still populate `last_update_check` so the passive toast
        // (rendered from that field, not from `update_check_silent`) can show.
        let (mut app, _ids) = app_with_photos(1);
        let (checker, tx) = update_check::hand_driven();
        app.update_checker = checker;
        app.update_check_silent = true;
        tx.send(UpdateCheckOutcome::Available {
            version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
            release: rpe_update::Release {
                tag_name: "v999.0.0".into(),
                html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.0.0"
                    .into(),
                body: String::new(),
                assets: vec![],
            },
        })
        .unwrap();

        app.pump_update_check();

        assert!(matches!(
            app.last_update_check,
            Some(UpdateCheckOutcome::Available { .. })
        ));
        assert!(app.update_state.last_check.is_some());
    }

    #[test]
    fn dismiss_update_persists_the_skipped_version_and_suppresses_the_toast() {
        let (mut app, _ids) = app_with_photos(1);
        let version = rpe_update::Version::parse_tag("v999.0.0").unwrap();

        app.dismiss_update(&version);

        assert_eq!(app.update_state.skipped_version.as_deref(), Some("999.0.0"));
        assert!(settings::is_dismissed(
            &version,
            app.update_state.skipped_version.as_deref()
        ));
    }

    #[test]
    fn update_toast_ui_renders_for_an_undismissed_available_outcome() {
        use egui_kittest::kittest::Queryable as _;
        let (mut app, _ids) = app_with_photos(1);
        // `update_state` loads real, machine-local state that other tests in
        // this suite may run concurrently with, so pin it to a known value
        // rather than trust whatever happens to be on disk right now.
        app.update_state.skipped_version = None;
        app.last_update_check = Some(UpdateCheckOutcome::Available {
            version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
            release: rpe_update::Release {
                tag_name: "v999.0.0".into(),
                html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.0.0"
                    .into(),
                body: String::new(),
                assets: vec![],
            },
        });
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.update_toast_ui(&ctx);
            },
            app,
        );
        harness.run();

        assert!(harness
            .query_by_label("Update available: v999.0.0")
            .is_some());
    }

    #[test]
    fn update_toast_ui_stays_hidden_once_that_version_is_dismissed() {
        use egui_kittest::kittest::Queryable as _;
        let (mut app, _ids) = app_with_photos(1);
        let version = rpe_update::Version::parse_tag("v999.0.0").unwrap();
        app.last_update_check = Some(UpdateCheckOutcome::Available {
            version,
            release: rpe_update::Release {
                tag_name: "v999.0.0".into(),
                html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.0.0"
                    .into(),
                body: String::new(),
                assets: vec![],
            },
        });
        // Set the dismissal on the in-memory state directly rather than via
        // `dismiss_update` (which also writes the shared real
        // `update_state.json`, racing other tests' reads/writes of that file)
        // — only the render behavior is under test here.
        app.update_state.skipped_version = Some(version.to_string());
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.update_toast_ui(&ctx);
            },
            app,
        );
        harness.run();

        assert!(harness
            .query_by_label("Update available: v999.0.0")
            .is_none());
    }

    #[test]
    fn update_toast_ui_notifies_again_for_a_newer_version_than_the_dismissed_one() {
        use egui_kittest::kittest::Queryable as _;
        let (mut app, _ids) = app_with_photos(1);
        app.update_state.skipped_version = Some("999.0.0".to_string());
        app.last_update_check = Some(UpdateCheckOutcome::Available {
            version: rpe_update::Version::parse_tag("v999.1.0").unwrap(),
            release: rpe_update::Release {
                tag_name: "v999.1.0".into(),
                html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.1.0"
                    .into(),
                body: String::new(),
                assets: vec![],
            },
        });
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.update_toast_ui(&ctx);
            },
            app,
        );
        harness.run();

        assert!(harness
            .query_by_label("Update available: v999.1.0")
            .is_some());
    }
}
