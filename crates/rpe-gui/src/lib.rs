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
mod catalog_flow;
mod catalog_lifecycle;
mod catalog_upgrade;
mod recovery_screen;
use recovery_screen::{restore_and_reopen, RecoveryOutcome, RecoveryScreen};
#[cfg(test)]
mod catalog_tests;
mod clip_overlay;
mod color_wheel;
mod copy_flow;
mod crop;
mod crop_rotate;
mod cull_toast;
mod denoise_gate;
mod denoise_job;
mod denoise_preview;
mod develop_preview;
mod develop_state;
mod diagnostics;
#[cfg(test)]
#[path = "edit_fidelity_fixture.rs"]
mod edit_fidelity_fixture;
#[cfg(test)]
#[path = "edit_fidelity_tests.rs"]
mod edit_fidelity_tests;
mod edited_thumb;
mod export;
mod export_jobs;
mod export_publish;
mod filmstrip_view;
mod import;
mod import_flow;
mod input_owner;
mod keymap;
mod library_browse;
mod library_filter;
mod logging;
mod mask_geometry;
mod mask_types;
mod module_switcher;
mod originals_flow;
mod overlays;
mod panic_recovery;
mod panic_worker;
mod platform;
mod preview_state;
mod settings;
mod snapshot;
#[cfg(feature = "stress-harness")]
mod stress_harness;
mod subject_select;
mod tag_input;
mod tasks;
mod textures;
mod thumb_cache;
mod thumb_names;
mod thumb_pool;
mod thumbs;
mod transfer;
mod ui_about;
mod ui_catalog;
mod ui_crop;
mod ui_crop_interact;
mod ui_dcp;
mod ui_develop_controls;
mod ui_develop_sliders;
mod ui_develop_view;
mod ui_export_diagnostics;
mod ui_export_profile;
mod ui_filmstrip;
mod ui_filter_bar;
mod ui_import_overlay;
mod ui_integrity_tags;
mod ui_library;
mod ui_mask_interact;
mod ui_masking_component;
mod ui_masking_list;
mod ui_move_mask;
mod ui_originals;
mod ui_preview;
mod ui_preview_choice;
mod ui_process;
mod ui_progress;
mod ui_screen;
mod ui_settings_overlay;
mod ui_thumbs;
mod ui_update_notice;
mod ui_update_settings;
mod ui_versions;
mod update_check;
mod update_install;
mod update_notice;
mod v2;
mod v2_develop;
mod v2_glass;
mod v2_library;
mod v2_scopes;
mod view_types;
mod widgets_misc;
mod widgets_sliders;
mod widgets_thumbs;
mod window_title;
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
    if let Some(result) = rpe_ai::denoise_worker::entry() {
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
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

    let prefs = catalog_flow::CatalogPreferences::load(catalog_flow::preferences_path().as_deref());
    let (catalog_path, create) = catalog_lifecycle::startup(
        std::env::args()
            .skip(1)
            .find(|a| a != "--v2")
            .map(PathBuf::from),
        app_paths::catalog_path(),
        &prefs,
    );
    let created = create && !catalog_path.exists();
    let state = match catalog_lifecycle::open_path(&catalog_path, create) {
        Ok((catalog, report)) => {
            let mut app = RpeApp::new_with_report(catalog, report).enable_panic_recovery();
            catalog_lifecycle::remember(&mut app);
            if created {
                app.status = "Created a new catalog.".into();
                app.catalog_flow.settings_open = true;
                app.refresh_catalog_backups();
            }
            RpeAppState::Open(Box::new(app))
        }
        Err(error) => RpeAppState::Recovery(RecoveryScreen::new(catalog_path, error)),
    };

    let gallery = std::env::args().any(|a| a == "--v2")
        || match &state {
            RpeAppState::Open(app) => ui_preview_choice::preferred(app),
            RpeAppState::Recovery(_) => ui_preview_choice::startup(&settings::Settings::load()),
        };
    let options = eframe::NativeOptions {
        // See `platform::renderer` for the cross-platform backend rationale.
        renderer: platform::renderer(gallery),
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
            configure_egui(&cc.egui_ctx);
            v2::enable(&cc.egui_ctx, gallery);
            if gallery && matches!(&state, RpeAppState::Recovery(_)) {
                settings::appearance::restore_startup(
                    &cc.egui_ctx,
                    &settings::Settings::load().appearance,
                );
            }
            Ok(Box::new(state))
        }),
    )
}

fn configure_egui(ctx: &egui::Context) {
    // Let the app keymap handle image and interface zoom independently.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    // egui paints unclipped red boxes when different IDs occupy the same
    // rectangle on consecutive passes. Animated panels and reflowing lists
    // do this by design. Keep same-frame ID clash checks enabled.
    #[cfg(debug_assertions)]
    ctx.all_styles_mut(|s| s.debug.warn_if_rect_changes_id = false);
}

/// At startup, show recovery over an empty workspace until a catalog opens.
enum RpeAppState {
    Open(Box<RpeApp>),
    Recovery(RecoveryScreen),
}

impl eframe::App for RpeAppState {
    #[cfg(feature = "stress-harness")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let RpeAppState::Open(app) = self {
            stress_harness::input(app, ctx, raw);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match self {
            RpeAppState::Open(app) => {
                app.ui(ui, frame);
                #[cfg(any(windows, target_os = "macos"))]
                app.preview_state.screen.check_window(ui.ctx(), frame);
                #[cfg(feature = "stress-harness")]
                stress_harness::sample(app, ui.ctx(), frame);
            }
            RpeAppState::Recovery(screen) => match screen.ui(ui) {
                RecoveryOutcome::None => {}
                RecoveryOutcome::Recovered(catalog) => {
                    *self =
                        RpeAppState::Open(Box::new(RpeApp::new(catalog).enable_panic_recovery()));
                    if let RpeAppState::Open(app) = self {
                        catalog_lifecycle::remember(app);
                    }
                }
                // Same shutdown path as the OS close button / quit shortcut,
                // rather than a raw process exit from inside a paint callback.
                RecoveryOutcome::Quit => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            },
        }
        catalog_lifecycle::process_request(self);
    }
}

fn ensure_catalog_parent(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "a11y_focus_tests.rs"]
mod a11y_focus_tests;
#[cfg(test)]
#[path = "a11y_harness.rs"]
mod a11y_harness;
#[cfg(test)]
#[path = "a11y_keyboard_tests.rs"]
mod a11y_keyboard_tests;
#[cfg(test)]
#[path = "a11y_names_tests.rs"]
mod a11y_names_tests;
#[cfg(test)]
#[path = "a11y_undo_tests.rs"]
mod a11y_undo_tests;
#[cfg(test)]
#[path = "edit_fidelity_thumb_tests.rs"]
mod edit_fidelity_thumb_tests;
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
#[path = "smoke_sharpen.rs"]
mod smoke_sharpen;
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
