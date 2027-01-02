//! `impl RpeApp` methods for RpeApp constructors.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    pub(crate) fn new(catalog: Catalog) -> Self {
        Self::new_with_settings_path(catalog, settings::settings_path())
    }

    /// Constructs an app whose settings are loaded from, and later persisted to, one path.
    pub(crate) fn new_with_settings_path(catalog: Catalog, settings_path: Option<PathBuf>) -> Self {
        let keymap_report = Keymap::load_report();
        let keymap_warning = keymap_report.warning.clone();
        let preferences_path = settings_path
            .as_ref()
            .map(|p| p.with_file_name("catalogs.json"));
        let preferences = catalog_flow::CatalogPreferences::load(preferences_path.as_deref());
        let mut app = RpeApp {
            session: Session::new(catalog),
            review: Default::default(),
            catalog_flow: catalog_flow::CatalogFlow {
                preferences_path,
                preferences,
                ..Default::default()
            },
            images: ImageStore::default(),
            thumbs: ThumbStore::default(),
            preview_state: PreviewState::new(FILMSTRIP_DEFAULT_HEIGHT),
            export_flow: ExportFlow::default(),
            subject: subject_select::SubjectSelector::default(),
            ai_paste: Default::default(),
            support_flow: diagnostics::SupportFlow::disabled(),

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
            cull_toast: CullToast::default(),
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
        v2_library::albums::initialize(&mut app);
        catalog_flow::restore_library(&mut app);
        crate::catalog_reconnect::prepare(&mut app);
        app
    }

    pub(crate) fn enable_panic_recovery(mut self) -> Self {
        self.support_flow = diagnostics::SupportFlow::production();
        self
    }

    /// Like [`RpeApp::new`], but surfaces an [`OpenReport`] from
    /// [`Catalog::open_with_report`] as a one-time status banner (e.g. "catalog
    /// upgraded from v1; backup saved to …") so open-time side effects aren't
    /// silent.
    pub(crate) fn new_with_report(catalog: Catalog, report: OpenReport) -> Self {
        let mut app = Self::new(catalog);
        if let Some(v) = report.migrated_from {
            let backup = report
                .premigration_backup
                .as_ref()
                .map(|b| format!("; backup saved to {}", b.path.display()))
                .unwrap_or_default();
            app.status = format!("catalog upgraded from v{v}{backup}");
        }
        rename_flow::recovered(&mut app, report.renames);
        app
    }
}
