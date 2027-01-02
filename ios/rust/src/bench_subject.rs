//! Opt-in on-device smoke harness for the same worker API the masking UI will
//! call. Enabled by the native Debug build only.
use crate::{log, render::RenderWorker};
use rpe_core::{DevelopSettings, Mask, MaskGeometry};
use spiteroom_ios_bridge::subject::Target;
use std::{io::Write, time::Instant};

pub(super) struct SubjectBenchmark {
    state: State,
}

enum State {
    Start,
    Running {
        id: u64,
        target: Target,
        started: Instant,
    },
    Done,
}

impl SubjectBenchmark {
    pub fn new() -> Option<Self> {
        crate::render::subject_benchmark_enabled().then_some(Self {
            state: State::Start,
        })
    }

    pub fn step(&mut self, worker: &RenderWorker) {
        match self.state {
            State::Start => self.request(worker, Target::Subject),
            State::Running {
                id,
                target,
                started,
            } => {
                let Some(result) = worker.try_recv_selection() else {
                    return;
                };
                if id != result.id {
                    return;
                }
                let Ok(component) = result.component else {
                    log(&format!("[subject-bench] failed: {:?}", result.component));
                    self.state = State::Done;
                    return;
                };
                let MaskGeometry::Raster {
                    data,
                    width,
                    height,
                    ..
                } = &component.geometry
                else {
                    return;
                };
                let foreground = data.iter().filter(|&&v| v > 127).count();
                let soft = data.iter().filter(|&&v| v > 0 && v < 255).count();
                let mut settings = DevelopSettings::default();
                let mut mask = Mask::from_geometry(component.geometry.clone());
                mask.components[0] = component.clone();
                settings.masks.push(mask);
                let persisted = settings
                    .to_json()
                    .ok()
                    .and_then(|json| DevelopSettings::from_json(&json).ok())
                    .is_some_and(|loaded| loaded.masks == settings.masks);
                let file = write_mask(target, *width, *height, data);
                log(&format!("[subject-bench] {target:?} {width}x{height} elapsed_ms={:.1} covered={foreground} soft={soft} persisted={persisted} output={file:?}", started.elapsed().as_secs_f64()*1000.));
                if target == Target::Subject {
                    self.request(worker, Target::Background);
                } else {
                    self.state = State::Done;
                    log("[subject-bench] complete");
                }
            }
            State::Done => {}
        }
    }

    fn request(&mut self, worker: &RenderWorker, target: Target) {
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        self.state = State::Running {
            id: worker.request_selection(settings, target),
            target,
            started: Instant::now(),
        };
    }
}

fn write_mask(
    target: Target,
    width: u32,
    height: u32,
    data: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    let path = std::env::temp_dir().join(format!("spiteroom-{target:?}.pgm"));
    let mut output = std::fs::File::create(&path)?;
    write!(output, "P5\n{width} {height}\n255\n")?;
    output.write_all(data)?;
    Ok(path)
}
