//! Usage: highlight_sweep RAW [max_dim]. stdout is binary. Each line
//! "case width height\n" precedes two RGBA buffers (V1, reconstructed).
//! Counts are written to stderr. No images are saved by this diagnostic.
use rpe_core::{
    decode, render::highlight_recovery::Plan, CpuRenderer, DevelopSettings, ProcessVersion,
    RenderParams, Sharpen,
};
use std::{
    env,
    error::Error,
    io::{self, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let file = args.next().ok_or("expected a RAW path")?;
    let max_dim = args
        .next()
        .map(|v| v.to_string_lossy().parse::<usize>())
        .transpose()?
        .unwrap_or(960);
    if max_dim == 0 {
        return Err("max_dim must be positive".into());
    }
    let raw = decode(Path::new(&file))?;
    let cpu = CpuRenderer::default();
    let params = RenderParams::for_max_dim(&raw, max_dim);
    let mut head = cpu
        .working_image(&raw, &params, None)
        .ok_or("preview failed")?;
    let plan = Plan::build(&head, &raw, None).ok_or("analysis failed")?;
    eprintln!(
        "downsample={} sensor blocks {:?}",
        params.downsample,
        plan.counts()
    );
    let render = |head: &_, exposure| {
        cpu.render_working(
            head,
            &raw,
            &DevelopSettings {
                process_version: ProcessVersion::V1,
                exposure,
                color_nr: 0.,
                luma_nr: 0.,
                sharpen: Sharpen {
                    amount: 0.,
                    ..Default::default()
                },
                ..Default::default()
            },
            None,
        )
        .expect("uncancelled render")
    };
    let cases = [("ev0", 0.), ("ev-1", -1.), ("ev-2", -2.)];
    let original = cases.map(|(_, ev)| render(&head, ev));
    plan.apply_to(&mut head);
    let mut out = io::stdout().lock();
    for ((case, ev), before) in cases.into_iter().zip(original) {
        let after = render(&head, ev);
        writeln!(out, "{case} {} {}", before.width, before.height)?;
        out.write_all(&before.rgba)?;
        out.write_all(&after.rgba)?;
    }
    Ok(())
}
