//! Proposed changes, and the one place that carries them out.

use anyhow::Result;
use rpe_catalog::{Asset, AssetId, Catalog, ColorLabel, DevelopAction, DevelopVersionId, Flag};
use rpe_core::DevelopSettings;

use crate::journal::{Batch, Done, Entry};

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Flag(Flag),
    Rating(u8),
    Label(ColorLabel),
    Tag(String),
    Collection(String),
    /// Save an edit into the version the photo shows.
    Edit {
        settings: Box<DevelopSettings>,
    },
    /// Save an edit as a new Develop version.
    Version {
        name: String,
        settings: Box<DevelopSettings>,
        /// Switch the photo to the new version.
        show: bool,
    },
}

/// One change to one photo, with what the photo looked like when it was planned.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: AssetId,
    pub photo: String,
    pub change: Change,
    pub reason: String,
    seen: Seen,
}

#[derive(Debug, Clone, PartialEq)]
struct Seen {
    flag: Flag,
    rating: u8,
    label: ColorLabel,
    version: DevelopVersionId,
    develop: Box<DevelopSettings>,
}

impl Seen {
    fn of(asset: &Asset) -> Seen {
        Seen {
            flag: asset.cull.flag,
            rating: asset.cull.rating,
            label: asset.cull.label,
            version: asset.versions.active_version_id,
            develop: Box::new(asset.develop.clone()),
        }
    }
}

impl Item {
    /// A planned Develop change is valid only for the version and settings it saw.
    pub fn edit_is_current(&self, asset: &Asset) -> bool {
        asset.versions.active_version_id == self.seen.version && asset.develop == *self.seen.develop
    }

    pub fn new(asset: &Asset, change: Change, reason: impl Into<String>) -> Item {
        Item {
            id: asset.id,
            photo: asset.display_name(),
            change,
            reason: reason.into(),
            seen: Seen::of(asset),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Default)]
pub struct Applied {
    pub done: usize,
    /// Photos left alone, with the reason.
    pub skipped: Vec<(String, String)>,
}

/// Carry out a plan. A photo that has changed since the plan was made is
/// skipped, so the user's newer work always wins.
pub fn apply(catalog: &Catalog, plan: &Plan, batch: &mut Batch) -> Result<Applied> {
    let mut out = Applied::default();
    for item in &plan.items {
        let done = match catalog.get(item.id)? {
            None => Err("No longer in the catalog".to_string()),
            Some(asset) => apply_one(catalog, item, &asset)?,
        };
        match done {
            Ok(done) => {
                batch.record(Entry {
                    id: item.id,
                    photo: item.photo.clone(),
                    done,
                })?;
                out.done += 1;
            }
            Err(reason) => out.skipped.push((item.photo.clone(), reason)),
        }
    }
    batch.save()?;
    Ok(out)
}

fn apply_one(
    catalog: &Catalog,
    item: &Item,
    asset: &Asset,
) -> Result<std::result::Result<Done, String>> {
    let id = item.id;
    let now = Seen::of(asset);
    let changed = |what: &str| Ok(Err(format!("{what} changed since this was planned")));
    let same = || Ok(Err("Already set".to_string()));
    if let Change::Edit { settings } | Change::Version { settings, .. } = &item.change {
        if !item.edit_is_current(asset) {
            return changed("Edit");
        }
        if settings.profile != asset.develop.profile
            || settings.creative_look != asset.develop.creative_look
        {
            if let Err(error) = crate::tools::looks::validate(catalog, asset, settings) {
                return Ok(Err(format!("{error:#}")));
            }
        }
    }
    Ok(Ok(match &item.change {
        Change::Flag(to) => {
            if now.flag != item.seen.flag {
                return changed("Flag");
            }
            if now.flag == *to {
                return same();
            }
            catalog.set_flag(id, *to)?;
            Done::Flag {
                from: now.flag,
                to: *to,
            }
        }
        Change::Rating(to) => {
            if now.rating != item.seen.rating {
                return changed("Rating");
            }
            if now.rating == *to {
                return same();
            }
            catalog.set_rating(id, *to)?;
            Done::Rating {
                from: now.rating,
                to: *to,
            }
        }
        Change::Label(to) => {
            if now.label != item.seen.label {
                return changed("Label");
            }
            if now.label == *to {
                return same();
            }
            catalog.set_label(id, *to)?;
            Done::Label {
                from: now.label,
                to: *to,
            }
        }
        Change::Tag(name) => {
            if asset.cull.tags.iter().any(|t| t.eq_ignore_ascii_case(name)) {
                return same();
            }
            catalog.add_tag(id, name)?;
            Done::Tag { name: name.clone() }
        }
        Change::Collection(name) => {
            let known = rpe_catalog::collections::list(catalog)?;
            let found = known
                .groups
                .iter()
                .find(|(_, (n, _))| n.eq_ignore_ascii_case(name));
            let collection = match found {
                Some((_, (_, members))) if members.contains(&id) => return same(),
                Some((collection, _)) => {
                    rpe_catalog::collections::add(catalog, *collection, &[id])?;
                    *collection
                }
                None => rpe_catalog::collections::create(catalog, name, &[id])?,
            };
            Done::Collection { collection }
        }
        Change::Edit { settings } => {
            let saved =
                catalog.commit_develop(now.version, settings, DevelopAction::ExternalUpdate)?;
            if saved.is_none() {
                return same();
            }
            Done::Edit {
                version: now.version,
                from: now.develop,
                to: settings.clone(),
            }
        }
        Change::Version {
            name,
            settings,
            show,
        } => {
            let made = catalog.create_develop_version(id)?;
            // Creating a version selects it. Go back at once unless it should show,
            // including when a later step fails.
            let filled = catalog
                .rename_develop_version(id, made.id, name)
                .and_then(|_| {
                    catalog.commit_develop(made.id, settings, DevelopAction::ExternalUpdate)
                });
            if !show || filled.is_err() {
                catalog.select_develop_version(id, now.version)?;
            }
            filled?;
            Done::Version {
                from: now.version,
                version: made.id,
                settings: settings.clone(),
                shown: *show,
            }
        }
    }))
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
