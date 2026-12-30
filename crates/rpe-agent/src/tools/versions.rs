//! Seeing a photo's versions and choosing which one it shows.

use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::{json, Value};

use super::Agent;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Show {
    id: Option<i64>,
    name: Option<String>,
}

pub(super) fn show_version(agent: &mut Agent, args: Show) -> Result<Value> {
    let id = agent.or_open_photo(args.id.into_iter().collect())?[0];
    let shown = agent.photo(id)?.versions.active_version_id;
    let all = agent.catalog.develop_versions(id)?;
    let mut now = shown;
    if let Some(name) = args.name {
        // Names can repeat. The newest is most likely the one meant.
        let found = all
            .iter()
            .rev()
            .find(|v| v.name.eq_ignore_ascii_case(name.trim()));
        now = found
            .ok_or_else(|| anyhow!("This photo has no version called \"{name}\""))?
            .id;
        if now != shown {
            agent.catalog.select_develop_version(id, now)?;
        }
    }
    let rows: Vec<_> = all
        .iter()
        .map(|v| json!({"name": v.name, "shown": v.id == now}))
        .collect();
    Ok(json!({"id": id, "versions": rows}))
}
