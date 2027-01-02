use super::*;
use crate::pending_journal::{self, Candidate};

impl EditHistory {
    pub fn publish(&self, active_action: DevelopAction) {
        let Some(binding) = &self.binding else {
            return;
        };
        let base = self.pending.as_ref().unwrap_or(&self.working);
        let target = self.failed_target.as_ref().unwrap_or(&self.working);
        if base == target {
            pending_journal::publish(None, false);
            return;
        }
        if let (Some(catalog_path), Some(identity)) =
            (binding.catalog.path(), binding.identity.as_ref())
        {
            let path = pending_journal::path(catalog_path);
            let action = self.failed.unwrap_or(active_action).into();
            if pending_journal::already_published(
                &path,
                identity,
                binding.latest,
                base,
                target,
                action,
            ) {
                // A previously active gesture may have just become a failed save.
                if self.save_failed() {
                    pending_journal::ensure_checkpoint();
                }
                return;
            }
            pending_journal::publish(
                Some((
                    path,
                    Candidate {
                        format: 1,
                        identity: identity.clone(),
                        latest: binding.latest,
                        base: base.clone(),
                        target: target.clone(),
                        action,
                    },
                )),
                self.save_failed(),
            );
        }
    }

    /// The checkpoint is only usable for the unchanged photo/version/base.
    /// Recognize a successful save that preceded deletion of the checkpoint.
    pub fn recover(&mut self, candidate: &Candidate) -> Result<bool, String> {
        let binding = self.binding.as_ref().ok_or("Photo library unavailable.")?;
        if binding.identity.as_ref() != Some(&candidate.identity) {
            return Err(
                "The recovered edit belongs to a different catalog or photo version.".into(),
            );
        }
        if binding.latest != candidate.latest && self.working == candidate.target {
            let steps = history_steps(&binding.catalog, binding.version)
                .map_err(|error| error.to_string())?;
            let previous_matches = match candidate.latest {
                Some(id) => {
                    history_develop(&binding.catalog, binding.version, id)
                        .map_err(|error| error.to_string())?
                        == candidate.base
                }
                None => true,
            };
            if steps.get(1).map(|step| step.id) == candidate.latest && previous_matches {
                return Ok(false);
            }
        }
        if binding.latest != candidate.latest || self.working != candidate.base {
            return Err("This photo changed after the recovery checkpoint.".into());
        }
        let action = DevelopAction::from(candidate.action);
        if matches!(action, DevelopAction::Undo | DevelopAction::Redo) {
            let snapshot = if action == DevelopAction::Undo {
                self.past.last()
            } else {
                self.future.last()
            }
            .cloned()
            .ok_or("The recovered History step is unavailable.")?;
            if self.load(&snapshot).as_ref() != Some(&candidate.target) {
                return Err("The recovered History step changed.".into());
            }
        } else {
            self.pending = Some(candidate.base.clone());
            self.working = candidate.target.clone();
        }
        self.failed = Some(action);
        self.failed_target = Some(candidate.target.clone());
        self.error = Some("Recovered an unsaved edit.".into());
        Ok(true)
    }
}
