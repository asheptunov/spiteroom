//! Session-local selected Develop settings and per-version paste history.
use super::edit_history::EditHistory;
use eframe::egui::{self, Button, Context};
use rpe_catalog::{
    history_develop, history_steps, AssetId, Catalog, DevelopAction, DevelopHistoryId,
    DevelopVersionId,
};
use rpe_core::{
    develop::transfer::{offered, Recipe, LABELS},
    DevelopSettings,
};
use std::sync::Arc;

fn clipboard() -> egui::Id {
    egui::Id::new("Develop clipboard")
}
fn draft() -> egui::Id {
    clipboard().with("draft")
}

pub fn ready(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<Recipe>(clipboard()).is_some())
}

pub fn begin(ctx: &Context, settings: &DevelopSettings) {
    let mut recipe = Recipe {
        source: Arc::new(settings.clone()),
        selected: 0,
    };
    recipe.selected = recipe.changed() & offered(&recipe.source);
    ctx.data_mut(|data| data.insert_temp(draft(), recipe));
}

pub fn recipe(ctx: &Context) -> Option<Recipe> {
    ctx.data(|data| data.get_temp(clipboard()))
}

pub fn show(ctx: &Context) -> bool {
    let Some(mut recipe) = ctx.data(|data| data.get_temp::<Recipe>(draft())) else {
        return false;
    };
    let available = offered(&recipe.source);
    let mut copy = false;
    let mut cancel = false;
    let modal = egui::Modal::new(draft()).show(ctx, |ui| {
        ui.set_width(360.0_f32.min((ctx.content_rect().width() - 48.0).max(180.0)));
        ui.horizontal(|ui| {
            ui.heading("Copy edits");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                cancel = ui.button("Close").clicked()
            });
        });
        ui.horizontal(|ui| {
            if ui.button("All").clicked() {
                recipe.selected = available;
            }
            if ui.button("None").clicked() {
                recipe.selected = 0;
            }
        });
        egui::ScrollArea::vertical()
            .max_height(ctx.content_rect().height() * 0.55)
            .show(ui, |ui| {
                for (index, label) in LABELS.iter().enumerate() {
                    let bit = 1 << index;
                    if available & bit == 0 {
                        continue;
                    }
                    if ui
                        .add_sized(
                            [ui.available_width(), 44.0],
                            Button::selectable(recipe.selected & bit != 0, *label),
                        )
                        .clicked()
                    {
                        recipe.selected ^= bit;
                    }
                }
            });
        if recipe.includes_local_profile() {
            ui.label("The copied camera profile requires a matching V2 photo.");
        }
        copy = ui
            .add_enabled(recipe.selected != 0, Button::new("Copy edits"))
            .clicked();
    });
    cancel |= modal.should_close();
    ctx.data_mut(|data| {
        if copy || cancel {
            data.remove::<Recipe>(draft());
            if copy && !cancel {
                data.insert_temp(clipboard(), recipe);
            }
        } else {
            data.insert_temp(draft(), recipe);
        }
    });
    true
}

pub fn paste_current(
    ctx: &Context,
    edits: &mut EditHistory,
    validate: impl FnOnce(&DevelopSettings) -> Result<(), String>,
) -> Result<bool, String> {
    let Some(recipe) = recipe(ctx) else {
        return Ok(false);
    };
    if !edits.commit() {
        return Err(edits.error().unwrap_or("Could not save edit").into());
    }
    let mut next = edits.working().clone();
    recipe.apply(&mut next);
    if &next == edits.working() {
        return Ok(false);
    }
    if recipe.includes_local_profile() {
        validate(&next)?;
    }
    *edits.working_mut() = next;
    if !edits.commit() {
        return Err(edits.error().unwrap_or("Could not save edit").into());
    }
    Ok(true)
}

#[derive(Clone, Copy)]
pub struct Pasted {
    pub asset: AssetId,
    version: DevelopVersionId,
    before: DevelopHistoryId,
    after: DevelopHistoryId,
    latest: DevelopHistoryId,
    pub undone: bool,
}

#[derive(Default)]
pub struct Batch {
    pub edits: Vec<Pasted>,
    pub failures: Vec<(AssetId, String)>,
}

pub fn paste_many(
    catalog: &Catalog,
    recipe: &Recipe,
    targets: impl IntoIterator<Item = AssetId>,
    validate: impl Fn(AssetId, &DevelopSettings) -> Result<(), String>,
) -> Batch {
    let mut result = Batch::default();
    for asset in targets {
        let paste = (|| {
            let version = catalog
                .active_develop_version(asset)
                .map_err(|error| error.to_string())?;
            let mut next = version.develop.clone();
            recipe.apply(&mut next);
            if next == version.develop {
                return Ok::<_, String>(None);
            }
            if recipe.includes_local_profile() {
                validate(asset, &next)?;
            }
            let before = history_steps(catalog, version.id)
                .map_err(|error| error.to_string())?
                .first()
                .ok_or("Missing edit history")?
                .id;
            let after = catalog
                .commit_develop(version.id, &next, DevelopAction::Auto)
                .map_err(|error| error.to_string())?;
            Ok(after.map(|entry| Pasted {
                asset,
                version: version.id,
                before,
                after: entry.id,
                latest: entry.id,
                undone: false,
            }))
        })();
        match paste {
            Ok(Some(edit)) => result.edits.push(edit),
            Ok(None) => {}
            Err(error) => result.failures.push((asset, error)),
        }
    }
    result
}

pub fn replay(catalog: &Catalog, edits: &mut Vec<Pasted>, undo: bool) -> Vec<(AssetId, String)> {
    let mut failures = Vec::new();
    for edit in edits.iter_mut() {
        if edit.undone == undo {
            continue;
        }
        let result = (|| {
            let steps = history_steps(catalog, edit.version).map_err(|error| error.to_string())?;
            if steps.first().map(|step| step.id) != Some(edit.latest) {
                return Err("Photo has newer edits".to_owned());
            }
            let source = if undo { edit.before } else { edit.after };
            let settings = history_develop(catalog, edit.version, source)
                .map_err(|error| error.to_string())?;
            let kind = if undo {
                DevelopAction::Undo
            } else {
                DevelopAction::Redo
            };
            if let Some(entry) = catalog
                .commit_develop(edit.version, &settings, kind)
                .map_err(|error| error.to_string())?
            {
                edit.latest = entry.id;
            }
            Ok(())
        })();
        match result {
            Ok(()) => edit.undone = undo,
            Err(error) => failures.push((edit.asset, error)),
        }
    }
    edits.retain(|edit| !failures.iter().any(|(asset, _)| *asset == edit.asset));
    failures
}

/// Match desktop's validation against the scoped destination RAW and the
/// current catalog's registered profile and creative look.
pub fn validate_profile(
    source: Option<&crate::catalog_session::CatalogPhoto>,
    next: &DevelopSettings,
) -> Result<(), String> {
    let rpe_core::Profile::Dcp(id) = next.profile else {
        return Ok(());
    };
    if next.process_version != rpe_core::ProcessVersion::V2 {
        return Err(rpe_catalog::dcp::ProfileError::RequiresV2.to_string());
    }
    let source = source.ok_or("Open a saved catalog to use local camera profiles.")?;
    #[cfg(target_os = "ios")]
    {
        let request = crate::lifecycle::request()
            .ok_or("Open the original photo to validate the camera profile.")?;
        let original = source.resolve(spiteroom_ios_bridge::native::NativeProvider, request)?;
        let input =
            rpe_core::raw::probe_dcp_input(original.path(), source.asset.frame_index as usize)
                .map_err(|_| "Check that the original RAW photo is available.")?;
        rpe_catalog::dcp::ProfileStore::for_catalog(source.catalog_path())
            .validate(id, &input)
            .map_err(|error| error.to_string())?;
        if let Some(look) = next.creative_look {
            rpe_catalog::look::LookStore::for_catalog(source.catalog_path())
                .name(look)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (source, id);
        Err("Open the original photo on iPad to validate its camera profile.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_catalog::RollPolicy;
    use rpe_core::{Mask, MaskGeometry, Profile};

    #[test]
    fn selected_paste_respects_versions_masks_partial_failure_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let originals: Vec<_> = (0..3)
            .map(|n| {
                let path = dir.path().join(format!("fixture-{n}.dng"));
                std::fs::write(
                    &path,
                    rpe_core::test_support::mosaic_dng(32, 16, &vec![8000 + n; 512]),
                )
                .unwrap();
                path
            })
            .collect();
        let path = dir.path().join("catalog.rpedb");
        let catalog = Catalog::open(&path).unwrap();
        rpe_catalog::v2_choice::turn_on_with_version(&catalog, rpe_core::V2Minor::V2_1).unwrap();
        let report =
            rpe_catalog::import::import_files(&catalog, &originals, RollPolicy::First).unwrap();
        let targets = report.imported;
        let alt = catalog.create_develop_version(targets[0]).unwrap();
        let mut source = DevelopSettings::default();
        source.upgrade_process();
        source.exposure = 1.25;
        source.contrast = 40.0;
        source.profile = Profile::Dcp(rpe_core::dcp::ProfileId::from_sha256([1; 32]));
        source.masks.push(Mask::from_geometry(MaskGeometry::Linear {
            start: [0., 0.],
            end: [1., 1.],
        }));
        let select = |label: &str| 1 << LABELS.iter().position(|name| *name == label).unwrap();
        let recipe = Recipe {
            source: Arc::new(source),
            selected: select("Profile") | select("Exposure") | select("Masks and local edits"),
        };
        let mut result = paste_many(&catalog, &recipe, targets.iter().copied(), |asset, _| {
            if asset == targets[1] {
                Err("Profile camera mismatch".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(result.edits.len(), 2, "{:?}", result.failures);
        assert_eq!(
            result.failures,
            [(targets[1], "Profile camera mismatch".into())]
        );
        assert_eq!(
            catalog
                .primary_version(targets[0])
                .unwrap()
                .develop
                .exposure,
            0.0
        );
        assert_eq!(
            catalog.active_develop_version(targets[0]).unwrap().id,
            alt.id
        );
        let settings = catalog.active_develop_version(targets[0]).unwrap().develop;
        assert_eq!(settings.exposure, 1.25);
        assert_eq!(settings.contrast, 0.0);
        assert_eq!(settings.masks.len(), 1);
        assert_eq!(
            catalog
                .active_develop_version(targets[1])
                .unwrap()
                .develop
                .exposure,
            0.0
        );
        assert!(replay(&catalog, &mut result.edits, true).is_empty());
        assert_eq!(
            catalog
                .active_develop_version(targets[0])
                .unwrap()
                .develop
                .exposure,
            0.0
        );
        assert!(replay(&catalog, &mut result.edits, false).is_empty());
        assert_eq!(
            catalog
                .active_develop_version(targets[0])
                .unwrap()
                .develop
                .exposure,
            1.25
        );
        let mut newest = catalog.active_develop_version(targets[2]).unwrap();
        newest.develop.contrast = 20.0;
        catalog
            .commit_develop(newest.id, &newest.develop, DevelopAction::Auto)
            .unwrap();
        assert_eq!(
            replay(&catalog, &mut result.edits, true),
            [(targets[2], "Photo has newer edits".into())]
        );
        assert_eq!(
            catalog
                .active_develop_version(targets[2])
                .unwrap()
                .develop
                .contrast,
            20.0
        );
        assert_eq!(
            catalog
                .active_develop_version(targets[0])
                .unwrap()
                .develop
                .exposure,
            0.0
        );
        drop(catalog);
        let catalog = Catalog::open(path).unwrap();
        assert_eq!(
            catalog
                .active_develop_version(targets[2])
                .unwrap()
                .develop
                .masks
                .len(),
            1
        );
        assert_eq!(
            catalog
                .active_develop_version(targets[0])
                .unwrap()
                .develop
                .masks
                .len(),
            0
        );
    }
}
