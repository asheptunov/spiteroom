//! Off-thread Select Subject (#176): fetch the segmentation model on first
//! use, render the photo's final frame, run inference, and hand back a baked
//! [`MaskGeometry::Raster`] component.
//!
//! Same one-shot worker shape as [`crate::update_check::UpdateChecker`] and
//! [`crate::export::Exporter`]: at most one in-flight job, `std::thread` +
//! `mpsc`, progress messages drained per-frame, the outcome surfaced exactly
//! once via `poll`. No async runtime.
//!
//! The worker renders its own final-frame RGB (decode + [`CpuRenderer`] at a
//! ~[`INFER_MAX_DIM`] downsample, the same self-contained pattern as
//! `export::run_export`) rather than borrowing the preview texture: the
//! preview may be a coarse proxy mid-drag, and inference wants a deterministic
//! input. The model's square coverage output spans the full `[0,1]²` final
//! frame — matching the non-aspect-preserving resize the reference
//! implementation feeds these models — so it bakes directly into a
//! [`MaskGeometry::Raster`] with no letterboxing bookkeeping.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use egui::Context;
use rpe_core::{
    decode, CombineOp, CpuRenderer, Crop, DevelopSettings, MaskGeometry, RenderParams, Renderer,
};

/// Long-side cap for the inference render. The model itself works at
/// `SUBJECT_MODEL.side` (1024), so decoding/rendering much finer is wasted.
const INFER_MAX_DIM: usize = 1024;

/// What the finished subject selection should become, and for which photo.
/// Both are captured at click time and validated when the result lands: the
/// user can switch photos or delete masks while inference runs, and a stale
/// result must never attach to the wrong image.
///
/// Not `Eq`: `anchor` carries `f32` fields (`Crop`), which can't implement it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubjectTarget {
    /// The photo the inference render was taken from.
    pub asset: rpe_catalog::AssetId,
    pub kind: SubjectTargetKind,
    /// The combine op to apply when landing as a component (issue #267:
    /// Add/Subtract/Intersect: Subject). Ignored for `NewMask`, whose single
    /// component is always the base.
    pub op: CombineOp,
    /// Select Background (#269): bake the *complement* of the subject coverage,
    /// so one click masks everything the subject model does **not** select.
    /// Uses the same model; only the bake is inverted.
    pub invert: bool,
    /// The crop active when inference was launched (#270): the frame the
    /// worker's render — and therefore the baked raster's grid — actually
    /// spans. Anchoring the landed component to this crop (rather than
    /// whatever crop is current when the result lands, up to ~a minute
    /// later) keeps the selection on the content it was segmented from.
    pub anchor: Crop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectTargetKind {
    /// A fresh single-component mask.
    NewMask,
    /// A combine component appended to the mask at this index.
    AddToMask(usize),
}

/// Progress heartbeat while the job runs, for the panel's status line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SubjectPhase {
    /// Downloading the model (first use only).
    Fetching { downloaded: u64, total: u64 },
    /// Building the inference session (one-time cost per app run).
    Loading,
    /// Decoding + rendering the photo for the model.
    Rendering,
    /// Running the model.
    Segmenting,
}

impl SubjectPhase {
    pub fn label(&self) -> String {
        match self {
            SubjectPhase::Fetching { downloaded, total } => {
                if *total > 0 {
                    format!(
                        "Downloading model… {}%",
                        (downloaded * 100 / total).min(100)
                    )
                } else {
                    "Downloading model…".into()
                }
            }
            SubjectPhase::Loading => "Preparing model…".into(),
            SubjectPhase::Rendering => "Rendering photo…".into(),
            SubjectPhase::Segmenting => "Selecting subject…".into(),
        }
    }
}

pub(crate) enum SubjectMsg {
    Phase(SubjectPhase),
    Done(MaskGeometry),
    Failed(String),
}

/// Drives one in-flight Select Subject job off the UI thread.
#[derive(Default)]
pub struct SubjectSelector {
    in_flight: Option<(Receiver<SubjectMsg>, SubjectTarget)>,
    phase: Option<SubjectPhase>,
}

impl SubjectSelector {
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// The current phase's status line, while busy.
    pub fn status(&self) -> Option<String> {
        self.in_flight.as_ref()?;
        self.phase.as_ref().map(|p| p.label())
    }

    /// Spawn the real job for `path` rendered with `settings`. A no-op while
    /// busy — the caller gates on [`Self::is_busy`].
    pub fn start(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        settings: DevelopSettings,
        target: SubjectTarget,
    ) {
        if self.in_flight.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        let invert = target.invert;
        thread::spawn(move || {
            let send = |msg: SubjectMsg| {
                let _ = tx.send(msg);
                ctx2.request_repaint();
            };
            match run_subject_job(&path, &settings, invert, &send) {
                Ok(geometry) => send(SubjectMsg::Done(geometry)),
                Err(e) => send(SubjectMsg::Failed(e)),
            }
        });
        self.in_flight = Some((rx, target));
        self.phase = None;
    }

    /// Drain progress and return the outcome exactly once, the frame the job
    /// finishes: `Ok((geometry, target))` on success, `Err(message)` on
    /// failure. `None` while running or idle.
    #[allow(clippy::type_complexity)]
    pub fn poll(&mut self) -> Option<Result<(MaskGeometry, SubjectTarget), String>> {
        let (rx, target) = self.in_flight.as_ref()?;
        let target = *target;
        loop {
            match rx.try_recv() {
                Ok(SubjectMsg::Phase(p)) => self.phase = Some(p),
                Ok(SubjectMsg::Done(geometry)) => {
                    self.in_flight = None;
                    self.phase = None;
                    return Some(Ok((geometry, target)));
                }
                Ok(SubjectMsg::Failed(e)) => {
                    self.in_flight = None;
                    self.phase = None;
                    return Some(Err(e));
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.in_flight = None;
                    self.phase = None;
                    return Some(Err("subject selection worker stopped".into()));
                }
            }
        }
    }
}

/// Where model weights live: a machine-local data dir (they're redownloadable
/// caches, not roaming preferences).
fn models_dir() -> PathBuf {
    crate::app_paths::data_dir().join("models")
}

/// The whole job, run on the worker thread. Fetches the model on first use
/// (pinned SHA-256, atomic finalize — see `rpe_ai::fetch`), renders the final
/// frame, segments, and bakes the coverage into a raster geometry.
fn run_subject_job(
    path: &std::path::Path,
    settings: &DevelopSettings,
    invert: bool,
    send: &impl Fn(SubjectMsg),
) -> Result<MaskGeometry, String> {
    use rpe_ai::SubjectBackend;

    let dir = models_dir();
    let spec = rpe_ai::SUBJECT_MODEL;
    if !rpe_ai::fetch::is_fetched(&spec, &dir) {
        send(SubjectMsg::Phase(SubjectPhase::Fetching {
            downloaded: 0,
            total: spec.bytes,
        }));
        // Report at ~1% granularity: every 64 KiB chunk would be thousands of
        // repaints for a 176 MB model.
        let mut last_pct = u64::MAX;
        rpe_ai::fetch::fetch_model(
            &ureq::Agent::new_with_defaults(),
            &spec,
            &dir,
            |p: rpe_ai::fetch::Progress| {
                let pct = (p.downloaded * 100).checked_div(p.total).unwrap_or(0);
                if pct != last_pct {
                    last_pct = pct;
                    send(SubjectMsg::Phase(SubjectPhase::Fetching {
                        downloaded: p.downloaded,
                        total: p.total,
                    }));
                }
            },
        )
        .map_err(|e| e.to_string())?;
    }

    send(SubjectMsg::Phase(SubjectPhase::Loading));
    let model_path = rpe_ai::fetch::model_path(&spec, &dir);
    let mut model =
        rpe_ai::SubjectModel::load(&model_path, spec.side).map_err(|e| e.to_string())?;

    send(SubjectMsg::Phase(SubjectPhase::Rendering));
    let decoded = decode(path).map_err(|e| e.to_string())?;
    let params = RenderParams::for_max_dim(&decoded, INFER_MAX_DIM);
    let out = CpuRenderer::default()
        .render(&decoded, settings, &params)
        .map_err(|e| e.to_string())?;
    let img = &out.image;
    // RGBA → tightly-packed RGB for the model.
    let mut rgb = Vec::with_capacity(img.width * img.height * 3);
    for px in img.rgba.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }

    send(SubjectMsg::Phase(SubjectPhase::Segmenting));
    let cov = model
        .segment(&rgb, img.width, img.height)
        .map_err(|e| e.to_string())?;
    let (w, h) = (cov.width as u32, cov.height as u32);
    Ok(if invert {
        // Select Background: the complement of the subject.
        MaskGeometry::raster_from_coverage_inverted(w, h, &cov.data)
    } else {
        MaskGeometry::raster_from_coverage(w, h, &cov.data)
    })
}

/// A [`SubjectSelector`] with a hand-driven worker end, so tests control
/// exactly when phases/outcomes arrive without a thread, model, or network.
#[cfg(test)]
pub(crate) fn hand_driven(target: SubjectTarget) -> (SubjectSelector, mpsc::Sender<SubjectMsg>) {
    let (tx, rx) = mpsc::channel();
    let selector = SubjectSelector {
        in_flight: Some((rx, target)),
        phase: None,
    };
    (selector, tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster_1x1() -> MaskGeometry {
        MaskGeometry::raster_from_coverage(1, 1, &[1.0])
    }

    #[test]
    fn poll_is_none_when_idle() {
        let mut s = SubjectSelector::default();
        assert!(!s.is_busy());
        assert!(s.poll().is_none());
        assert!(s.status().is_none());
    }

    fn target(kind: SubjectTargetKind) -> SubjectTarget {
        SubjectTarget {
            asset: 7,
            kind,
            op: CombineOp::Add,
            invert: false,
            anchor: Crop::default(),
        }
    }

    #[test]
    fn phases_update_status_then_done_surfaces_once_with_target() {
        let (mut s, tx) = hand_driven(target(SubjectTargetKind::AddToMask(2)));
        assert!(s.is_busy());

        tx.send(SubjectMsg::Phase(SubjectPhase::Segmenting))
            .unwrap();
        assert!(s.poll().is_none());
        assert_eq!(s.status().as_deref(), Some("Selecting subject…"));

        tx.send(SubjectMsg::Done(raster_1x1())).unwrap();
        match s.poll() {
            Some(Ok((
                MaskGeometry::Raster {
                    width: 1,
                    height: 1,
                    ..
                },
                t,
            ))) => {
                assert_eq!(t, target(SubjectTargetKind::AddToMask(2)));
            }
            other => panic!("expected Done with target, got {other:?}"),
        }
        assert!(!s.is_busy());
        assert!(s.poll().is_none(), "outcome surfaces exactly once");
    }

    #[test]
    fn failure_and_disconnect_surface_as_errors() {
        let (mut s, tx) = hand_driven(target(SubjectTargetKind::NewMask));
        tx.send(SubjectMsg::Failed("no dice".into())).unwrap();
        assert_eq!(s.poll(), Some(Err("no dice".into())));

        let (mut s, tx) = hand_driven(target(SubjectTargetKind::NewMask));
        drop(tx);
        assert!(matches!(s.poll(), Some(Err(_))));
        assert!(!s.is_busy());
    }

    #[test]
    fn fetch_percentage_label_formats() {
        let p = SubjectPhase::Fetching {
            downloaded: 50,
            total: 200,
        };
        assert_eq!(p.label(), "Downloading model… 25%");
    }

    #[test]
    fn background_target_carries_the_invert_flag_through_to_the_outcome() {
        // Select Background sets invert on the target; the flag survives the
        // worker round-trip so the same start/poll plumbing serves both modes.
        let bg = SubjectTarget {
            asset: 7,
            kind: SubjectTargetKind::NewMask,
            op: CombineOp::Add,
            invert: true,
            anchor: Crop::default(),
        };
        let (mut s, tx) = hand_driven(bg);
        tx.send(SubjectMsg::Done(raster_1x1())).unwrap();
        match s.poll() {
            Some(Ok((_, t))) => assert!(t.invert, "background target must report invert=true"),
            other => panic!("expected Done, got {other:?}"),
        }
    }

    #[test]
    fn start_is_a_no_op_while_busy() {
        let (mut s, _tx) = hand_driven(target(SubjectTargetKind::NewMask));
        let ctx = Context::default();
        s.start(
            &ctx,
            PathBuf::from("/nonexistent"),
            DevelopSettings::default(),
            target(SubjectTargetKind::NewMask),
        );
        // Still the hand-driven receiver: polling yields nothing rather than a
        // real worker's immediate decode failure.
        assert!(s.poll().is_none());
    }
}
