use rpe_catalog::{Asset, Catalog, DevelopAction, DevelopVersionId};
use rpe_core::DevelopSettings;
use std::rc::Rc;

/// A working recipe, with one history step per completed gesture.
pub struct EditHistory {
    initial: DevelopSettings,
    working: DevelopSettings,
    past: Vec<DevelopSettings>,
    future: Vec<DevelopSettings>,
    pending: Option<DevelopSettings>,
    binding: Option<Binding>,
    error: Option<String>,
}

struct Binding {
    catalog: Rc<Catalog>,
    version: DevelopVersionId,
}

impl EditHistory {
    pub fn new(initial: DevelopSettings) -> Self {
        Self {
            working: initial.clone(),
            initial,
            past: Vec::new(),
            future: Vec::new(),
            pending: None,
            binding: None,
            error: None,
        }
    }
    /// Open the selected catalog version and rebuild gesture undo/redo from
    /// its durable history. A desktop edit uses the same snapshots.
    pub fn from_catalog(catalog: Rc<Catalog>, asset: &Asset) -> rpe_catalog::Result<Self> {
        let version = asset.versions.active_version_id;
        let mut entries = catalog.develop_history(version)?;
        entries.reverse();
        let mut initial = asset.develop.clone();
        initial.reset();
        let mut history = Self::new(initial);
        if let Some(first) = entries.first() {
            history.working = first.develop.clone();
        }
        for entry in entries.into_iter().skip(1) {
            if entry.action_key == "undo" && history.past.last() == Some(&entry.develop) {
                history.undo();
            } else if entry.action_key == "redo" && history.future.last() == Some(&entry.develop) {
                history.redo();
            } else {
                *history.working_mut() = entry.develop;
                history.commit();
            }
        }
        if history.working != asset.develop {
            *history.working_mut() = asset.develop.clone();
            history.commit();
        }
        history.binding = Some(Binding { catalog, version });
        Ok(history)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn persist(&mut self, settings: &DevelopSettings, action: DevelopAction) -> bool {
        let Some(binding) = &self.binding else {
            return true;
        };
        match binding
            .catalog
            .commit_develop(binding.version, settings, action)
        {
            Ok(_) => {
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not save edit: {error}"));
                false
            }
        }
    }

    pub fn working(&self) -> &DevelopSettings {
        &self.working
    }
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
    fn commit_as(&mut self, action: DevelopAction) -> bool {
        if let Some(before) = self.pending.take() {
            if before != self.working {
                let settings = self.working.clone();
                if !self.persist(&settings, action) {
                    self.working = before;
                    return false;
                }
                self.past.push(before);
                self.future.clear();
            }
        }
        true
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
        let Some(previous) = self.past.last().cloned() else {
            return false;
        };
        if !self.persist(&previous, DevelopAction::Undo) {
            return false;
        }
        self.past.pop();
        self.future
            .push(std::mem::replace(&mut self.working, previous));
        true
    }
    pub fn redo(&mut self) -> bool {
        if !self.commit() {
            return false;
        }
        let Some(next) = self.future.last().cloned() else {
            return false;
        };
        if !self.persist(&next, DevelopAction::Redo) {
            return false;
        }
        self.future.pop();
        self.past.push(std::mem::replace(&mut self.working, next));
        true
    }
    pub fn reset(&mut self) -> bool {
        if self.working == self.initial {
            return false;
        }
        *self.working_mut() = self.initial.clone();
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
