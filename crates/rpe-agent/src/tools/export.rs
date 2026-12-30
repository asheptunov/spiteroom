//! Only the open app can approve a destination and write the files.
use super::Agent;
use anyhow::{ensure, Context, Result};
use rpe_catalog::app_link::Request;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Export {
    #[serde(default)]
    ids: Vec<i64>,
    folder: Option<PathBuf>,
    subfolder: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Status {
    export_id: String,
}

pub(super) fn start(agent: &Agent, args: Export) -> Result<Value> {
    let ids = agent.or_open_photo(args.ids)?;
    let request = Request::Export {
        ids,
        folder: args.folder,
        subfolder: args.subfolder,
    };
    report(agent, request, None)
}

pub(super) fn status(agent: &Agent, args: Status) -> Result<Value> {
    report(agent, Request::State, Some(args.export_id))
}

fn report(agent: &Agent, request: Request, expected: Option<String>) -> Result<Value> {
    let showing = agent.ask_app(&request)?;
    if let Some(reason) = showing.problem {
        anyhow::bail!("{reason}")
    }
    let report = showing
        .export
        .context("No agent export is available in this app")?;
    ensure!(
        expected.is_none_or(|id| id == report.export_id),
        "That export is no longer the most recent one in this app"
    );
    Ok(json!(report))
}
