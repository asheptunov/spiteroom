use rpe_catalog::{
    history_develop, history_steps, Asset, Catalog, DevelopAction, DevelopHistoryId,
    DevelopVersionId,
};
use rpe_core::{
    develop::{BrushStroke, MaskGeometry, StrokePoint},
    DevelopSettings,
};
use std::rc::Rc;

const SAMPLE_HISTORY_STEPS: usize = 32;
const SAMPLE_HISTORY_MASK_BYTES: usize = 16 * 1024 * 1024;

/// A working recipe, with one history step per completed gesture. Stored
/// history references do not hold onto copies of painted or AI raster masks.
pub struct EditHistory {
    initial: DevelopSettings,
    reference: Option<(String, DevelopSettings)>,
    working: DevelopSettings,
    past: Vec<Snapshot>,
    future: Vec<Snapshot>,
    pending: Option<DevelopSettings>,
    binding: Option<Binding>,
    error: Option<String>,
    failed: Option<DevelopAction>,
    failed_target: Option<DevelopSettings>,
}

#[derive(Clone)]
enum Snapshot {
    Stored(DevelopHistoryId),
    Sample(Box<DevelopSettings>),
}

impl Snapshot {
    fn mask_bytes(&self) -> usize {
        let Self::Sample(settings) = self else {
            return 0;
        };
        settings
            .masks
            .iter()
            .flat_map(|mask| &mask.components)
            .map(|component| match &component.geometry {
                MaskGeometry::Raster { data, .. } => data.len(),
                MaskGeometry::Brush { strokes } => strokes
                    .iter()
                    .map(|stroke| {
                        std::mem::size_of::<BrushStroke>()
                            + stroke.points.len() * std::mem::size_of::<StrokePoint>()
                    })
                    .sum(),
                _ => 0,
            })
            .sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscardOutcome {
    Continued,
    Reloaded,
    RetirePhoto,
    RetireCatalog,
}

struct Binding {
    catalog: Rc<Catalog>,
    asset: rpe_catalog::AssetId,
    version: DevelopVersionId,
    latest: Option<DevelopHistoryId>,
    identity: Option<crate::pending_journal::Identity>,
}

impl EditHistory {
    pub fn new(initial: DevelopSettings) -> Self {
        Self {
            working: initial.clone(),
            initial,
            reference: None,
            past: Vec::new(),
            future: Vec::new(),
            pending: None,
            binding: None,
            error: None,
            failed: None,
            failed_target: None,
        }
    }

    /// Load the selected version and rebuild the cursor using the same compact
    /// History metadata the desktop uses. Only the currently selected recipe
    /// is loaded when opening an edited photo.
    pub fn from_catalog(catalog: Rc<Catalog>, asset: &Asset) -> rpe_catalog::Result<Self> {
        let version = asset.versions.active_version_id;
        let steps = history_steps(&catalog, version)?;
        let mut initial = asset.develop.clone();
        initial.reset();
        let mut history = Self::new(initial);
        let mut latest = None;
        for step in steps.into_iter().rev() {
            if let Some(previous) = latest.map(Snapshot::Stored) {
                match step.action_key.as_str() {
                    "undo" if history.past.pop().is_some() => history.future.push(previous),
                    "redo" if history.future.pop().is_some() => history.past.push(previous),
                    _ => {
                        history.past.push(previous);
                        history.future.clear();
                    }
                }
            }
            latest = Some(step.id);
        }
        history.working = asset.develop.clone();
        history.binding = Some(Binding {
            identity: crate::pending_journal::Identity::new(&catalog, asset),
            catalog,
            asset: asset.id,
            version,
            latest,
        });
        Ok(history)
    }

    pub fn report_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn persist(&mut self, settings: &DevelopSettings, action: DevelopAction) -> bool {
        let Some(binding) = &mut self.binding else {
            return true;
        };
        match binding
            .catalog
            .commit_develop(binding.version, settings, action)
        {
            Ok(entry) => {
                if let Some(entry) = entry {
                    binding.latest = Some(entry.id);
                }
                crate::pending_journal::mark_saved();
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not save edit: {error}"));
                false
            }
        }
    }

    fn snapshot(&self, sample: &DevelopSettings) -> Snapshot {
        self.binding
            .as_ref()
            .and_then(|binding| binding.latest)
            .map_or_else(
                || Snapshot::Sample(Box::new(sample.clone())),
                Snapshot::Stored,
            )
    }

    fn load(&mut self, snapshot: &Snapshot) -> Option<DevelopSettings> {
        match snapshot {
            Snapshot::Sample(settings) => Some((**settings).clone()),
            Snapshot::Stored(id) => {
                let binding = self.binding.as_ref()?;
                match history_develop(&binding.catalog, binding.version, *id) {
                    Ok(settings) => Some(settings),
                    Err(error) => {
                        self.error = Some(format!("Could not read edit history: {error}"));
                        None
                    }
                }
            }
        }
    }

    fn trim_sample_history(&mut self) {
        if self.binding.is_some() {
            return;
        }
        while self.past.len() + self.future.len() > SAMPLE_HISTORY_STEPS
            || self
                .past
                .iter()
                .chain(&self.future)
                .map(Snapshot::mask_bytes)
                .sum::<usize>()
                > SAMPLE_HISTORY_MASK_BYTES
        {
            if self.past.is_empty() {
                self.future.remove(0);
            } else {
                self.past.remove(0);
            }
        }
    }

    pub fn working(&self) -> &DevelopSettings {
        &self.working
    }
    #[cfg(test)]
    pub fn initial(&self) -> &DevelopSettings {
        &self.initial
    }
    pub fn working_mut(&mut self) -> &mut DevelopSettings {
        self.pending.get_or_insert_with(|| self.working.clone());
        &mut self.working
    }
    pub fn commit(&mut self) -> bool {
        self.commit_as(DevelopAction::Auto)
    }

    pub(super) fn commit_as(&mut self, action: DevelopAction) -> bool {
        if self.failed.is_some() {
            return false;
        }
        if let Some(before) = self.pending.take() {
            if before != self.working {
                let previous = self.snapshot(&before);
                let settings = self.working.clone();
                if !self.persist(&settings, action) {
                    self.pending = Some(before);
                    self.failed = Some(action);
                    self.failed_target = Some(settings);
                    return false;
                }
                self.past.push(previous);
                self.future.clear();
                self.trim_sample_history();
            }
        }
        true
    }

    pub fn save_failed(&self) -> bool {
        self.failed.is_some()
    }

    fn retry_base(&self) -> Result<Option<Asset>, String> {
        let Some(binding) = &self.binding else {
            return Ok(None);
        };
        if binding.catalog.path().is_some()
            && !binding
                .identity
                .as_ref()
                .is_some_and(|identity| identity.matches_file(&binding.catalog))
        {
            return Err("The photo library changed after the failed save. Discard the unsaved edit to close the old editor.".into());
        }
        let asset = binding
            .catalog
            .get(binding.asset)
            .map_err(|error| error.to_string())?
            .ok_or("The photo is unavailable.")?;
        let identity = crate::pending_journal::Identity::new(&binding.catalog, &asset);
        let latest = history_steps(&binding.catalog, binding.version)
            .map_err(|error| error.to_string())?
            .first()
            .map(|step| step.id);
        let base = self.pending.as_ref().unwrap_or(&self.working);
        if identity != binding.identity
            || asset.versions.active_version_id != binding.version
            || latest != binding.latest
            || !recovery::stored_equivalent(&asset.develop, base)
        {
            return Err("This photo changed after the failed save. Discard the unsaved edit to reload its current settings.".into());
        }
        Ok(Some(asset))
    }

    pub fn retry_failed(&mut self) -> bool {
        let Some(action) = self.failed else {
            return true;
        };
        if let Err(error) = self.retry_base() {
            self.error = Some(error);
            return false;
        }
        let Some(target) = self.failed_target.clone() else {
            return false;
        };
        if matches!(action, DevelopAction::Undo | DevelopAction::Redo) {
            let snapshot = if action == DevelopAction::Undo {
                self.past.last()
            } else {
                self.future.last()
            }
            .cloned();
            let actual = snapshot.as_ref().and_then(|snapshot| self.load(snapshot));
            if actual.as_ref() != Some(&target) {
                self.error = Some("Could not read the original History step. Retry or discard the unsaved action.".into());
                return false;
            }
        }
        self.failed = None;
        self.failed_target = None;
        let success = match action {
            DevelopAction::Undo => self.undo(),
            DevelopAction::Redo => self.redo(),
            _ => {
                self.working = target.clone();
                self.commit_as(action)
            }
        };
        if !success {
            self.failed = Some(action);
            self.failed_target = Some(target);
        }
        success
    }

    /// Resolve a failed intent without rebinding the current preview to a
    /// different original. A replaced file or reused photo ID retires the editor.
    pub fn discard_failed(&mut self) -> Result<DiscardOutcome, String> {
        if self.failed.is_none() {
            return Ok(DiscardOutcome::Continued);
        }
        crate::pending_journal::mark_discarded();
        let mut outcome = DiscardOutcome::Continued;
        if self.retry_base().is_err() {
            if let Some(binding) = &self.binding {
                let identity = binding.identity.as_ref();
                if binding.catalog.path().is_some()
                    && !identity.is_some_and(|identity| identity.matches_file(&binding.catalog))
                {
                    outcome = DiscardOutcome::RetireCatalog;
                } else {
                    let asset = binding
                        .catalog
                        .get(binding.asset)
                        .map_err(|error| error.to_string())?;
                    if let Some(asset) = asset.filter(|asset| {
                        identity.is_some_and(|identity| identity.matches_photo(asset))
                    }) {
                        *self = Self::from_catalog(Rc::clone(&binding.catalog), &asset)
                            .map_err(|error| error.to_string())?;
                        return Ok(DiscardOutcome::Reloaded);
                    }
                    outcome = DiscardOutcome::RetirePhoto;
                }
            }
        }
        self.failed = None;
        self.failed_target = None;
        self.cancel_pending();
        self.error = None;
        Ok(outcome)
    }

    pub fn freeze_failed(&mut self) {
        if matches!(self.failed, Some(DevelopAction::Undo | DevelopAction::Redo)) {
            if let Some(before) = self.pending.take() {
                self.working = before;
            }
        } else if self.pending.is_some() {
            if let Some(target) = &self.failed_target {
                if &self.working != target {
                    self.working = target.clone();
                }
            }
        }
    }

    /// Abort an uncommitted pointer gesture, including ancillary recipe edits.
    pub fn cancel_pending(&mut self) {
        if self.failed.is_some() {
            return;
        }
        if let Some(before) = self.pending.take() {
            self.working = before;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
            || self
                .pending
                .as_ref()
                .is_some_and(|before| *before != self.working)
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
            && self
                .pending
                .as_ref()
                .is_none_or(|before| *before == self.working)
    }

    pub fn undo(&mut self) -> bool {
        if !self.commit() {
            return false;
        }
        let Some(previous) = self
            .past
            .last()
            .cloned()
            .and_then(|snapshot| self.load(&snapshot))
        else {
            return false;
        };
        let current = self.snapshot(&self.working);
        if !self.persist(&previous, DevelopAction::Undo) {
            self.failed = Some(DevelopAction::Undo);
            self.failed_target = Some(previous);
            return false;
        }
        self.past.pop();
        self.future.push(current);
        self.working = previous;
        self.trim_sample_history();
        true
    }

    pub fn redo(&mut self) -> bool {
        if !self.commit() {
            return false;
        }
        let Some(next) = self
            .future
            .last()
            .cloned()
            .and_then(|snapshot| self.load(&snapshot))
        else {
            return false;
        };
        let current = self.snapshot(&self.working);
        if !self.persist(&next, DevelopAction::Redo) {
            self.failed = Some(DevelopAction::Redo);
            self.failed_target = Some(next);
            return false;
        }
        self.future.pop();
        self.past.push(current);
        self.working = next;
        self.trim_sample_history();
        true
    }

    pub fn can_reset(&self) -> bool {
        self.working != rpe_core::develop::reset_defaults(&self.working)
    }

    pub fn reset(&mut self) -> bool {
        if self.save_failed() || !self.can_reset() {
            return false;
        }
        self.working_mut().reset();
        self.commit_as(DevelopAction::Reset)
    }
}

impl Default for EditHistory {
    fn default() -> Self {
        let mut initial = DevelopSettings::default();
        initial.upgrade_process();
        Self::new(initial)
    }
}

#[test]
fn gestures_reset_and_branching() {
    let mut h = EditHistory::default();
    h.working_mut().exposure = 0.1;
    h.working_mut().exposure = 1.0;
    h.commit();
    assert!(h.undo());
    assert_eq!(h.working(), h.initial());
    assert!(h.redo());
    assert_eq!(h.working().exposure, 1.0);
    assert!(h.reset());
    assert!(h.undo());
    h.working_mut().contrast = 20.0;
    h.commit();
    assert!(!h.can_redo());
    assert!(h.undo());
    assert_eq!(h.working().contrast, 0.0);
}

#[test]
fn sample_history_caps_large_masks() {
    use rpe_core::develop::Mask;
    let mut history = EditHistory::default();
    let side = 1024;
    history
        .working_mut()
        .masks
        .push(Mask::from_geometry(MaskGeometry::raster_from_coverage(
            side,
            side,
            &vec![1.0; (side * side) as usize],
        )));
    assert!(history.commit());
    for step in 1..100 {
        history.working_mut().exposure = step as f32 / 10.0;
        assert!(history.commit());
    }
    assert!(history.past.len() <= SAMPLE_HISTORY_MASK_BYTES / (side * side) as usize);
    assert!(history.undo());
    assert!(history.redo());
}

#[path = "version_history.rs"]
pub(super) mod version_history;

#[cfg(test)]
#[path = "edit_history_failure_tests.rs"]
mod failure_tests;

#[path = "process_choice.rs"]
pub(super) mod process_choice;
#[path = "edit_recovery.rs"]
mod recovery;
