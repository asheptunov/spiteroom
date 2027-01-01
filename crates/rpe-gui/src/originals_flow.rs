//! Moving originals to the Trash or Recycle Bin: the one place the app calls
//! the system for it, the offer to clean up extracted bursts, and how the
//! outcome is worded. The rules live in [`rpe_catalog::originals`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use rpe_catalog::recycle_bin::{RecycleBins, SystemBins, TrashDecides};
use rpe_catalog::{
    AssetId, BurstOriginal, BurstRemoval, BurstRemovalReport, Catalog, Consent, DeletionReport,
    Trash,
};

pub const TRASH: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

type SendFn = dyn Fn(&Path) -> Result<(), String> + Send + Sync;

/// Where deleted files go, and the Recycle Bin settings to respect. Tests
/// replace both, so they neither touch nor depend on the real ones.
#[derive(Clone)]
pub struct TrashSink {
    pub send: Arc<SendFn>,
    pub bins: Arc<dyn RecycleBins + Send + Sync>,
}

impl TrashSink {
    /// The Trash for one batch of files.
    fn batch(self) -> Trash<'static> {
        Trash::with_bins(move |path| (self.send)(path), self.bins)
    }
}

impl Default for TrashSink {
    fn default() -> Self {
        // A test that forgets to supply its own must not delete for real.
        if cfg!(test) {
            return Self {
                send: Arc::new(|_| Err("no Trash in tests".into())),
                bins: Arc::new(TrashDecides),
            };
        }
        Self {
            send: Arc::new(|path| crate::move_to_trash(path).map_err(|e| e.to_string())),
            bins: Arc::new(SystemBins),
        }
    }
}

/// Delete from Disk. Every file is read again first and Windows can be slow to
/// answer about its Recycle Bin, so a worker does it on a connection of its own.
#[derive(Default)]
pub struct DiskDeletion {
    running: Option<Receiver<DeletionReport>>,
    pending: HashSet<AssetId>,
    file_progress: Arc<Mutex<Option<(usize, usize)>>>,
    committed_ids: Arc<Mutex<Vec<CommittedAsset>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommittedAsset {
    pub id: AssetId,
    pub path: PathBuf,
    pub frame_index: u32,
    pub content_hash: String,
    pub imported_at: String,
}

impl CommittedAsset {
    pub(crate) fn from_asset(asset: &rpe_catalog::Asset) -> Self {
        Self {
            id: asset.id,
            path: asset.path.clone(),
            frame_index: asset.frame_index,
            content_hash: asset.content_hash.clone(),
            imported_at: asset.imported_at.clone(),
        }
    }

    pub(crate) fn matches(&self, asset: &rpe_catalog::Asset) -> bool {
        self.id == asset.id
            && self.path == asset.path
            && self.frame_index == asset.frame_index
            && self.content_hash == asset.content_hash
            && self.imported_at == asset.imported_at
    }
}

impl DiskDeletion {
    /// On an error nothing was deleted.
    pub fn start(
        &mut self,
        catalog: &Catalog,
        ids: Vec<AssetId>,
        identities: Vec<CommittedAsset>,
        ctx: &egui::Context,
        trash: TrashSink,
    ) -> Result<(), String> {
        let worker = catalog.path().map(rpe_catalog::management::connect);
        let worker = worker.transpose().map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel();
        self.running = Some(rx);
        self.file_progress = Arc::default();
        self.committed_ids = Arc::default();
        self.pending = ids.iter().copied().collect();
        let identities: std::collections::HashMap<_, _> = identities
            .into_iter()
            .map(|asset| (asset.id, asset))
            .collect();
        let committed = Arc::clone(&self.committed_ids);
        let Some(own) = worker else {
            // An in-memory catalog cannot be opened twice.
            let _ = tx.send(rpe_catalog::delete_from_disk_with_events(
                catalog,
                &ids,
                &mut trash.batch(),
                |_, _| {},
                |removed| {
                    let mut committed = committed.lock().unwrap();
                    committed.extend(removed.iter().filter_map(|id| identities.get(id).cloned()));
                },
            ));
            return Ok(());
        };
        let ctx = ctx.clone();
        let progress = Arc::clone(&self.file_progress);
        std::thread::spawn(move || {
            let report = rpe_catalog::delete_from_disk_with_events(
                &own,
                &ids,
                &mut trash.batch(),
                |done, total| {
                    *progress.lock().unwrap() = (total > 0).then_some((done, total));
                    ctx.request_repaint();
                },
                |removed| {
                    let mut committed = committed.lock().unwrap();
                    committed.extend(removed.iter().filter_map(|id| identities.get(id).cloned()));
                    drop(committed);
                    ctx.request_repaint();
                },
            );
            let _ = tx.send(report);
            ctx.request_repaint();
        });
        Ok(())
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    pub(crate) fn progress(&self) -> Option<(usize, usize)> {
        self.running.as_ref()?;
        *self.file_progress.lock().unwrap()
    }

    pub(crate) fn is_pending(&self, id: AssetId) -> bool {
        self.pending.contains(&id)
    }

    /// Asset ids whose individual file transactions committed since last poll.
    pub(crate) fn take_committed(&mut self) -> Vec<CommittedAsset> {
        let committed = std::mem::take(&mut *self.committed_ids.lock().unwrap());
        for asset in &committed {
            self.pending.remove(&asset.id);
        }
        committed
    }

    /// A deletion whose worker the test plays.
    #[cfg(test)]
    pub(crate) fn hand_driven(&mut self, ids: &[AssetId]) -> mpsc::Sender<DeletionReport> {
        let (tx, rx) = mpsc::channel();
        self.running = Some(rx);
        self.pending = ids.iter().copied().collect();
        tx
    }

    #[cfg(test)]
    pub(crate) fn hand_commit(&self, assets: &[rpe_catalog::Asset]) {
        self.committed_ids
            .lock()
            .unwrap()
            .extend(assets.iter().map(CommittedAsset::from_asset));
    }

    /// The outcome, once. `Err` if the worker died part-way.
    pub fn poll(&mut self) -> Option<Result<DeletionReport, String>> {
        let outcome = finished(&mut self.running)?;
        self.pending.clear();
        Some(outcome.ok_or_else(|| "Could not finish deleting photos from disk".into()))
    }
}

/// `None` while the worker runs, `Some(None)` if it died without a result.
fn finished<T>(running: &mut Option<Receiver<T>>) -> Option<Option<T>> {
    let outcome = running.as_ref()?.try_recv();
    if matches!(outcome, Err(TryRecvError::Empty)) {
        return None;
    }
    *running = None;
    Some(outcome.ok())
}
/// The offer to remove original bursts after their frames were extracted.
/// Nothing is removed unless [`Self::accept`] is called.
#[derive(Default)]
pub struct BurstCleanup {
    offered: Vec<BurstRemoval>,
    running: Option<Receiver<BurstRemovalReport>>,
}

impl BurstCleanup {
    /// Offer the bursts whose every frame is safely in the catalog. The others
    /// are kept without asking.
    pub fn offer(&mut self, catalog: &Catalog, bursts: &[BurstOriginal]) {
        let ready = bursts
            .iter()
            .filter_map(|burst| rpe_catalog::review_burst(catalog, burst).ok());
        self.offered.extend(ready);
    }

    pub fn offered(&self) -> impl ExactSizeIterator<Item = &BurstOriginal> {
        self.offered.iter().map(BurstRemoval::original)
    }

    pub fn is_open(&self) -> bool {
        !self.offered.is_empty()
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// A clean-up whose worker the test plays.
    #[cfg(test)]
    pub(crate) fn hand_driven(&mut self) -> mpsc::Sender<BurstRemovalReport> {
        let (tx, rx) = mpsc::channel();
        self.running = Some(rx);
        tx
    }

    pub fn decline(&mut self) {
        self.offered.clear();
    }

    /// The person chose to remove what was listed. The catalog is consulted
    /// again now; then every file is read again, which can take a while, so
    /// that happens on a worker.
    pub fn accept(&mut self, catalog: &Catalog, ctx: &egui::Context, trash: TrashSink) {
        let bursts: Vec<_> = std::mem::take(&mut self.offered)
            .into_iter()
            .map(|offer| {
                let burst = offer.original();
                let ready = rpe_catalog::review_burst(catalog, burst);
                (burst.path.clone(), ready)
            })
            .collect();
        let (tx, rx) = mpsc::channel();
        self.running = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut report = BurstRemovalReport::default();
            let mut trash = trash.batch();
            for (path, ready) in bursts {
                let consent = Consent::given_by_user();
                match ready.and_then(|burst| burst.remove(consent, &mut trash)) {
                    Ok(()) => report.removed.push(path),
                    Err(reason) => report.kept.push((path, reason)),
                }
            }
            let _ = tx.send(report);
            ctx.request_repaint();
        });
    }

    /// The status line for a removal that just ended.
    pub fn poll(&mut self) -> Option<String> {
        Some(match finished(&mut self.running)? {
            Some(report) => burst_status(&report),
            None => format!("Could not finish moving original bursts to the {TRASH}"),
        })
    }
}

pub(crate) fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `a.cr3 (and 2 more)`
pub(crate) fn name_and_more<'a>(
    mut paths: impl ExactSizeIterator<Item = &'a PathBuf>,
) -> Option<String> {
    let name = paths.next()?.file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    Some(match paths.len() {
        0 => name.into_owned(),
        n => format!("{name} (and {n} more)"),
    })
}

/// `; could not move a.cr3: reason (and 2 more)`
pub(crate) fn refused(verb: &str, failed: &[(PathBuf, String)]) -> String {
    let Some((path, reason)) = failed.first() else {
        return String::new();
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let more = match failed.len() - 1 {
        0 => String::new(),
        n => format!(" (and {n} more)"),
    };
    format!("; could not {verb} {name}: {reason}{more}")
}
fn burst_status(report: &BurstRemovalReport) -> String {
    let moved = count(report.removed.len(), "original burst");
    format!(
        "Moved {moved} to the {TRASH}{}",
        refused("move", &report.kept)
    )
}

pub fn deletion_status(report: &DeletionReport) -> String {
    let mut msg = format!(
        "Removed {} from the catalog",
        count(report.removed.len(), "photo")
    );
    if !report.trashed.is_empty() {
        let files = count(report.trashed.len(), "file");
        msg += &format!("; moved {files} to the {TRASH}");
    }
    if !report.shared.is_empty() {
        let files = count(report.shared.len(), "file");
        msg += &format!("; kept {files} that other frames use");
    }
    if !report.unavailable.is_empty() {
        msg += &format!(
            "; skipped {} on an unavailable location (reconnect the drive, or use Remove from Catalog)",
            count(report.unavailable.len(), "file")
        );
    }
    if !report.changed.is_empty() {
        msg += &format!(
            "; skipped {} changed since import (use Remove from Catalog)",
            count(report.changed.len(), "file")
        );
    }
    msg + &refused("move", &report.failed)
}

#[cfg(test)]
#[path = "originals_flow_tests.rs"]
pub(crate) mod tests;
