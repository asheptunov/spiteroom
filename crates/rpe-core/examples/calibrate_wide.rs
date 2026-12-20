//! Offline trial only. Pass explicit RAW and sRGB reference pairs, in order.
//! See documentation/render-pipeline.md for the fitting and verification protocol.

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use rpe_core::{
    color::WorkingSpace::{self, LinearProPhoto, LinearSrgb},
    decode,
    parity::Reference,
    render::wide,
    Calibration, CpuRenderer, DecodedRaw, DevelopSettings, ParityOptions, ParityReport,
    RenderParams, WorkingImage,
};
use std::{
    error::Error,
    fs::File,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Bounded offsets from the shipping look. The order is fixed for reproducibility.
/// Keep the gray axis and the black/white knots fixed. Only six off-diagonal
/// matrix coefficients are independent, since the rows must still sum to one.
const PARAMETERS: usize = 21;
type Offsets = [f32; PARAMETERS];

fn calibration(v: &Offsets) -> Option<Calibration> {
    if !v.iter().all(|x| (-1.0..=1.0).contains(x)) {
        return None;
    }
    let mut c = Calibration::default();
    c.base_exposure_ev += 0.40 * v[0];
    for (knot, x) in c.base_curve[1..7].iter_mut().zip(&v[1..7]) {
        *knot += 0.12 * x;
    }
    if c.base_curve.windows(2).any(|pair| pair[1] <= pair[0]) {
        return None;
    }
    for (gain, x) in c.chroma_by_luma.iter_mut().zip(&v[7..11]) {
        *gain += 0.45 * x;
    }
    for (gain, x) in c.wb_trim.iter_mut().zip(&v[11..13]) {
        *gain += 0.05 * x;
    }
    for (i, x) in v[13..19].iter().enumerate() {
        let row = i / 2;
        let col = (row + i % 2 + 1) % 3;
        c.look_matrix[row][col] += 0.08 * x;
        c.look_matrix[row][row] -= 0.08 * x;
    }
    c.exposure_shoulder[0] += 0.1 * v[19];
    c.exposure_shoulder[1] += 0.6 * v[20];
    Some(c)
}

struct Pair {
    raw: DecodedRaw,
    head: WorkingImage,
    reference: Reference,
}

fn prepare(
    raw: &Path,
    dim: usize,
    settings: &DevelopSettings,
) -> Result<(DecodedRaw, WorkingImage)> {
    let raw = decode(raw)?;
    let head = CpuRenderer::default()
        .working_image_for_settings(&raw, &RenderParams::for_max_dim(&raw, dim), settings, None)
        .ok_or("Could not build RAW head")?;
    Ok((raw, head))
}

fn render_png(
    raw: &Path,
    output: &Path,
    dim: usize,
    settings: &DevelopSettings,
    cpu: &CpuRenderer,
) -> Result<()> {
    if !output
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new("png")))
    {
        return Err("Choose a new .png output file".into());
    }
    let (raw, head) = prepare(raw, dim, settings)?;
    let image = wide::render_working(cpu, &head, &raw, settings, LinearProPhoto, None)?
        .ok_or("Render cancelled")?
        .image;
    PngEncoder::new(File::create_new(output)?).write_image(
        &image.rgba,
        image.width.try_into()?,
        image.height.try_into()?,
        ExtendedColorType::Rgba8,
    )?;
    Ok(())
}

impl Pair {
    fn load(raw: &Path, reference: &Path, dim: usize, settings: &DevelopSettings) -> Result<Self> {
        let (raw, head) = prepare(raw, dim, settings)?;
        let compare_dim = head.width.max(head.height).min(512) as u32;
        let reference = Reference::new(
            &image::open(reference)?.to_rgb8(),
            &ParityOptions { compare_dim },
        );
        Ok(Self {
            raw,
            head,
            reference,
        })
    }

    fn score(
        &self,
        cpu: &CpuRenderer,
        settings: &DevelopSettings,
        space: WorkingSpace,
    ) -> Result<ParityReport> {
        let trial = wide::render_working(cpu, &self.head, &self.raw, settings, space, None)?
            .ok_or("Render cancelled")?;
        Ok(self.reference.score(&trial.image))
    }
}

/// Deterministic bounded coordinate search. Retain the center on ties and
/// compare both signs against the same starting point for each coordinate.
fn fit(mut loss: impl FnMut(Calibration) -> Result<f64>) -> Result<Offsets> {
    let mut best = [0.; PARAMETERS];
    let mut error = loss(Calibration::default())?;
    for step in [0.5, 0.25, 0.125, 0.0625] {
        for i in 0..PARAMETERS {
            let center = best;
            for delta in [-step, step] {
                let mut candidate = center;
                candidate[i] += delta;
                let Some(c) = calibration(&candidate) else {
                    continue;
                };
                let value = loss(c)?;
                if value < error {
                    error = value;
                    best = candidate;
                }
            }
        }
    }
    Ok(best)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let usage = "calibrate_wide fit|score OFFSETS.json MAX_DIM [--set NAME=VALUE]... RAW REF [RAW REF]...\n\
                 calibrate_wide render OFFSETS.json MAX_DIM [--set NAME=VALUE]... RAW NEW.png\n\
                 For score or render, use - for the unmodified calibration.";
    let mode = args.next().ok_or(usage)?;
    let file = PathBuf::from(args.next().ok_or(usage)?);
    let dim: usize = args.next().ok_or(usage)?.to_string_lossy().parse()?;
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let mut paths = Vec::new();
    while let Some(path) = args.next() {
        if path == "--set" {
            let edit = args.next().ok_or(usage)?;
            let (name, value) = edit.to_str().and_then(|s| s.split_once('=')).ok_or(usage)?;
            let v: f32 = value.parse()?;
            if !v.is_finite() || !settings.set_slider(name, v) {
                return Err(usage.into());
            }
        } else {
            paths.push((
                PathBuf::from(path),
                PathBuf::from(args.next().ok_or(usage)?),
            ));
        }
    }
    let stock_only = file == Path::new("-");
    let valid_mode = match mode.to_str() {
        Some("fit") => !stock_only,
        Some("score") => true,
        Some("render") => paths.len() == 1,
        _ => false,
    };
    if paths.is_empty() || !valid_mode {
        return Err(usage.into());
    }
    let load = |(raw, reference): &(PathBuf, PathBuf)| Pair::load(raw, reference, dim, &settings);
    if mode == "fit" {
        // Keep the optimization set small. Full-frame verification below
        // processes only one pair at a time and never adjusts the offsets.
        if !(64..=512).contains(&dim) {
            return Err("Fit MAX_DIM must be 64 to 512. Use score for larger renders.".into());
        }
        let pairs = paths.iter().map(load).collect::<Result<Vec<_>>>()?;
        let offsets = fit(|calibration| {
            let cpu = CpuRenderer {
                calibration,
                ..Default::default()
            };
            let mut sum = 0.0;
            for pair in &pairs {
                sum += f64::from(pair.score(&cpu, &settings, LinearProPhoto)?.delta_e_mean);
            }
            Ok(sum / pairs.len() as f64)
        })?;
        serde_json::to_writer_pretty(File::create_new(file)?, &offsets)?;
        return Ok(());
    }
    let stock = CpuRenderer::default();
    let fitted = if stock_only {
        None
    } else {
        let offsets: Offsets = serde_json::from_reader(File::open(file)?)?;
        Some(CpuRenderer {
            calibration: calibration(&offsets).ok_or("Invalid calibration offsets")?,
            ..Default::default()
        })
    };
    if mode == "render" {
        let (raw, output) = &paths[0];
        return render_png(
            raw,
            output,
            dim,
            &settings,
            fitted.as_ref().unwrap_or(&stock),
        );
    }
    let mut variants = vec![
        ("standard", &stock, LinearSrgb),
        ("wide", &stock, LinearProPhoto),
    ];
    if let Some(refit) = &fitted {
        variants.push(("refit", refit, LinearProPhoto));
    }
    println!("pair,variant,delta_e,p95,luma_rms,chroma_rms");
    for (index, paths) in paths.iter().enumerate() {
        let pair = load(paths)?;
        for &(variant, cpu, space) in &variants {
            let p = pair.score(cpu, &settings, space)?;
            println!(
                "{index},{variant},{},{},{},{}",
                p.delta_e_mean, p.delta_e_p95, p.luma_rms, p.chroma_rms
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmodified_trial_writes_a_scoreable_png_and_protects_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("test.dng");
        let output = dir.path().join("test.png");
        std::fs::write(&raw, rpe_core::test_support::dcp_pair().0).unwrap();
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        let cpu = CpuRenderer::default();
        render_png(&raw, &output, 0, &settings, &cpu).unwrap();
        assert!(render_png(&raw, &output, 0, &settings, &cpu).is_err());
        let pair = Pair::load(&raw, &output, 0, &settings).unwrap();
        assert!(
            pair.score(&cpu, &settings, LinearProPhoto)
                .unwrap()
                .delta_e_mean
                < 1e-4
        );
    }

    #[test]
    fn offsets_keep_the_gray_axis_and_refuse_tone_reversals() {
        assert_eq!(
            calibration(&[0.; PARAMETERS]).unwrap(),
            Calibration::default()
        );
        let mut v = [0.; PARAMETERS];
        v[13..19].copy_from_slice(&[-1., 0.3, 0.5, 0.8, 1., -0.5]);
        for row in calibration(&v).unwrap().look_matrix {
            assert!((row.iter().sum::<f32>() - 1.).abs() < 1e-6);
        }
        v[1] = -1.;
        assert!(calibration(&v).is_none());
        v[1] = f32::NAN;
        assert!(calibration(&v).is_none());
    }

    #[test]
    fn search_moves_toward_known_optimum_and_preserves_tied_parameters() {
        let result = fit(|c| {
            let target = Calibration::default().base_exposure_ev - 0.3;
            Ok(f64::from((c.base_exposure_ev - target).abs()))
        })
        .unwrap();
        assert_eq!(result[0], -0.75);
        assert!(result[1..].iter().all(|x| *x == 0.));
    }
}
