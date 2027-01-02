//! `impl RpeApp` methods for the import overlay lifecycle (open, confirm, pump).
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Open the import dialog. Opens blank — the dialog's own "📂 Choose
    /// folder…" button or manual path entry is how a source gets picked — and
    /// is a no-op if the dialog is already open, so it never clobbers
    /// in-progress selections.
    pub(crate) fn open_import_overlay(&mut self) {
        if !self.import_flow.open() {
            return;
        }
        match rpe_catalog::organization::Organization::load(&self.session.catalog) {
            Ok(settings) => {
                if let Some(ov) = &mut self.import_flow.overlay {
                    if settings.managed {
                        ov.extract_frames = false;
                    }
                    ov.gap =
                        rpe_catalog::organization::Organization::load_gap(&self.session.catalog)
                            .unwrap_or(ov.gap);
                    ov.gallery.prefs.init(&settings, ov.gap);
                    ov.organization = settings;
                    match rpe_catalog::shoots::Preview::load(&self.session.catalog) {
                        Ok(preview) => ov.shoots = preview,
                        Err(e) => {
                            ov.settings_message =
                                Some(format!("Could not preview existing shoots. {e}"))
                        }
                    }
                }
            }
            Err(e) => {
                self.import_flow.overlay = None;
                self.status = format!("Could not load import settings. {e}");
            }
        }
    }

    /// Kick off a background import of the dialog's checked files and remember
    /// its options for next time. The cheap path pre-flight runs here (the
    /// disk catalog gets a dedicated writer); expensive probing starts on a
    /// worker and [`Self::pump_import`] folds results in as they land.
    pub(crate) fn import_checked(&mut self, ctx: &egui::Context, ov: &ImportOverlay) {
        if ov.scanning() || ov.scan_error().is_some() {
            return;
        }
        // The plan knows where the library already holds each photo.
        if self.overlays.rename.is_busy() {
            self.status = rename_flow::BUSY.into();
            return;
        }
        let picked: Vec<PathBuf> = ov
            .rows
            .iter()
            .filter(|(_, checked)| *checked)
            .map(|(c, _)| c.path.clone())
            .collect();
        if picked.is_empty() {
            return;
        }
        self.import_flow.move_after = None;
        let moving = ov.move_files && ov.organization.managed;
        let options = self.import_flow.remember(ov);
        let scanned_dir = PathBuf::from(ov.dir.trim());
        let kickoff = rpe_catalog::split_new_paths(&self.session.catalog, picked).and_then(
            |(to_probe, already_catalogued)| {
                let mut sources = Vec::new();
                if !scanned_dir.as_os_str().is_empty() {
                    sources.push(scanned_dir.clone())
                }
                let mut plan = if moving {
                    ov.organization.plan_move(&self.session.catalog, options)?
                } else {
                    ov.organization
                        .plan(&self.session.catalog, options, &sources)?
                };
                plan.set_shoot_gap(ov.gap);
                if ov.keeps_content_duplicates() {
                    plan.allow_distinct_content_duplicate();
                }
                ov.gallery.arrange(ov, &mut plan);
                let writer = self
                    .session
                    .catalog
                    .path()
                    .map(rpe_catalog::management::connect)
                    .transpose()?;
                let import_id = self.session.catalog.begin_import(
                    (!scanned_dir.as_os_str().is_empty()).then_some(scanned_dir.as_path()),
                )?;
                Ok((to_probe, already_catalogued, plan, import_id, writer))
            },
        );
        match kickoff {
            Ok((to_probe, already_catalogued, plan, import_id, writer)) => {
                self.import_flow.titles = ov.gallery.titles(ov);
                if moving {
                    self.import_flow.move_after = Some((
                        ov.organization.root.clone(),
                        to_probe.iter().cloned().collect(),
                    ));
                }
                self.status = format!("importing {} file(s)…", to_probe.len());
                self.import_flow.importer.start(
                    ctx,
                    to_probe,
                    plan,
                    already_catalogued,
                    Some(import_id),
                    writer,
                );
            }
            Err(e) => self.status = format!("import failed: {e}"),
        }
    }

    /// Fold finished probes into the catalog and surface the outcome when the
    /// background import ends. Runs every frame (a no-op while idle).
    pub(crate) fn pump_import(&mut self) {
        let pump = self.import_flow.importer.pump(&self.session.catalog);
        // Merge just the newly-inserted rows into the snapshot so the library
        // fills in live without reloading the whole catalog every frame:
        // `all_assets()` is O(n) (~48 ms at 5k assets) and would stall editing
        // during a large import (#159). Nothing is removed, so the image cache
        // stays warm (no `images.clear()`). A canonical `reload_assets()` runs
        // once the import settles, below, to reconcile counts and ordering.
        self.import_flow.titles.track(pump.sources);
        if !pump.newly_imported.is_empty() {
            let imported = pump
                .newly_imported
                .iter()
                // An intervening reload can already include committed rows.
                // Don't duplicate them or put a since-hidden photo back.
                .filter(|&&id| self.assets.get(id).is_none())
                .filter_map(|&id| self.session.catalog.get(id).ok().flatten())
                .filter(|asset| !asset.hidden)
                .collect();
            self.assets.extend_sorted(imported);
            self.imports = self.session.catalog.list_imports().unwrap_or_default();
            self.untracked_count = self.session.catalog.count_untracked().unwrap_or(0);
        }
        match pump.finished {
            Some(ImportOutcome::Done { report, cancelled }) => {
                // Originals are only ever removed by the answer to this offer.
                let bursts = &report.extracted_bursts;
                self.overlays.bursts.offer(&self.session.catalog, bursts);
                // Canonical reconcile now that the import has settled: reloads
                // from the catalog (fixes any incremental-merge drift, drops
                // stale textures) and refreshes counts one final time.
                let titles = std::mem::take(&mut self.import_flow.titles);
                let named = if cancelled {
                    Ok(())
                } else {
                    titles.apply(&self.session.catalog)
                };
                self.reload_assets();
                self.status = import_status(&report, cancelled);
                if let Err(e) = named {
                    self.status
                        .push_str(&format!(" Could not save shoot names. {e}"));
                }
                if let Some((root, allowed)) =
                    self.import_flow.move_after.take().filter(|_| !cancelled)
                {
                    let files = report
                        .imported
                        .iter()
                        .filter_map(|&id| {
                            let path = self.asset(id)?.path.clone();
                            allowed.contains(&path).then_some((id, path))
                        })
                        .collect::<Vec<_>>();
                    if !files.is_empty() {
                        rename_flow::organize(self, root, files);
                    }
                }
            }
            Some(ImportOutcome::Failed { error, report }) => {
                self.reload_assets();
                self.import_flow.move_after = None;
                let done = import_status(&report, false);
                self.status = format!("import failed: {error} ({done})");
            }
            None => {}
        }
    }
}

/// Open directly on a source, without authorizing a transfer.
pub(crate) fn preview_folder(app: &mut RpeApp, ctx: &egui::Context, dir: String) {
    if dir.is_empty() || app.overlays.rename.is_open() {
        return;
    }
    app.open_import_overlay();
    if let Some(overlay) = &mut app.import_flow.overlay {
        overlay.dir = dir;
        app.import_flow.rescan(ctx, None);
    }
}

const SOURCE: &str = "--import-folder=";
pub(crate) fn startup_catalog() -> Option<PathBuf> {
    std::env::args()
        .skip(1)
        .find(|a| a != "--v2" && !a.starts_with(SOURCE))
        .map(PathBuf::from)
}
pub(crate) fn startup_preview(app: &mut RpeApp, ctx: &egui::Context) {
    if let Some(dir) = std::env::args()
        .skip(1)
        .find_map(|s| s.strip_prefix(SOURCE).map(str::to_owned))
    {
        if let Some(flow) = &mut app.catalog_flow.reconnect {
            flow.startup_source = Some(dir);
        } else {
            preview_folder(app, ctx, dir);
        }
    }
}
