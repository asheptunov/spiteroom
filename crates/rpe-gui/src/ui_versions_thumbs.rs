//! Small recipe-aware thumbnails. Limit work to visible rows and one queued
//! request behind the worker. Drop the decoded source after an idle interval.
//!
//! A finished render is only ever returned for the exact photo, frame, version
//! and edit that asked for it, so a late one cannot stand in for a newer edit.
use super::*;
use egui::{Context, Id, TextureHandle, Ui};
use rpe_core::{DecodedRaw, RenderParams, RenderedImage, Renderer};
use std::{
    collections::VecDeque,
    sync::{
        mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError},
        Arc, Mutex, Weak,
    },
    time::Duration,
};

#[derive(Default)]
struct Bank {
    images: VecDeque<Entry>,
    pending: Vec<Id>,
    jobs: Option<SyncSender<Job>>,
}

#[derive(Clone)]
struct Entry {
    key: Id,
    recipe: Arc<DevelopSettings>,
    texture: Option<TextureHandle>,
}

type Shared = Arc<Mutex<Bank>>;

const VERSIONS: usize = 144;

/// Longest side of a rendered preview.
#[derive(Clone, Copy)]
pub(crate) enum Size {
    Tile = 320,
    Compare = 1600,
    // Independent queue so a slow decode cannot hold up the other photo.
    CompareRight,
}

impl Size {
    pub(crate) fn for_side(index: usize) -> Self {
        [Self::Compare, Self::CompareRight][index]
    }
}

const BANKS: [usize; 4] = [
    VERSIONS,
    Size::Tile as usize,
    Size::Compare as usize,
    Size::CompareRight as usize,
];

/// Edited previews queued or rendering, for the stress harness.
#[cfg(feature = "stress-harness")]
pub(crate) fn pending(ctx: &Context) -> usize {
    BANKS
        .into_iter()
        .filter_map(|limit| ctx.data(|d| d.get_temp::<Shared>(bank_id(limit))))
        .filter_map(|bank| bank.lock().ok().map(|b| b.pending.len()))
        .sum()
}

pub(super) fn invalidate(ctx: &Context) {
    // The worker holds a weak reference. Replacing the bank also prevents
    // late failures from repopulating the new cache after registration.
    ctx.data_mut(|d| {
        for limit in BANKS {
            d.remove::<Shared>(bank_id(limit));
        }
    });
}

/// Render edited thumbnails that failed again.
pub(crate) fn retry_failed(ctx: &Context) {
    let bank = ctx.data(|d| d.get_temp::<Shared>(bank_id(Size::Tile as usize)));
    for mut bank in bank.iter().flat_map(|bank| bank.lock()) {
        bank.images.retain(|e| e.texture.is_some());
    }
}

pub(crate) struct Job {
    bank: Weak<Mutex<Bank>>,
    catalog: Option<PathBuf>,
    ctx: Context,
    key: Id,
    path: PathBuf,
    recipe: Arc<DevelopSettings>,
    frame: usize,
    limit: usize,
}

/// The last decoded original, kept while consecutive jobs share it.
#[derive(Default)]
pub(crate) struct Source(Option<(PathBuf, usize, Option<DecodedRaw>)>);

impl Job {
    pub(crate) fn render(&self, source: &mut Source) -> Option<RenderedImage> {
        if !matches!(&source.0, Some((p, f, _)) if p == &self.path && *f == self.frame) {
            source.0 = None;
            source.0 = Some((
                self.path.clone(),
                self.frame,
                rpe_core::raw::decode_editable(&self.path, self.frame).ok(),
            ));
        }
        let raw = source.0.as_ref()?.2.as_ref()?;
        let params = RenderParams::for_max_dim(raw, self.limit);
        Some(
            rpe_catalog::dcp::renderer_for(self.catalog.as_deref(), raw, &self.path, &self.recipe)
                .ok()?
                .render(raw, &self.recipe, &params)
                .ok()?
                .image,
        )
    }

    /// Publish the answer. Returns `false` when the cache it was asked from is
    /// gone, so the answer is discarded.
    pub(crate) fn finish(self, image: Option<RenderedImage>) -> bool {
        let Some(shared) = self.bank.upgrade() else {
            return false;
        };
        let texture = image.map(|img| {
            crate::textures::rgba_to_texture(
                &self.ctx,
                "version preview",
                [img.width, img.height],
                &img.rgba,
            )
        });
        if let Ok(mut b) = shared.lock() {
            b.pending.retain(|key| *key != self.key);
            b.images.retain(|e| e.key != self.key);
            b.images.push_front(Entry {
                key: self.key,
                recipe: self.recipe,
                texture,
            });
            b.images.truncate(match self.limit {
                1600 => 2,
                320 => 192,
                _ => 48,
            });
        }
        self.ctx.request_repaint();
        true
    }
}

fn worker(bank: &Weak<Mutex<Bank>>) -> SyncSender<Job> {
    let (tx, rx) = sync_channel::<Job>(1);
    let bank = bank.clone();
    std::thread::spawn(move || serve(&bank, || rx.recv_timeout(Duration::from_secs(2))));
    tx
}

/// Whether an idle worker may exit. `request` sends under the same lock, so a
/// job accepted just as the wait timed out is seen here and still served.
fn retire(bank: &Weak<Mutex<Bank>>) -> bool {
    let Some(shared) = bank.upgrade() else {
        return true;
    };
    let Ok(mut b) = shared.lock() else {
        return true;
    };
    if !b.pending.is_empty() {
        return false;
    }
    b.jobs = None;
    true
}

fn serve(bank: &Weak<Mutex<Bank>>, mut next: impl FnMut() -> Result<Job, RecvTimeoutError>) {
    let mut source = Source::default();
    loop {
        let job = match next() {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) if !retire(bank) => continue,
            Err(_) => return,
        };
        // A panic must still finish the job, or its slot is never released.
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.render(&mut source)))
                .ok()
                .flatten();
        if !job.finish(result) {
            return;
        }
    }
}

/// Hand render jobs to the test instead of a worker, so it chooses when and in
/// which order they finish.
#[cfg(test)]
pub(crate) fn intercept(ctx: &Context, limit: usize) -> std::sync::mpsc::Receiver<Job> {
    let (tx, rx) = sync_channel(8);
    let bank = ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(bank_id(limit)).clone());
    bank.lock().unwrap().jobs = Some(tx);
    rx
}

fn bank_id(limit: usize) -> Id {
    if limit == VERSIONS {
        Id::new("versions thumbnails")
    } else {
        Id::new(("edited previews", limit))
    }
}

/// The saved edit of `asset`'s selected version. `None` while it renders,
/// `Some(None)` when it cannot be rendered.
pub(crate) fn edited(
    ui: &Ui,
    app: &RpeApp,
    asset: &Asset,
    size: Size,
    enqueue: bool,
) -> Option<Option<TextureHandle>> {
    version(
        ui,
        app,
        asset,
        asset.versions.active_version_id,
        &asset.develop,
        size,
        enqueue,
    )
}

/// Render a specific version with the requested framing.
pub(crate) fn version(
    ui: &Ui,
    app: &RpeApp,
    asset: &Asset,
    id: rpe_catalog::DevelopVersionId,
    recipe: &DevelopSettings,
    size: Size,
    enqueue: bool,
) -> Option<Option<TextureHandle>> {
    let catalog = app.session.catalog.path();
    let key = Id::new((
        catalog,
        &asset.path,
        asset.frame_index,
        id,
        // A reload re-reads files; rating or tagging a photo does not.
        app.assets.revision(asset.id).0,
    ));
    request(
        ui,
        key,
        catalog,
        &asset.path,
        recipe,
        asset.frame_index as usize,
        size as usize,
        enqueue,
    )
}

/// `None` while it renders, `Some(None)` when it cannot be rendered.
#[allow(clippy::too_many_arguments)]
fn request(
    ui: &Ui,
    key: Id,
    catalog: Option<&Path>,
    path: &Path,
    recipe: &DevelopSettings,
    frame: usize,
    limit: usize,
    enqueue: bool,
) -> Option<Option<TextureHandle>> {
    let bank = ui
        .ctx()
        .data_mut(|d| d.get_temp_mut_or_default::<Shared>(bank_id(limit)).clone());
    let mut b = bank.lock().ok()?;
    if let Some(index) = b
        .images
        .iter()
        .position(|e| e.key == key && *e.recipe == *recipe)
    {
        let entry = b.images.remove(index)?;
        b.images.push_front(entry.clone());
        return Some(entry.texture);
    }
    if !enqueue || !b.pending.is_empty() {
        return None;
    }
    let job = Job {
        bank: Arc::downgrade(&bank),
        catalog: catalog.map(Path::to_owned),
        ctx: ui.ctx().clone(),
        key,
        path: path.to_owned(),
        recipe: Arc::new(recipe.clone()),
        frame,
        limit: limit.min(Size::Compare as usize),
    };
    let weak = Arc::downgrade(&bank);
    let tx = b.jobs.get_or_insert_with(|| worker(&weak));
    match tx.try_send(job) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => return None,
        Err(TrySendError::Disconnected(job)) => {
            *tx = worker(&weak);
            tx.try_send(job).ok()?;
        }
    }
    b.pending.push(key);
    None
}

#[path = "ui_versions_thumb_row.rs"]
mod row;
pub(crate) use row::show;

#[cfg(test)]
#[path = "ui_versions_thumbs_tests.rs"]
mod tests;
