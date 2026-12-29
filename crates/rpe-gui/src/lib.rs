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
mod bulk;
mod catalog_flow;
mod catalog_lifecycle;
mod catalog_upgrade;
mod graphics;
mod recovery_screen;
mod rename_flow;
use recovery_screen::{restore_and_reopen, RecoveryOutcome, RecoveryScreen};
mod app_shell;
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
mod denoise_queue;
mod denoise_recent;
mod denoise_reuse;
mod denoise_selection;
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
mod egui_setup;
mod export;
mod export_jobs;
mod export_publish;
mod filmstrip_view;
mod focus_guard;
mod focus_reveal;
mod import;
mod import_flow;
mod input_owner;
mod keymap;
mod library_browse;
mod library_filter;
mod logging;
mod mask_geometry;
mod mask_types;
mod menu_keys;
mod module_switcher;
mod offscreen_cells;
mod originals_flow;
mod overlays;
mod panic_recovery;
mod panic_worker;
mod platform;
pub mod preview_compute;
mod preview_state;
mod repaint;
mod settings;
mod slider_run;
mod snapshot;
mod spoken_values;
#[cfg(feature = "stress-harness")]
mod stress_harness;
mod subject_select;
mod tag_input;
mod tasks;
pub mod texture_cleanup;
mod textures;
mod thumb_cache;
mod thumb_names;
mod thumb_pool;
mod thumbs;
mod timeline;
mod transfer;
mod ui_about;
mod ui_catalog;
mod ui_crop;
mod ui_crop_interact;
mod ui_dcp;
mod ui_denoise_queue;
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
mod ui_preview_only;
mod ui_process;
mod ui_progress;
mod ui_rename;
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
mod v2_focus;
mod v2_glass;
mod v2_library;
mod v2_scopes;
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
use egui_setup::{configure_egui, MIN_WINDOW};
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
    if denoise_selection::handle_command() {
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
    if let Some(result) = denoise_gate::acceleration::setup_if_requested() {
        return result;
    }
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
            graphics::loss::greet(&mut app);
            if created {
                app.status = "Created a new catalog.".into();
                app.catalog_flow.settings_open = true;
                app.refresh_catalog_backups();
            }
            RpeAppState::Open(Box::new(app))
        }
        Err(error) => RpeAppState::Recovery(Box::new(RecoveryScreen::new(catalog_path, error))),
    };

    let gallery = std::env::args().any(|a| a == "--v2")
        || match &state {
            RpeAppState::Open(app) => ui_preview_choice::preferred(app),
            RpeAppState::Recovery(_) => ui_preview_choice::startup(&settings::Settings::load()),
        };
    let graphics = graphics::Startup::new();
    let options = eframe::NativeOptions {
        // See `platform::renderer` for the cross-platform backend rationale.
        renderer: platform::renderer(gallery),
        wgpu_options: graphics.options(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size(MIN_WINDOW)
            .with_title(branding::APP_NAME)
            .with_icon(branding::window_icon()),
        ..Default::default()
    };

    graphics::loss::run(options, move |cc| {
        configure_egui(&cc.egui_ctx);
        v2::enable(&cc.egui_ctx, gallery);
        graphics.install(cc);
        crate::develop_preview::install_gpu(cc);
        if gallery && matches!(&state, RpeAppState::Recovery(_)) {
            settings::appearance::restore_startup(
                &cc.egui_ctx,
                &settings::Settings::load().appearance,
            );
        }
        state
    })
}

/// At startup, show recovery over an empty workspace until a catalog opens.
enum RpeAppState {
    Open(Box<RpeApp>),
    Recovery(Box<RecoveryScreen>),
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
#[path = "a11y_lens_tests.rs"]
mod a11y_lens_tests;
#[cfg(test)]
#[path = "a11y_names_tests.rs"]
mod a11y_names_tests;
#[cfg(test)]
#[path = "a11y_reading_tests.rs"]
mod a11y_reading_tests;
#[cfg(test)]
#[path = "a11y_slider_run_tests.rs"]
mod a11y_slider_run_tests;
#[cfg(test)]
#[path = "a11y_timeline_tests.rs"]
mod a11y_timeline_tests;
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
#[path = "smoke_history.rs"]
mod smoke_history;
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
#[path = "glyph_tests.rs"]
mod glyph_tests;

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
