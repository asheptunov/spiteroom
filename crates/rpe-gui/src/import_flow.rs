//! Import dialog state and the background import that follows it (#390).
//!
//! Groups the fields the File → Import… flow owns: the open dialog, the worker
//! running the checked files, and the three option values remembered across
//! imports. They were seven separate fields on `RpeApp`; holding them together
//! is what lets the dialog be borrowed disjointly from the rest of the app
//! (see [`ImportFlow::overlay`]), which in turn removed the `take()`/put-back
//! dance the overlay renderer used to need.

use crate::import::Importer;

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
    /// Whether `rows` reflects a completed scan of `dir` (drives the empty
    /// state: "choose a folder" vs "nothing found").
    pub scanned: bool,
    /// Scan failure to surface, if any.
    pub error: Option<String>,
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
            scanned: false,
            error: None,
        });
        true
    }

    /// (Re)scan the open dialog's source folder into its rows. Discovery only
    /// — no hashing or decoding — so it's cheap even on a big card dump.
    ///
    /// Takes the catalog rather than the whole app so the overlay can stay
    /// borrowed in place out of its own field; nothing is moved, so there is
    /// no window in which an early return could drop it.
    pub fn rescan(&mut self, catalog: &rpe_catalog::Catalog) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        scan_into(catalog, ov);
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

/// Scan `ov.dir` into `ov.rows`, replacing whatever was there.
pub fn scan_into(catalog: &rpe_catalog::Catalog, ov: &mut ImportOverlay) {
    ov.gallery.reset_source();
    ov.error = None;
    let dir = std::path::PathBuf::from(ov.dir.trim());
    if dir.as_os_str().is_empty() {
        ov.rows.clear();
        ov.scanned = false;
        return;
    }
    ov.scanned = true;
    match rpe_catalog::scan_dir(catalog, &dir, ov.recursive) {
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

#[cfg(test)]
#[path = "import_flow_tests.rs"]
mod tests;
