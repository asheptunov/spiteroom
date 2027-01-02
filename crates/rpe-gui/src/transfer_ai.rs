//! Destination-bound preparation before a guarded, grouped Develop paste.
use super::{source, Recipe, LABELS};
use crate::subject_select::{self, AiTarget};
use crate::{AssetId, DevelopSettings, RpeApp};
use egui::Context;
use rpe_catalog::organization::locations::ResolvedFile;
use rpe_catalog::store::DevelopPasteTarget;
use rpe_core::{MaskGeometry, RasterSource};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

#[path = "transfer_ai_source.rs"]
mod clipboard;
#[path = "transfer_ai_original.rs"]
mod original;
pub(super) use clipboard::{finish_source, remember_source, Source};
use original::{verified_file, FileStamp};

fn target_kind(geometry: &MaskGeometry) -> Option<AiTarget> {
    let MaskGeometry::Raster { source, .. } = geometry else {
        return None;
    };
    let source = source.unwrap_or(RasterSource::Subject);
    AiTarget::ALL
        .iter()
        .copied()
        .find(|kind| kind.raster_source() == source)
}

fn includes_ai_masks(recipe: &Recipe) -> bool {
    LABELS
        .iter()
        .enumerate()
        .any(|(i, name)| *name == "Masks and local edits" && recipe.selected & (1 << i) != 0)
        && recipe
            .source
            .masks
            .iter()
            .flat_map(|mask| &mask.components)
            .any(|component| target_kind(&component.geometry).is_some())
}

pub(super) fn requires_recompute(
    app: &RpeApp,
    recipe: &Recipe,
    origin: Option<&Source>,
    targets: &[AssetId],
) -> bool {
    includes_ai_masks(recipe)
        && targets.iter().any(|&id| {
            app.asset(id)
                .is_some_and(|asset| !origin.is_some_and(|origin| origin.matches(asset)))
        })
}

struct Input {
    target: DevelopPasteTarget,
    next: DevelopSettings,
    original: Option<ResolvedFile>,
}

struct Destination {
    edit: (DevelopPasteTarget, DevelopSettings),
    original: Option<(ResolvedFile, FileStamp)>,
}

type Batch = Vec<Destination>;

struct CatalogOwner {
    session: Arc<()>,
    path: Option<PathBuf>,
    identity: Option<String>,
}

impl CatalogOwner {
    fn read(app: &RpeApp) -> Result<Self, String> {
        let catalog = &app.session.catalog;
        let identity =
            rpe_catalog::portable::identity(catalog, rpe_catalog::portable::Entity::Library)
                .map_err(|error| error.to_string())?;
        Ok(Self {
            session: Arc::clone(&app.ai_paste.1),
            path: catalog.path().map(Path::to_owned),
            identity,
        })
    }
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.session, &other.session)
            && self.path == other.path
            && self.identity == other.identity
    }
}

struct Pending {
    owner: CatalogOwner,
    from_develop: bool,
    result: Receiver<Result<Batch, String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct PasteJob(Option<Pending>, Arc<()>);

pub(super) fn start(
    app: &mut RpeApp,
    ctx: &Context,
    recipe: &Recipe,
    origin: Option<&Source>,
    targets: Vec<AssetId>,
) {
    if app.ai_paste.0.is_some() {
        app.status = "An AI mask paste is already running.".into();
        return;
    }
    let prepare = |id| -> Result<Input, String> {
        let catalog = &app.session.catalog;
        let target = catalog
            .develop_paste_target(id)
            .map_err(|e| e.to_string())?;
        let asset = app.asset(id).ok_or("A paste destination is unavailable.")?;
        if !working_matches(app, &target) {
            return Err("Finish the pending Develop edit before pasting AI masks.".into());
        }
        let mut next = target.before.clone();
        recipe.apply(&mut next);
        if recipe.includes_local_profile() {
            crate::ui_dcp::check(app, id, &next)?;
        }
        let original = if origin.is_some_and(|origin| origin.matches(asset)) {
            None
        } else {
            Some(catalog.resolve_original(id).map_err(|e| e.to_string())?)
        };
        Ok(Input {
            target,
            next,
            original,
        })
    };
    let inputs = match targets
        .into_iter()
        .map(prepare)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(inputs) => inputs,
        Err(error) => {
            app.status = error;
            return;
        }
    };
    let owner = match CatalogOwner::read(app) {
        Ok(owner) => owner,
        Err(error) => {
            app.status = error;
            return;
        }
    };
    let path = owner.path.clone();
    let from_develop = app.session.module() == crate::Module::Develop;
    let cache = app.subject.shared_cache();
    let (send, result) = mpsc::channel();
    let cancel: Arc<AtomicBool> = Default::default();
    let cancelled = Arc::clone(&cancel);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let batch = inputs
            .into_iter()
            .map(|mut input| {
                check_cancelled(&cancelled)?;
                let original = if let Some(original) = input.original {
                    let stamp =
                        FileStamp::read(original.path()).map_err(|error| error.to_string())?;
                    let before = verified_file(original.path(), &input.target.content_hash)?;
                    rebuild(&mut input.next, |settings, kind| {
                        check_cancelled(&cancelled)?;
                        subject_select::run_subject_job(
                            (original.path(), input.target.frame),
                            path.as_deref(),
                            settings,
                            kind,
                            &cache,
                            &|_| {},
                        )
                        .map(|mask| mask.with_frame(input.target.frame))
                    })?;
                    if verified_file(original.path(), &input.target.content_hash)? != before
                        || FileStamp::read(original.path()).ok().as_ref() != Some(&stamp)
                    {
                        return Err(
                            "A destination original changed during AI mask preparation.".into()
                        );
                    }
                    Some((original, stamp))
                } else {
                    None
                };
                Ok(Destination {
                    edit: (input.target, input.next),
                    original,
                })
            })
            .collect::<Result<Batch, String>>();
        let _ = send.send(batch);
        ctx.request_repaint();
    });
    app.ai_paste.0 = Some(Pending {
        owner,
        from_develop,
        result,
        cancel,
    });
    app.status = "Preparing destination AI masks…".into();
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("AI mask paste cancelled.".into())
    } else {
        Ok(())
    }
}

fn rebuild(
    next: &mut DevelopSettings,
    mut infer: impl FnMut(&DevelopSettings, AiTarget) -> Result<MaskGeometry, String>,
) -> Result<(), String> {
    let mut input = next.clone();
    // Do not render coordinates from the source photo into the model input.
    input.masks.clear();
    let anchor = input.crop.unwrap_or_default();
    let mut results: Vec<(AiTarget, MaskGeometry)> = Vec::new();
    for component in next.masks.iter_mut().flat_map(|mask| &mut mask.components) {
        let Some(kind) = target_kind(&component.geometry) else {
            continue;
        };
        let cached = results.iter().find(|(target, _)| *target == kind);
        let geometry = if let Some((_, geometry)) = cached {
            geometry.clone()
        } else {
            let geometry = infer(&input, kind)?;
            results.push((kind, geometry.clone()));
            geometry
        };
        component.geometry = geometry;
        component.anchor = Some(anchor);
    }
    Ok(())
}

pub(crate) fn pump(app: &mut RpeApp, ctx: &Context) {
    let Some(pending) = &app.ai_paste.0 else {
        return;
    };
    let cancelling = pending.cancel.load(Ordering::Relaxed);
    let mut cancel = false;
    egui::Area::new(egui::Id::new("AI mask paste status"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0., 38.))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if cancelling {
                        "Cancelling AI mask paste…"
                    } else {
                        "Preparing destination AI masks…"
                    });
                    cancel = ui
                        .add_enabled(!cancelling, egui::Button::new("Cancel"))
                        .clicked();
                });
            });
        });
    if cancel {
        pending.cancel.store(true, Ordering::Relaxed);
        app.status = "Cancelling AI mask paste…".into();
    }
    let outcome = match pending.result.try_recv() {
        Ok(outcome) => outcome,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("AI mask paste worker stopped.".into()),
    };
    let Some(pending) = app.ai_paste.0.take() else {
        return;
    };
    let was_cancelled = pending.cancel.load(Ordering::Relaxed);
    app.status = match (was_cancelled, outcome) {
        (true, _) => "AI mask paste cancelled.".into(),
        (false, Err(error)) => error,
        (false, Ok(batch)) => match apply(app, &pending.owner, pending.from_develop, batch) {
            Ok(count) => format!("Updated {count} photos."),
            Err(error) => error,
        },
    };
}

fn working_matches(app: &RpeApp, target: &DevelopPasteTarget) -> bool {
    source(app, target.asset) == Some(&target.before)
        && (app.develop.working_id != Some(target.asset)
            || app.develop.working_version == Some(target.version))
}

fn apply(
    app: &mut RpeApp,
    owner: &CatalogOwner,
    from_develop: bool,
    batch: Batch,
) -> Result<usize, String> {
    if !owner.matches(&CatalogOwner::read(app)?) {
        return Err("The catalog changed while preparing the AI mask paste.".into());
    }
    if app.mask_edit().is_some() || app.crop_edit().is_some() {
        return Err("Finish cropping or masking before pasting edits.".into());
    }
    for destination in &batch {
        let (target, _) = &destination.edit;
        if destination
            .original
            .as_ref()
            .is_some_and(|(file, stamp)| FileStamp::read(file.path()).ok().as_ref() != Some(stamp))
        {
            return Err("A destination original changed while preparing the paste.".into());
        }
        if !working_matches(app, target) {
            return Err("A destination edit changed while preparing the paste.".into());
        }
    }
    let (batch, _leases): (Vec<_>, Vec<_>) = batch
        .into_iter()
        .map(|item| (item.edit, item.original))
        .unzip();
    let applied = app
        .session
        .catalog
        .commit_prepared_develop_paste(&batch)
        .map_err(|error| error.to_string())?;
    let mut edits = Vec::new();
    for (asset_id, entry) in applied {
        let (target, after) = batch
            .iter()
            .find(|(t, _)| t.asset == asset_id)
            .expect("a committed destination is a member of the prepared batch");
        if let Some(asset) = app.asset_mut(asset_id) {
            asset.develop = after.clone();
        }
        if app.develop.working_id == Some(asset_id) {
            app.develop.replace_working(after.clone(), &mut app.canvas);
            app.develop.history.settled = after.clone();
            app.develop.develop_history.insert(0, entry.into());
        }
        edits.push(crate::v2_library::Edit {
            asset: asset_id,
            version: target.version,
            before: Box::new(target.before.clone()),
            after: Box::new(after.clone()),
        });
    }
    let count = edits.len();
    crate::v2_library::record_prepared_edits(app, edits, from_develop);
    Ok(count)
}

#[cfg(test)]
#[path = "transfer_ai_tests.rs"]
mod tests;
