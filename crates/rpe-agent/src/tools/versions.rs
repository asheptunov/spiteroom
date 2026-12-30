//! Seeing a photo's versions and choosing which one it shows.

use anyhow::{anyhow, Result};
use rpe_catalog::app_link::{Request, VersionComparisonMode};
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
        .map(|v| json!({"id": v.id, "name": v.name, "shown": v.id == now}))
        .collect();
    Ok(json!({"id": id, "versions": rows}))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Compare {
    Open {
        id: i64,
        versions: [i64; 2],
        mode: Option<VersionComparisonMode>,
    },
    Close,
}

pub(super) fn compare_versions(agent: &mut Agent, args: Compare) -> Result<Value> {
    let request = match args {
        Compare::Open { id, versions, mode } => {
            agent.photo(id)?;
            if versions[0] == versions[1] {
                return Err(anyhow!("Choose two different versions"));
            }
            let available = agent.catalog.develop_versions(id)?;
            for version in versions {
                if !available.iter().any(|v| v.id == version) {
                    return Err(anyhow!("Version {version} does not belong to photo {id}"));
                }
            }
            Request::CompareVersions { id, versions, mode }
        }
        Compare::Close => Request::CloseVersionComparison,
    };
    let showing = agent.ask_app(&request)?;
    if let Some(problem) = showing.problem {
        return Err(anyhow!(problem));
    }
    let screen = showing
        .screen
        .ok_or_else(|| anyhow!("The app did not report its screen state"))?;
    Ok(json!({"comparing_versions": screen.comparing_versions}))
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
