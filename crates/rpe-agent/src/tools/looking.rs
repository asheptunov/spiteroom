//! Tools that only look.

use std::collections::BTreeMap;

use anyhow::Result;
use rpe_catalog::{Asset, Catalog, Flag};
use rpe_core::DevelopSettings;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{progress, shorten, Agent, TIME_LIMIT};
use crate::measure::Measured;
use crate::select::Selection;
use crate::sliders::{difference, number};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Find {
    #[serde(default)]
    photos: Selection,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Inspect {
    ids: Vec<i64>,
}

fn flag_name(flag: Flag) -> &'static str {
    match flag {
        Flag::Pick => "pick",
        Flag::Reject => "reject",
        Flag::Unflagged => "none",
    }
}

/// Most common first.
fn counts(assets: &[Asset], of: impl Fn(&Asset) -> Option<String>) -> Value {
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    for name in assets.iter().filter_map(of) {
        *tally.entry(name).or_default() += 1;
    }
    let mut rows: Vec<_> = tally.into_iter().collect();
    rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    shorten(rows.into_iter().map(|(k, n)| json!([k, n])).collect())
}

fn brief(a: &Asset) -> Value {
    let mut out = json!({
        "id": a.id,
        "name": a.display_name(),
        "taken": a.captured_at,
        "iso": a.metadata.iso,
        "flag": flag_name(a.cull.flag),
        "rating": a.cull.rating,
        "edited": a.is_edited(),
    });
    if !a.cull.tags.is_empty() {
        out["tags"] = json!(a.cull.tags);
    }
    if a.missing {
        out["file_missing"] = json!(true);
    }
    out
}

fn overview(catalog: &Catalog) -> Result<Value> {
    let all = catalog.all_assets()?;
    let count = |f: fn(&&Asset) -> bool| all.iter().filter(f).count();
    let collections: Vec<_> = rpe_catalog::collections::list(catalog)?
        .groups
        .into_values()
        .map(|(name, photos)| json!([name, photos.len()]))
        .collect();
    let folder = |a: &Asset| a.path.parent().map(|p| p.display().to_string());
    Ok(json!({
        "photos": all.len(),
        "first_taken": all.iter().filter_map(|a| a.captured_at.as_ref()).min(),
        "last_taken": all.iter().filter_map(|a| a.captured_at.as_ref()).max(),
        "picks": count(|a| a.cull.flag == Flag::Pick),
        "rejects": count(|a| a.cull.flag == Flag::Reject),
        "unflagged": count(|a| a.cull.flag == Flag::Unflagged),
        "edited": count(|a| a.is_edited()),
        "files_missing": count(|a| a.missing),
        "folders": counts(&all, folder),
        "cameras": counts(&all, |a| Some(format!("{} {}", a.metadata.make, a.metadata.model))),
        "days": counts(&all, |a| a.captured_at.as_ref()?.get(..10).map(String::from)),
        "collections": shorten(collections),
    }))
}

fn details(a: &Asset, measured: &Measured) -> Value {
    let failed = measured.failed.iter().find(|f| f.0 == a.id);
    let m = &a.metadata;
    let mut row = brief(a);
    row["camera"] = json!(format!("{} {}", m.make, m.model));
    row["lens"] = json!(m.lens);
    row["aperture"] = json!(m.aperture);
    row["shutter_seconds"] = json!(m.shutter_speed);
    row["focal_length"] = json!(m.focal_length);
    row["crop"] = json!(a.develop.crop.unwrap_or_default());
    row["full_frame_pixels"] = json!(rpe_core::crop::oriented_size(
        &a.metadata,
        a.develop.orientation
    ));
    row["version"] = json!(a.versions.active_version_name);
    row["image_processing"] = json!(format!("{:?}", a.develop.process_version));
    row["edits"] = difference(&DevelopSettings::default(), &a.develop);
    if !a.develop.masks.is_empty() {
        row["masks"] = crate::masks::describe(&a.develop);
    }
    if let Some(m) = measured.photos.get(&a.id) {
        row["measured"] = json!({
            "sharpness": number(m.sharpness),
            "middle_brightness": number(m.tone.median),
            "pure_white_percent": number(m.tone.blown * 100.0),
            "near_black_percent": number(m.tone.crushed * 100.0),
        });
    } else if let Some((_, why)) = failed {
        row["not_measured"] = json!(why);
    }
    row
}

pub(super) fn library_overview(agent: &mut Agent) -> Result<Value> {
    overview(&agent.catalog)
}

pub(super) fn find_photos(agent: &mut Agent, args: Find) -> Result<Value> {
    let found = args.photos.photos(&agent.catalog)?;
    let rows = found.iter().skip(args.offset).map(brief).collect();
    Ok(json!({"found": found.len(), "offset": args.offset, "photos": shorten(rows)}))
}

pub(super) fn inspect_photos(agent: &mut Agent, args: Inspect) -> Result<Value> {
    let photos = Selection {
        ids: Some(args.ids.into_iter().take(super::SHOWN).collect()),
        ..Default::default()
    }
    .photos(&agent.catalog)?;
    let wanted: Vec<&Asset> = photos.iter().collect();
    let measured = agent.measurements.photos(&wanted, TIME_LIMIT)?;
    if measured.waiting > 0 {
        return Ok(progress(photos.len() - measured.waiting, measured.waiting));
    }
    let mut rows = Vec::new();
    for asset in &photos {
        let mut row = details(asset, &measured);
        let versions = agent.catalog.develop_versions(asset.id)?;
        if versions.len() > 1 {
            row["versions"] = versions.iter().map(|v| json!(v.name)).collect();
        }
        row["version_details"] = versions
            .iter()
            .map(|v| {
                json!({
                    "id": v.id, "name": v.name, "shown": v.id == asset.versions.active_version_id,
                })
            })
            .collect();
        rows.push(row);
    }
    Ok(json!({
        "photos": rows,
        "note": "Measured from the camera's preview, before edits. Compare sharpness between similar photos only."
    }))
}
