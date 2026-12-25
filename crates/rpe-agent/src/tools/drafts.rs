//! Baseline edits worked out so far. Each takes seconds, so a large request
//! is spread over several calls.

use std::collections::HashMap;
use std::time::Instant;

use anyhow::Result;
use rayon::prelude::*;
use rpe_catalog::{Asset, AssetId};

use super::TIME_LIMIT;
use crate::baseline::{suggest, Suggestion};
use crate::measure::Measurements;

type Draft = std::result::Result<Suggestion, String>;

#[derive(Default)]
pub(super) struct Drafts {
    /// With the edit each one started from, as text.
    made: HashMap<AssetId, (String, Draft)>,
}

impl Drafts {
    /// Work out edits until time runs out. Returns how many are left.
    pub(super) fn work_out(&mut self, photos: &[Asset], on: &Measurements) -> Result<usize> {
        let started = Instant::now();
        let mut todo = Vec::new();
        for asset in photos {
            let from = asset.develop.to_json()?;
            if self.made.get(&asset.id).is_none_or(|d| d.0 != from) {
                todo.push((asset, from));
            }
        }
        let mut left = todo.len();
        for batch in todo.chunks(2) {
            if started.elapsed() >= TIME_LIMIT {
                break;
            }
            let made: Vec<_> = on.run(|| {
                batch
                    .par_iter()
                    .map(|(a, _)| suggest(a).map_err(|e| format!("{e:#}")))
                    .collect()
            });
            left -= batch.len();
            for ((asset, from), draft) in batch.iter().zip(made) {
                self.made.insert(asset.id, (from.clone(), draft));
            }
        }
        Ok(left)
    }

    pub(super) fn get(&self, id: AssetId) -> &Draft {
        &self.made[&id].1
    }
}
