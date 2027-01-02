/// Import status independent of the worker and native callback timing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Notice {
    #[default]
    Idle,
    Receiving,
    Cancelling,
    CopyComplete,
}

impl Notice {
    pub fn receiving(&mut self, cancelling: bool) {
        *self = if cancelling {
            Self::Cancelling
        } else {
            Self::Receiving
        };
    }

    pub fn selection_finished(&mut self) {
        // Even a cancelled or unsupported drop completes the previous action.
        *self = Self::Idle;
    }

    pub fn import_finished(&mut self, copy_complete: bool) {
        *self = if copy_complete {
            Self::CopyComplete
        } else {
            Self::Idle
        };
    }
}

#[cfg(test)]
mod tests {
    use super::Notice;

    #[test]
    fn new_drop_replaces_previous_success_even_if_it_has_no_valid_items() {
        let mut notice = Notice::default();
        notice.import_finished(true);
        notice.receiving(false);
        assert_eq!(notice, Notice::Receiving);
        notice.receiving(true);
        assert_eq!(notice, Notice::Cancelling);
        notice.selection_finished();
        assert_eq!(notice, Notice::Idle);
        // An unsupported representation may finish before a receiving frame.
        notice.import_finished(true);
        notice.selection_finished();
        assert_eq!(notice, Notice::Idle);
        // A new copy worker that reports errors must also clear success.
        notice.import_finished(true);
        notice.receiving(false);
        notice.selection_finished();
        notice.import_finished(false);
        assert_eq!(notice, Notice::Idle);
    }
}
