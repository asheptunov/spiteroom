//! Choosing which photos a tool works on.

use anyhow::{anyhow, Result};
use rpe_catalog::{Asset, AssetId, Catalog, ColorLabel, Filter, Flag, FolderFilter};
use serde::Deserialize;
use serde_json::{json, Value};

/// Either exact photos or a search. Conditions add up.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Selection {
    pub ids: Option<Vec<AssetId>>,
    pub name_contains: Option<String>,
    pub folder: Option<String>,
    pub collection: Option<String>,
    pub tag: Option<String>,
    pub camera_contains: Option<String>,
    pub lens_contains: Option<String>,
    pub taken_from: Option<String>,
    pub taken_until: Option<String>,
    pub iso_min: Option<u32>,
    pub iso_max: Option<u32>,
    pub min_rating: Option<u8>,
    pub flag: Option<String>,
    pub label: Option<String>,
    pub edited: Option<bool>,
}

pub fn schema() -> Value {
    let text = |about: &str| json!({"type": "string", "description": about});
    json!({
        "type": "object",
        "description": "Which photos. All conditions must match. Leave empty for the whole catalog.",
        "additionalProperties": false,
        "properties": {
            "ids": {"type": "array", "items": {"type": "integer"}, "description": "Exact photo ids"},
            "name_contains": text("Part of the file name"),
            "folder": text("Full path of a folder. Includes its subfolders"),
            "collection": text("Name of a collection"),
            "tag": text("A tag"),
            "camera_contains": text("Part of the camera make or model"),
            "lens_contains": text("Part of the lens name"),
            "taken_from": text("Earliest capture time, such as 2026-03-01 or 2026-03-01T18:00"),
            "taken_until": text("Latest capture time. A date includes that whole day"),
            "iso_min": {"type": "integer"},
            "iso_max": {"type": "integer"},
            "min_rating": {"type": "integer", "minimum": 0, "maximum": 5},
            "flag": {"type": "string", "enum": ["pick", "reject", "none"]},
            "label": {"type": "string", "enum": ["none", "red", "yellow", "green", "blue", "purple"]},
            "edited": {"type": "boolean"}
        }
    })
}

impl Selection {
    /// Matching photos in capture order.
    pub fn photos(&self, catalog: &Catalog) -> Result<Vec<Asset>> {
        let filter = Filter {
            min_rating: self.min_rating,
            flag: self.flag.as_deref().map(flag).transpose()?,
            label: self.label.as_deref().map(label).transpose()?,
            tag: self.tag.clone(),
            folder: self.folder.as_ref().map(FolderFilter::known),
            edited: self.edited,
            ..Default::default()
        };
        let members = match &self.collection {
            Some(name) => Some(
                rpe_catalog::collections::list(catalog)?
                    .groups
                    .into_values()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .ok_or_else(|| anyhow!("There is no collection called \"{name}\""))?
                    .1,
            ),
            None => None,
        };
        let has = |text: &str, part: &Option<String>| {
            part.as_ref()
                .is_none_or(|p| text.to_lowercase().contains(&p.to_lowercase()))
        };
        let mut found = catalog.all_assets()?;
        found.retain(|a| {
            let m = &a.metadata;
            filter.matches(a)
                && self.ids.as_ref().is_none_or(|ids| ids.contains(&a.id))
                && members.as_ref().is_none_or(|ids| ids.contains(&a.id))
                && has(&a.filename, &self.name_contains)
                && has(&format!("{} {}", m.make, m.model), &self.camera_contains)
                && has(m.lens.as_deref().unwrap_or(""), &self.lens_contains)
                && self
                    .iso_min
                    .is_none_or(|v| m.iso.is_some_and(|iso| iso >= v))
                && self
                    .iso_max
                    .is_none_or(|v| m.iso.is_some_and(|iso| iso <= v))
                && self.taken_in_range(a)
        });
        Ok(found)
    }

    fn taken_in_range(&self, asset: &Asset) -> bool {
        if self.taken_from.is_none() && self.taken_until.is_none() {
            return true;
        }
        let Some(taken) = &asset.captured_at else {
            return false;
        };
        // Capture times are written largest unit first, so text order is time
        // order. Comparing only as much as was given makes a date a whole day.
        self.taken_from.as_ref().is_none_or(|t| taken >= t)
            && self.taken_until.as_ref().is_none_or(|t| {
                let end = t.len().min(taken.len());
                taken.get(..end).is_some_and(|start| start <= t.as_str())
            })
    }
}

pub fn flag(text: &str) -> Result<Flag> {
    Flag::parse(text).ok_or_else(|| anyhow!("\"{text}\" is not a flag. Use pick, reject or none"))
}

pub fn label(text: &str) -> Result<ColorLabel> {
    ColorLabel::parse(text).ok_or_else(|| anyhow!("\"{text}\" is not a color label"))
}
