//! Photo-local selection and editing state. Recipes and undo use the same
//! history as all other Develop adjustments.
use eframe::egui;
use rpe_core::develop::{Mask, MaskGeometry, RasterSource};
use rpe_core::DevelopSettings;
use spiteroom_ios_bridge::subject::{SelectionError, Target};

use super::edit_history::EditHistory;
use crate::render::{RenderWorker, SelectionResult};

#[path = "masking_brush.rs"]
mod brush;
#[path = "masking_brush_controls.rs"]
mod brush_controls;
#[path = "masking_component_controls.rs"]
mod component_controls;
#[path = "masking_controls.rs"]
mod controls;
#[path = "masking_range.rs"]
mod range;
#[path = "masking_shape.rs"]
mod shape;
use brush::{BrushOptions, BrushTarget, Draft};
use shape::{ShapeDraft, ShapeTarget};

#[derive(Default)]
pub(super) struct Masking {
    selected: Option<usize>,
    pending: Option<(u64, Target)>,
    error: Option<String>,
    overlay: bool,
    texture: Option<egui::TextureHandle>,
    texture_dirty: bool,
    dragging: bool,
    fine: bool,
    brush: BrushOptions,
    brush_target: Option<BrushTarget>,
    draft: Option<Draft>,
    shape_target: Option<ShapeTarget>,
    shape_draft: Option<ShapeDraft>,
    selected_component: usize,
    pixel_overlay: Option<(u64, usize, egui::TextureHandle)>,
}

impl Masking {
    pub fn cancel(&mut self, worker: Option<&RenderWorker>) {
        self.cancel_brush();
        self.cancel_shape();
        self.cancel_selection(worker);
        self.error = None;
    }

    pub fn cancel_selection(&mut self, worker: Option<&RenderWorker>) {
        if self.pending.take().is_some() {
            if let Some(worker) = worker {
                worker.cancel_selection();
            }
        }
    }

    pub fn has_draft(&self) -> bool {
        self.draft.is_some() || self.shape_draft.is_some()
    }

    pub fn settle_drafts(&mut self, history: &mut EditHistory) -> bool {
        if history.save_failed() {
            return false;
        }
        self.settle_brush(history);
        if history.save_failed() {
            return false;
        }
        self.settle_shape(history);
        !history.save_failed()
    }

    pub fn refresh_selection(&mut self, edit: &DevelopSettings) {
        self.sync_selection(edit);
        self.invalidate_texture();
        self.pixel_overlay = None;
    }

    fn start(&mut self, worker: &RenderWorker, history: &mut EditHistory, target: Target) {
        if !history.commit() {
            return;
        }
        self.cancel_brush();
        self.cancel_shape();
        self.brush_target = None;
        self.shape_target = None;
        self.error = None;
        self.pending = Some((
            worker.request_selection(history.working().clone(), target),
            target,
        ));
    }

    pub fn accept(&mut self, result: SelectionResult, history: &mut EditHistory) -> bool {
        if self.pending.is_none_or(|(id, _)| result.id != id) {
            return false;
        }
        self.pending = None;
        match result.component {
            Ok(component) => {
                let mask = Mask {
                    name: None,
                    components: vec![component],
                    adjustments: Default::default(),
                    invert: false,
                    opacity: 1.0,
                };
                let index = history.working().masks.len();
                history.working_mut().masks.push(mask);
                if !history.commit() {
                    return false;
                }
                self.selected = Some(index);
                self.selected_component = 0;
                self.brush_target = None;
                self.shape_target = None;
                self.overlay = true;
                self.invalidate_texture();
                true
            }
            Err(SelectionError::Cancelled) => false,
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    pub fn pixel_overlay_request(&self, edit: &DevelopSettings) -> Option<usize> {
        if !self.overlay {
            return None;
        }
        self.selected.filter(|&index| {
            edit.masks
                .get(index)
                .is_some_and(|mask| !coverage_available(mask))
        })
    }

    pub fn accept_pixel_overlay(
        &mut self,
        ctx: &egui::Context,
        id: u64,
        result: Option<(usize, rpe_core::render::RenderedMaskCoverage)>,
    ) {
        self.pixel_overlay = result.map(|(index, coverage)| {
            let pixels = coverage
                .coverage
                .into_iter()
                .map(|value| {
                    egui::Color32::from_rgba_unmultiplied(
                        255,
                        0,
                        0,
                        (127.5 * value).clamp(0., 255.) as u8,
                    )
                })
                .collect();
            let image = egui::ColorImage::new([coverage.width, coverage.height], pixels);
            (
                id,
                index,
                ctx.load_texture(
                    "Pixel-aware mask coverage",
                    image,
                    egui::TextureOptions::LINEAR,
                ),
            )
        });
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    pub fn finish(&mut self, history: &mut EditHistory) -> bool {
        self.cancel_brush();
        self.cancel_shape();
        self.texture = None;
        self.pixel_overlay = None;
        if std::mem::take(&mut self.dragging) {
            history.commit();
            true
        } else {
            false
        }
    }

    fn invalidate_texture(&mut self) {
        self.texture_dirty = true;
    }

    fn overlay_mask<'a>(&'a self, edit: &'a DevelopSettings) -> Option<&'a Mask> {
        if !self.overlay {
            return None;
        }
        if let Some(draft) = &self.shape_draft {
            Some(&draft.mask)
        } else if let Some(draft) = &self.draft {
            Some(&draft.mask)
        } else if self.brush_target == Some(BrushTarget::New)
            || matches!(self.shape_target, Some(ShapeTarget::New(_)))
        {
            None
        } else {
            edit.masks.get(self.selected?)
        }
    }

    fn pixel_texture(&self, shown_id: u64, latest_id: u64) -> Option<&egui::TextureHandle> {
        let (id, index, texture) = self.pixel_overlay.as_ref()?;
        (*id == shown_id && shown_id == latest_id && Some(*index) == self.selected)
            .then_some(texture)
    }

    pub fn overlay_status(
        &self,
        edit: &DevelopSettings,
        shown_id: u64,
        latest_id: u64,
    ) -> Option<&'static str> {
        let mask = self.overlay_mask(edit)?;
        if coverage_available(mask) {
            return None;
        }
        if self.draft.is_some() || self.shape_draft.is_some() {
            Some("Approximate mask")
        } else if self.pixel_texture(shown_id, latest_id).is_none() {
            Some("Updating mask…")
        } else {
            None
        }
    }

    pub fn texture(
        &mut self,
        ctx: &egui::Context,
        edit: &DevelopSettings,
        source: [usize; 2],
        oriented: (usize, usize),
        shown_id: u64,
        latest_id: u64,
    ) -> Option<&egui::TextureHandle> {
        let mask = self.overlay_mask(edit)?;
        let drafting = self.draft.is_some() || self.shape_draft.is_some();
        if !coverage_available(mask) && !drafting {
            return self.pixel_texture(shown_id, latest_id);
        }
        // While drawing, use the same geometric proxy as the desktop. Pixel
        // gates need the worker's pre-local image and replace it after release.
        if self.texture_dirty || self.texture.is_none() {
            let resolution = if drafting { 256.0 } else { 768.0 };
            let scale = (resolution / source[0].max(source[1]) as f32).min(1.0);
            let width = (source[0] as f32 * scale).round().max(1.0) as usize;
            let height = (source[1] as f32 * scale).round().max(1.0) as usize;
            let coverage = rpe_core::coverage_for_edit(mask, width, height, oriented, edit);
            let pixels = coverage
                .into_iter()
                .map(|value| {
                    egui::Color32::from_rgba_unmultiplied(
                        255,
                        0,
                        0,
                        (127.5 * mask.opacity * value).clamp(0.0, 255.0) as u8,
                    )
                })
                .collect();
            let image = egui::ColorImage::new([width, height], pixels);
            if let Some(texture) = &mut self.texture {
                if texture.size() == image.size {
                    texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR);
                } else {
                    texture.set(image, egui::TextureOptions::LINEAR);
                }
            } else {
                self.texture =
                    Some(ctx.load_texture("Mask coverage", image, egui::TextureOptions::LINEAR));
            }
            self.texture_dirty = false;
        }
        self.texture.as_ref()
    }
}

fn coverage_available(mask: &Mask) -> bool {
    // Range gates and Auto Mask brush strokes need pre-local image pixels.
    mask.components.iter().all(|component| component.range.is_none() && !matches!(&component.geometry, MaskGeometry::Brush { strokes } if strokes.iter().any(|stroke| stroke.auto_mask)))
}

fn mask_label(mask: &Mask) -> String {
    if let Some(name) = &mask.name {
        return name.clone();
    }
    let Some(first) = mask.components.first() else {
        return "Empty mask".into();
    };
    let name = match &first.geometry {
        MaskGeometry::Raster { source, .. } => source.unwrap_or(RasterSource::Subject).label(),
        MaskGeometry::Brush { .. } => "Brush",
        MaskGeometry::Linear { .. } => "Linear gradient",
        MaskGeometry::Radial { .. } => "Radial gradient",
        MaskGeometry::Rect { .. } => "Rectangle",
    };
    if mask.components.len() == 1 {
        name.into()
    } else {
        format!("{name} +{}", mask.components.len() - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_core::MaskComponent;

    fn component() -> MaskComponent {
        MaskComponent::new(MaskGeometry::raster_from_coverage_with_source(
            2,
            1,
            &[1.0, 0.0],
            Some(RasterSource::Subject),
        ))
    }

    #[test]
    fn selection_is_undoable_and_stale_results_do_not_change_the_recipe() {
        let mut history = EditHistory::default();
        let mut state = Masking {
            pending: Some((2, Target::Subject)),
            ..Default::default()
        };
        assert!(!state.accept(
            SelectionResult {
                id: 1,
                component: Ok(component())
            },
            &mut history
        ));
        assert!(history.working().masks.is_empty());
        assert!(state.accept(
            SelectionResult {
                id: 2,
                component: Ok(component())
            },
            &mut history
        ));
        assert_eq!(state.selected, Some(0));
        assert!(state.overlay);
        assert_eq!(history.working().masks[0].components, vec![component()]);
        // Add and adjustment are separate history entries.
        history.working_mut().masks[0].adjustments.exposure = 1.25;
        history.commit();
        assert!(history.undo());
        assert!(history.working().masks[0].adjustments.is_identity());
        assert!(history.undo());
        assert!(history.working().masks.is_empty());
        assert!(history.redo());
        assert_eq!(history.working().masks[0].components, vec![component()]);
        state.pending = Some((3, Target::Background));
        state.cancel(None);
        assert!(!state.accept(
            SelectionResult {
                id: 3,
                component: Ok(component())
            },
            &mut history
        ));
        assert_eq!(history.working().masks.len(), 1);
    }

    #[test]
    fn accepted_subject_survives_catalog_reopen_and_undo() {
        use std::rc::Rc;
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("fixture.dng");
        std::fs::write(
            &original,
            rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
        )
        .unwrap();
        let path = directory.path().join("catalog.rpedb");
        let catalog = Rc::new(rpe_catalog::Catalog::open(&path).unwrap());
        let report = rpe_catalog::import::import_files(
            &catalog,
            &[original],
            rpe_catalog::RollPolicy::First,
        )
        .unwrap();
        let id = report.imported[0];
        let asset = catalog.get(id).unwrap().unwrap();
        let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
        let mut state = Masking {
            pending: Some((1, Target::Subject)),
            ..Default::default()
        };
        let mut component = component();
        component.anchor = Some(asset.develop.crop.unwrap_or_default());
        assert!(state.accept(
            SelectionResult {
                id: 1,
                component: Ok(component.clone())
            },
            &mut history
        ));
        history.working_mut().masks[0].adjustments.exposure = 1.25;
        assert!(history.commit());
        drop(history);
        drop(catalog);
        let catalog = Rc::new(rpe_catalog::Catalog::open(path).unwrap());
        let asset = catalog.get(id).unwrap().unwrap();
        assert_eq!(asset.develop.masks[0].components, vec![component]);
        assert_eq!(asset.develop.masks[0].adjustments.exposure, 1.25);
        let mut history = EditHistory::from_catalog(catalog, &asset).unwrap();
        assert!(history.undo());
        assert!(history.working().masks[0].adjustments.is_identity());
        assert!(history.undo());
        assert!(history.working().masks.is_empty());
        assert!(history.redo());
        assert_eq!(history.working().masks.len(), 1);
    }

    #[test]
    fn empty_selection_reports_error_and_does_not_add_history() {
        let mut history = EditHistory::default();
        let mut state = Masking {
            pending: Some((1, Target::Subject)),
            ..Default::default()
        };
        assert!(!state.accept(
            SelectionResult {
                id: 1,
                component: Err(SelectionError::NoSubject)
            },
            &mut history
        ));
        assert_eq!(state.error.as_deref(), Some("No subject detected"));
        assert!(state.pending.is_none());
        assert!(!history.can_undo());
    }
}
