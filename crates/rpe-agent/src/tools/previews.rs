//! Letting the agent see a photo as it looks now. The only tool that hands
//! over a picture.

use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rayon::prelude::*;
use rpe_catalog::app_link::Request;
use rpe_catalog::{agent_sharing, Asset};
use rpe_core::export::{encode, ExportFormat};
use rpe_core::render::{RenderParams, Renderer};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

use super::Agent;
use crate::measure::Measurements;

/// Most pictures in one answer.
pub(super) const AT_ONCE: usize = 6;
/// Longest side of one or two pictures, enough to judge a look or place a mask.
const LARGE: usize = 1024;
/// Longest side when there are more to compare.
const SMALL: usize = 640;
const QUALITY: u8 = 80;
const NOT_ALLOWED: &str = "The user hasn't turned on photo previews. Carry on without seeing the photo if you can, \
    and don't get the picture another way. If you need it, say so in one sentence: they can turn on \
    \"Let your AI agent see photo previews\" in Spiteroom, in Settings under Catalog.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct View {
    #[serde(default)]
    ids: Vec<i64>,
}

/// The current version of a photo as a JPEG. It is encoded from pixels alone,
/// so it carries no camera data or location.
fn picture(catalog: &Path, asset: &Asset, long_side: usize) -> Result<Vec<u8>> {
    let mut settings = asset.develop.clone();
    // Too slow here, and its effect can't be seen at this size.
    settings.ai_denoise.enabled = false;
    let raw = rpe_core::raw::decode_editable(&asset.path, asset.frame_index as usize)?;
    let renderer = rpe_catalog::dcp::renderer_for(Some(catalog), &raw, &asset.path, &settings)?;
    let size = RenderParams::for_max_dim(&raw, long_side);
    let image = renderer.render(&raw, &settings, &size)?.image;
    Ok(encode(&image, ExportFormat::Jpeg { quality: QUALITY })?)
}

fn show(catalog: &Path, photos: &[Asset], measurements: &Measurements) -> Value {
    let long_side = if photos.len() > 2 { SMALL } else { LARGE };
    let pictures: Vec<_> = measurements.run(|| {
        photos
            .par_iter()
            .map(|a| picture(catalog, a, long_side))
            .collect()
    });
    let mut shown = Vec::new();
    for (asset, made) in photos.iter().zip(pictures) {
        let mut row = json!({"id": asset.id, "name": asset.display_name()});
        match made.with_context(|| format!("couldn't show {}", asset.display_name())) {
            Ok(jpeg) => row["jpeg"] = json!(STANDARD.encode(jpeg)),
            Err(e) => row["problem"] = json!(format!("{e:#}")),
        }
        shown.push(row);
    }
    json!({"photos": shown})
}

impl Agent {
    /// `mcp` turns each `jpeg` into a picture the agent can see.
    pub(super) fn view_photos(&mut self, mut args: View) -> Result<Value> {
        let catalog = self.catalog.path().context("the catalog has no file")?;
        if !agent_sharing::read(catalog).previews {
            return Err(anyhow!(NOT_ALLOWED));
        }
        if args.ids.is_empty() {
            let open = self.ask_app(&Request::State)?.open;
            args.ids =
                vec![open.ok_or_else(|| {
                    anyhow!("No photo is open in the app. Say which photo to see")
                })?];
        }
        if args.ids.len() > AT_ONCE {
            return Err(anyhow!("Look at up to {AT_ONCE} photos at a time"));
        }
        let photos = args
            .ids
            .iter()
            .map(|id| self.photo(*id))
            .collect::<Result<Vec<_>>>()?;
        Ok(show(catalog, &photos, &self.measurements))
    }
}
