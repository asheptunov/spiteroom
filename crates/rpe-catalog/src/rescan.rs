//! Keeping the catalog honest about which originals are still on disk (M3
//! Phase B). [`rescan`] checks every asset's path and updates its `missing`
//! flag; [`crate::relink`] then re-points the missing ones. Pure bookkeeping:
//! files are read, never moved or rewritten.

use std::collections::BTreeSet;
use std::path::PathBuf;

use rayon::prelude::*;

use crate::error::Result;
use crate::model::AssetId;
use crate::originals::{original_state, OriginalState};
use crate::store::Catalog;
use crate::volume;

/// Summary of a [`rescan`] run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RescanReport {
    /// Assets that were present and are now gone (newly flagged `missing`).
    pub newly_missing: Vec<AssetId>,
    /// Assets that were `missing` and are present again (flag cleared).
    pub recovered: Vec<AssetId>,
    /// Missing assets whose path now holds a different photo. They stay
    /// `missing`, so their edits are never applied to someone else's file.
    pub replaced: Vec<AssetId>,
    /// Drives that are unplugged or unmounted. Everything on them is missing
    /// for now and recovers on a rescan once they are back.
    pub offline: Vec<PathBuf>,
    /// Assets whose on-disk state already matched the catalog (no change).
    pub unchanged: usize,
}

enum Finding {
    Gone { offline: Option<PathBuf> },
    Recovered,
    Replaced,
    Present,
}

/// Check every catalogued asset's original path on disk and reconcile its
/// `missing` flag. The checks are I/O-bound and independent, so they run in
/// parallel; the (few) flag updates are applied serially against SQLite.
///
/// A file reappearing at a missing asset's path has to be the same photo:
/// cameras reuse names, and so do drive letters.
pub fn rescan(catalog: &Catalog) -> Result<RescanReport> {
    let assets = catalog.all_assets()?;
    let findings: Vec<Finding> = assets
        .par_iter()
        .map(|a| match (a.path.exists(), a.missing) {
            (false, _) => Finding::Gone {
                offline: volume::root(&a.path).filter(|root| !root.exists()),
            },
            (true, false) => Finding::Present,
            (true, true) => match original_state(a) {
                OriginalState::Same => Finding::Recovered,
                OriginalState::Different => Finding::Replaced,
                OriginalState::Unavailable => Finding::Gone { offline: None },
            },
        })
        .collect();

    let mut report = RescanReport::default();
    let mut offline = BTreeSet::new();
    for (asset, finding) in assets.iter().zip(findings) {
        match finding {
            Finding::Gone { offline: root } => {
                offline.extend(root);
                if asset.missing {
                    report.unchanged += 1;
                } else {
                    catalog.set_missing(asset.id, true)?;
                    report.newly_missing.push(asset.id);
                }
            }
            Finding::Recovered => {
                catalog.set_missing(asset.id, false)?;
                report.recovered.push(asset.id);
            }
            Finding::Replaced => report.replaced.push(asset.id),
            Finding::Present => report.unchanged += 1,
        }
    }
    report.offline = offline.into_iter().collect();
    Ok(report)
}
