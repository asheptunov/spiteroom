//! Select Subject runs locally. Only the app can obtain new model weights.
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use rpe_ai::{fetch, SubjectBackend, SubjectModel, SUBJECT_MODEL};
use rpe_catalog::Asset;
use rpe_core::{DevelopSettings, MaskGeometry, RasterSource};

use super::previews;

pub(super) type Loader = fn() -> Result<Box<dyn SubjectBackend>>;

pub(super) fn installed() -> Result<Box<dyn SubjectBackend>> {
    load(&fetch::selection_models_dir())
}

fn load(dir: &Path) -> Result<Box<dyn SubjectBackend>> {
    let path = fetch::verify_model(&SUBJECT_MODEL, dir).map_err(|_| anyhow!(
        "The Subject model is missing or damaged. Ask the user to select Subject in Spiteroom and approve the model download there, then try again."
    ))?;
    Ok(Box::new(
        SubjectModel::load(&path, SUBJECT_MODEL.side)
            .context("Spiteroom couldn't load the Subject model")?,
    ))
}

/// Keep the session only for the duration of one edit or plan, even for a batch.
pub(super) struct Selector {
    loader: Loader,
    model: Option<Box<dyn SubjectBackend>>,
}

impl Selector {
    pub(super) fn new(loader: Loader) -> Self {
        Self {
            loader,
            model: None,
        }
    }

    pub(super) fn select(
        &mut self,
        catalog: Option<&Path>,
        asset: &Asset,
        settings: &DevelopSettings,
    ) -> Result<MaskGeometry> {
        if self.model.is_none() {
            self.model = Some((self.loader)()?);
        }
        let model = self.model.as_mut().unwrap();
        // Match the app's Select Subject render, including crop, profile and burst frame.
        let image = previews::render(catalog, asset, settings, 1024)?;
        let rgb: Vec<_> = image
            .rgba
            .chunks_exact(4)
            .flat_map(|px| px[..3].iter().copied())
            .collect();
        let coverage = model.segment(&rgb, image.width, image.height)?;
        Ok(MaskGeometry::raster_from_coverage_with_source(
            coverage.width as u32,
            coverage.height as u32,
            &coverage.data,
            Some(RasterSource::Subject),
        )
        .with_frame(asset.frame_index))
    }
}

#[cfg(test)]
#[path = "subject_tests.rs"]
mod tests;
