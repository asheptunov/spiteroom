//! Switching photos to V2 image processing.

use anyhow::{anyhow, Result};
use rpe_catalog::compatibility::needs_process_upgrade;
use rpe_catalog::v2_choice;
use serde::Deserialize;
use serde_json::{json, Value};

use super::edits::{change, Target, AT_ONCE};
use super::Agent;
use crate::journal::Ours;
use crate::plan::{Item, Plan};
use crate::select::Selection;

const NEEDS_OK: &str = concat!(
    "Nothing has changed yet. The first V2 photo updates the whole catalog, and older \
    versions of ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    " can't open it afterwards, even if the photo goes back to V1. A backup is made first. \
    After a yes, new photos and photos without edits use V2 too, and edited photos keep their look until someone switches them. \
    Ask the user in one short sentence whether that is all right, then call this again with upgrade_catalog."
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UseV2 {
    photos: Option<Selection>,
    #[serde(default)]
    upgrade_catalog: bool,
}

/// The user agrees once per catalog, here or in the app, and both follow the
/// same answer. A photo the user has edited keeps that version and gets another, because
/// V2 changes how the same sliders look.
pub(super) fn use_v2(agent: &mut Agent, args: UseV2) -> Result<Value> {
    let upgrade = needs_process_upgrade(&agent.catalog)?;
    let agreed = v2_choice::read(&agent.catalog)? == Some(true);
    if upgrade && !agreed && !args.upgrade_catalog {
        return Err(anyhow!(NEEDS_OK));
    }
    let switched = match args.upgrade_catalog && !agreed {
        true => v2_choice::turn_on(&agent.catalog)?,
        false => 0,
    };
    let photos = match args.photos {
        Some(photos) => photos.photos(&agent.catalog)?,
        None => {
            let open = agent.or_open_photo(Vec::new())?;
            open.into_iter()
                .map(|id| agent.photo(id))
                .collect::<Result<_>>()?
        }
    };
    let ours = Ours::read(&agent.folder)?;
    let mut items = Vec::new();
    for asset in &photos {
        let mut settings = asset.develop.clone();
        if settings.upgrade_process() {
            let change = change(asset, &ours, Target::Auto, "V2", settings);
            items.push(Item::new(asset, change, "Use V2"));
        }
    }
    let about = json!({
        "already_on_v2": photos.len() - items.len(),
        "photos_without_edits_switched": switched,
    });
    if items.is_empty() {
        return Ok(about);
    }
    let quick = items.len() <= AT_ONCE;
    let title = "Use V2".to_string();
    let plan = Plan { title, items };
    if quick {
        let mut done = agent.carry_out(&plan)?;
        done["photos_without_edits_switched"] = json!(switched);
        Ok(done)
    } else {
        agent.propose(plan, about)
    }
}
