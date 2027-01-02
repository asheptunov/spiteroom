use std::path::PathBuf;

use eframe::egui;

use crate::{
    log,
    render::{ExportTask, Preview, RenderWorker},
};

#[path = "app_brush.rs"]
mod app_brush;
#[path = "app_crop.rs"]
mod app_crop;
#[path = "bench.rs"]
mod bench;
#[path = "bench_subject.rs"]
mod bench_subject;
#[path = "canvas_input.rs"]
mod canvas_input;
#[path = "crop_edit.rs"]
mod crop_edit;
#[path = "crop_ui.rs"]
mod crop_ui;
#[path = "app_export.rs"]
mod export;
#[path = "app_pending_edit.rs"]
mod pending_edit;
use crop_edit::CropEdit;
#[path = "develop_navigation.rs"]
mod develop_navigation;
use develop_navigation::{Command as DevelopCommand, Navigation};
#[path = "library_cull.rs"]
mod cull;
#[path = "keyboard.rs"]
mod keyboard;
#[path = "photo.rs"]
mod photo;
#[path = "photo_info.rs"]
mod photo_info;
#[path = "photo_texture.rs"]
mod photo_texture;
#[path = "photo_tiles.rs"]
mod photo_tiles;
#[path = "proof.rs"]
mod proof;
#[path = "scopes.rs"]
mod scopes;
#[path = "tablet.rs"]
mod tablet;
#[path = "viewport.rs"]
mod viewport;

use bench::{Benchmark, Command};
use photo::Photo;
use tablet::{ActiveControl, HeaderAction, Lens, TabletLayout};
#[path = "edit_clipboard.rs"]
mod edit_clipboard;
#[path = "edit_history.rs"]
mod edit_history;
#[path = "masking.rs"]
mod masking;
#[path = "process_ui.rs"]
mod process_ui;
#[path = "versions_ui.rs"]
mod versions_ui;
use edit_history::EditHistory;
use viewport::Zoom;

pub struct PreviewApp {
    worker: Option<RenderWorker>,
    export: Option<ExportTask>,
    export_options: bool,
    export_quality: u8,
    export_error: Option<String>,
    request: Option<spiteroom_ios_bridge::Request>,
    path: PathBuf,
    source: Option<crate::catalog_session::CatalogPhoto>,
    info: photo_info::InfoDialog,
    go_back: bool,
    can_go_back: bool,
    back_to_compare: bool,
    navigation: Option<Navigation>,
    keyboard_command: Vec<DevelopCommand>,
    navigation_steps: Vec<develop_navigation::Direction>,
    canvas_id: Option<egui::Id>,
    canvas_surface: Option<(egui::Rect, egui::LayerId)>,
    trackpad: Vec<crate::gestures::TrackpadGesture>,
    photo: Photo,
    scopes: scopes::Scopes,
    proof: proof::Proof,
    filename: String,
    edits: EditHistory,
    lens: Lens,
    masking: masking::Masking,
    before: bool,
    as_shot: (f32, f32),
    fine_detail_supported: bool,
    latest_id: u64,
    require_latest: bool,
    shown: Option<Shown>,
    error: Option<String>,
    panel: PanelMode,
    active_control: Option<ActiveControl>,
    versions: versions_ui::VersionsUi,
    process: process_ui::ProcessUi,
    crop_edit: Option<CropEdit>,
    mask_entry: Option<rpe_core::DevelopSettings>,
    leave: Option<pending_edit::Leave>,
    leave_choice: Option<bool>,
    ready_leave: Option<pending_edit::Leave>,
    benchmark: Option<Benchmark>,
    subject_benchmark: Option<bench_subject::SubjectBenchmark>,
}

#[derive(Clone, Copy)]
struct Shown {
    id: u64,
    interactive: bool,
    screen_proof: bool,
    oriented_size: (usize, usize),
    crop: Option<rpe_core::Crop>,
    orientation: Option<rpe_core::Orientation>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelMode {
    Closed,
    Adjust,
    Masking,
    Crop,
    SoftProof,
}

impl PanelMode {
    fn toggle(self, target: Self) -> Self {
        if self == target {
            Self::Closed
        } else {
            target
        }
    }
}

impl PreviewApp {
    pub fn new(path: PathBuf, context: &eframe::CreationContext<'_>) -> Self {
        let ctx = &context.egui_ctx;
        tablet::style(ctx);
        if let Some(render_state) = &context.wgpu_render_state {
            let info = render_state.adapter.get_info();
            log(&format!(
                "[ios-prototype] graphics backend={:?} adapter={}",
                info.backend, info.name
            ));
        }

        Self::from_path(path)
    }

    fn from_path(path: PathBuf) -> Self {
        let filename = path.file_name().map_or_else(
            || "Photo".into(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self {
            worker: None,
            export: None,
            export_options: false,
            export_quality: rpe_core::export::DEFAULT_JPEG_QUALITY,
            export_error: None,
            request: None,
            path,
            source: None,
            info: Default::default(),
            go_back: false,
            can_go_back: false,
            back_to_compare: false,
            navigation: None,
            keyboard_command: Vec::new(),
            navigation_steps: Vec::new(),
            canvas_id: None,
            canvas_surface: None,
            trackpad: Vec::new(),
            photo: Photo::default(),
            scopes: Default::default(),
            proof: Default::default(),
            filename,
            edits: EditHistory::default(),
            lens: Lens::default(),
            masking: Default::default(),
            before: false,
            as_shot: (5500.0, 0.0),
            fine_detail_supported: false,
            latest_id: 0,
            require_latest: false,
            shown: None,
            error: None,
            panel: PanelMode::Adjust,
            active_control: None,
            versions: Default::default(),
            process: Default::default(),
            crop_edit: None,
            mask_entry: None,
            leave: None,
            leave_choice: None,
            ready_leave: None,
            benchmark: Benchmark::from_arguments(),
            subject_benchmark: bench_subject::SubjectBenchmark::new(),
        }
    }

    fn from_source(source: crate::catalog_session::CatalogPhoto, edits: EditHistory) -> Self {
        let mut app = Self::from_path(PathBuf::new());
        app.filename = source.display_name();
        app.source = Some(source);
        app.can_go_back = true;
        app.edits = edits;
        app.benchmark = None;
        app
    }

    fn submit(&mut self, exact: bool) {
        let settings = self.render_settings();
        let Some(worker) = &self.worker else { return };
        self.photo.clear_detail(worker);
        self.require_latest = exact;
        let mask = (self.panel == PanelMode::Masking)
            .then(|| self.masking.pixel_overlay_request(&settings))
            .flatten();
        self.latest_id =
            worker.submit_fit_with_proof(settings, !exact, mask, self.proof.choice.transform());
    }

    fn change_proof(&mut self) {
        // Let lifecycle cleanup publish and commit any pending edit before
        // retiring its interrupted worker. The next worker uses this choice.
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.cancelled())
        {
            return;
        }
        self.benchmark = None;
        self.shown = None;
        self.photo.clear_fit();
        self.scopes.clear();
        self.error = None;
        if self.worker.as_ref().is_some_and(RenderWorker::finished) {
            self.worker = None;
            self.request = None;
        }
        self.submit(true);
        self.proof.min_id = self.latest_id;
    }

    fn admit_proof_picker(&mut self) -> bool {
        if self.panel != PanelMode::SoftProof || self.modal_open() || self.masking.has_draft() {
            return false;
        }
        let saved = self.edits.commit();
        // The native picker can resign the scene before another UI frame.
        // Publish the exact saved or failed intent to the recovery mailbox.
        self.publish_edit();
        if !saved || self.modal_open() {
            return false;
        }
        self.active_control = None;
        true
    }

    fn modal_open(&self) -> bool {
        self.export_modal_open()
            || self.versions.is_open()
            || self.edits.save_failed()
            || self.leave.is_some()
            || self.ready_leave.is_some()
            || crate::pending_journal::clearing()
            || self.process.is_open()
            || self.info.is_open()
    }

    fn toggle_panel(&mut self, target: PanelMode) {
        if self.masking.has_draft() || !self.edits.commit() {
            return;
        }
        let next = self.panel.toggle(target);
        let finished = if self.panel == PanelMode::Masking {
            self.masking.cancel(self.worker.as_ref());
            self.masking.finish(&mut self.edits)
        } else {
            self.active_control.take().is_some()
        };
        let leave_before = next == PanelMode::Masking && self.before;
        if next == PanelMode::Masking {
            self.subject_benchmark = None;
            self.benchmark = None;
            self.before = false;
        }
        self.panel = next;
        if finished || leave_before {
            self.edits.commit();
            self.submit(true);
        } else if next == PanelMode::Masking
            && self
                .masking
                .pixel_overlay_request(self.edits.working())
                .is_some()
        {
            self.submit(true);
        }
        self.mask_entry = (next == PanelMode::Masking).then(|| self.edits.working().clone());
    }

    fn render_settings(&self) -> rpe_core::DevelopSettings {
        if self.crop_edit.is_some() {
            CropEdit::preview(self.edits.working())
        } else if self.before {
            self.edits.before().clone()
        } else {
            self.edits.working().clone()
        }
    }

    fn settled_edit(&self) -> Option<u64> {
        self.shown
            .filter(|shown| !shown.interactive && shown.id == self.latest_id)
            .map(|shown| shown.id)
    }

    fn accept(&mut self, ctx: &egui::Context, mut preview: Preview) {
        if preview.id < self.proof.min_id || (self.require_latest && preview.id != self.latest_id) {
            return;
        }
        if self.shown.is_some_and(|shown| {
            preview.id < shown.id
                || (preview.id == shown.id && (!shown.interactive || preview.interactive))
        }) {
            return;
        }
        self.require_latest = false;
        self.as_shot = preview.as_shot;
        self.fine_detail_supported = preview.fine_detail_supported;
        self.photo.set_fit(ctx, &preview);
        self.scopes.accept(
            [preview.width, preview.height],
            std::mem::take(&mut preview.rgba),
        );
        self.masking
            .accept_pixel_overlay(ctx, preview.id, preview.mask_coverage.take());
        self.shown = Some(Shown {
            id: preview.id,
            interactive: preview.interactive,
            screen_proof: preview.screen_rgba.is_some(),
            oriented_size: preview.oriented_size,
            crop: preview.crop,
            orientation: preview.orientation,
        });
        self.error = None;

        let through_texture_ms = preview.timing.issued_at.elapsed().as_secs_f64() * 1000.0;
        let peak = preview
            .timing
            .peak_mib
            .into_iter()
            .chain(crate::render::peak_footprint_mib())
            .reduce(f64::max);
        let sampled_peak = memory_label(peak);
        if let Some(cold) = preview.timing.cold_ms {
            let dimensions = format!("{} × {}", preview.width, preview.height);
            log(&format!(
                "[ios-prototype] cold {dimensions} decode_and_render_ms={cold:.2} through_texture_ms={through_texture_ms:.2} sampled_peak={sampled_peak}"
            ));
        } else if let Some(slider) = preview.timing.slider_ms {
            let source = if let Some(benchmark) = &mut self.benchmark {
                benchmark.record(through_texture_ms, preview.interactive);
                "auto"
            } else {
                "touch"
            };
            let quality = if preview.interactive {
                "interactive"
            } else {
                "settled"
            };
            log(&format!(
                "[ios-prototype] slider source={source} quality={quality} id={} ev={:+.2} contrast={:+.0} render_ms={slider:.2} through_texture_ms={through_texture_ms:.2} sampled_peak={sampled_peak}",
                preview.id, preview.exposure, preview.contrast
            ));
        }
    }

    fn advance_benchmark(&mut self, ctx: &egui::Context, canvas: egui::Rect) {
        let settled = self.settled_edit().is_some();
        let Some(benchmark) = &mut self.benchmark else {
            return;
        };
        match benchmark.step(ctx, settled) {
            Some(Command::Edit { edits, exact }) => {
                self.edits.working_mut().exposure = edits.exposure;
                self.edits.working_mut().contrast = edits.contrast;
                if exact {
                    self.edits.commit();
                }
                self.submit(exact);
            }
            Some(Command::Zoom(zoom)) => self.photo.select_zoom(zoom),
            Some(Command::Pan(delta)) => self.photo.pan(canvas, ctx, delta),
            Some(Command::Reset) => {
                self.photo.select_zoom(Zoom::Fit);
                self.edits.reset();
                self.submit(true);
            }
            Some(Command::Complete) => self.benchmark = None,
            None => {}
        }
    }
}

impl PreviewApp {
    fn handle_input(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        map: &keyboard::Bindings,
    ) {
        if self.modal_open() {
            self.keyboard_command.clear();
            self.trackpad = crate::gestures::route_trackpad(ctx, raw, None);
            return;
        }
        if self.crop_keyboard(ctx, raw, map) {
            self.keyboard_command.clear();
        } else {
            self.keyboard_command = develop_navigation::keyboard(
                ctx,
                self.canvas_id,
                raw,
                self.panel == PanelMode::Masking && self.masking.brush_active(),
                self.crop_edit.is_some(),
                map,
            );
        }
        self.trackpad = crate::gestures::route_trackpad(ctx, raw, self.canvas_surface);
        self.publish_edit();
    }
}

impl eframe::App for PreviewApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.handle_input(ctx, raw, &keyboard::Bindings::default());
    }

    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_export();
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.cancelled())
        {
            if let Some(crop) = &mut self.crop_edit {
                crop.finish_drag(&mut self.edits);
                crop.finish_angle(&mut self.edits);
            }
            self.edits.commit();
            self.active_control = None;
            if self.export.take().is_some() {
                self.export_error = Some("Export interrupted. Try again.".into());
            }
            self.export_options = false;
            let viewport = std::mem::take(&mut self.photo.viewport);
            self.photo = Photo::default();
            self.photo.viewport = viewport;
            self.shown = None;
            self.scopes.clear();
            self.latest_id = 0;
            self.proof.min_id = 0;
            self.require_latest = false;
            self.error = None;
            self.subject_benchmark = None;
            if self.leave.is_some() {
                self.masking.cancel_selection(self.worker.as_ref());
            } else {
                self.masking.cancel(self.worker.as_ref());
                self.masking.finish(&mut self.edits);
            }
            self.publish_edit();
            // The old decode may still be inside an uninterruptible library call.
            // Retain its handle until it exits, without waiting on the UI thread.
            if self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.finished())
            {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            self.worker = None;
            self.request = None;
        }
        // A proof completion is a display request. Defer it through edit
        // recovery, save failures and resolved navigation until the editor
        // owns a usable photo again.
        if !self.modal_open() && self.proof.poll(ctx) {
            self.change_proof();
        }
        if self.worker.is_none() {
            let Some(request) = crate::lifecycle::request() else {
                return;
            };
            let settings = self.render_settings();
            self.latest_id = 0;
            self.proof.min_id = 0;
            self.require_latest = false;
            let worker = || {
                RenderWorker::spawn_scoped_with_proof(
                    self.path.clone(),
                    ctx.clone(),
                    request.clone(),
                    settings.clone(),
                    self.proof.choice.transform(),
                )
            };
            #[cfg(target_os = "ios")]
            let worker = self.source.as_ref().map_or_else(worker, |source| {
                RenderWorker::spawn_file(
                    source.clone(),
                    ctx.clone(),
                    request.clone(),
                    settings.clone(),
                    self.proof.choice.transform(),
                )
            });
            #[cfg(not(target_os = "ios"))]
            let worker = worker();
            self.worker = Some(worker);
            self.request = Some(request);
            // A replacement worker's cold preview has no selected coverage.
            // Re-request it when returning from a suspended masking session.
            if self.panel == PanelMode::Masking
                && self
                    .masking
                    .pixel_overlay_request(self.edits.working())
                    .is_some()
            {
                self.submit(true);
            }
        }
        while let Some(result) = self.worker.as_ref().and_then(RenderWorker::try_recv) {
            match result {
                Ok(preview) => self.accept(ctx, preview),
                Err(error) => {
                    log(&format!("[ios-prototype] render failed: {error}"));
                    self.error = Some(error);
                    self.photo = Photo::default();
                    self.shown = None;
                    self.benchmark = None;
                }
            }
        }
        if let Some(benchmark) = &mut self.subject_benchmark {
            if let Some(worker) = &self.worker {
                if self.shown.is_some() {
                    benchmark.step(worker);
                }
            }
        }
        if self.subject_benchmark.is_none() {
            if let Some(result) = self
                .worker
                .as_ref()
                .and_then(RenderWorker::try_recv_selection)
            {
                if !self.edits.save_failed()
                    && !self.modal_open()
                    && self.masking.accept(result, &mut self.edits)
                {
                    self.before = false;
                    self.submit(true);
                } else if self.modal_open() {
                    self.masking.cancel_selection(self.worker.as_ref());
                    if self.edits.save_failed() {
                        self.submit(true);
                    }
                }
                self.publish_edit();
            }
        }
        // Keep a queued group of uploads from taking over an input frame.
        for _ in 0..4 {
            let Some(detail) = self.worker.as_ref().and_then(RenderWorker::try_recv_detail) else {
                return;
            };
            if self.photo.accept_tile(ctx, &detail, self.latest_id) {
                if let Some(benchmark) = &mut self.benchmark {
                    let through_texture_ms = detail.issued_at.elapsed().as_secs_f64() * 1000.0;
                    benchmark.record_tile(&detail, through_texture_ms);
                }
            }
        }
        ctx.request_repaint();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::Frame::central_panel(ui.style())
            .inner_margin(0)
            .show(ui, |ui| {
                if self.modal_open() {
                    if self.leave.is_none() && self.ready_leave.is_none() {
                        self.masking.cancel_brush();
                        self.masking.cancel_shape();
                    }
                    ui.disable();
                }
                let content = ui.ctx().content_rect();
                ui.set_min_size(content.size());
                let mut layout = TabletLayout::new(
                    content,
                    self.panel != PanelMode::Closed,
                    self.crop_edit.is_none()
                        && self
                            .navigation
                            .is_some_and(|navigation| navigation.previous || navigation.next),
                );

                self.canvas_id = Some(ui.id().with("photo"));
                let trackpad = std::mem::take(&mut self.trackpad);
                self.photo.navigation = None;
                let scopes_enabled = self.crop_edit.is_none()
                    && self.panel != PanelMode::Masking
                    && self.photo.source.is_some();
                if scopes_enabled && self.scopes.needs_more_canvas(layout.canvas) {
                    if self.active_control.take().is_some() {
                        self.edits.commit();
                        self.submit(true);
                    }
                    layout = self.scopes.fit_layout(content, layout);
                }
                let dock = scopes_enabled.then(|| {
                    let (canvas, dock) = self.scopes.layout(layout.canvas);
                    layout.canvas = canvas;
                    dock
                });
                self.canvas_surface = Some((layout.canvas, ui.layer_id()));
                if !self.modal_open() {
                    self.advance_benchmark(ui.ctx(), layout.canvas);
                }
                let settled_edit = if self.modal_open() {
                    None
                } else {
                    self.settled_edit()
                };
                let brushing = self.panel == PanelMode::Masking
                    && (self.masking.brush_active() || self.masking.shape_active())
                    && !self.modal_open();
                let mask_geometry_ready = self.shown.is_some_and(|shown| {
                    shown.crop == self.edits.working().crop
                        && shown.orientation == self.edits.working().orientation
                });
                let brush_ready = brushing && mask_geometry_ready && self.error.is_none();
                let overlay = if self.panel == PanelMode::Masking
                    && !self.before
                    && !brushing
                    && mask_geometry_ready
                {
                    self.photo.source.and_then(|source| {
                        self.masking.texture(
                            ui.ctx(),
                            self.edits.working(),
                            source,
                            self.shown?.oriented_size,
                            self.shown?.id,
                            self.latest_id,
                        )
                    })
                } else {
                    None
                };
                let cropping = self.crop_edit.is_some();
                let crop_ready = cropping && settled_edit.is_some() && self.error.is_none();
                self.photo.crop_preview = crop_ready;
                let clipping = self.scopes.overlay(ui.ctx(), scopes_enabled);
                if let Some(detail) = self.worker.as_ref().and_then(|worker| {
                    self.photo.show(
                        ui,
                        layout.canvas,
                        worker,
                        if cropping { None } else { settled_edit },
                        overlay.or(clipping),
                        trackpad,
                        cropping || brushing,
                    )
                }) {
                    if let Some(benchmark) = &mut self.benchmark {
                        benchmark.record_view(detail.coverage, ui.ctx());
                    }
                    tablet::detail_status(ui, layout.canvas, detail.state);
                }
                if self.modal_open() {
                    self.photo.take_tool_events();
                } else if cropping {
                    self.crop_overlay(ui, layout.canvas, crop_ready);
                } else {
                    self.brush_overlay(ui, layout.canvas, brush_ready);
                }
                if self.edits.save_failed() {
                    self.edits.freeze_failed();
                    ui.disable();
                }
                if self.before {
                    tablet::before_status(ui, layout.canvas, self.edits.before_name());
                }
                if self.panel == PanelMode::Masking && mask_geometry_ready && self.error.is_none() {
                    if let Some(status) = self.shown.and_then(|shown| {
                        self.masking
                            .overlay_status(self.edits.working(), shown.id, self.latest_id)
                    }) {
                        tablet::canvas_status(ui, layout.canvas, status);
                    }
                }
                if self.shown.is_some_and(|shown| shown.screen_proof) {
                    let mut badge_area = layout.canvas;
                    if self.before || self.panel == PanelMode::Masking {
                        badge_area.min.y += 38.0;
                    }
                    tablet::canvas_status(ui, badge_area, "Soft proof");
                } else if self.shown.is_none()
                    && self.photo.source.is_some()
                    && self.error.is_none()
                {
                    tablet::canvas_status(ui, layout.canvas, "Preparing preview…");
                }
                if self.photo.source.is_none()
                    || self.error.is_some()
                    || (self.edits.error().is_some() && !self.edits.save_failed())
                {
                    tablet::empty_canvas(
                        ui,
                        layout.canvas,
                        self.error.as_deref().or(self.edits.error()),
                    );
                }
                if let Some(dock) = dock {
                    self.scopes.show(ui, dock);
                }
                let scale = self.photo.scale(layout.canvas, ui.ctx());
                if let Some(action) = layout.header(
                    ui,
                    &self.filename,
                    self.photo.source,
                    self.photo.viewport.zoom,
                    scale,
                    self.can_go_back,
                    self.back_to_compare,
                    self.panel == PanelMode::Masking,
                    self.panel == PanelMode::SoftProof,
                    !cropping && !self.before && self.settled_edit().is_some(),
                    cropping,
                    self.info.available(),
                    self.masking.has_draft(),
                ) {
                    match action {
                        HeaderAction::Export => {
                            if !self.masking.has_draft() && self.edits.commit() {
                                self.active_control = None;
                                self.masking.cancel_selection(self.worker.as_ref());
                                self.export_options = true;
                            }
                        }
                        HeaderAction::Back => {
                            self.go_back = true;
                        }
                        HeaderAction::ToggleCrop => {
                            if cropping {
                                self.finish_crop(false);
                            } else {
                                self.enter_crop();
                            }
                        }
                        HeaderAction::Fit => self.photo.select_zoom(Zoom::Fit),
                        HeaderAction::Actual => self.photo.select_zoom(Zoom::Actual),
                        HeaderAction::ToggleAdjustments
                            if self.panel == PanelMode::Adjust
                                && layout.panel.is_none()
                                && self.scopes.open =>
                        {
                            self.scopes.open = false;
                        }
                        HeaderAction::ToggleAdjustments => self.toggle_panel(PanelMode::Adjust),
                        HeaderAction::ToggleMasking => {
                            if !cropping {
                                self.toggle_panel(PanelMode::Masking);
                            }
                        }
                        HeaderAction::Info => {
                            if !self.masking.has_draft() && self.edits.commit() {
                                self.active_control = None;
                                self.masking.cancel_selection(self.worker.as_ref());
                                self.info.open();
                            }
                        }
                        HeaderAction::ToggleSoftProof
                            if self.panel == PanelMode::SoftProof
                                && layout.panel.is_none()
                                && self.scopes.open =>
                        {
                            self.scopes.open = false;
                        }
                        HeaderAction::ToggleSoftProof => {
                            if !cropping {
                                if layout.panel.is_none() && self.scopes.open {
                                    self.scopes.open = false;
                                }
                                self.toggle_panel(PanelMode::SoftProof);
                            }
                        }
                        HeaderAction::Versions => {
                            if cropping {
                                self.finish_crop(false);
                            }
                            if self.panel == PanelMode::Masking {
                                self.toggle_panel(PanelMode::Masking);
                            }
                            self.active_control = None;
                            if self.edits.commit() {
                                self.versions.open(&self.edits);
                            }
                        }
                    }
                    ui.ctx().request_repaint();
                }
                if let Some(navigation) = self.navigation.filter(|_| !cropping) {
                    if let Some(direction) = layout.navigation(ui, navigation) {
                        self.photo.navigation = Some(direction);
                    }
                }
                if let Some(panel) = layout
                    .panel
                    .filter(|_| self.panel != PanelMode::Closed && !self.modal_open())
                {
                    if self.crop_edit.is_some() {
                        self.crop_panel(ui, panel, crop_ready);
                    } else if self.panel == PanelMode::SoftProof {
                        let controls = panel.show_proof(ui, &mut self.proof);
                        if controls.changed {
                            self.change_proof();
                        }
                        if controls.choose && self.admit_proof_picker() {
                            #[cfg(target_os = "ios")]
                            self.proof.pick_profile();
                        }
                    } else if self.panel == PanelMode::Masking {
                        let was_active = self.masking.dragging();
                        let prior_overlay =
                            self.masking.pixel_overlay_request(self.edits.working());
                        let changed = ui
                            .add_enabled_ui(self.photo.source.is_some(), |ui| {
                                panel.show_masking(
                                    ui,
                                    &mut self.masking,
                                    &mut self.edits,
                                    self.worker.as_ref(),
                                )
                            })
                            .inner;
                        let overlay_changed = prior_overlay
                            != self.masking.pixel_overlay_request(self.edits.working());
                        if changed || overlay_changed || (was_active && !self.masking.dragging()) {
                            self.before = false;
                            self.benchmark = None;
                            self.submit(!self.masking.dragging());
                        }
                    } else {
                        let was_active = self.active_control.is_some();
                        let changed = ui
                            .add_enabled_ui(self.photo.source.is_some(), |ui| {
                                panel.show(
                                    ui,
                                    &mut self.edits,
                                    &mut self.active_control,
                                    &mut self.lens,
                                    &mut self.before,
                                    self.as_shot,
                                    self.fine_detail_supported,
                                    &mut self.process,
                                )
                            })
                            .inner;
                        if changed || (was_active && self.active_control.is_none()) {
                            self.benchmark = None;
                            self.submit(self.active_control.is_none());
                        }
                    }
                }
                self.navigation_steps.clear();
                if self.modal_open() {
                    self.keyboard_command.clear();
                    return;
                }
                if !cropping {
                    self.navigation_steps.extend(self.photo.navigation.take());
                }
                for command in std::mem::take(&mut self.keyboard_command) {
                    match command {
                        DevelopCommand::Navigate(direction) if !cropping => {
                            self.navigation_steps.push(direction)
                        }
                        DevelopCommand::ToggleZoom if self.photo.source.is_some() => {
                            let zoom = if self.photo.viewport.zoom == Zoom::Fit {
                                Zoom::Actual
                            } else {
                                Zoom::Fit
                            };
                            self.photo.select_zoom(zoom);
                            ui.ctx().request_repaint();
                        }
                        DevelopCommand::ZoomIn => self.photo.zoom_by(layout.canvas, ui.ctx(), 1.25),
                        DevelopCommand::ZoomOut => {
                            self.photo.zoom_by(layout.canvas, ui.ctx(), 1.0 / 1.25)
                        }
                        DevelopCommand::Cull(change)
                            if !cropping && !self.masking.has_draft() && self.edits.commit() =>
                        {
                            if let Err(error) = self.info.apply_cull(change) {
                                self.error = Some(error.to_string());
                            }
                        }
                        DevelopCommand::Undo | DevelopCommand::Redo
                            if !cropping && !self.masking.has_draft() =>
                        {
                            let changed = if command == DevelopCommand::Undo {
                                self.edits.undo()
                            } else {
                                self.edits.redo()
                            };
                            if changed {
                                self.active_control = None;
                                self.submit(true);
                            }
                        }
                        DevelopCommand::BrushSmaller => self.masking.step_brush(1.0 / 1.15),
                        DevelopCommand::BrushLarger => self.masking.step_brush(1.15),
                        _ => {}
                    }
                }
            });
        self.edits.freeze_failed();
        self.publish_edit();
        if self.edits.save_failed()
            || self.leave.is_some()
            || self.ready_leave.is_some()
            || crate::pending_journal::clearing()
        {
            self.pending_edit_dialog(ui.ctx());
            self.publish_edit();
            return;
        }
        let outcome = self.versions.show(
            ui.ctx(),
            &mut self.edits,
            &mut self.before,
            self.source.as_ref(),
        );
        if outcome {
            self.benchmark = None;
            self.submit(true);
        }
        if self.edits.save_failed() {
            self.edits.freeze_failed();
            self.publish_edit();
            return;
        }
        if self.process.show(ui.ctx(), &mut self.edits) {
            self.before = false;
            self.active_control = None;
            self.benchmark = None;
            self.submit(true);
        }
        self.info.show(ui.ctx());
        self.export_dialog(ui.ctx());
        self.publish_edit();
    }
}

fn memory_label(mib: Option<f64>) -> String {
    mib.map_or_else(|| "unavailable".to_owned(), |mib| format!("{mib:.1} MiB"))
}

#[cfg(any(target_os = "ios", test))]
#[path = "app_settings.rs"]
mod app_settings;
#[cfg(target_os = "ios")]
#[path = "library.rs"]
mod library;
#[path = "settings_preferences.rs"]
mod settings_preferences;
#[cfg(any(target_os = "ios", test))]
#[path = "shortcut_settings.rs"]
mod shortcut_settings;
#[cfg(target_os = "ios")]
pub use library::EmptyApp;
