//! Off-thread Select Subject (#176): fetch the segmentation model on first
//! use, render the photo's final frame, run inference, and hand back a baked
//! [`MaskGeometry::Raster`] component.
//!
//! One job runs at a time, with progress and a single result drained by poll.
//!
//! The worker renders its own final-frame RGB (decode + [`rpe_core::CpuRenderer`] at a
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
    raw::decode_editable, CombineOp, Crop, DevelopSettings, MaskGeometry, RasterSource,
    RenderParams, Renderer,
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
    /// Which AI selection to run (#236). `AiTarget::Background` bakes the
    /// *complement* of the subject coverage (#269) — one click masks
    /// everything the subject model does **not** select, using the same
    /// model with only the bake direction inverted.
    pub ai: AiTarget,
    /// The crop active when inference was launched (#270): the frame the
    /// worker's render — and therefore the baked raster's grid — actually
    /// spans. Anchoring the landed component to this crop (rather than
    /// whatever crop is current when the result lands, up to ~a minute
    /// later) keeps the selection on the content it was segmented from.
    pub anchor: Crop,
}

/// What the AI should select. `Subject`/`Background` run the ISNet
/// salient-object model (#176, #269); the rest run the shared ADE20K semantic
/// model (#236), where each is a set of class indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiTarget {
    Subject,
    /// The complement of `Subject` — same model, inverted bake.
    Background,
    Semantic(rpe_ai::SemanticTarget),
}

impl AiTarget {
    /// Every target, in the order the "AI Select" menu lists them: the two
    /// salient-object entries first (they predate the semantic model and are
    /// what most photos want), then the scene classes.
    pub const ALL: [AiTarget; 8] = [
        AiTarget::Subject,
        AiTarget::Background,
        AiTarget::Semantic(rpe_ai::SemanticTarget::Sky),
        AiTarget::Semantic(rpe_ai::SemanticTarget::Vegetation),
        AiTarget::Semantic(rpe_ai::SemanticTarget::Water),
        AiTarget::Semantic(rpe_ai::SemanticTarget::Building),
        AiTarget::Semantic(rpe_ai::SemanticTarget::Person),
        AiTarget::Semantic(rpe_ai::SemanticTarget::Ground),
    ];

    pub(crate) const GALLERY: [Self; 3] = [
        Self::Subject,
        Self::Background,
        Self::Semantic(rpe_ai::SemanticTarget::Sky),
    ];
    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            AiTarget::Subject => "Subject",
            AiTarget::Background => "Background",
            AiTarget::Semantic(t) => t.label(),
        }
    }

    /// Hover text explaining what the entry selects.
    pub fn tooltip(self) -> &'static str {
        match self {
            AiTarget::Subject => "Select the main subject in the photo",
            AiTarget::Background => "Select everything outside the detected subject",
            AiTarget::Semantic(t) => match t {
                rpe_ai::SemanticTarget::Sky => "Select the sky",
                rpe_ai::SemanticTarget::Vegetation => "Select trees, grass, and plants",
                rpe_ai::SemanticTarget::Water => "Select water, sea, river, and lake",
                rpe_ai::SemanticTarget::Building => "Select buildings and houses",
                rpe_ai::SemanticTarget::Person => "Select people",
                rpe_ai::SemanticTarget::Ground => "Select ground, road, sidewalk, sand, and land",
            },
        }
    }

    /// The label stored on the baked raster so the mask list can name it.
    pub fn raster_source(self) -> RasterSource {
        match self {
            AiTarget::Subject => RasterSource::Subject,
            AiTarget::Background => RasterSource::Background,
            AiTarget::Semantic(t) => match t {
                rpe_ai::SemanticTarget::Sky => RasterSource::Sky,
                rpe_ai::SemanticTarget::Vegetation => RasterSource::Vegetation,
                rpe_ai::SemanticTarget::Water => RasterSource::Water,
                rpe_ai::SemanticTarget::Building => RasterSource::Building,
                rpe_ai::SemanticTarget::Person => RasterSource::Person,
                rpe_ai::SemanticTarget::Ground => RasterSource::Ground,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectTargetKind {
    /// A fresh single-component mask.
    NewMask,
    /// A combine component appended to the mask at this index.
    AddToMask(usize),
    /// A new selection for an AI component that is already there.
    Replace { mask: usize, component: usize },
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
            SubjectPhase::Segmenting => "Selecting…".into(),
        }
    }

    /// The status line, naming the target being selected so the eight menu
    /// entries don't all report "Selecting subject…".
    pub fn label_for(&self, ai: AiTarget) -> String {
        match self {
            SubjectPhase::Segmenting => format!("Selecting {}…", ai.label().to_lowercase()),
            other => other.label(),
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

    pub(crate) fn download_progress(&self) -> Option<(u64, u64)> {
        match self.phase.filter(|_| self.is_busy())? {
            SubjectPhase::Fetching { downloaded, total } if total > 0 => Some((downloaded, total)),
            _ => None,
        }
    }

    /// The current phase's status line, while busy.
    pub fn status(&self) -> Option<String> {
        let (_, target) = self.in_flight.as_ref()?;
        let ai = target.ai;
        self.phase.as_ref().map(|p| p.label_for(ai))
    }

    /// Spawn the real job for `path` rendered with `settings`. A no-op while
    /// busy — the caller gates on [`Self::is_busy`].
    pub fn start(
        &mut self,
        ctx: &Context,
        (path, frame): (PathBuf, u32),
        catalog: Option<&std::path::Path>,
        settings: DevelopSettings,
        target: SubjectTarget,
    ) {
        if self.in_flight.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        let ai = target.ai;
        let catalog = catalog.map(std::path::Path::to_owned);
        thread::spawn(move || {
            let send = |msg: SubjectMsg| {
                let _ = tx.send(msg);
                ctx2.request_repaint();
            };
            match run_subject_job((&path, frame), catalog.as_deref(), &settings, ai, &send) {
                Ok(geometry) => send(SubjectMsg::Done(geometry.with_frame(frame))),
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

#[cfg(not(test))]
use rpe_ai::fetch::selection_models_dir as models_dir;

#[cfg(test)]
fn models_dir() -> PathBuf {
    crate::app_paths::data_dir().join("models")
}

/// The whole job, run on the worker thread. Fetches the model on first use
/// (pinned SHA-256, atomic finalize — see `rpe_ai::fetch`), renders the final
/// frame, segments, and bakes the coverage into a raster geometry.
fn run_subject_job(
    (path, frame): (&std::path::Path, u32),
    catalog: Option<&std::path::Path>,
    settings: &DevelopSettings,
    ai: AiTarget,
    send: &impl Fn(SubjectMsg),
) -> Result<MaskGeometry, String> {
    use rpe_ai::{SemanticBackend, SubjectBackend};

    let dir = models_dir();
    // Each target picks its own model; the fetch/load/render/segment shape is
    // identical either way.
    let spec = match ai {
        AiTarget::Subject | AiTarget::Background => rpe_ai::SUBJECT_MODEL,
        AiTarget::Semantic(_) => rpe_ai::SEMANTIC_MODEL,
    };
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
    // Load eagerly per job, as Select Subject already does: session build is the
    // expensive part, but a mask is a one-shot user action, not a hot path.
    let mut loaded = match ai {
        AiTarget::Subject | AiTarget::Background => LoadedModel::Subject(Box::new(
            rpe_ai::SubjectModel::load(&model_path, spec.side).map_err(|e| e.to_string())?,
        )),
        AiTarget::Semantic(_) => LoadedModel::Semantic(Box::new(
            rpe_ai::SemanticModel::load(&model_path, spec.side, spec.mean, spec.std)
                .map_err(|e| e.to_string())?,
        )),
    };

    send(SubjectMsg::Phase(SubjectPhase::Rendering));
    let decoded = decode_editable(path, frame as usize).map_err(|e| e.to_string())?;
    let params = RenderParams::for_max_dim(&decoded, INFER_MAX_DIM);
    let out = rpe_catalog::dcp::renderer_for(catalog, &decoded, path, settings)
        .map_err(|e| e.to_string())?
        .render(&decoded, settings, &params)
        .map_err(|e| e.to_string())?;
    let img = &out.image;
    // RGBA → tightly-packed RGB for the model.
    let mut rgb = Vec::with_capacity(img.width * img.height * 3);
    for px in img.rgba.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }

    send(SubjectMsg::Phase(SubjectPhase::Segmenting));
    let cov = match (&mut loaded, ai) {
        (LoadedModel::Subject(m), _) => m.segment(&rgb, img.width, img.height),
        (LoadedModel::Semantic(m), AiTarget::Semantic(t)) => {
            m.segment_classes(&rgb, img.width, img.height, t.classes())
        }
        // Unreachable: `loaded` is chosen from `ai` a few lines above.
        (LoadedModel::Semantic(_), other) => {
            return Err(format!("{} does not use the semantic model", other.label()))
        }
    }
    .map_err(|e| e.to_string())?;

    let (w, h) = (cov.width as u32, cov.height as u32);
    let source = Some(ai.raster_source());
    Ok(if matches!(ai, AiTarget::Background) {
        // Select Background: the complement of the subject.
        MaskGeometry::raster_from_coverage_inverted_with_source(w, h, &cov.data, source)
    } else {
        MaskGeometry::raster_from_coverage_with_source(w, h, &cov.data, source)
    })
}

/// The concrete model a job loaded, so the segment step can dispatch without
/// boxing behind a shared trait the two backends don't have.
enum LoadedModel {
    Subject(Box<rpe_ai::SubjectModel>),
    Semantic(Box<rpe_ai::SemanticModel>),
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
    fn shared_selection_cache_matches_the_app_data_directory() {
        let data = crate::app_paths::data_dir_from(
            std::env::var_os("LOCALAPPDATA"),
            std::env::var_os("XDG_DATA_HOME"),
            std::env::var_os("HOME"),
        );
        assert_eq!(rpe_ai::fetch::selection_models_dir(), data.join("models"));
        assert_eq!(models_dir(), crate::app_paths::data_dir().join("models"));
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
            ai: AiTarget::Subject,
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
    fn every_ai_target_survives_the_worker_round_trip() {
        // The chosen target rides SubjectTarget through the off-thread job, so
        // the outcome knows which model ran and how to label the raster. All
        // eight menu entries, not just the two that predate #236 — including
        // Background, whose invert semantics now live entirely in `ai`
        // (#270 added `anchor` alongside it).
        for ai in AiTarget::ALL {
            let t0 = SubjectTarget {
                asset: 7,
                kind: SubjectTargetKind::NewMask,
                op: CombineOp::Add,
                ai,
                anchor: Crop::default(),
            };
            let (mut s, tx) = hand_driven(t0);
            tx.send(SubjectMsg::Done(raster_1x1())).unwrap();
            match s.poll() {
                Some(Ok((_, t))) => assert_eq!(t.ai, ai, "{} did not survive", ai.label()),
                other => panic!("expected Done for {}, got {other:?}", ai.label()),
            }
        }
    }

    #[test]
    fn semantic_targets_carry_their_ade20k_classes() {
        // Sky is the marquee target and its index is easy to get wrong (the
        // canonical CSV is 1-based, the tensor is 0-based).
        let AiTarget::Semantic(sky) = AiTarget::Semantic(rpe_ai::SemanticTarget::Sky) else {
            unreachable!()
        };
        assert_eq!(sky.classes(), &[2]);
    }

    #[test]
    fn each_target_maps_to_its_own_raster_source_label() {
        // The mask list names a raster by its source, so the mapping must be
        // total and must not collapse two targets onto one label.
        let mut labels: Vec<&str> = Vec::new();
        for ai in AiTarget::ALL {
            let label = ai.raster_source().label();
            assert_eq!(label, ai.label(), "menu and mask-list labels must agree");
            assert!(!labels.contains(&label), "duplicate label {label}");
            labels.push(label);
        }
        assert_eq!(labels.len(), 8);
    }

    #[test]
    fn the_status_line_names_the_target_being_selected() {
        let sky = AiTarget::Semantic(rpe_ai::SemanticTarget::Sky);
        assert_eq!(SubjectPhase::Segmenting.label_for(sky), "Selecting sky…");
        assert_eq!(
            SubjectPhase::Segmenting.label_for(AiTarget::Subject),
            "Selecting subject…"
        );
        // Non-segmenting phases are target-independent.
        assert_eq!(SubjectPhase::Loading.label_for(sky), "Preparing model…");
    }

    #[test]
    fn start_is_a_no_op_while_busy() {
        let (mut s, _tx) = hand_driven(target(SubjectTargetKind::NewMask));
        let ctx = Context::default();
        s.start(
            &ctx,
            (PathBuf::from("/nonexistent"), 0),
            None,
            DevelopSettings::default(),
            target(SubjectTargetKind::NewMask),
        );
        // Still the hand-driven receiver: polling yields nothing rather than a
        // real worker's immediate decode failure.
        assert!(s.poll().is_none());
    }
}
