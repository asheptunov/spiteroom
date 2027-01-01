//! Import dialog state and the background import that follows it (#390).
//!
//! Groups the fields the File → Import… flow owns: the open dialog, the worker
//! running the checked files, and the three option values remembered across
//! imports. They were seven separate fields on `RpeApp`; holding them together
//! is what lets the dialog be borrowed disjointly from the rest of the app
//! (see [`ImportFlow::overlay`]), which in turn removed the `take()`/put-back
//! dance the overlay renderer used to need.

use crate::import::Importer;
use std::path::PathBuf;

#[path = "import_scan.rs"]
mod scan;

#[derive(Debug, Default)]
pub enum ScanState {
    #[default]
    Idle,
    Scanning,
    Done,
    Failed(String),
}

/// Allow the same small mouse travel as the Import checkboxes, only on Cancel.
fn scan_cancel_clicked(ui: &mut egui::Ui) -> bool {
    let response = ui.button("Cancel scan");
    let (pressed, released, down, pointer, time, touch) = ui.input(|input| {
        let pointer = &input.pointer;
        (
            pointer.primary_pressed(),
            pointer.primary_released(),
            pointer.primary_down(),
            pointer.interact_pos(),
            input.time,
            input.any_touches(),
        )
    });
    let max_duration = ui
        .ctx()
        .options(|options| options.input_options.max_click_duration);
    let key = response.id.with("cancel-scan-press");
    let mut start = ui.data_mut(|data| data.remove_temp::<(egui::Pos2, f64)>(key));
    if pressed {
        start = pointer
            .filter(|_| response.is_pointer_button_down_on())
            .map(|origin| (origin, time));
    }
    // Latch cancellation even if the backend batches an outward and return move.
    let valid = start.is_some_and(|(origin, began)| {
        let near = |position: egui::Pos2| position.distance(origin) <= 10.;
        !touch
            && time - began <= max_duration
            && pointer.is_some_and(near)
            && ui.input(|input| {
                input.events.iter().all(|event| match event {
                    egui::Event::PointerMoved(position) => near(*position),
                    egui::Event::PointerGone => false,
                    _ => true,
                })
            })
    });
    if valid && down && !released {
        ui.data_mut(|data| data.insert_temp(key, start.unwrap()));
    }
    response.clicked() || released && valid && ui.rect_contains_pointer(response.interact_rect)
}

/// State of the Import… dialog (Lightroom-style): a scanned source folder
/// shown as a checkable thumbnail grid, plus the options applied on import.
pub struct ImportOverlay {
    pub gallery: crate::ui_import_overlay::groups::View,
    pub move_files: bool,
    pub gap: u16,
    pub shoots: rpe_catalog::shoots::Preview,
    pub organization: rpe_catalog::organization::Organization,
    pub settings_message: Option<String>,
    /// Source folder as picked/typed; scanned on pick, Enter, or Scan.
    pub dir: String,
    /// Include subfolders in the scan.
    pub recursive: bool,
    /// Roll-burst handling for this import.
    pub rolls: rpe_catalog::RollPolicy,
    /// Copy files into a destination instead of referencing them in place.
    pub copy: bool,
    /// Copy destination folder as picked/typed.
    pub copy_dest: String,
    /// Lay copies out in dated subfolders (`YYYY/YYYY-MM-DD/`).
    pub dated: bool,
    /// Extract each unpacked burst/roll frame into its own standalone DNG so
    /// per-frame delete is safe (costs ~N× storage). Only applies with the
    /// Unpack roll policy.
    pub extract_frames: bool,
    /// The scan: each supported file with its checked state. Files already in
    /// the catalog scan in unchecked and can't be checked.
    pub rows: Vec<(rpe_catalog::ScanCandidate, bool)>,
    pub scan: ScanState,
}

/// The File → Import… flow: the dialog, the worker it starts, and the options
/// remembered between imports.
#[derive(Default)]
pub struct ImportFlow {
    pub titles: crate::ui_import_overlay::groups::Titles,
    pub move_after: Option<(
        std::path::PathBuf,
        std::collections::HashSet<std::path::PathBuf>,
    )>,
    /// Open import dialog (File → Import…), if any.
    pub overlay: Option<ImportOverlay>,
    /// Background import of the dialog's checked files (probes on a worker
    /// thread; frames fold into the catalog between frames).
    pub importer: Importer,
    scanner: scan::Scanner,
    /// Roll-file (burst CR3) handling, remembered across imports and seeded
    /// into each new import dialog.
    pub roll_policy: rpe_catalog::RollPolicy,
    /// File handling (Add vs Copy + destination), remembered the same way.
    pub file_handling: rpe_catalog::FileHandling,
    /// Extract burst/roll frames to standalone DNGs on import, remembered the
    /// same way.
    pub extract_frames: bool,
}

impl ImportOverlay {
    pub fn scanned(&self) -> bool {
        matches!(self.scan, ScanState::Done)
    }
    pub fn scanning(&self) -> bool {
        matches!(self.scan, ScanState::Scanning)
    }
    pub fn scan_error(&self) -> Option<&str> {
        match &self.scan {
            ScanState::Failed(error) => Some(error),
            _ => None,
        }
    }

    fn finish_scan(&mut self) {
        self.rows.sort_unstable_by(|a, b| a.0.path.cmp(&b.0.path));
        // A single dropped file is a candidate, not an import source folder.
        if let [(candidate, _)] = self.rows.as_slice() {
            if candidate.path == std::path::Path::new(&self.dir) {
                self.dir.clear();
            }
        }
        self.gallery.reset_source();
        self.scan = ScanState::Done;
    }

    pub fn scan_progress(&self, ui: &mut egui::Ui) -> bool {
        if self.scanning() {
            ui.horizontal(|ui| {
                ui.label(format!("Scanning… {} found", self.rows.len()));
                scan_cancel_clicked(ui)
            })
            .inner
        } else {
            self.scan_error().is_some()
                && !self.rows.is_empty()
                && ui.button("Use found photos").clicked()
        }
    }

    pub fn needs_destination(&self) -> bool {
        if self.organization.managed {
            self.organization.root.as_os_str().is_empty()
        } else {
            self.copy && self.copy_dest.trim().is_empty()
        }
    }
}
impl ImportFlow {
    /// A flow with no dialog open and the shipped default options.
    ///
    /// Not `Default`: `extract_frames` defaults to `true` here (safe per-frame
    /// delete is the shipped behavior), which `bool`'s `Default` cannot give.
    pub fn new() -> Self {
        Self {
            extract_frames: true,
            ..Self::default()
        }
    }

    /// Seed a fresh dialog from the remembered options, unless one is already
    /// open. Returns whether a dialog was opened.
    pub fn open(&mut self) -> bool {
        if self.overlay.is_some() {
            return false;
        }
        let (copy, copy_dest, dated) = match &self.file_handling {
            rpe_catalog::FileHandling::Add => (false, String::new(), true),
            rpe_catalog::FileHandling::Copy { dest, dated } => {
                (true, dest.display().to_string(), *dated)
            }
        };
        self.overlay = Some(ImportOverlay {
            gap: rpe_catalog::shoots::DEFAULT_GAP_MINUTES,
            gallery: Default::default(),
            move_files: false,
            shoots: Default::default(),
            organization: Default::default(),
            settings_message: None,
            dir: String::new(),
            recursive: true,
            rolls: self.roll_policy,
            copy,
            copy_dest,
            dated,
            extract_frames: self.extract_frames,
            rows: Vec::new(),
            scan: ScanState::Idle,
        });
        true
    }

    pub fn rescan(&mut self, ctx: &egui::Context, sources: Option<Vec<PathBuf>>) {
        let Some(ov) = &mut self.overlay else { return };
        ov.gallery.reset_source();
        ov.rows.clear();
        let sources = sources.unwrap_or_else(|| {
            let dir = ov.dir.trim();
            if dir.is_empty() {
                vec![]
            } else {
                vec![PathBuf::from(dir)]
            }
        });
        self.scanner.cancel();
        ov.scan = if sources.is_empty() {
            ScanState::Idle
        } else {
            self.scanner.start(ctx, sources, ov.recursive);
            ScanState::Scanning
        };
    }

    pub fn cancel_scan(&mut self, keep_rows: bool) {
        self.scanner.cancel();
        if let Some(ov) = &mut self.overlay {
            if keep_rows {
                ov.finish_scan();
            } else {
                ov.rows.clear();
                ov.scan = ScanState::Idle;
            }
        }
    }

    pub fn pump_scan(&mut self, catalog: &rpe_catalog::Catalog, ctx: &egui::Context) {
        let Some(ov) = &mut self.overlay else {
            self.scanner.cancel();
            return;
        };
        match self.scanner.pump() {
            Some(scan::Message::Batch(batch)) => {
                let (paths, sizes): (Vec<_>, Vec<_>) = batch.into_iter().unzip();
                match catalog.path_states(&paths) {
                    Ok(states) => {
                        for ((path, file_size), state) in paths.into_iter().zip(sizes).zip(states) {
                            let already_imported = state == rpe_catalog::PathState::Visible;
                            ov.rows.push((
                                rpe_catalog::ScanCandidate {
                                    path,
                                    file_size,
                                    already_imported,
                                },
                                !already_imported,
                            ));
                        }
                    }
                    Err(e) => {
                        self.scanner.cancel();
                        ov.scan = ScanState::Failed(e.to_string());
                    }
                }
                ctx.request_repaint();
            }
            Some(scan::Message::Finished(outcome)) => {
                match outcome {
                    Ok(()) => ov.finish_scan(),
                    Err(error) => ov.scan = ScanState::Failed(error),
                }
                ctx.request_repaint();
            }
            None if ov.scanning() => {
                ctx.request_repaint_after(std::time::Duration::from_millis(150))
            }
            None => {}
        }
    }

    /// Remember `ov`'s options as the defaults for the next import, and return
    /// the [`rpe_catalog::ImportOptions`] they describe.
    pub fn remember(&mut self, ov: &ImportOverlay) -> rpe_catalog::ImportOptions {
        self.roll_policy = ov.rolls;
        self.extract_frames = ov.extract_frames;
        self.file_handling = if ov.copy {
            rpe_catalog::FileHandling::Copy {
                dest: std::path::PathBuf::from(ov.copy_dest.trim()),
                dated: ov.dated,
            }
        } else {
            rpe_catalog::FileHandling::Add
        };
        rpe_catalog::ImportOptions {
            rolls: ov.rolls,
            handling: self.file_handling.clone(),
            extract_frames: ov.extract_frames,
        }
    }
}

#[cfg(test)]
#[path = "import_flow_tests.rs"]
mod tests;
