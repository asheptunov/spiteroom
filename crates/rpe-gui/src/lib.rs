//! `rpe-gui` — native GUI for Spiteroom.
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
mod app_driver;
mod app_helpers;
mod app_hide_folder;
mod app_history;
mod app_import;
mod app_library;
mod app_mask;
mod app_mask_edit;
mod app_metadata;
mod app_new;
mod app_paths;
mod app_types;
mod app_version;
mod branding;
mod clip_overlay;
mod color_wheel;
mod crop;
mod crop_rotate;
mod cull_toast;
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
mod mask_geometry;
mod mask_types;
mod module_switcher;
mod overlays;
mod panic_recovery;
mod panic_worker;
mod platform;
mod preview_state;
mod settings;
mod snapshot;
mod subject_select;
mod tag_input;
mod tasks;
mod textures;
mod thumb_cache;
mod thumb_pool;
mod thumbs;
mod ui_about;
mod ui_crop;
mod ui_crop_interact;
mod ui_develop_controls;
mod ui_develop_sliders;
mod ui_develop_view;
mod ui_export_diagnostics;
mod ui_filmstrip;
mod ui_filter_bar;
mod ui_import_overlay;
mod ui_integrity_tags;
mod ui_library;
mod ui_mask_interact;
mod ui_masking_component;
mod ui_masking_list;
mod ui_move_mask;
mod ui_preview;
mod ui_settings_overlay;
mod ui_thumbs;
mod ui_update_notice;
mod ui_update_settings;
mod ui_versions;
mod update_check;
mod update_install;
mod update_notice;
mod view_types;
mod widgets_misc;
mod widgets_sliders;
mod widgets_thumbs;
mod zoom;

use std::{
    fs,
    path::{Path, PathBuf},
};

use eframe::egui;
use egui::load::SizedTexture;

use crate::cull_toast::CullToast;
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
use thumbs::{ThumbKey, ThumbStore};
use update_check::{UpdateCheckOutcome, UpdateFlow};
use update_install::InstallOutcome;

/// Start the GUI: parse args, open (or offer to recover) the catalog, and run
/// the eframe event loop. The binary's `main` is a one-line call to this.
pub fn run() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--print-keybindings") {
        print!("{}", Keymap::load().to_config());
        return Ok(());
    }

    // Before logging: `logging::init` creates the data directory, which would
    // make the migration's "only if the new location does not exist yet" guard
    // fail and leave a pre-rename catalog stranded. Report once a sink exists.
    let migration = app_paths::migrate_legacy_app_dir();

    logging::init(app_paths::logs_dir());
    if let Some(line) = migration {
        logging::log_line(line);
    }
    if std::env::args().any(|argument| argument == "--test-panic") {
        panic!("controlled packaged-app panic for recovery testing");
    }
    platform::prepare();
    // Bound the thumbnail cache once, at launch, on a background thread. Never
    // mid-session: a sweep then could delete an entry the grid is about to ask
    // for (#345 decision 8).
    thumb_pool::spawn_startup_trim();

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
            RpeAppState::Open(Box::new(
                RpeApp::new_with_report(catalog, report).enable_panic_recovery(),
            ))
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
            .with_title(branding::APP_NAME)
            .with_icon(branding::window_icon()),
        ..Default::default()
    };

    eframe::run_native(
        branding::APP_NAME,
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
                    *self =
                        RpeAppState::Open(Box::new(RpeApp::new(catalog).enable_panic_recovery()));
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
    pub(crate) fn new(catalog_path: PathBuf, error: String) -> Self {
        let backups = rpe_catalog::list_backups(&catalog_path).unwrap_or_default();
        Self {
            catalog_path,
            error,
            backups,
            restore_error: None,
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) -> RecoveryOutcome {
        let mut outcome = RecoveryOutcome::None;
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            branding::masthead(ui, 280.0);
            ui.add_space(16.0);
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

#[cfg(test)]
#[path = "smoke_branding.rs"]
mod smoke_branding;
#[cfg(test)]
#[path = "smoke_crop.rs"]
mod smoke_crop;
#[cfg(test)]
#[path = "smoke_cull_a.rs"]
mod smoke_cull_a;
#[cfg(test)]
#[path = "smoke_cull_b.rs"]
mod smoke_cull_b;
#[cfg(test)]
#[path = "smoke_develop_a.rs"]
mod smoke_develop_a;
#[cfg(test)]
#[path = "smoke_develop_b.rs"]
mod smoke_develop_b;
#[cfg(test)]
#[path = "smoke_export.rs"]
mod smoke_export;
#[cfg(test)]
#[path = "smoke_helpers.rs"]
mod smoke_helpers;
#[cfg(test)]
#[path = "smoke_import.rs"]
mod smoke_import;
#[cfg(test)]
#[path = "smoke_library.rs"]
mod smoke_library;
#[cfg(test)]
#[path = "smoke_masking_a.rs"]
mod smoke_masking_a;
#[cfg(test)]
#[path = "smoke_masking_b.rs"]
mod smoke_masking_b;
#[cfg(test)]
#[path = "smoke_masking_c.rs"]
mod smoke_masking_c;
#[cfg(test)]
#[path = "smoke_settings.rs"]
mod smoke_settings;
#[cfg(test)]
#[path = "smoke_sort_group.rs"]
mod smoke_sort_group;

#[cfg(test)]
#[path = "diagnostics_ui_tests.rs"]
mod diagnostics_ui_tests;

#[cfg(test)]
#[path = "panic_recovery_ui_tests.rs"]
mod panic_recovery_ui_tests;

#[cfg(test)]
#[path = "panic_worker_tests.rs"]
mod panic_worker_tests;

pub(crate) use self::app_helpers::*;
pub(crate) use self::app_types::*;
pub(crate) use self::mask_geometry::*;
pub(crate) use self::mask_types::*;
pub(crate) use self::view_types::*;
pub(crate) use self::widgets_misc::*;
pub(crate) use self::widgets_sliders::*;
pub(crate) use self::widgets_thumbs::*;
