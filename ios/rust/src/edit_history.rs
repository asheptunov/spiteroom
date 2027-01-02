use rpe_core::DevelopSettings;

/// A working recipe, with one history step per completed gesture.
pub struct EditHistory {
    initial: DevelopSettings,
    working: DevelopSettings,
    past: Vec<DevelopSettings>,
    future: Vec<DevelopSettings>,
    pending: Option<DevelopSettings>,
}

impl EditHistory {
    pub fn new(initial: DevelopSettings) -> Self {
        Self {
            working: initial.clone(),
            initial,
            past: Vec::new(),
            future: Vec::new(),
            pending: None,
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
    pub fn commit(&mut self) {
        if let Some(before) = self.pending.take() {
            if before != self.working {
                self.past.push(before);
                self.future.clear();
            }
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
        self.commit();
        let Some(previous) = self.past.pop() else {
            return false;
        };
        self.future
            .push(std::mem::replace(&mut self.working, previous));
        true
    }
    pub fn redo(&mut self) -> bool {
        self.commit();
        let Some(next) = self.future.pop() else {
            return false;
        };
        self.past.push(std::mem::replace(&mut self.working, next));
        true
    }
    pub fn reset(&mut self) -> bool {
        if self.working == self.initial {
            return false;
        }
        *self.working_mut() = self.initial.clone();
        self.commit();
        true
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
