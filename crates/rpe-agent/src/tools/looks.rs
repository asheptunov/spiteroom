//! Camera profile and creative look selection using catalog-registered IDs.

use anyhow::{anyhow, Context, Result};
use rpe_catalog::{
    dcp::{ProfileError, ProfileStore},
    look::LookStore,
    Asset, Catalog,
};
use rpe_core::{
    dcp::{CameraInput, LookId, ProfileId},
    raw::probe_dcp_input,
    DevelopSettings, ProcessVersion, Profile,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::OnceCell;

use super::{
    edits::{change, place, Target},
    Agent,
};
use crate::{
    journal::Ours,
    plan::{Item, Plan},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct List {
    id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Apply {
    id: Option<i64>,
    look: String,
    #[serde(default)]
    version: Target,
    #[serde(default)]
    plan: bool,
}

#[derive(Clone, Copy)]
enum Choice {
    Profile(Profile),
    Creative(Option<LookId>),
}

impl Choice {
    fn parse(value: &str) -> Result<Self> {
        if let Some(id) = value.strip_prefix("dcp:") {
            return Ok(Self::Profile(Profile::Dcp(
                id.parse().map_err(|e| anyhow!("{e}"))?,
            )));
        }
        if let Some(id) = value.strip_prefix("xmp:") {
            return Ok(Self::Creative(Some(
                id.parse().map_err(|e| anyhow!("{e}"))?,
            )));
        }
        if value == "no_creative_look" {
            return Ok(Self::Creative(None));
        }
        Ok(Self::Profile(value.parse().map_err(|e| anyhow!("{e}"))?))
    }

    fn id(self) -> String {
        match self {
            Self::Profile(Profile::Dcp(id)) => format!("dcp:{id}"),
            Self::Profile(profile) => profile.name().into(),
            Self::Creative(Some(id)) => format!("xmp:{id}"),
            Self::Creative(None) => "no_creative_look".into(),
        }
    }

    fn name(self, profiles: &ProfileStore, looks: &LookStore) -> Result<String> {
        Ok(match self {
            Self::Profile(Profile::Camera) => "Camera default".into(),
            Self::Profile(Profile::Monochrome) => "Monochrome (B&W)".into(),
            Self::Profile(Profile::Linear) => "Linear (none)".into(),
            Self::Profile(Profile::Dcp(id)) => profiles.name(id)?,
            Self::Creative(Some(id)) => looks.name(id)?,
            Self::Creative(None) => "No creative look".into(),
        })
    }

    fn selected(self, settings: &DevelopSettings) -> bool {
        match self {
            Self::Profile(p) => settings.profile == p,
            Self::Creative(id) => settings.creative_look == id,
        }
    }

    fn settings(self, asset: &Asset) -> DevelopSettings {
        let mut settings = asset.develop.clone();
        match self {
            Self::Profile(profile) => settings.set_profile(profile),
            Self::Creative(id) => settings.creative_look = id,
        }
        settings
    }
}

/// Revalidate a changed look before writing a saved Develop edit, including when
/// a plan has waited for approval and the original or stored copy has changed.
pub(crate) fn validate(catalog: &Catalog, asset: &Asset, settings: &DevelopSettings) -> Result<()> {
    let db = catalog
        .path()
        .context("Open a saved catalog to use local looks.")?;
    validate_with_input(db, settings, &|| {
        probe_dcp_input(&asset.path, asset.frame_index as usize)
            .context("Check that the original RAW photo is available")
    })
}

fn validate_with_input(
    db: &std::path::Path,
    settings: &DevelopSettings,
    input: &impl Fn() -> Result<CameraInput>,
) -> Result<()> {
    if let Profile::Dcp(id) = settings.profile {
        if settings.process_version != ProcessVersion::V2 {
            return Err(ProfileError::RequiresV2.into());
        }
        ProfileStore::for_catalog(db).validate(id, &input()?)?;
    }
    LookStore::for_catalog(db).resolve(settings)?;
    Ok(())
}

fn photo(agent: &Agent, id: Option<i64>) -> Result<Asset> {
    let ids = agent.or_open_photo(id.into_iter().collect())?;
    agent.photo(ids[0])
}

pub(super) fn list(agent: &Agent, args: List) -> Result<Value> {
    let asset = photo(agent, args.id)?;
    let db = agent
        .catalog
        .path()
        .context("Open a saved catalog to use local looks.")?;
    let profiles = ProfileStore::for_catalog(db);
    let looks = LookStore::for_catalog(db);
    let mut profile_ids = profiles.ids()?;
    let mut look_ids = looks.ids()?;
    if let Profile::Dcp(id) = asset.develop.profile {
        if !profile_ids.contains(&id) {
            profile_ids.push(id);
        }
    }
    if let Some(id) = asset.develop.creative_look {
        if !look_ids.contains(&id) {
            look_ids.push(id);
        }
    }
    let choices = Profile::ALL
        .into_iter()
        .map(Choice::Profile)
        .chain(
            profile_ids
                .into_iter()
                .map(|id: ProfileId| Choice::Profile(Profile::Dcp(id))),
        )
        .chain(std::iter::once(Choice::Creative(None)))
        .chain(look_ids.into_iter().map(|id| Choice::Creative(Some(id))));
    let input = OnceCell::new();
    let probe = || {
        input
            .get_or_init(|| {
                probe_dcp_input(&asset.path, asset.frame_index as usize).map_err(|error| {
                    format!("Check that the original RAW photo is available: {error}")
                })
            })
            .clone()
            .map_err(|error| anyhow!(error))
    };
    let rows: Vec<_> = choices.map(|choice| {
        let name = choice.name(&profiles, &looks);
        let available = validate_with_input(db, &choice.settings(&asset), &probe);
        let reason = name.as_ref().err().or(available.as_ref().err());
        let mut row = json!({"look": choice.id(), "name": name.as_ref().ok(), "selected": choice.selected(&asset.develop), "available": reason.is_none()});
        if let Some(error) = reason { row["reason"] = json!(format!("{error:#}")); }
        row
    }).collect();
    Ok(json!({"id": asset.id, "name": asset.display_name(), "looks": rows}))
}

pub(super) fn apply(agent: &mut Agent, args: Apply) -> Result<Value> {
    let asset = photo(agent, args.id)?;
    let choice = Choice::parse(&args.look)?;
    let settings = choice.settings(&asset);
    validate(&agent.catalog, &asset, &settings)?;
    let db = agent
        .catalog
        .path()
        .context("Open a saved catalog to use local looks.")?;
    let name = choice.name(&ProfileStore::for_catalog(db), &LookStore::for_catalog(db))?;
    if settings == asset.develop {
        return Ok(
            json!({"id": asset.id, "look": choice.id(), "changed": 0, "note": "Already set"}),
        );
    }
    let ours = Ours::read(&agent.folder)?;
    let change = change(&asset, &ours, args.version, "Agent camera look", settings);
    let about = json!({"id": asset.id, "look": choice.id(), "name": name, "goes_into": place(&asset, &change)});
    let plan = Plan {
        title: format!("Camera look: {name}"),
        items: vec![Item::new(&asset, change, name)],
    };
    if args.plan {
        agent.propose(plan, about)
    } else {
        let mut done = agent.carry_out(&plan)?;
        done["edit"] = about;
        Ok(done)
    }
}

#[cfg(test)]
#[path = "looks_tests.rs"]
mod tests;
