//! Native launch and shutdown.

use super::*;

/// Start the GUI: parse args, open (or offer to recover) the catalog, and run
/// the eframe event loop. The binary's `main` is a one-line call to this.
pub fn run() -> eframe::Result<()> {
    if denoise_selection::handle_command() {
        return Ok(());
    }
    if std::env::args().any(|a| a == "--print-keybindings") {
        print!("{}", keymap_desktop::load().to_config());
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
        app_import::startup_catalog(),
        app_paths::catalog_path(),
        &prefs,
    );
    let created = create && !catalog_path.exists();
    let mut state = match catalog_lifecycle::open_path(&catalog_path, create) {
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
    let session_exit =
        session_exit::SessionExit::start(&app_paths::data_dir().join("session-exit")).ok();
    let interrupted = session_exit
        .as_ref()
        .is_some_and(|(_, interrupted)| *interrupted);
    let gallery = std::env::args().any(|a| a == "--v2")
        || match &state {
            RpeAppState::Open(app) => ui_preview_choice::preferred(app),
            RpeAppState::Recovery(_) => ui_preview_choice::startup(&settings::Settings::load()),
        };
    let graphics = graphics::Startup::new();
    let options = graphics::window(&graphics, gallery);
    let finish_session = move || {
        if let Some((session, _)) = session_exit {
            let _ = session.finish();
        }
    };
    graphics::loss::run(options, finish_session, move |cc| {
        configure_egui(&cc.egui_ctx);
        if let RpeAppState::Open(app) = &mut state {
            app_import::startup_preview(app, &cc.egui_ctx);
            if interrupted {
                app.status = session_exit::NOTICE.into();
            }
        }
        v2::enable(&cc.egui_ctx, gallery);
        agent_watch::presence::start(&cc.egui_ctx);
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
