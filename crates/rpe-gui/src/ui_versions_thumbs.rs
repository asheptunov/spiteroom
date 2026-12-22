//! Small recipe-aware thumbnails. Limit work to visible rows and one queued
//! request behind the worker. Drop the decoded source after an idle interval.
use super::*;
use egui::{Context, Id, TextureHandle, Ui};
use rpe_core::{RenderParams, Renderer};
use std::{
    collections::VecDeque,
    sync::{
        mpsc::{sync_channel, SyncSender, TrySendError},
        Arc, Mutex,
    },
    time::Duration,
};

#[derive(Default)]
struct Bank {
    images: VecDeque<(Id, Option<TextureHandle>)>,
    pending: Vec<Id>,
    jobs: Option<SyncSender<Job>>,
}

type Shared = Arc<Mutex<Bank>>;

pub(super) fn invalidate(ctx: &Context) {
    // The worker holds a weak reference. Replacing the bank also prevents
    // late failures from repopulating the new cache after registration.
    ctx.data_mut(|d| {
        for limit in [144, 320, 1600] {
            d.remove::<Shared>(bank_id(limit));
        }
    });
}

struct Job {
    catalog: Option<PathBuf>,
    ctx: Context,
    key: Id,
    path: PathBuf,
    recipe: DevelopSettings,
    frame: usize,
    limit: usize,
}

fn worker(bank: std::sync::Weak<Mutex<Bank>>) -> SyncSender<Job> {
    let (tx, rx) = sync_channel::<Job>(1);
    std::thread::spawn(move || {
        let mut source = None;
        while let Ok(job) = rx.recv_timeout(Duration::from_secs(2)) {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if !matches!(&source,Some((p,f,_)) if p==&job.path && *f==job.frame) {
                    drop(source.take());
                    source = Some((
                        job.path.clone(),
                        job.frame,
                        rpe_core::decode_frame(&job.path, job.frame).ok(),
                    ));
                }
                let raw = source.as_ref()?.2.as_ref()?;
                let params = RenderParams::for_max_dim(raw, job.limit);
                let img = rpe_catalog::dcp::renderer_for(
                    job.catalog.as_deref(),
                    raw,
                    &job.path,
                    &job.recipe,
                )
                .ok()?
                .render(raw, &job.recipe, &params)
                .ok()?
                .image;
                Some(crate::textures::rgba_to_texture(
                    &job.ctx,
                    "version preview",
                    [img.width, img.height],
                    &img.rgba,
                ))
            }))
            .ok()
            .flatten();
            let Some(shared) = bank.upgrade() else { return };
            if let Ok(mut b) = shared.lock() {
                b.pending.retain(|key| *key != job.key);
                b.images.push_front((job.key, result));
                b.images.truncate(match job.limit {
                    1600 => 2,
                    320 => 192,
                    _ => 48,
                });
            }
            job.ctx.request_repaint();
        }
    });
    tx
}

fn bank_id(limit: usize) -> Id {
    if limit == 144 {
        Id::new("versions thumbnails")
    } else {
        Id::new(("edited previews", limit))
    }
}
pub(crate) fn edited(
    ui: &Ui,
    app: &RpeApp,
    asset: &Asset,
    large: bool,
) -> Option<Option<TextureHandle>> {
    let limit = if large { 1600 } else { 320 };
    let recipe = if app.develop.working_id == Some(asset.id) {
        app.develop.working()
    } else {
        &asset.develop
    };
    let catalog = app.session.catalog.path();
    let key = Id::new((
        catalog,
        &asset.path,
        asset.frame_index,
        asset.versions.active_version_id,
        app.assets.revision(asset.id),
    ));
    request(
        ui,
        key,
        catalog,
        &asset.path,
        recipe,
        asset.frame_index as usize,
        limit,
    )
    .map(|result| match result {
        Thumbnail::Ready(t) => Some(t),
        Thumbnail::Unavailable => None,
    })
}
enum Thumbnail {
    Ready(TextureHandle),
    Unavailable,
}

fn request(
    ui: &Ui,
    key: Id,
    catalog: Option<&Path>,
    path: &Path,
    recipe: &DevelopSettings,
    frame: usize,
    limit: usize,
) -> Option<Thumbnail> {
    let bank = ui
        .ctx()
        .data_mut(|d| d.get_temp_mut_or_default::<Shared>(bank_id(limit)).clone());
    let mut b = bank.lock().ok()?;
    if let Some(index) = b.images.iter().position(|(id, _)| *id == key) {
        let entry = b.images.remove(index)?;
        b.images.push_front(entry.clone());
        return Some(entry.1.map_or(Thumbnail::Unavailable, Thumbnail::Ready));
    }
    if !b.pending.is_empty() {
        return None;
    }
    let job = Job {
        catalog: catalog.map(Path::to_owned),
        ctx: ui.ctx().clone(),
        key,
        path: path.to_owned(),
        recipe: recipe.clone(),
        frame,
        limit,
    };
    let tx = b.jobs.get_or_insert_with(|| worker(Arc::downgrade(&bank)));
    match tx.try_send(job) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => return None,
        Err(TrySendError::Disconnected(job)) => {
            *tx = worker(Arc::downgrade(&bank));
            tx.try_send(job).ok()?;
        }
    }
    b.pending.push(key);
    None
}

pub(super) fn show(ui: &mut Ui, app: &RpeApp, index: usize, snapshot: bool) -> egui::Response {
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
            if Some(v.id) == app.develop.working_version {
                app.develop.working()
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
    let key = Id::new((
        epoch,
        match recipe.profile {
            Profile::Dcp(id) => Some((
                id,
                recipe.dcp_camera_tone,
                recipe.dcp_highlights,
                recipe.dcp_camera_boundary,
                recipe.dcp_preserve_hue,
            )),
            _ => None,
        },
        app.session.catalog.path(),
        &asset.path,
        snapshot,
        salt,
        revision,
    ));
    let thumb = request(
        ui,
        key,
        app.session.catalog.path(),
        &asset.path,
        recipe,
        asset.frame_index as usize,
        144,
    );
    let unavailable = matches!(thumb, Some(Thumbnail::Unavailable));
    // Keep the full hit area but fit both outlines to the visible image.
    let rect = if let Some(Thumbnail::Ready(tex)) = thumb {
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

    #[test]
    fn dcp_recovery_discards_failed_thumbnails_and_detaches_pending_jobs() {
        let ctx = Context::default();
        let key = Id::new("versions thumbnails");
        let bank = Shared::default();
        bank.lock().unwrap().images.push_back((Id::new(1), None));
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
