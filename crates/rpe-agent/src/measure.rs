//! Measure many photos within a time limit, remembering the results.
//!
//! An agent's tool call must answer in reasonable time, so a large request
//! returns what it finished. Calling again picks up where it stopped.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use rayon::prelude::*;
use rpe_catalog::{Asset, AssetId};
use serde::{Deserialize, Serialize};

use crate::pixels::{Luma, Tone};

/// Longer side that sharpness is judged at. Large enough to show a slightly
/// missed focus, small enough to go through a shoot quickly.
const JUDGED_AT: usize = 2400;
/// Decoded photos are large, so only a few are held at a time.
const AT_ONCE: usize = 4;
/// Change this when a measurement changes meaning, so old results are ignored.
const FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub sharpness: f32,
    pub layout: u64,
    pub tone: Tone,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    format: u32,
    photos: HashMap<String, Measurement>,
}

/// Results so far for one catalog, saved beside it.
pub struct Measurements {
    file: Option<PathBuf>,
    saved: Saved,
    pool: rayon::ThreadPool,
}

/// What one request managed to measure.
#[derive(Default)]
pub struct Measured {
    pub photos: HashMap<AssetId, Measurement>,
    pub failed: Vec<(AssetId, String)>,
    /// Photos not reached before the time limit.
    pub waiting: usize,
}

impl Measurements {
    pub fn open(folder: Option<&Path>) -> Result<Measurements> {
        let file = folder.map(|f| f.join("measurements.json"));
        // Results can always be measured again, so an unreadable file is not an error.
        let saved = file
            .as_deref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
            .filter(|s| s.format == FORMAT)
            .unwrap_or(Saved {
                format: FORMAT,
                ..Default::default()
            });
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(AT_ONCE)
            .build()?;
        Ok(Measurements { file, saved, pool })
    }

    /// Run `f` on the threads set aside for decoding.
    pub fn run<T: Send>(&self, f: impl FnOnce() -> T + Send) -> T {
        self.pool.install(f)
    }

    pub fn photos(&mut self, assets: &[&Asset], limit: Duration) -> Result<Measured> {
        let started = Instant::now();
        let rolls = rolls(assets);
        let mut out = Measured::default();
        let mut todo = Vec::new();
        for asset in assets {
            match self
                .saved
                .photos
                .get(&key(asset, rolls.contains(asset.path.as_path())))
            {
                Some(m) => drop(out.photos.insert(asset.id, m.clone())),
                None => todo.push(*asset),
            }
        }
        let mut learned = false;
        let mut done = 0;
        for batch in todo.chunks(AT_ONCE) {
            if started.elapsed() >= limit {
                break;
            }
            let results: Vec<_> = self.run(|| {
                batch
                    .par_iter()
                    .map(|a| (*a, measure(a, rolls.contains(a.path.as_path()))))
                    .collect()
            });
            done += results.len();
            for (asset, result) in results {
                match result {
                    Ok(m) => {
                        let roll = rolls.contains(asset.path.as_path());
                        self.saved.photos.insert(key(asset, roll), m.clone());
                        out.photos.insert(asset.id, m);
                        learned = true;
                    }
                    Err(e) => out.failed.push((asset.id, format!("{e:#}"))),
                }
            }
        }
        out.waiting = todo.len() - done;
        if learned {
            self.save()?;
        }
        Ok(out)
    }

    fn save(&self) -> Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        crate::write_file(file, &serde_json::to_vec(&self.saved)?)
    }
}

/// Built-in previews and developed frames have different detail, so their
/// results are kept apart.
fn key(asset: &Asset, roll: bool) -> String {
    let source = if roll { "frame" } else { "photo" };
    format!("{}#{}:{source}", asset.content_hash, asset.frame_index)
}

/// Files holding several of these photos. Their built-in preview shows only
/// the first frame, so each frame has to be developed instead.
fn rolls<'a>(assets: &[&'a Asset]) -> HashSet<&'a Path> {
    let mut seen = HashSet::new();
    assets
        .iter()
        .filter(|a| !seen.insert(a.path.as_path()) || a.frame_index > 0)
        .map(|a| a.path.as_path())
        .collect()
}

fn measure(asset: &Asset, roll: bool) -> Result<Measurement> {
    let embedded = if roll {
        None
    } else {
        rpe_core::embedded_preview(&asset.path)
            .ok()
            .flatten()
            // A thumbnail is too small to judge focus.
            .filter(|p| p.width.max(p.height) >= 1000)
    };
    let picture = match embedded {
        Some(p) => p,
        None => rpe_core::render_preview_frame(&asset.path, asset.frame_index as usize, JUDGED_AT)
            .with_context(|| format!("couldn't read {}", asset.display_name()))?,
    };
    let (w, h) = (picture.width as usize, picture.height as usize);
    if w == 0 || h == 0 {
        return Err(anyhow!("{} has an empty preview", asset.display_name()));
    }
    let luma = Luma::from_rgba(w, h, &picture.rgba, JUDGED_AT);
    Ok(Measurement {
        sharpness: luma.sharpness(),
        layout: luma.layout(),
        tone: Tone::of(&picture.rgba),
    })
}
