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
    scroll: Option<ScrollTrace>,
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
    let scroll = std::env::var_os("RPE_STRESS_IMPORT_SCROLL").map(|_| ScrollTrace::default());
    let shared = Arc::new(Mutex::new(Harness {
        scroll,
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
    if let Some(trace) = &mut h.scroll {
        trace.next_frame(app, ctx);
    }
    h.metrics.frame_started();
    h.frame += 1;
    let Some((cycle, phase)) = h.script.at(h.metrics.elapsed()) else {
        // `done` must stay the last line, so `sample` writes nothing after it.
        if h.entered.take().is_some() {
            if let Some(trace) = &h.scroll {
                trace.save(&h.root);
            }
            h.metrics.finish();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint_after(Duration::from_millis(500));
        return;
    };
    if h.entered != Some((cycle, phase)) {
        h.metrics.phase_ended();
        h.leave(app);
        h.enter(app, ctx, cycle, phase);
        h.entered = Some((cycle, phase));
    }
    h.drive(app, ctx, phase, raw);
}

/// Called after each frame: sample queues once a second and ask for the next
/// one. A request made before the pass begins would be consumed by that pass,
/// leaving a quiet app asleep.
pub(crate) fn sample(app: &RpeApp, ctx: &egui::Context, frame: &eframe::Frame) {
    let Some(shared) = harness(ctx) else { return };
    let Ok(mut h) = shared.lock() else { return };
    if let Some((cycle, phase)) = h.entered {
        h.metrics.sample(app, ctx, frame, cycle, phase.name());
        if phase == Phase::Idle {
            ctx.request_repaint_after(Duration::from_millis(500));
        } else {
            ctx.request_repaint();
        }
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

    fn enter(&mut self, app: &mut RpeApp, ctx: &egui::Context, cycle: usize, phase: Phase) {
        self.actions = 0;
        self.last_action = Instant::now();
        // Jumps scroll the Library grid; the default Develop layout shows no
        // thumbnails to time. Idle alternates so both modules must go quiet.
        let module = match phase {
            Phase::Idle if cycle % 2 == 1 => Module::Develop,
            Phase::Browse | Phase::Jumps | Phase::Import | Phase::Idle => Module::Library,
            Phase::Alternate | Phase::Strokes => Module::Develop,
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
            let writer = catalog
                .path()
                .map(rpe_catalog::management::connect)
                .transpose()?;
            Ok((paths, plan, known, import, writer))
        });
        match started {
            Ok((paths, plan, known, import, writer)) => {
                app.import_flow
                    .importer
                    .start(ctx, paths, plan, known, Some(import), writer)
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
            Phase::Import if self.scroll.is_some() => {
                let dy = if self.frame % 120 < 60 { -24. } else { 24. };
                wheel(ctx, raw, dy);
                self.metrics.input_sent();
                if let Some(trace) = &mut self.scroll {
                    trace.sent = Some((Instant::now(), dy));
                }
            }
            Phase::Browse | Phase::Import => {
                // Key repeat: about thirty steps a second.
                if self.due(Duration::from_millis(33)) {
                    press(raw, egui::Key::ArrowRight);
                    self.metrics.input_sent();
                }
            }
            Phase::Jumps => {
                if self.due(Duration::from_millis(1_500)) {
                    jump(ctx, raw, self.actions);
                    self.metrics.jumped(ctx);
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

/// Wheel far across the grid: many screens forward, and every fifth time most of
/// the way back.
fn jump(ctx: &egui::Context, raw: &mut egui::RawInput, action: usize) {
    let distance = if action.is_multiple_of(5) {
        150_000.0
    } else {
        -40_000.0
    };
    wheel(ctx, raw, distance);
}

fn wheel(ctx: &egui::Context, raw: &mut egui::RawInput, distance: f32) {
    raw.events
        .push(egui::Event::PointerMoved(ctx.content_rect().center()));
    raw.events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: egui::vec2(0.0, distance),
        modifiers: Default::default(),
    });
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

/// Input injection to next native frame start. Includes the render submission
/// but cannot measure hardware input delivery or physical display scanout.
/// Keep per-frame records in memory so logging never flushes during import.
#[derive(Default)]
struct ScrollTrace {
    sent: Option<(Instant, f32)>,
    rows: String,
}

impl ScrollTrace {
    fn next_frame(&mut self, app: &RpeApp, ctx: &egui::Context) {
        use std::fmt::Write;
        if let Some((sent, dy)) = self.sent.take() {
            let us = sent.elapsed().as_micros();
            let offset = ctx
                .data(|d| d.get_temp::<f32>(egui::Id::new("stress gallery offset")))
                .unwrap_or(-1.);
            let left = app
                .import_flow
                .importer
                .progress()
                .map_or(0, |(n, total)| total - n);
            let _ = writeln!(self.rows, "{dy},{offset},{left},{},{us}", app.assets.len());
        }
    }

    fn save(&self, root: &std::path::Path) {
        let header = "wheel_points,viewport_top,remaining,assets,input_to_next_frame_us\n";
        if let Err(err) = std::fs::write(root.join("gallery.csv"), format!("{header}{}", self.rows))
        {
            eprintln!("Could not save scroll trace: {err}");
        }
    }
}
