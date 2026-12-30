//! Letting the agent see a photo as it looks now. The only tools that hand
//! over a picture.

use anyhow::{anyhow, Context, Result};
use rayon::prelude::*;
use rpe_catalog::{agent_sharing, Asset};
use rpe_core::export::{encode_base64, ExportFormat};
use rpe_core::render::{RenderParams, RenderedImage, Renderer};
use rpe_core::PreviewImage;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

use super::Agent;
use crate::measure::Measurements;
use crate::plan::Change;
use crate::select::Selection;

/// Most pictures in one answer.
pub(super) const AT_ONCE: usize = 6;
/// Longest side of one or two pictures, enough to judge a look or place a mask.
const LARGE: usize = 1024;
/// Longest side when there are more to compare.
const SMALL: usize = 640;
/// Longest side when looking through many for something.
const TINY: usize = 256;
/// Most pictures in one page of those.
const PAGE: usize = 40;
const QUALITY: u8 = 80;
const NOT_ALLOWED: &str = concat!(
    "The user hasn't turned on photo previews. Carry on without seeing the photo if you can, \
    and don't get the picture another way. If you need it, say so in one sentence: they can turn on \
    \"Let your AI agent see photo previews\" in ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    ", in Settings under AI agents."
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct View {
    #[serde(default)]
    ids: Vec<i64>,
    plan_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Browse {
    #[serde(default)]
    photos: Selection,
    #[serde(default)]
    offset: usize,
}

/// The current version of a photo as a JPEG. It is encoded from pixels alone,
/// so it carries no camera data or location.
fn picture(catalog: &Path, asset: &Asset, long_side: usize) -> Result<String> {
    let mut settings = asset.develop.clone();
    // Too slow here, and its effect can't be seen at this size.
    settings.ai_denoise.enabled = false;
    jpeg(&render(Some(catalog), asset, &settings, long_side)?)
}

pub(super) fn render(
    catalog: Option<&Path>,
    asset: &Asset,
    settings: &rpe_core::DevelopSettings,
    long_side: usize,
) -> Result<RenderedImage> {
    let raw = rpe_core::raw::decode_editable(&asset.path, asset.frame_index as usize)?;
    let renderer = rpe_catalog::dcp::renderer_for(catalog, &raw, &asset.path, settings)?;
    let size = RenderParams::for_max_dim(&raw, long_side);
    Ok(renderer.render(&raw, settings, &size)?.image)
}

fn jpeg(image: &RenderedImage) -> Result<String> {
    Ok(encode_base64(
        image,
        ExportFormat::Jpeg { quality: QUALITY },
    )?)
}

/// A quick small picture. The camera's own is much faster, and right for a
/// photo without edits.
fn glimpse(catalog: &Path, asset: &Asset) -> Result<String> {
    if asset.is_edited() || asset.frame_index > 0 {
        return picture(catalog, asset, TINY);
    }
    match rpe_core::embedded_preview(&asset.path) {
        Ok(Some(p)) if p.width > 0 && p.height > 0 => jpeg(&shrink(&p, TINY)),
        _ => picture(catalog, asset, TINY),
    }
}

/// Average whole blocks of pixels, so fine texture doesn't turn into noise.
fn shrink(p: &PreviewImage, long_side: usize) -> RenderedImage {
    let (w, h) = (p.width as usize, p.height as usize);
    let block = w.max(h).div_ceil(long_side).max(1);
    let (width, height) = ((w / block).max(1), (h / block).max(1));
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for row in y * block..((y + 1) * block).min(h) {
                let start = (row * w + x * block) * 4;
                let end = (row * w + ((x + 1) * block).min(w)) * 4;
                for pixel in p.rgba[start..end].chunks_exact(4) {
                    count += 1;
                    for (total, value) in sum.iter_mut().zip(pixel) {
                        *total += u32::from(*value);
                    }
                }
            }
            rgba.extend(sum.map(|total| (total / count) as u8));
        }
    }
    RenderedImage {
        width,
        height,
        rgba,
    }
}

fn show(
    photos: &[Asset],
    measurements: &Measurements,
    make: impl Fn(usize, &Asset) -> Result<String> + Sync,
) -> Value {
    let pictures: Vec<_> = measurements.run(|| {
        photos
            .par_iter()
            .enumerate()
            .map(|(i, a)| make(i, a))
            .collect()
    });
    let mut shown = Vec::new();
    for (asset, made) in photos.iter().zip(pictures) {
        let mut row = json!({"id": asset.id, "name": asset.display_name()});
        match made.with_context(|| format!("couldn't show {}", asset.display_name())) {
            Ok(jpeg) => row["jpeg"] = json!(jpeg),
            Err(e) => row["problem"] = json!(format!("{e:#}")),
        }
        shown.push(row);
    }
    json!({"photos": shown})
}

/// `mcp` turns each `jpeg` into a picture the agent can see.
pub(super) fn view_photos(agent: &mut Agent, mut args: View) -> Result<Value> {
    let catalog = agent.catalog.path().context("the catalog has no file")?;
    if !agent_sharing::read(catalog).previews {
        return Err(anyhow!(NOT_ALLOWED));
    }
    args.ids = agent.or_open_photo(args.ids)?;
    if args.ids.len() > AT_ONCE {
        return Err(anyhow!("Look at up to {AT_ONCE} photos at a time"));
    }
    let photos = args
        .ids
        .iter()
        .map(|id| agent.photo(*id))
        .collect::<Result<Vec<_>>>()?;
    if let Some(id) = args.plan_id {
        return planned_photos(agent, &id, &photos);
    }
    let long_side = if photos.len() > 2 { SMALL } else { LARGE };
    let make = |_, a: &Asset| picture(catalog, a, long_side);
    Ok(show(&photos, &agent.measurements, make))
}

/// Render planned settings from memory, without consuming the plan or saving edits.
fn planned_photos(agent: &Agent, id: &str, photos: &[Asset]) -> Result<Value> {
    let plan = agent
        .plans
        .get(id)
        .ok_or_else(|| anyhow!("There is no plan \"{id}\". Plan it again"))?;
    let catalog = agent.catalog.path().context("the catalog has no file")?;
    let (mut proposed, mut labels, mut stale) = (Vec::new(), Vec::new(), Vec::new());
    for asset in photos {
        let before = proposed.len();
        for item in plan.items.iter().filter(|item| item.id == asset.id) {
            let settings = match &item.change {
                Change::Edit { settings } | Change::Version { settings, .. } => settings,
                _ => continue,
            };
            if proposed.len() == AT_ONCE {
                return Err(anyhow!("Look at up to {AT_ONCE} planned edits at a time"));
            }
            let mut photo = asset.clone();
            photo.develop = (**settings).clone();
            proposed.push(photo);
            labels.push(super::edits::place(asset, &item.change));
            stale.push(!item.edit_is_current(asset));
        }
        if proposed.len() == before {
            return Err(anyhow!(
                "Photo {} has no planned Develop edit in {id}",
                asset.id
            ));
        }
    }
    let long_side = if proposed.len() > 2 { SMALL } else { LARGE };
    let mut out = show(&proposed, &agent.measurements, |i, asset| {
        if stale[i] {
            return Err(anyhow!(
                "Edit changed since this was planned. Plan it again"
            ));
        }
        picture(catalog, asset, long_side)
    });
    for (row, label) in out["photos"].as_array_mut().unwrap().iter_mut().zip(labels) {
        row["goes_into"] = json!(label);
    }
    out["plan_id"] = json!(id);
    Ok(out)
}

/// Many small pictures at once, for finding something by how it looks.
pub(super) fn browse_photos(agent: &mut Agent, args: Browse) -> Result<Value> {
    let catalog = agent.catalog.path().context("the catalog has no file")?;
    if !agent_sharing::read(catalog).previews {
        return Err(anyhow!(NOT_ALLOWED));
    }
    let found = args.photos.photos(&agent.catalog)?;
    let page: Vec<_> = found.iter().skip(args.offset).take(PAGE).cloned().collect();
    let mut out = show(&page, &agent.measurements, |_, a| glimpse(catalog, a));
    out["found"] = json!(found.len());
    let next = args.offset + page.len();
    if next < found.len() {
        out["next_offset"] = json!(next);
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grid {
    #[serde(default)]
    offset: usize,
}

pub(super) fn view_grid(agent: &mut Agent, args: Grid) -> Result<Value> {
    let catalog = agent.catalog.path().context("the catalog has no file")?;
    if !agent_sharing::read(catalog).previews {
        return Err(anyhow!(NOT_ALLOWED));
    }
    let showing = agent.ask_app(&rpe_catalog::app_link::Request::State)?;
    let screen = showing.screen.context(concat!(
        "Update ",
        env!("RPE_BRAND_DISPLAY_NAME"),
        " to see the grid"
    ))?;
    if !screen.new_ui || screen.view != "grid" || screen.dialog.is_some() {
        return Err(anyhow!(
            "The New UI grid must be visible. Use show_in_app with look to see what is open"
        ));
    }
    // The app supplies both membership and order. An empty grid must never
    // turn into a whole-catalog selection.
    let visible = showing.on_screen;
    let page = visible
        .iter()
        .skip(args.offset)
        .take(PAGE)
        .map(|&id| agent.photo(id))
        .collect::<Result<Vec<_>>>()?;
    let mut out = show(&page, &agent.measurements, |_, a| glimpse(catalog, a));
    if !agent_sharing::read(catalog).previews {
        return Err(anyhow!(NOT_ALLOWED));
    }
    out["visible"] = json!(visible.len());
    out["offset"] = json!(args.offset);
    let next = args.offset + page.len();
    if next < visible.len() {
        out["next_offset"] = json!(next);
    }
    Ok(out)
}
