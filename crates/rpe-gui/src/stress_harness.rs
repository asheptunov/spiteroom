//! Scripted workload for `scripts/stress/run.py` (#529).
//!
//! Compiled only with the `stress-harness` feature, which no release build
//! enables, and idle unless `RPE_STRESS_SCRIPT` is set by the driver. It then
//! refuses any catalog outside `RPE_STRESS_ROOT`, so it cannot edit real work.
//! Browsing and painting go through ordinary input events.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;

#[path = "stress_metrics.rs"]
mod metrics;
#[path = "stress_script.rs"]
mod script;
use metrics::Metrics;
use script::{Phase, Script};

type Shared = Arc<Mutex<Harness>>;

struct Harness {
    script: Script,
    metrics: Metrics,
    root: PathBuf,
    /// Phase and cycle last acted on, so entry actions run once.
    entered: Option<(usize, Phase)>,
    frame: u64,
    /// When the current phase last did its periodic action.
    last_action: Instant,
    actions: usize,
    /// Edits to restore once the strokes phase ends.
    before_strokes: Option<DevelopSettings>,
}

fn harness(ctx: &egui::Context) -> Option<Shared> {
    let id = egui::Id::new("stress harness");
    if let Some(shared) = ctx.data(|d| d.get_temp::<Shared>(id)) {
        return Some(shared);
    }
    let mode = std::env::var("RPE_STRESS_SCRIPT").ok()?;
    let root = PathBuf::from(std::env::var_os("RPE_STRESS_ROOT")?);
    let (Some(script), Ok(metrics)) = (Script::named(&mode), Metrics::create(&root)) else {
        eprintln!("stress harness: unknown mode or unwritable root");
        std::process::exit(2);
    };
    let shared = Arc::new(Mutex::new(Harness {
        script,
        metrics,
        root,
        entered: None,
        frame: 0,
        last_action: Instant::now(),
        actions: 0,
        before_strokes: None,
    }));
    ctx.data_mut(|d| d.insert_temp(id, shared.clone()));
    Some(shared)
}

/// Called before each frame: drive the script and add synthetic input.
pub(crate) fn input(app: &mut RpeApp, ctx: &egui::Context, raw: &mut egui::RawInput) {
    let Some(shared) = harness(ctx) else { return };
    let Ok(mut h) = shared.lock() else { return };
    let inside = app
        .session
        .catalog
        .path()
        .is_some_and(|path| path.starts_with(&h.root));
    if !inside {
        eprintln!("stress harness: the catalog is outside RPE_STRESS_ROOT");
        std::process::exit(2);
    }
    h.metrics.frame_started();
    h.frame += 1;
    let Some((cycle, phase)) = h.script.at(h.metrics.elapsed()) else {
        h.metrics.finish();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        return;
    };
    if h.entered != Some((cycle, phase)) {
        h.leave(app);
        h.enter(app, ctx, phase);
        h.entered = Some((cycle, phase));
    }
    h.drive(app, ctx, phase, raw);
    if phase == Phase::Idle {
        ctx.request_repaint_after(Duration::from_millis(500));
    } else {
        ctx.request_repaint();
    }
}

/// Called after each frame: sample queues once a second.
pub(crate) fn sample(app: &RpeApp, ctx: &egui::Context, frame: &eframe::Frame) {
    let Some(shared) = harness(ctx) else { return };
    let Ok(mut h) = shared.lock() else { return };
    if let Some((cycle, phase)) = h.entered {
        h.metrics.sample(app, ctx, frame, cycle, phase.name());
    }
}

impl Harness {
    fn leave(&mut self, app: &mut RpeApp) {
        let Some(saved) = self.before_strokes.take() else {
            return;
        };
        app.exit_mask_mode();
        app.develop.replace_working(saved, &mut app.canvas);
        app.commit_edit();
    }

    fn enter(&mut self, app: &mut RpeApp, ctx: &egui::Context, phase: Phase) {
        self.actions = 0;
        self.last_action = Instant::now();
        let module = match phase {
            Phase::Browse | Phase::Import | Phase::Idle => Module::Library,
            Phase::Jumps | Phase::Alternate | Phase::Strokes => Module::Develop,
        };
        app.session.enter_module(module);
        let ids = app.visible_asset_ids();
        if app.session.active_id().is_none() || phase != Phase::Browse {
            if let Some(&first) = ids.first() {
                app.session.select_single(first);
            }
        }
        match phase {
            Phase::Strokes => {
                app.sync_working();
                self.before_strokes = Some(app.develop.working().clone());
                app.enter_mask_mode();
            }
            Phase::Import => self.start_import(app, ctx),
            _ => {}
        }
    }

    fn start_import(&mut self, app: &mut RpeApp, ctx: &egui::Context) {
        let started = rpe_catalog::scan_dir(
            &app.session.catalog,
            &self.root.join("import-source"),
            false,
        )
        .and_then(|found| {
            let paths = found.into_iter().map(|c| c.path).collect();
            let catalog = &app.session.catalog;
            let (paths, known) = rpe_catalog::split_new_paths(catalog, paths)?;
            let plan = rpe_catalog::ProbePlan::add(rpe_catalog::RollPolicy::Unpack);
            let import = catalog.begin_import(None)?;
            Ok((paths, plan, known, import))
        });
        match started {
            Ok((paths, plan, known, import)) => {
                app.import_flow
                    .importer
                    .start(ctx, paths, plan, known, Some(import))
            }
            Err(error) => eprintln!("stress harness: import did not start: {error}"),
        }
    }

    /// Whether `every` has passed since the last periodic action.
    fn due(&mut self, every: Duration) -> bool {
        if self.last_action.elapsed() < every {
            return false;
        }
        self.last_action = Instant::now();
        self.actions += 1;
        true
    }

    fn drive(
        &mut self,
        app: &mut RpeApp,
        ctx: &egui::Context,
        phase: Phase,
        raw: &mut egui::RawInput,
    ) {
        match phase {
            Phase::Browse | Phase::Import => {
                // Key repeat: about thirty steps a second.
                if self.due(Duration::from_millis(33)) {
                    press(raw, egui::Key::ArrowRight);
                    self.metrics.input_sent();
                }
            }
            Phase::Jumps => {
                if self.due(Duration::from_millis(1_500)) {
                    self.jump(app);
                    ctx.request_repaint();
                }
            }
            Phase::Alternate => {
                if self.due(Duration::from_secs(3)) {
                    let ids = app.visible_asset_ids();
                    if let Some(&id) = ids.get(self.actions % 2) {
                        app.session.select_single(id);
                        self.metrics.input_sent();
                    }
                }
            }
            Phase::Strokes => self.stroke(ctx, raw),
            Phase::Idle => {}
        }
    }

    /// Select a photo far from the current one. The multiplier walks the whole
    /// catalog, and `| 1` keeps clear of the edited every-third photo often
    /// enough for the thumbnail timing to be about the thumbnail store.
    fn jump(&mut self, app: &mut RpeApp) {
        let ids = app.visible_asset_ids();
        if ids.is_empty() {
            return;
        }
        let mut index = ((self.actions * 3_331) % ids.len()) | 1;
        if index.is_multiple_of(3) {
            index += 1;
        }
        if let Some(&id) = ids.get(index.min(ids.len() - 1)) {
            app.session.select_single(id);
            self.metrics.jumped(app, id);
        }
    }

    /// One mask stroke per thirty frames: press, drag across the photo, release.
    fn stroke(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(photo) = crate::ui_preview::photo_rect(ctx) else {
            return;
        };
        let step = self.frame % 30;
        let row = (self.frame / 30 % 5) as f32;
        let pos = photo.lerp_inside(egui::vec2(0.3 + 0.4 * step as f32 / 30.0, 0.3 + 0.1 * row));
        raw.events.push(egui::Event::PointerMoved(pos));
        if step == 1 || step == 25 {
            raw.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: step == 1,
                modifiers: Default::default(),
            });
            self.metrics.input_sent();
        }
    }
}

fn press(raw: &mut egui::RawInput, key: egui::Key) {
    for pressed in [true, false] {
        raw.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        });
    }
}
