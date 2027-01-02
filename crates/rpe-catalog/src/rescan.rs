//! Keeping the catalog honest about which originals are still on disk (M3
//! Phase B). [`rescan`] checks every asset's path and updates its `missing`
//! flag; [`crate::relink`] then re-points the missing ones. Pure bookkeeping:
//! files are read, never moved or rewritten.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use rayon::prelude::*;

use crate::error::Result;
use crate::model::{Asset, AssetId};
use crate::originals::{check_originals, OriginalState};
use crate::store::Catalog;
use crate::volume;

/// Summary of a [`rescan`] run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RescanReport {
    /// Assets that were present and are now gone (newly flagged `missing`).
    pub newly_missing: Vec<AssetId>,
    /// Assets that were `missing` and are present again (flag cleared).
    pub recovered: Vec<AssetId>,
    /// Missing assets whose path now holds other contents. They stay
    /// `missing`, so their edits are never applied to someone else's file.
    pub replaced: Vec<AssetId>,
    /// Drives that are unplugged or unmounted. Everything on them is missing
    /// for now and recovers on a rescan once they are back.
    pub offline: Vec<PathBuf>,
    /// Assets whose on-disk state already matched the catalog (no change).
    pub unchanged: usize,
    /// Location failures from a host-managed original, with precise causes.
    pub unavailable: Vec<(AssetId, crate::organization::locations::Unavailable)>,
}

enum Finding {
    Gone { offline: Option<PathBuf> },
    Recovered,
    Replaced,
    Present,
}

/// Check every catalogued asset's original path on disk and reconcile its
/// `missing` flag. The checks are I/O-bound and independent, so they run in
/// parallel; flag updates are applied serially against SQLite.
///
/// A file reappearing at a missing asset's path has to hold the imported bytes:
/// cameras reuse names, and so do drive letters. That reads each returning file
/// in full. Files that were never missing are not read.
pub fn rescan(catalog: &Catalog) -> Result<RescanReport> {
    let assets = catalog.all_assets()?;
    if catalog.resolver.is_some() {
        return rescan_resolved(catalog, &assets);
    }
    let present: Vec<bool> = assets.par_iter().map(|a| a.path.exists()).collect();
    let returning: Vec<&Asset> = assets
        .iter()
        .zip(&present)
        .filter_map(|(a, &here)| (here && a.missing).then_some(a))
        .collect();
    let mut states = HashMap::new();
    check_originals(&returning, |asset, state| {
        // Saved as each file is verified, so stopping a long run keeps these.
        if state == OriginalState::Same {
            catalog.set_missing(asset.id, false)?;
        }
        states.insert(asset.id, state);
        Ok(())
    })?;
    let findings: Vec<Finding> = assets
        .iter()
        .zip(present)
        .map(|(a, here)| match (here, states.get(&a.id)) {
            (false, _) => Finding::Gone {
                offline: volume::root(&a.path).filter(|root| !root.exists()),
            },
            (true, None) => Finding::Present,
            (true, Some(OriginalState::Same)) => Finding::Recovered,
            (true, Some(OriginalState::Different)) => Finding::Replaced,
            (true, Some(OriginalState::Unavailable)) => Finding::Gone { offline: None },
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
            Finding::Recovered => report.recovered.push(asset.id),
            Finding::Replaced => report.replaced.push(asset.id),
            Finding::Present => report.unchanged += 1,
        }
    }
    report.offline = offline.into_iter().collect();
    Ok(report)
}

fn rescan_resolved(catalog: &Catalog, assets: &[Asset]) -> Result<RescanReport> {
    use crate::organization::locations::UnavailableKind;
    let mut report = RescanReport::default();
    for asset in assets {
        match catalog.resolve_original(asset.id) {
            Ok(_) if asset.missing => {
                catalog.set_missing(asset.id, false)?;
                report.recovered.push(asset.id);
            }
            Ok(_) => report.unchanged += 1,
            Err(crate::CatalogError::Location(error)) => {
                if error.kind == UnavailableKind::Damaged {
                    report.replaced.push(asset.id);
                }
                if asset.missing {
                    report.unchanged += 1;
                } else {
                    catalog.set_missing(asset.id, true)?;
                    report.newly_missing.push(asset.id);
                }
                report.unavailable.push((asset.id, error));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(report)
}
