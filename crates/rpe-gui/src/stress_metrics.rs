//! The in-process half of the stress samples: queue depths, in-flight jobs,
//! texture memory and input-to-paint time, one CSV row a second. The driver
//! adds process memory, CPU and GPU from outside.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::*;

const HEADER: &str = "unix_s,elapsed_s,cycle,phase,frames,thumbs_pending,thumbs_in_flight,\
thumb_textures,edited_pending,textures,texture_mib,developing,import_left,\
input_p95_ms,first_thumb_ms,adapter";

pub(super) struct Metrics {
    out: std::fs::File,
    started: Instant,
    sampled: Instant,
    frames: u64,
    /// When input was added to the frame now being painted.
    input: Option<Instant>,
    /// Input-to-paint times since the last row.
    painted: Vec<f32>,
    /// A jump with no new thumbnail yet: when it was sent, and how many
    /// thumbnails had been decoded by then.
    waiting: Option<(Instant, u64)>,
    first_thumb_ms: Option<f32>,
}

impl Metrics {
    pub(super) fn create(root: &Path) -> std::io::Result<Self> {
        let mut out = std::fs::File::create(root.join("app.csv"))?;
        writeln!(out, "{HEADER}")?;
        Ok(Self {
            out,
            started: Instant::now(),
            sampled: Instant::now(),
            frames: 0,
            input: None,
            painted: Vec::new(),
            waiting: None,
            first_thumb_ms: None,
        })
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The previous frame has been presented once the next one starts.
    pub(super) fn frame_started(&mut self) {
        self.frames += 1;
        if let Some(sent) = self.input.take() {
            self.painted.push(millis(sent));
        }
    }

    pub(super) fn input_sent(&mut self) {
        self.input = Some(Instant::now());
    }

    pub(super) fn jumped(&mut self, ctx: &egui::Context) {
        self.input_sent();
        self.waiting = Some((Instant::now(), crate::thumbs::decoded(ctx)));
    }

    /// A jump to thumbnails that were already there never gets a new one, so
    /// the next phase's work must not end its wait.
    pub(super) fn phase_ended(&mut self) {
        self.waiting = None;
    }

    pub(super) fn sample(
        &mut self,
        app: &RpeApp,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        cycle: usize,
        phase: &str,
    ) {
        if let Some((since, before)) = self.waiting {
            if crate::thumbs::decoded(ctx) > before {
                self.first_thumb_ms = Some(millis(since));
                self.waiting = None;
            }
        }
        if self.sampled.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.sampled = Instant::now();
        let (textures, bytes) = {
            let manager = ctx.tex_manager();
            let manager = manager.read();
            let bytes: usize = manager.allocated().map(|(_, m)| m.bytes_used()).sum();
            (manager.num_allocated(), bytes)
        };
        let (pending, in_flight, thumbs) = app.thumbs.depths();
        let preview = &app.preview_state;
        // Only the Develop view collects render results, so elsewhere the flag
        // is left over from the last visit rather than work in progress.
        let developing = app.session.module() == Module::Develop
            && (preview.preview().is_rendering() || preview.before_preview().is_rendering());
        if phase == "idle" {
            // Into app.log, to name what keeps an idle app painting.
            eprintln!("idle repaint causes: {:?}", ctx.repaint_causes());
        }
        let import_left = app
            .import_flow
            .importer
            .progress()
            .map_or(0, |(done, total)| total - done);
        self.painted.sort_by(f32::total_cmp);
        let p95 = self
            .painted
            .get((self.painted.len().saturating_sub(1)) * 95 / 100)
            .map_or(String::new(), |ms| format!("{ms:.1}"));
        self.painted.clear();
        let first = self
            .first_thumb_ms
            .take()
            .map_or(String::new(), |ms| format!("{ms:.1}"));
        let row = format!(
            "{},{:.1},{cycle},{phase},{},{pending},{in_flight},{thumbs},{},{textures},{:.1},{},{import_left},{p95},{first},{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            self.started.elapsed().as_secs_f32(),
            self.frames,
            crate::ui_versions::thumbs::pending(ctx),
            bytes as f64 / (1024.0 * 1024.0),
            u8::from(developing),
            adapter(frame),
        );
        if let Err(error) = writeln!(self.out, "{row}") {
            eprintln!("stress harness: {error}");
        }
    }

    /// The last line: the driver treats a run without it as a crash.
    pub(super) fn finish(&mut self) {
        let _ = writeln!(self.out, "done");
        let _ = self.out.flush();
    }
}

fn millis(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1_000.0
}

/// The graphics adapter actually in use, without commas.
fn adapter(frame: &eframe::Frame) -> String {
    let name = if let Some(state) = frame.wgpu_render_state() {
        let info = state.adapter.get_info();
        format!("{:?} {}", info.backend, info.name)
    } else if let Some(gl) = frame.gl() {
        use eframe::glow::HasContext;
        // SAFETY: a parameter query on the context eframe is painting with.
        let renderer = unsafe { gl.get_parameter_string(eframe::glow::RENDERER) };
        format!("OpenGL {renderer}")
    } else {
        "unknown".into()
    };
    name.replace(',', " ")
}
