//! Scope queued Develop work and preserve the last accepted render.

use super::*;
use crate::denoise_queue::Owner;
use crate::denoise_recent::Source;
use std::sync::mpsc::TrySendError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DenoiseAction {
    Retry(Option<crate::denoise_job::Download>),
    Cancel,
}

pub(super) struct Pending {
    catalog: Option<PathBuf>,
    id: AssetId,
    version: DevelopVersionId,
    path: PathBuf,
    frame: u32,
    action: DenoiseAction,
}

impl Pending {
    #[cfg(test)]
    pub(super) fn for_request(req: &Request, action: DenoiseAction) -> Self {
        Self {
            catalog: req.catalog.clone(),
            id: req.id,
            version: req.version,
            path: req.path.clone(),
            frame: req.frame,
            action,
        }
    }
    fn matches(&self, key: &RequestKey) -> bool {
        self.catalog == key.catalog
            && self.id == key.id
            && self.version == key.version
            && self.path == key.path
            && self.frame == key.frame
    }
}

/// Capture the selection when the button is pressed. The last render can
/// belong to another version, or even another frame of the same file.
pub(crate) fn queue_denoise(app: &mut crate::RpeApp, action: DenoiseAction) {
    let Some(id) = app.develop.working_id else {
        return;
    };
    let Some(asset) = app.asset(id) else { return };
    let pending = Pending {
        catalog: app.session.catalog.path().map(Path::to_owned),
        id,
        version: app.develop.working_version.unwrap_or(-1),
        path: asset.path.clone(),
        frame: asset.frame_index,
        action,
    };
    // The preview channel coalesces slider gestures. An explicit denoise
    // request must survive even if another photo opens before the next frame.
    let preview = app.preview_state.preview();
    if let Some(queue) = background(preview) {
        let owner = Owner {
            id,
            version: pending.version,
            catalog: pending.catalog.clone(),
            path: pending.path.clone(),
            frame: pending.frame,
        };
        match action {
            DenoiseAction::Retry(download) => {
                queue.submit(
                    owner,
                    app.develop.working(),
                    denoise_gate(preview),
                    Some(download),
                );
            }
            DenoiseAction::Cancel => queue.cancel(&owner),
        }
    }
    app.preview_state.preview_mut().status.pending = Some(pending);
}

pub(super) fn submit(
    preview: &mut LivePreview,
    ctx: &Context,
    desired: RequestKey,
    motion: motion::Phase,
) {
    if preview
        .status
        .pending
        .as_ref()
        .is_some_and(|p| !p.matches(&desired))
    {
        preview.status.pending = None;
    }
    let action = preview.status.pending.as_ref().map(|p| p.action);
    if action.is_none()
        && !preview.status.dragging
        && (preview.requested.as_ref() == Some(&desired) || preview.shown_suffices(&desired))
    {
        ready::request(preview, ctx, desired);
        return;
    }
    let Some(worker) = &preview.worker else {
        ctx.request_repaint();
        return;
    };
    let reuse_base = preview.native.reuse(preview.requested.as_ref(), &desired);
    let generation = preview.generation.wrapping_add(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let ticket = background(preview).and_then(|queue| {
        let owner = Owner {
            id: desired.id,
            version: desired.version,
            catalog: desired.catalog.clone(),
            path: desired.path.clone(),
            frame: desired.frame,
        };
        queue.submit(owner, &desired.settings, denoise_gate(preview), None)
    });
    let req = Request {
        motion,
        ticket,
        window: desired.window,
        reuse_base,
        screen: preview.status.screen.clone(),
        catalog: desired.catalog.clone(),
        generation,
        id: desired.id,
        version: desired.version,
        path: desired.path.clone(),
        frame: desired.frame,
        settings: desired.settings.clone(),
        downsample: desired.downsample,
        sharpen_mask: desired.sharpen_mask,
        mask_overlay: desired.mask_overlay,
        cancel: cancel.clone(),
        action,
    };

    // Only an accepted replacement may cancel the previous render. A drag
    // can return to its exact recipe or zoom before the queue has space.
    match worker.tx.try_send(req) {
        Err(TrySendError::Full(_)) => {
            ctx.request_repaint();
            return;
        }
        Err(TrySendError::Disconnected(_)) => {
            worker_stopped(preview);
            ctx.request_repaint();
            return;
        }
        Ok(()) => {}
    }
    if let Some(old) = preview.cancel.replace(cancel) {
        old.store(true, Ordering::Relaxed);
    }
    if reuse_base.is_none() {
        preview.native.clear_refinement();
        preview.shown_mask_overlay = None;
    }
    preview.generation = generation;
    preview.status.dragging = motion == motion::Phase::Drag;
    preview.in_flight = true;
    preview.status.pending = None;
    preview.status.error = None;
    preview.status.denoise = if denoise_requested(&desired.settings) {
        DenoiseStatus::Pending
    } else {
        DenoiseStatus::Off
    };
    preview.requested = Some(desired);
}

/// Keep a button click through later edits to the same selection. A newer
/// button click takes precedence, and switching sources drops the command.
pub(super) fn newest(mut req: Request, rx: &Receiver<Request>) -> Request {
    while let Ok(mut newer) = rx.try_recv() {
        if newer.action.is_none()
            && newer.catalog == req.catalog
            && newer.id == req.id
            && newer.version == req.version
            && newer.path == req.path
            && newer.frame == req.frame
        {
            newer.action = req.action;
        }
        req = newer;
    }
    req
}

/// A panic took the worker. Release the render so the app can idle; the next
/// edit or photo starts a new worker.
pub(super) fn worker_stopped(preview: &mut LivePreview) {
    preview.status.dragging = false;
    preview.worker = None;
    preview.in_flight = false;
    preview.cancel = None;
    preview.native = Default::default();
    preview.status.error = Some("Couldn\u{2019}t render this photo.".into());
}

impl worker::Caches {
    // A completed plate belongs to the decoded sensor data. Pending jobs,
    // errors and download permissions belong to one version in one catalog.
    pub(super) fn select(&mut self, req: &Request) -> Result<(), String> {
        if self.catalog != req.catalog {
            self.ai.forget_recent();
        }
        self.ensure_decoded(req.id, &req.path, req.frame)?;
        if self.version != Some(req.version) || self.catalog != req.catalog {
            if self.ai.plate.is_none() {
                self.ai.reset();
            }
            self.version = Some(req.version);
            self.catalog.clone_from(&req.catalog);
        }
        Ok(())
    }

    fn source(&self) -> Option<Source> {
        let (id, path, _) = self.decoded.as_ref()?;
        Some(Source {
            id: *id,
            path: path.clone(),
            frame: self.frame,
            stamp: self.source_stamp?,
        })
    }

    /// Decode `id` if it isn't already cached; clears stale heads on a switch.
    pub(super) fn ensure_decoded(
        &mut self,
        id: AssetId,
        path: &Path,
        frame: u32,
    ) -> Result<(), String> {
        let stamp = std::fs::metadata(path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        if self.decoded.as_ref().map(|(i, p, _)| (*i, p.as_path())) != Some((id, path))
            || frame != self.frame
            || stamp != self.source_stamp
        {
            let previous = self.source();
            self.ai.leave(previous.as_ref());
            let decoded = match decode_editable(path, frame as usize) {
                Ok(decoded) => decoded,
                Err(e) => {
                    // The previous photo stays decoded, so it keeps its result.
                    self.ai.enter(previous.as_ref());
                    return Err(e.to_string());
                }
            };
            self.decoded = Some((id, path.to_path_buf(), Arc::new(decoded)));
            self.heads.clear();
            self.native = Default::default();
            self.source_stamp = stamp;
            self.frame = frame;
            let source = self.source();
            self.ai.enter(source.as_ref());
        }
        Ok(())
    }
}

/// One verified snapshot feeds proxy, full resolution and both overlays.
/// Re-check the store on the next edit, even with a cached RAW head.
pub(super) fn prepare(
    caches: &mut worker::Caches,
    req: &Request,
    tx: &Sender<Response>,
) -> Option<CpuRenderer> {
    let prepared = caches.select(req).and_then(|_| {
        rpe_catalog::dcp::renderer_for(
            req.catalog.as_deref(),
            &caches.decoded.as_ref().expect("decoded ensured").2,
            &req.path,
            &req.settings,
        )
        .map_err(|e| e.to_string())
    });
    match prepared {
        Ok(renderer) => Some(renderer),
        Err(e) => {
            let _ = tx.send(Response {
                generation: req.generation,
                short_white: None,
                result: Err(e),
                render_ms: 0.0,
                finished: true,
                denoise: DenoiseStatus::Off,
                status_only: false,
            });
            None
        }
    }
}

pub(super) fn sync_ticket(
    caches: &mut worker::Caches,
    ticket: &crate::denoise_queue::Ticket,
) -> bool {
    let (status, plate, model) = ticket.snapshot(caches.source_stamp);
    let changed = status != caches.ai.status;
    caches.ai.status = status;
    caches.ai.plate = plate;
    caches.ai.model_stamp = model;
    changed
}

// Standalone and comparison previews have no catalog queue.
pub(super) fn start_local(
    caches: &mut worker::Caches,
    req: &Request,
    renderer: &CpuRenderer,
    lens: bool,
    tx: &Sender<Response>,
    ctx: &Context,
) {
    if denoise_requested(&req.settings)
        && caches.ai.needs_head()
        && !req.cancel.load(Ordering::Relaxed)
    {
        let params = RenderParams::full();
        let raw = &caches.decoded.as_ref().expect("decoded").2;
        caches.heads.retain(|(id, ds, head)| {
            *ds != 1 || (*id == req.id && head.matches_demosaic(raw, &req.settings))
        });
        if !caches.heads.iter().any(|(_, ds, _)| *ds == 1) {
            if let Some(head) = renderer.ai_input(
                caches.decoded.as_ref().expect("decoded").2.as_ref(),
                &params,
                &req.settings,
                Some(req.cancel.as_ref()),
            ) {
                if caches.heads.len() >= 2 {
                    caches.heads.remove(0);
                }
                caches.heads.push((req.id, 1, head));
            }
        }
        if let Some((_, _, head)) = caches.heads.iter().find(|(_, ds, _)| *ds == 1) {
            caches.ai.begin(
                head,
                &caches.decoded.as_ref().expect("decoded").2.metadata,
                caches
                    .source_stamp
                    .map(|stamp| crate::denoise_reuse::Input {
                        catalog: req.catalog.clone(),
                        path: req.path.clone(),
                        frame: req.frame,
                        stamp,
                        lens,
                        detail: req.settings.ai_denoise.detailed_input(),
                    }),
            );
            let _ = tx.send(Response::status(req.generation, caches.ai.status.clone()));
            ctx.request_repaint();
        }
    }
}
