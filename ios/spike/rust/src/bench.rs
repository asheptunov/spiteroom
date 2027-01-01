use std::time::{Duration, Instant};

use eframe::egui;

use crate::log;

use super::{photo_tiles::Coverage, tablet::Edits, viewport::Zoom};

const ORIGINAL_EDITS: [(f32, f32); 8] = [
    (1.0, 0.0),
    (-1.0, 0.0),
    (0.0, 35.0),
    (0.0, -35.0),
    (0.5, 20.0),
    (-0.5, -20.0),
    (1.0, 35.0),
    (0.0, 0.0),
];
const SCRUB_FRAMES: usize = 36;
const SCRUB_INTERVAL: Duration = Duration::from_micros(16_667);
const PAN_FRAMES: usize = 8;
const PAN_INTERVAL: Duration = Duration::from_millis(24);
const DETAIL_TIMEOUT: Duration = Duration::from_secs(15);

enum Mode {
    Exact,
    Interactive,
}

#[derive(PartialEq)]
enum Phase {
    Edit,
    Settling,
    Intermediate,
    Pan,
    Panned,
    Native,
    Reset,
}

pub(super) enum Command {
    Edit { edits: Edits, exact: bool },
    Zoom(Zoom),
    Pan(egui::Vec2),
    Reset,
    Complete,
}

pub(super) struct Benchmark {
    mode: Mode,
    phase: Phase,
    next: usize,
    due: Instant,
    samples: Vec<f64>,
    exact_samples: Vec<f64>,
    detail: DetailBenchmark,
}

#[derive(Default)]
struct DetailBenchmark {
    requested_at: Option<Instant>,
    uploaded_first_scale: Vec<usize>,
    intermediate: Option<Coverage>,
    native: Option<Coverage>,
    pan_complete: bool,
    pan_remaining: usize,
    pan_observed: usize,
    pan_min_ready: Option<usize>,
    pan_sample_due: bool,
}

impl Benchmark {
    pub fn from_arguments() -> Option<Self> {
        let mode = std::env::args_os().find_map(|arg| {
            if arg == "--bench-interactive" {
                Some(Mode::Interactive)
            } else if arg == "--benchmark-edits" {
                Some(Mode::Exact)
            } else {
                None
            }
        })?;
        Some(Self {
            mode,
            phase: Phase::Edit,
            next: 0,
            due: Instant::now(),
            samples: Vec::new(),
            exact_samples: Vec::new(),
            detail: DetailBenchmark::default(),
        })
    }

    pub fn record(&mut self, through_texture_ms: f64, interactive: bool) {
        if self.phase == Phase::Reset {
            return;
        }
        let samples = if interactive {
            &mut self.samples
        } else {
            &mut self.exact_samples
        };
        samples.push(through_texture_ms);
    }

    pub fn record_tile(&mut self, tile: &crate::render::Detail, through_texture_ms: f64) {
        let scale = tile.key.scale;
        if self.detail.uploaded_first_scale.contains(&scale) {
            return;
        }
        self.detail.uploaded_first_scale.push(scale);
        let (x, y, _, _) = tile.key.window;
        let peak = super::memory_label(crate::render::peak_footprint_mib());
        log(&format!(
            "[ios-prototype] detail first id={} edit={} scale={scale} origin={x},{y} output={}x{} render_ms={:.2} through_texture_ms={through_texture_ms:.2} sampled_peak={peak}",
            tile.id, tile.edit_id, tile.width, tile.height, tile.elapsed_ms,
        ));
    }

    pub fn record_view(&mut self, coverage: Option<Coverage>, ctx: &egui::Context) {
        let Some(coverage) = coverage else { return };
        if std::mem::take(&mut self.detail.pan_sample_due) {
            let ready = self
                .detail
                .pan_min_ready
                .map_or(coverage.ready, |n| n.min(coverage.ready));
            self.detail.pan_min_ready = Some(ready);
            self.detail.pan_observed += 1;
        }
        if !coverage.complete() {
            return;
        }
        let hold = match self.phase {
            Phase::Intermediate if self.detail.intermediate.is_none() => {
                self.detail.intermediate = Some(coverage);
                600
            }
            Phase::Panned if !self.detail.pan_complete => {
                self.detail.pan_complete = true;
                250
            }
            Phase::Native if self.detail.native.is_none() => {
                self.detail.native = Some(coverage);
                500
            }
            _ => return,
        };
        if let Some(requested) = self.detail.requested_at.take() {
            let phase = match self.phase {
                Phase::Intermediate => "intermediate",
                Phase::Panned => "after_last_pan",
                Phase::Native => "native",
                _ => unreachable!(),
            };
            let elapsed = requested.elapsed().as_secs_f64() * 1_000.0;
            crate::render::log_footprint(phase);
            log(&format!(
                "[ios-prototype] coverage phase={phase} tiles={} elapsed_ms={elapsed:.2}",
                coverage.total,
            ));
        }
        let hold = Duration::from_millis(hold);
        self.due = Instant::now() + hold;
        ctx.request_repaint_after(hold);
    }

    pub fn step(&mut self, ctx: &egui::Context, settled: bool) -> Option<Command> {
        match self.mode {
            Mode::Exact => self.step_exact(ctx, settled),
            Mode::Interactive => self.step_scrub(ctx, settled),
        }
    }

    fn step_exact(&mut self, ctx: &egui::Context, settled: bool) -> Option<Command> {
        if !settled || !self.ready(ctx) {
            return None;
        }
        if let Some(&(exposure, contrast)) = ORIGINAL_EDITS.get(self.next) {
            self.next += 1;
            self.due = Instant::now() + Duration::from_millis(100);
            return Some(Command::Edit {
                edits: Edits { exposure, contrast },
                exact: true,
            });
        }
        if let Some((count, median, max)) = statistics(&mut self.exact_samples) {
            log(&format!(
                "[ios-prototype] auto complete samples={count} median_through_texture_ms={median:.2} max_through_texture_ms={max:.2} neutral=true"
            ));
        }
        Some(Command::Complete)
    }

    fn step_scrub(&mut self, ctx: &egui::Context, settled: bool) -> Option<Command> {
        if self.next == 0 && !settled {
            return None;
        }
        match self.phase {
            Phase::Edit if self.ready(ctx) => {
                let fraction = self.next as f32 / (SCRUB_FRAMES - 1) as f32;
                let exposure =
                    ((fraction * std::f32::consts::TAU).sin() * 1.4 + fraction * 0.6) * 100.0;
                self.next += 1;
                self.due = Instant::now() + SCRUB_INTERVAL;
                if self.next == SCRUB_FRAMES {
                    self.phase = Phase::Settling;
                } else {
                    ctx.request_repaint_after(SCRUB_INTERVAL);
                }
                Some(Command::Edit {
                    edits: Edits {
                        exposure: exposure.round() / 100.0,
                        contrast: 0.0,
                    },
                    exact: false,
                })
            }
            Phase::Settling if settled => {
                self.wait_for_detail(ctx, Phase::Intermediate);
                Some(Command::Zoom(Zoom::Custom(0.40)))
            }
            Phase::Intermediate if self.ready(ctx) => {
                self.phase = Phase::Pan;
                self.detail.pan_remaining = PAN_FRAMES;
                ctx.request_repaint();
                None
            }
            Phase::Pan if self.ready(ctx) => {
                self.detail.pan_remaining -= 1;
                self.detail.pan_sample_due = true;
                if self.detail.pan_remaining == 0 {
                    self.wait_for_detail(ctx, Phase::Panned);
                } else {
                    self.due = Instant::now() + PAN_INTERVAL;
                    ctx.request_repaint_after(PAN_INTERVAL);
                }
                Some(Command::Pan(egui::vec2(-48.0, -9.0)))
            }
            Phase::Panned if self.ready(ctx) => {
                self.wait_for_detail(ctx, Phase::Native);
                Some(Command::Zoom(Zoom::Actual))
            }
            Phase::Native if self.ready(ctx) => {
                self.phase = Phase::Reset;
                Some(Command::Reset)
            }
            Phase::Reset if settled => {
                let (count, median, max) = statistics(&mut self.samples).unwrap_or_default();
                let settled_ms = self.exact_samples.last().copied().unwrap_or_default();
                let intermediate = self
                    .detail
                    .intermediate
                    .map_or(0, |coverage| coverage.scale);
                let intermediate_tiles = self
                    .detail
                    .intermediate
                    .map_or(0, |coverage| coverage.total);
                let native = self
                    .detail
                    .native
                    .is_some_and(|coverage| coverage.scale == 1);
                let native_tiles = self.detail.native.map_or(0, |coverage| coverage.total);
                log(&format!(
                    "[ios-prototype] interactive benchmark submitted={} interactive_samples={count} median_through_texture_ms={median:.2} max_through_texture_ms={max:.2} settled_through_texture_ms={settled_ms:.2} intermediate_zoom=40 intermediate_scale={intermediate} intermediate_tiles={intermediate_tiles} pan_frames={} pan_min_cached_tiles={} pan_complete={} native_detail={native} native_tiles={native_tiles} returned_fit=true neutral=true",
                    self.next, self.detail.pan_observed, self.detail.pan_min_ready.unwrap_or_default(), self.detail.pan_complete,
                ));
                Some(Command::Complete)
            }
            _ => None,
        }
    }

    fn wait_for_detail(&mut self, ctx: &egui::Context, phase: Phase) {
        self.detail.requested_at = Some(Instant::now());
        self.phase = phase;
        self.due = Instant::now() + DETAIL_TIMEOUT;
        ctx.request_repaint_after(DETAIL_TIMEOUT);
    }

    fn ready(&self, ctx: &egui::Context) -> bool {
        if let Some(wait) = self.due.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(wait);
            false
        } else {
            true
        }
    }
}

fn statistics(samples: &mut [f64]) -> Option<(usize, f64, f64)> {
    samples.sort_by(f64::total_cmp);
    let count = samples.len();
    let maximum = *samples.last()?;
    let median = (samples[(count - 1) / 2] + samples[count / 2]) / 2.0;
    Some((count, median, maximum))
}
