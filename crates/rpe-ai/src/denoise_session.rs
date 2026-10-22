//! Retain model state only. Photo pixels and cancellation tokens belong to each job.
use crate::AiError;
use std::{path::PathBuf, time::SystemTime};
pub type Identity = (PathBuf, Vec<(u64, Option<SystemTime>)>);
pub struct SessionSlot<T> {
    identity: Option<Identity>,
    model: Option<T>,
    skip_rtx: bool,
}
impl<T> Default for SessionSlot<T> {
    fn default() -> Self {
        Self {
            identity: None,
            model: None,
            skip_rtx: false,
        }
    }
}
impl<T> SessionSlot<T> {
    pub fn acquire(
        &mut self,
        identity: Identity,
        load: impl FnOnce(bool) -> Result<T, AiError>,
    ) -> Result<&mut T, AiError> {
        if self.identity.as_ref() != Some(&identity) {
            self.model = None;
            self.skip_rtx = false;
            self.identity = Some(identity);
        }
        if self.model.is_none() {
            self.model = Some(load(!self.skip_rtx)?);
        }
        Ok(self.model.as_mut().expect("model loaded"))
    }
    pub fn discard(&mut self, rtx_failed: bool) {
        self.model = None;
        self.skip_rtx |= rtx_failed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn photos_reuse_only_a_healthy_session_and_identity_changes_reload_it() {
        let mut cache = SessionSlot::default();
        let key = (PathBuf::from("model"), vec![(1, None)]);
        *cache.acquire(key.clone(), |_| Ok(41)).unwrap() += 1;
        assert_eq!(
            *cache
                .acquire(key.clone(), |_| panic!("unnecessary reload"))
                .unwrap(),
            42
        );
        cache.discard(true);
        assert_eq!(
            *cache
                .acquire(key, |allow| {
                    assert!(!allow);
                    Ok(7)
                })
                .unwrap(),
            7
        );
        assert_eq!(
            *cache
                .acquire((PathBuf::from("new model"), vec![]), |allow| {
                    assert!(allow);
                    Ok(9)
                })
                .unwrap(),
            9
        );
    }
    #[test]
    fn cancellation_discards_without_blacklisting_acceleration_and_load_errors_are_retryable() {
        let mut cache = SessionSlot::default();
        let key = (PathBuf::from("model"), vec![]);
        cache.acquire(key.clone(), |_| Ok(1)).unwrap();
        cache.discard(false);
        assert!(cache
            .acquire(key.clone(), |allow| {
                assert!(allow);
                Err(AiError::Inference("failed".into()))
            })
            .is_err());
        assert_eq!(
            *cache
                .acquire(key, |allow| {
                    assert!(allow);
                    Ok(2)
                })
                .unwrap(),
            2
        );
    }
}
