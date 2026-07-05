//! Criterion benches for the two hot engine paths — RAW **decode** and the
//! **render** pipeline — plus the demosaic head/tail split from #83, so a
//! regression in either the one-time demosaic *head* or the per-edit *tail*
//! surfaces independently instead of hiding inside one fused number.
//!
//! Real RAWs drive these: decode and demosaic cost is data-dependent (sensor
//! size, CFA layout, compression), so synthetic buffers wouldn't track what
//! actually regresses. They're gated on the same `samples/` fixtures as the
//! tests — a missing fixture is skipped (that case simply isn't registered), so
//! `cargo bench` still runs, with fewer cases, on a machine without them.
//!
//! Run locally:  `cargo bench -p rpe-core`
//! Save/compare a baseline (regression tracking):
//!   `cargo bench -p rpe-core -- --save-baseline before`
//!   …make a change…
//!   `cargo bench -p rpe-core -- --baseline before`

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};

use rpe_core::test_support::samples_dir;
use rpe_core::{decode, CpuRenderer, DevelopSettings, RenderParams, Renderer};

/// Fixtures to bench when present. The two demosaic paths carry the most
/// signal — Bayer (`canon.CR2`) and X-Trans (`fuji_xt1.RAF`) — the rest round
/// out decode coverage across containers.
const FIXTURES: &[&str] = &["canon.CR2", "fuji_xt1.RAF", "sigma_fp.DNG", "nikon_d2h.NEF"];

/// The demosaic paths worth benching end-to-end (Bayer + X-Trans).
const RENDER_FIXTURES: &[&str] = &["canon.CR2", "fuji_xt1.RAF"];

/// Longest-side cap for the render benches — the interactive develop preview's
/// working resolution (rpe-gui's `PREVIEW_MAX_DIM`), i.e. the render latency
/// #83 targeted. Full-res decode is measured separately by `bench_decode`.
const PREVIEW_MAX_DIM: usize = 1600;

/// Resolve a fixture path, or `None` when it isn't staged under `samples/`.
fn present(name: &str) -> Option<PathBuf> {
    let p = samples_dir().join(name);
    p.exists().then_some(p)
}

/// Decode throughput per format — bytes of RAW file parsed per iteration.
fn bench_decode(c: &mut Criterion) {
    let mut group = c.benchmark_group("decode");
    for &name in FIXTURES {
        let Some(path) = present(name) else { continue };
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        group.throughput(Throughput::Bytes(bytes));
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            b.iter(|| decode(black_box(&path)).expect("decode"))
        });
    }
    group.finish();
}

/// Render throughput as output pixels/iteration, split three ways per fixture:
/// `full` (the whole pipeline), `head` (the one-time demosaic that #83 caches),
/// and `tail` (the per-edit work a slider drag re-runs against a cached head).
fn bench_render(c: &mut Criterion) {
    let renderer = CpuRenderer::default();
    let settings = DevelopSettings::default();

    for &name in RENDER_FIXTURES {
        let Some(path) = present(name) else { continue };
        let raw = decode(&path).expect("decode");
        let params = RenderParams::for_max_dim(&raw, PREVIEW_MAX_DIM);
        let head = renderer
            .working_image(&raw, &params, None)
            .expect("head render");
        let out_pixels = (head.width * head.height) as u64;

        let mut group = c.benchmark_group(format!("render/{name}"));
        group.throughput(Throughput::Elements(out_pixels));

        // The whole pipeline from a decoded RAW (decode is excluded — measured
        // by `bench_decode`). This is what a cold, uncached edit costs.
        group.bench_function("full", |b| {
            b.iter(|| {
                renderer
                    .render(black_box(&raw), &settings, &params)
                    .expect("render")
            })
        });

        // The demosaic head: paid once per (asset, resolution) and cached.
        group.bench_function("head", |b| {
            b.iter(|| {
                renderer
                    .working_image(black_box(&raw), &params, None)
                    .expect("head render")
            })
        });

        // The settings-dependent tail against a cached head: the slider-drag
        // hot path #83 optimized. Reruns the cheap develop stages only.
        group.bench_function("tail", |b| {
            b.iter(|| {
                renderer
                    .render_working(black_box(&head), &raw, &settings, None)
                    .expect("tail render")
            })
        });

        group.finish();
    }
}

criterion_group!(benches, bench_decode, bench_render);
criterion_main!(benches);
