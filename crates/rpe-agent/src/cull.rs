//! Find bursts and suggest which frames to keep.
//!
//! Only photos of the same moment are compared. A photo on its own is never
//! judged, because sharpness means nothing without something to compare.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDateTime};
use rpe_catalog::{Asset, AssetId, Flag};

use crate::measure::Measurement;

/// Layouts differing by more than this many of 64 bits are different pictures.
const SAME_SCENE: u32 = 22;
/// Within a burst, a layout this far from where the scene began starts another.
const NEW_SCENE: u32 = 12;
/// Two frames this close are equally sharp as far as this can tell.
const CLOSE_CALL: f32 = 0.92;

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Longest pause between two frames of one burst, in seconds.
    pub gap: f64,
    /// Reject frames with less than this share of the best frame's sharpness.
    pub reject_below: f32,
    /// Also reject fine frames beyond this many of the best.
    pub keep_best: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            gap: 1.0,
            reject_below: 0.6,
            keep_best: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub id: AssetId,
    pub flag: Flag,
    /// Sharpness as a share of the best frame's.
    pub relative: f32,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// One verdict per frame, best first.
    Judged(Vec<Verdict>),
    /// The user has already flagged or rated a frame here, so it is left alone.
    AlreadyReviewed,
    /// Some frames have not been measured.
    NotMeasured,
}

/// Group photos taken by one camera in quick succession, in capture order.
/// Photos without a capture time are left out, except frames of one file.
pub fn bursts<'a>(assets: &[&'a Asset], gap: f64) -> Vec<Vec<&'a Asset>> {
    let mut sorted: Vec<_> = assets.iter().map(|a| (taken_at(a), *a)).collect();
    sorted.sort_by(|(ta, a), (tb, b)| {
        (
            &a.metadata.make,
            &a.metadata.model,
            ta,
            &a.filename,
            a.frame_index,
        )
            .cmp(&(
                &b.metadata.make,
                &b.metadata.model,
                tb,
                &b.filename,
                b.frame_index,
            ))
    });
    let mut out: Vec<Vec<&Asset>> = Vec::new();
    let mut last: Option<(Option<CaptureTime>, &Asset)> = None;
    for (time, asset) in sorted {
        let joins = last.is_some_and(|(last_time, prev)| {
            let near = match (last_time, time) {
                (Some(CaptureTime::Local(a)), Some(CaptureTime::Local(b)))
                | (Some(CaptureTime::Utc(a)), Some(CaptureTime::Utc(b))) => {
                    (b - a).num_milliseconds() as f64 <= gap * 1000.0
                }
                _ => false,
            };
            prev.metadata.make == asset.metadata.make
                && prev.metadata.model == asset.metadata.model
                && (prev.path == asset.path || near)
        });
        match out.last_mut() {
            Some(burst) if joins => burst.push(asset),
            _ => out.push(vec![asset]),
        }
        last = Some((time, asset));
    }
    out.retain(|b| b.len() > 1);
    out
}

// Without an offset we cannot place a camera clock on the UTC timeline.
// Keep these two sets separate when sorting and comparing frames.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CaptureTime {
    Local(NaiveDateTime),
    Utc(NaiveDateTime),
}

fn taken_at(asset: &Asset) -> Option<CaptureTime> {
    let text = asset.captured_at.as_deref()?;
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(CaptureTime::Utc(time.naive_utc()));
    }
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f"))
        .ok()
        .map(CaptureTime::Local)
}

/// Whether the user has already flagged or rated a frame.
pub fn reviewed(burst: &[&Asset]) -> bool {
    burst
        .iter()
        .any(|a| a.cull.flag != Flag::Unflagged || a.cull.rating > 0)
}

/// Split a burst where the camera moved on to something else, so each frame is
/// compared with frames of the same view. None if a frame hasn't been measured.
pub fn scenes<'a>(
    burst: &[&'a Asset],
    measured: &HashMap<AssetId, Measurement>,
) -> Option<Vec<Vec<&'a Asset>>> {
    let mut out: Vec<Vec<&Asset>> = Vec::new();
    let mut began = 0;
    for asset in burst {
        let layout = measured.get(&asset.id)?.layout;
        match out.last_mut() {
            Some(scene) if (layout ^ began).count_ones() <= NEW_SCENE => scene.push(asset),
            _ => {
                began = layout;
                out.push(vec![asset]);
            }
        }
    }
    Some(out)
}

pub fn judge(
    burst: &[&Asset],
    measured: &HashMap<AssetId, Measurement>,
    options: Options,
) -> Outcome {
    if reviewed(burst) {
        return Outcome::AlreadyReviewed;
    }
    let mut frames = Vec::with_capacity(burst.len());
    for asset in burst {
        let Some(m) = measured.get(&asset.id) else {
            return Outcome::NotMeasured;
        };
        // Lost highlights can't be recovered, so they count against a frame.
        let score = m.sharpness * (1.0 - (m.tone.blown * 2.0).min(0.5));
        frames.push((asset.id, m, score));
    }
    frames.sort_by(|a, b| b.2.total_cmp(&a.2));
    let (_, best, top) = frames[0];
    let verdicts = frames
        .iter()
        .enumerate()
        .map(|(place, (id, m, score))| {
            let relative = if top > 0.0 { score / top } else { 1.0 };
            let percent = (relative * 100.0).round();
            let similar = (m.layout ^ best.layout).count_ones() <= SAME_SCENE;
            let (flag, reason) = if place == 0 {
                let tied = frames.get(1).is_some_and(|f| f.2 >= CLOSE_CALL * top);
                let note = if tied { ", but it's a close call" } else { "" };
                (Flag::Pick, format!("Sharpest of {}{note}", frames.len()))
            } else if !similar {
                let reason = "Framed differently from the best frame, so not compared";
                (Flag::Unflagged, reason.into())
            } else if relative < options.reject_below {
                let reason = format!("Softer: {percent}% of the best frame's detail");
                (Flag::Reject, reason)
            } else if options.keep_best.is_some_and(|n| place >= n) {
                let reason = format!("Similar to the best frame, with {percent}% of its detail");
                (Flag::Reject, reason)
            } else {
                (
                    Flag::Unflagged,
                    format!("Usable: {percent}% of the best frame's detail"),
                )
            };
            Verdict {
                id: *id,
                flag,
                relative,
                reason,
            }
        })
        .collect();
    Outcome::Judged(verdicts)
}

#[cfg(test)]
#[path = "cull_tests.rs"]
mod tests;
