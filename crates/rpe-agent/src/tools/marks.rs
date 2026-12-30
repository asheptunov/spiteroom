//! Ratings, flags, labels, tags and collections the user asks for directly.

use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::Value;

use super::changes::Organize;
use super::edits::AT_ONCE;
use super::Agent;
use crate::plan::{Item, Plan};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Marks {
    #[serde(default)]
    ids: Vec<i64>,
    flag: Option<String>,
    rating: Option<u8>,
    label: Option<String>,
    add_tag: Option<String>,
    add_to_collection: Option<String>,
}

/// Unlike `plan_organize`, this replaces a mark the user made, because they
/// asked for exactly this photo. It can be undone.
pub(super) fn mark_photos(agent: &mut Agent, args: Marks) -> Result<Value> {
    let ids = agent.or_open_photo(args.ids)?;
    if ids.len() > AT_ONCE {
        return Err(anyhow!(
            "That is more than {AT_ONCE} photos. Use plan_organize so the user can see the plan first"
        ));
    }
    let changes = Organize {
        photos: Default::default(),
        flag: args.flag,
        rating: args.rating,
        label: args.label,
        add_tag: args.add_tag,
        add_to_collection: args.add_to_collection,
    }
    .changes()?;
    let mut items = Vec::new();
    for id in ids {
        let asset = agent.photo(id)?;
        for change in &changes {
            items.push(Item::new(&asset, change.clone(), "Requested"));
        }
    }
    let title = "Mark photos".to_string();
    agent.carry_out(&Plan { title, items })
}
