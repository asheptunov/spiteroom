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
    let catalog = app.session.catalog.path();
    let key = Id::new((
        catalog,
        &asset.path,
        asset.frame_index,
        asset.versions.active_version_id,
        // A reload re-reads files; rating or tagging a photo does not.
        app.assets.revision(asset.id).0,
    ));
    request(
        ui,
        key,
        catalog,
        &asset.path,
        &asset.develop,
        asset.frame_index as usize,
        size as usize,
        enqueue,
    )
}

/// An explicitly named version with the comparison's framing.
pub(crate) fn version(
    ui: &Ui,
    app: &RpeApp,
    asset: &Asset,
    id: rpe_catalog::DevelopVersionId,
    recipe: &DevelopSettings,
) -> Option<Option<TextureHandle>> {
    let catalog = app.session.catalog.path();
    let key = Id::new((
        catalog,
        &asset.path,
        asset.frame_index,
        id,
        app.assets.revision(asset.id).0,
    ));
    request(
        ui,
        key,
        catalog,
        &asset.path,
        recipe,
        asset.frame_index as usize,
        Size::Compare as usize,
        true,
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

pub(crate) fn show(ui: &mut Ui, app: &RpeApp, index: usize, snapshot: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(58., 42.), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let Some(asset) = app.develop.working_id.and_then(|id| app.asset(id)) else {
        return response;
    };
    let (salt, recipe, label) = if snapshot {
        let s = &app.develop.develop_snapshots[index];
        (Id::new((s.id, &s.created_at)), &s.develop, &s.name)
    } else {
        let v = &app.develop.develop_versions[index];
        (
            Id::new(v.id),
            // The list is not refreshed by edits to the selected version.
            if Some(v.id) == app.develop.working_version {
                &asset.develop
            } else {
                &v.develop
            },
            &v.name,
        )
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Preview {label}"))
    });
    let revision = Id::new((
        app.develop.working_id,
        app.develop.working_version,
        app.develop.develop_history.first().map(|h| h.id),
    ));
    // Returning to a previous version after a different version was edited
    // must refresh the now-inactive version's thumbnail too.
    let epoch = ui.ctx().data_mut(|d| {
        let cursor =
            d.get_temp_mut_or_insert_with(Id::new("versions revision"), || (revision, 0_u64));
        if cursor.0 != revision {
            *cursor = (revision, cursor.1.wrapping_add(1));
        }
        cursor.1
    });
    let catalog = app.session.catalog.path();
    let frame = asset.frame_index as usize;
    let key = Id::new((
        epoch,
        match recipe.profile {
            Profile::Dcp(id) => Some((
                id,
                (recipe.dcp_camera_tone, recipe.v2_minor),
                recipe.dcp_highlights,
                recipe.dcp_camera_boundary,
                recipe.dcp_preserve_hue,
            )),
            _ => None,
        },
        catalog,
        &asset.path,
        snapshot,
        salt,
        revision,
    ));
    let thumb = request(ui, key, catalog, &asset.path, recipe, frame, VERSIONS, true);
    let unavailable = matches!(thumb, Some(None));
    // Keep the full hit area but fit both outlines to the visible image.
    let rect = if let Some(Some(tex)) = thumb {
        let size = tex.size_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let fit = egui::Rect::from_center_size(rect.center(), size * scale);
        egui::Image::new(SizedTexture::new(tex.id(), fit.size()))
            .corner_radius(4)
            .paint_at(ui, fit);
        fit
    } else {
        ui.painter()
            .rect_filled(rect, 5, egui::Color32::from_black_alpha(65));
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if unavailable { "!" } else { "…" },
            egui::FontId::proportional(14.),
            ui.visuals().weak_text_color(),
        );
        rect
    };
    let glow = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
        if crate::v2::motion(ui.ctx()) {
            0.12
        } else {
            0.
        },
    );
    ui.painter().rect_stroke(
        rect.expand(1.),
        5,
        (1.5, ui.visuals().strong_text_color().gamma_multiply(glow)),
        egui::StrokeKind::Inside,
    );
    let response =
        egui::Response { rect, ..response }.on_hover_cursor(egui::CursorIcon::PointingHand);
    if unavailable {
        response
            .on_hover_text("Preview unavailable. Open this version to check the photo and profile.")
    } else {
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    fn job(bank: &Shared, n: u64) -> Job {
        Job {
            bank: Arc::downgrade(bank),
            catalog: None,
            ctx: Context::default(),
            key: Id::new(n),
            path: "missing.arw".into(),
            recipe: Default::default(),
            frame: 0,
            limit: 320,
        }
    }

    #[test]
    fn an_idle_timeout_cannot_strand_a_job_sent_at_the_same_moment() {
        let bank = Shared::default();
        let mut step = 0;
        serve(&Arc::downgrade(&bank), || {
            step += 1;
            match step {
                1 => {
                    bank.lock().unwrap().pending.push(Id::new(1_u64));
                    Err(RecvTimeoutError::Timeout)
                }
                2 => Ok(job(&bank, 1)),
                _ => Err(RecvTimeoutError::Timeout),
            }
        });
        let bank = bank.lock().unwrap();
        assert!(bank.pending.is_empty(), "the slot was released");
        assert_eq!(bank.images.len(), 1);
    }

    #[test]
    fn failing_previews_release_their_slot_and_stay_bounded() {
        let bank = Shared::default();
        let mut next = 0;
        serve(&Arc::downgrade(&bank), || {
            next += 1;
            if next > 300 {
                return Err(RecvTimeoutError::Disconnected);
            }
            bank.lock().unwrap().pending.push(Id::new(next));
            Ok(job(&bank, next))
        });
        let bank = bank.lock().unwrap();
        assert!(bank.pending.is_empty());
        assert_eq!(bank.images.len(), 192);
    }

    #[test]
    fn dcp_recovery_discards_failed_thumbnails_and_detaches_pending_jobs() {
        let ctx = Context::default();
        let key = Id::new("versions thumbnails");
        let bank = Shared::default();
        bank.lock().unwrap().images.push_back(Entry {
            key: Id::new(1),
            recipe: Default::default(),
            texture: None,
        });
        let worker = Arc::downgrade(&bank);
        ctx.data_mut(|d| d.insert_temp(key, bank));
        assert!(worker.upgrade().is_some());
        crate::ui_versions::invalidate_thumbnails(&ctx);
        assert!(worker.upgrade().is_none());
        assert!(ctx.data(|d| d.get_temp::<Shared>(key)).is_none());
    }

    #[test]
    fn versions_and_snapshots_have_labelled_previews_and_actions() {
        let (mut app, _) = crate::smoke_helpers::app_in_develop();
        app.set_develop_tool_mode(DevelopToolMode::Versions);
        let primary = app.develop.develop_versions[0].name.clone();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(Id::new("gallery"), true));
                app.versions_controls(ui);
            },
            app,
        );
        // Thumbnail work can keep requesting frames while these controls are usable.
        h.set_size(egui::vec2(345., 800.));
        h.run_steps(8);
        h.get_by_label(&format!("Preview {primary}"));
        h.ctx
            .data_mut(|d| d.insert_temp(Id::new("new version"), true));
        h.run_steps(8);
        assert_eq!(h.state().develop.develop_versions.len(), 2);
        h.get_by_label("Snapshots").click();
        h.run_steps(8);
        h.state_mut().snapshot_name_input = "Sunlight".into();
        h.get_by_label("Create snapshot").click();
        h.run_steps(8);
        for label in [
            "Preview Sunlight",
            "Sunlight",
            "Delete  (Sunlight)",
            "Restore  (Sunlight)",
        ] {
            h.get_by_label(label);
        }
        h.get_by_label("Delete  (Sunlight)").click();
        h.run_steps(8);
        assert!(h.state().develop.develop_snapshots.is_empty());
    }
}
