//! Binary stdout for scripts/compare_scene_tone.py. No previews are persisted.
use rpe_core::{decode, CpuRenderer, DevelopSettings, RenderParams};
use std::{
    env,
    error::Error,
    io::{self, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn Error>> {
    let file = env::args_os().nth(1).ok_or("expected a RAW path")?;
    let raw = decode(Path::new(&file))?;
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::for_max_dim(&raw, 960), None)
        .ok_or("preview failed")?;
    let mut out = io::stdout().lock();
    for (case, highlights, shadows) in [
        ("default", 0., 0.),
        ("highlights-50", -50., 0.),
        ("highlights-100", -100., 0.),
        ("shadows+50", 0., 50.),
        ("shadows+100", 0., 100.),
        ("recovery", -100., 100.),
    ] {
        let edits = DevelopSettings {
            highlights,
            shadows,
            ..Default::default()
        };
        let old = cpu
            .render_working(&head, &raw, &edits, None)
            .ok_or("V1 preview failed")?;
        let mut current = edits;
        current.upgrade_process();
        current.set_adaptive_tone(true);
        let trial = cpu
            .render_working(&head, &raw, &current, None)
            .ok_or("V2 preview failed")?;
        if (old.width, old.height) != (trial.width, trial.height) {
            return Err("inconsistent preview geometry".into());
        }
        writeln!(out, "{case} {} {}", old.width, old.height)?;
        out.write_all(&old.rgba)?;
        out.write_all(&trial.rgba)?;
    }
    Ok(())
}
