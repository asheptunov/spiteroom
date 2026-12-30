//! Slider and mask edits, and the choice of the version they go into.

use std::collections::{BTreeMap, HashMap};

use anyhow::{anyhow, Result};
use rpe_catalog::Asset;
use rpe_core::DevelopSettings;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{shorten, subject::Selector, Agent};
use crate::journal::Ours;
use crate::masks::{self, MaskEdit};
use crate::plan::{Change, Item, Plan};
use crate::sliders::{self, difference};

/// Most photos that can be edited without showing a plan first.
pub(super) const AT_ONCE: usize = 10;
const DEFAULT_NAME: &str = "Agent edits";

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Target {
    /// Keep the user's edits apart, and otherwise carry on where we were.
    #[default]
    Auto,
    New,
    Current,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edits {
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    #[serde(default)]
    ids: Vec<i64>,
    name: Option<String>,
    #[serde(default)]
    sliders: BTreeMap<String, f32>,
    #[serde(default)]
    adjust_by: BTreeMap<String, f32>,
    #[serde(default)]
    masks: Vec<MaskEdit>,
    crop: Option<super::crop::CropEdit>,
    #[serde(default)]
    version: Target,
    #[serde(default)]
    start_fresh: bool,
}

/// Whether a photo has no edits, whichever rendering process it uses.
pub(super) fn untouched(settings: &DevelopSettings) -> bool {
    let mut plain = settings.clone();
    plain.reset();
    plain == *settings
}

/// Put an edit where the user expects it: in the version on screen if that is
/// unedited or already the agent's, and otherwise in a new one.
pub(super) fn change(
    asset: &Asset,
    ours: &Ours,
    into: Target,
    name: &str,
    settings: DevelopSettings,
) -> Change {
    let here = match into {
        Target::Current => true,
        Target::New => false,
        Target::Auto => untouched(&asset.develop) || ours.has(asset),
    };
    let settings = Box::new(settings);
    if here {
        Change::Edit { settings }
    } else {
        Change::Version {
            name: name.into(),
            settings,
            show: true,
        }
    }
}

/// Which version a change goes into, as the user would name it.
pub(super) fn place(asset: &Asset, change: &Change) -> String {
    match change {
        Change::Version { name, .. } => format!("new version: {name}"),
        _ => format!("current version: {}", asset.versions.active_version_name),
    }
}

impl Edit {
    fn name(&self) -> Result<&str> {
        let name = self.name.as_deref().unwrap_or(DEFAULT_NAME).trim();
        if name.is_empty() || name.chars().count() > 60 {
            return Err(anyhow!("Give the version a name of up to 60 characters"));
        }
        Ok(name)
    }

    fn settings(
        &self,
        asset: &Asset,
        catalog: Option<&std::path::Path>,
        subject: &mut Selector,
    ) -> Result<DevelopSettings> {
        let nothing = self.sliders.is_empty() && self.adjust_by.is_empty() && self.masks.is_empty();
        if nothing && self.crop.is_none() && !self.start_fresh {
            return Err(anyhow!(
                "Say what to change: sliders, adjust_by, crop or masks"
            ));
        }
        let mut out = asset.develop.clone();
        if self.start_fresh {
            let mut plain = out.clone();
            plain.reset();
            for (slider, ..) in sliders::SLIDERS {
                sliders::copy(&plain, &mut out, slider);
            }
        }
        let out = sliders::set(&out, &self.sliders)?;
        let mut out = sliders::adjust(&out, &self.adjust_by)?;
        if let Some(crop) = &self.crop {
            crop.apply(&asset.metadata, &mut out)?;
        }
        masks::set_with_subject(&out, &self.masks, |settings| {
            subject.select(catalog, asset, settings)
        })
    }
}

impl Agent {
    pub(super) fn photo(&self, id: i64) -> Result<Asset> {
        self.catalog
            .get(id)?
            .ok_or_else(|| anyhow!("There is no photo {id}"))
    }

    pub(super) fn plan_edits(&mut self, args: Edits) -> Result<Value> {
        let ours = Ours::read(&self.folder)?;
        let mut subject = Selector::new(self.subject_loader);
        let mut uses: HashMap<i64, usize> = HashMap::new();
        for id in args.edits.iter().flat_map(|e| &e.ids) {
            *uses.entry(*id).or_default() += 1;
        }
        let (mut items, mut shown) = (Vec::new(), Vec::new());
        for edit in &args.edits {
            let name = edit.name()?;
            if edit.ids.is_empty() {
                return Err(anyhow!("Each edit needs the ids of its photos"));
            }
            for id in &edit.ids {
                let asset = self.photo(*id)?;
                let settings = edit.settings(&asset, self.catalog.path(), &mut subject)?;
                let crop = settings.crop.unwrap_or_default();
                let sliders = difference(&asset.develop, &settings);
                // Several edits of one photo are choices, so each gets a
                // version and none is chosen.
                let change = if uses[id] > 1 {
                    Change::Version {
                        name: name.into(),
                        settings: Box::new(settings),
                        show: false,
                    }
                } else {
                    change(&asset, &ours, edit.version, name, settings)
                };
                shown.push(json!({
                    "id": id,
                    "name": asset.display_name(),
                    "goes_into": place(&asset, &change),
                    "sliders": sliders,
                    "crop": crop,
                }));
                items.push(Item::new(&asset, change, name));
            }
        }
        let about = json!({"edits": shorten(shown)});
        let title = match args.edits.as_slice() {
            [one] => format!("Edit: {}", one.name()?),
            many => format!("{} edits", many.len()),
        };
        self.propose(Plan { title, items }, about)
    }

    /// The quick way: a few photos, no plan, and undoable like any other batch.
    pub(super) fn edit_photos(&mut self, mut edit: Edit) -> Result<Value> {
        edit.ids = self.or_open_photo(edit.ids)?;
        edit.ids.sort_unstable();
        edit.ids.dedup();
        if edit.ids.len() > AT_ONCE {
            return Err(anyhow!(
                "That is more than {AT_ONCE} photos. Use plan_edits so the user can see the plan first"
            ));
        }
        let ours = Ours::read(&self.folder)?;
        let mut subject = Selector::new(self.subject_loader);
        let name = edit.name()?;
        let (mut items, mut shown) = (Vec::new(), Vec::new());
        for id in &edit.ids {
            let asset = self.photo(*id)?;
            let settings = edit.settings(&asset, self.catalog.path(), &mut subject)?;
            let crop = settings.crop.unwrap_or_default();
            let sliders = difference(&asset.develop, &settings);
            let change = change(&asset, &ours, edit.version, name, settings);
            shown.push(json!({
                "id": id,
                "name": asset.display_name(),
                "went_into": place(&asset, &change),
                "sliders": sliders,
                "crop": crop,
            }));
            items.push(Item::new(&asset, change, name));
        }
        let title = format!("Edit: {name}");
        let mut done = self.carry_out(&Plan { title, items })?;
        done["edits"] = json!(shown);
        done["reply"] =
            json!("Tell the user in a few words. No numbers or version names unless they ask.");
        Ok(done)
    }
}
