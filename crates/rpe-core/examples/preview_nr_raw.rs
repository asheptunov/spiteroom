//! Headless V2 manual NR probe. See docs/preview-nr-performance.md.
//! No catalog, GUI, files written or filenames in the JSONL output.
use rpe_core::{CpuRenderer, DecodedRaw, DevelopSettings, RenderParams, WorkingImage};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const USAGE: &str = "preview_nr_raw [--repeats 1..50] [--fit-only] RAW [RAW ...]";
const CANCEL_AFTER: Duration = Duration::from_millis(10);

struct Options {
    repeats: usize,
    fit_only: bool,
    paths: Vec<PathBuf>,
}

fn options(mut args: impl Iterator<Item = OsString>) -> Result<Options, &'static str> {
    let mut opts = Options {
        repeats: 5,
        fit_only: false,
        paths: vec![],
    };
    while let Some(arg) = args.next() {
        if arg == "--fit-only" {
            opts.fit_only = true;
        } else if arg == "--repeats" {
            let n = args.next().ok_or(USAGE)?;
            opts.repeats = n
                .to_str()
                .and_then(|s| s.parse().ok())
                .filter(|n| (1..=50).contains(n))
                .ok_or(USAGE)?;
        } else if arg == "--" {
            opts.paths.extend(args.map(PathBuf::from));
            break;
        } else if arg.to_string_lossy().starts_with('-') {
            return Err(USAGE);
        } else {
            opts.paths.push(arg.into());
        }
    }
    if opts.paths.is_empty() {
        return Err(USAGE);
    }
    Ok(opts)
}

fn rss() -> Option<usize> {
    memory_stats::memory_stats().map(|s| s.physical_mem)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

// Keep thread startup, joins, RSS calls and reporting outside the timed path.
// A sampled maximum is a lower bound on the actual peak.
fn measure<T>(mut event: Value, run: impl FnOnce() -> T) -> (Value, T) {
    thread::scope(|scope| {
        let before = rss();
        let (stop, rx) = mpsc::channel::<()>();
        let sampler = scope.spawn(move || {
            let mut peak = before;
            while rx.recv_timeout(Duration::from_millis(5)) == Err(mpsc::RecvTimeoutError::Timeout)
            {
                peak = peak.max(rss());
            }
            peak
        });
        let start = Instant::now();
        let result = run();
        let elapsed = start.elapsed();
        let after = rss();
        drop(stop);
        event["ms"] = json!(ms(elapsed));
        event["rss_before"] = json!(before);
        event["rss_end"] = json!(after);
        event["rss_peak"] = json!(sampler.join().unwrap().max(after));
        (event, result)
    })
}

fn edits(color: f32, luma: f32) -> DevelopSettings {
    let mut edit = DevelopSettings {
        color_nr: color,
        luma_nr: luma,
        ..Default::default()
    };
    edit.upgrade_process();
    edit
}

struct Pass<'a> {
    asset: usize,
    view: &'static str,
    ds: usize,
    cpu: &'a CpuRenderer,
    raw: &'a DecodedRaw,
}

impl Pass<'_> {
    fn event(&self, kind: &str) -> Value {
        json!({"asset":self.asset, "view":self.view, "ds":self.ds, "kind":kind})
    }

    fn render(&self, head: &WorkingImage, kind: &str, edit: &DevelopSettings) -> u64 {
        let cancel = AtomicBool::new(false);
        let (mut row, frame) = measure(self.event(kind), || {
            self.cpu
                .render_working(head, self.raw, edit, Some(&cancel))
                .expect("render failed")
        });
        let start = Instant::now();
        std::hint::black_box(frame.histogram(256));
        row["hist_ms"] = json!(ms(start.elapsed()));
        row["native_guide_bytes"] = json!(head.native_guide_bytes());
        row["color"] = json!(edit.color_nr);
        row["luma"] = json!(edit.luma_nr);
        println!("{row}");
        // Check replay after a superseded request without keeping a second
        // full frame resident or including the digest in the measurements.
        let mut hash = DefaultHasher::new();
        if matches!(kind, "first" | "resume") {
            frame.rgba.hash(&mut hash);
        }
        hash.finish()
    }

    fn cancel(&self, head: &WorkingImage) {
        let cancel = AtomicBool::new(false);
        let edit = edits(43., 70.);
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel::<()>();
            let flag = &cancel;
            let timer = scope.spawn(move || {
                rx.recv().unwrap();
                thread::sleep(CANCEL_AFTER);
                let signal = Instant::now();
                flag.store(true, Ordering::Relaxed);
                signal
            });
            let start = Instant::now();
            tx.send(()).unwrap();
            let output = self
                .cpu
                .render_working_checked(head, self.raw, &edit, Some(&cancel))
                .unwrap();
            let end = Instant::now();
            let signal = timer.join().unwrap();
            let mut row = self.event("cancel");
            row["ms"] = json!(ms(end - start));
            row["signal_ms"] = json!(ms(signal - start));
            row["cancelled"] = json!(output.is_none());
            row["after_signal_ms"] = json!(end.checked_duration_since(signal).map(ms));
            println!("{row}");
        });
    }

    fn run(&self, heads: &mut Vec<(usize, WorkingImage)>, repeats: usize) {
        // Mirror the Develop worker. A miss builds the new head before
        // evicting the oldest insertion. A hit does not reorder the pair.
        let baseline = edits(25., 50.);
        let hit = heads.iter().any(|(ds, _)| *ds == self.ds);
        let (mut row, ()) = measure(self.event("head"), || {
            if !hit {
                let p = RenderParams {
                    downsample: self.ds,
                    region: None,
                };
                let next = self
                    .cpu
                    .working_image_for_settings(self.raw, &p, &baseline, None)
                    .expect("head failed");
                if heads.len() == 2 {
                    heads.remove(0);
                }
                heads.push((self.ds, next));
            }
        });
        let (_, head) = heads.iter().find(|(ds, _)| *ds == self.ds).unwrap();
        row["hit"] = json!(hit);
        row["size"] = json!([head.width, head.height]);
        row["cached_rgb_bytes"] = json!(heads
            .iter()
            .map(|(_, h)| std::mem::size_of_val(h.camera_rgb()))
            .sum::<usize>());
        println!("{row}");
        // A stale head triggers a hidden rebuild inside the timed render.
        assert!(head.matches_demosaic(self.raw, &baseline));
        let expected = self.render(head, "first", &baseline);
        if repeats == 0 {
            return;
        }
        for slider in ["luma", "color"] {
            for i in 1..=repeats {
                let amount = 100. * i as f32 / repeats as f32;
                let edit = if slider == "luma" {
                    edits(25., amount)
                } else {
                    edits(amount, 50.)
                };
                self.render(head, slider, &edit);
            }
        }
        self.cancel(head);
        assert_eq!(
            self.render(head, "resume", &baseline),
            expected,
            "baseline changed after edits"
        );
    }
}

fn passes(proxy: usize, fit: usize, opts: &Options) -> Vec<(&'static str, usize, usize)> {
    let mut plan = vec![];
    if proxy > fit {
        plan.push(("proxy", proxy, opts.repeats));
    }
    plan.push(("fit", fit, opts.repeats));
    if !opts.fit_only && fit > 1 {
        plan.push(("zoom_proxy", proxy, 0));
        plan.push(("one_to_one", 1, opts.repeats));
        if proxy > fit {
            plan.push(("return_proxy", proxy, 0));
        }
        plan.push(("return_fit", fit, 0));
    }
    plan
}

fn run(opts: Options) -> Result<(), String> {
    let cpu = CpuRenderer::default();
    let mut heads = Vec::new();
    let mut previous = None;
    let recipe = edits(25., 50.);
    println!(
        "{}",
        json!({"kind":"config", "threads":rayon::current_num_threads(),
        "signed_color_guide":recipe.signed_color_guide, "smooth_mottling":recipe.smooth_mottling,
        "protect_color_fringes":recipe.protect_color_fringes, "preserve_point_colors":recipe.preserve_point_colors,
        "repeats":opts.repeats, "fit_only":opts.fit_only, "cancel_ms":ms(CANCEL_AFTER)})
    );
    for (index, path) in opts.paths.iter().enumerate() {
        let asset = index + 1;
        let (mut row, decoded) = measure(json!({"kind":"decode","asset":asset}), || {
            rpe_core::decode(path)
        });
        let raw = decoded.map_err(|_| format!("input {asset}: decode failed"))?;
        if !raw.metadata.is_renderable() {
            return Err(format!("input {asset}: unsupported mosaic"));
        }
        row["size"] = json!([raw.width, raw.height]);
        row["cfa_size"] = json!(raw.metadata.cfa_dims());
        println!("{row}");
        // Like ensure_decoded, retain the last photo and its heads until
        // the replacement has decoded successfully.
        drop(previous.take());
        heads.clear();
        let proxy = RenderParams::for_max_dim(&raw, 800).downsample;
        let fit = RenderParams::for_max_dim(&raw, 1600).downsample;
        for (view, ds, repeats) in passes(proxy, fit, &opts) {
            Pass {
                asset,
                view,
                ds,
                cpu: &cpu,
                raw: &raw,
            }
            .run(&mut heads, repeats);
        }
        previous = Some(raw);
    }
    drop(heads);
    drop(previous);
    println!("{}", json!({"kind":"released","rss_end":rss()}));
    Ok(())
}

fn main() -> Result<(), String> {
    let opts = options(std::env::args_os().skip(1))?;
    run(opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_or_pathless_commands_fail_early() {
        for args in [
            vec![],
            vec!["--repeats", "0", "raw"],
            vec!["--repeats", "51", "raw"],
            vec!["--unknown"],
        ] {
            assert!(options(args.into_iter().map(OsString::from)).is_err());
        }
    }

    #[test]
    fn switch_plan_matches_the_two_resolution_worker() {
        let opts = options(["--repeats", "3", "photo"].into_iter().map(OsString::from)).unwrap();
        assert_eq!(
            passes(9, 5, &opts),
            [
                ("proxy", 9, 3),
                ("fit", 5, 3),
                ("zoom_proxy", 9, 0),
                ("one_to_one", 1, 3),
                ("return_proxy", 9, 0),
                ("return_fit", 5, 0)
            ]
        );
        assert_eq!(passes(1, 1, &opts), [("fit", 1, 3)]);
        assert_eq!(
            passes(4, 4, &opts),
            [
                ("fit", 4, 3),
                ("zoom_proxy", 4, 0),
                ("one_to_one", 1, 3),
                ("return_fit", 4, 0)
            ]
        );
    }

    #[test]
    fn a_proxy_hit_does_not_reorder_the_two_cached_heads() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("tiny.dng");
        std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
        let raw = rpe_core::decode(&path).unwrap();
        let cpu = CpuRenderer::default();
        let mut heads = Vec::new();
        for ds in [4, 2, 4, 1] {
            Pass {
                asset: 1,
                view: "test",
                ds,
                cpu: &cpu,
                raw: &raw,
            }
            .run(&mut heads, 0);
        }
        assert_eq!(heads.len(), 2);
        assert_eq!((heads[0].0, heads[1].0), (2, 1));
        let mut current = DevelopSettings::default();
        assert!(current.upgrade_process());
        for (color, luma) in [(25., 50.), (43., 70.), (100., 50.), (25., 100.)] {
            current.color_nr = color;
            current.luma_nr = luma;
            assert_eq!(edits(color, luma), current);
            assert!(heads
                .iter()
                .all(|(_, h)| h.matches_demosaic(&raw, &current)));
        }
    }

    #[test]
    fn generated_mosaics_replay_after_edits_and_switches() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("tiny.dng");
        std::fs::write(&p, rpe_core::test_support::dcp_pair().0).unwrap();
        let opts = options(
            [
                "--fit-only".into(),
                "--repeats".into(),
                "1".into(),
                p.clone().into(),
                p.into(),
            ]
            .into_iter(),
        )
        .unwrap();
        assert!(opts.fit_only);
        assert_eq!(passes(6, 3, &opts), [("proxy", 6, 1), ("fit", 3, 1)]);
        run(opts).unwrap();
    }
}
