//! Seeing and moving what the open app shows.

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use rpe_catalog::app_link::{self, Request, Showing};
use rpe_catalog::Catalog;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{shorten, Agent};
use crate::select::Selection;

/// The app looks for requests at least this often, with time to spare for a
/// slow frame. It may be asleep for four seconds before the first one.
const WAIT: Duration = Duration::from_secs(8);

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Look,
    Open,
    Next,
    Previous,
    Grid,
    Select,
    Review,
    ScrollUp,
    ScrollDown,
    Top,
    Bottom,
}

/// More screens than any grid has.
const ALL_THE_WAY: i32 = 1_000_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Command {
    command: String,
    panel: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Show {
    action: Action,
    photos: Option<Selection>,
}

impl Show {
    fn request(&self, catalog: &Catalog) -> Result<Request> {
        let ids = || -> Result<Vec<i64>> {
            let photos = self.photos.as_ref();
            let photos = photos.ok_or_else(|| anyhow!("Say which photos"))?;
            let found = photos.photos(catalog)?;
            if found.is_empty() {
                return Err(anyhow!("No photo matches"));
            }
            Ok(found.iter().map(|a| a.id).collect())
        };
        Ok(match self.action {
            Action::Look => Request::State,
            Action::Next => Request::Next,
            Action::Previous => Request::Previous,
            Action::Grid => Request::Grid,
            Action::ScrollUp => Request::Scroll(-1),
            Action::ScrollDown => Request::Scroll(1),
            Action::Top => Request::Scroll(-ALL_THE_WAY),
            Action::Bottom => Request::Scroll(ALL_THE_WAY),
            Action::Select => Request::Select(ids()?),
            Action::Review => Request::Review(ids()?),
            Action::Open => match ids()?.as_slice() {
                [one] => Request::Open(*one),
                many => return Err(anyhow!("{} photos match. Open one at a time", many.len())),
            },
        })
    }
}

impl Agent {
    pub(super) fn ask_app(&self, request: &Request) -> Result<Showing> {
        let catalog = self.catalog.path().context("the catalog has no file")?;
        app_link::ask(catalog, request, WAIT)?.ok_or_else(|| {
            anyhow!(
                "{} didn't answer. It may be closed, minimized or showing another catalog",
                rpe_core::brand::DISPLAY_NAME
            )
        })
    }

    /// The photos a request names, or else the one open in the app.
    pub(super) fn or_open_photo(&self, ids: Vec<i64>) -> Result<Vec<i64>> {
        if !ids.is_empty() {
            return Ok(ids);
        }
        let open = self.ask_app(&Request::State)?.open;
        let open = open.ok_or_else(|| anyhow!("No photo is open in the app. Say which photo"))?;
        Ok(vec![open])
    }
}

pub(super) fn app_command(agent: &mut Agent, args: Command) -> Result<Value> {
    let open = args.command == "open_panel";
    let request = if open || args.command == "close_panel" {
        let name = args.panel.ok_or_else(|| anyhow!("Say which panel"))?;
        Request::Panel { name, open }
    } else {
        Request::Command(args.command)
    };
    match agent.ask_app(&request)?.problem {
        Some(problem) => Err(anyhow!(problem)),
        None => Ok(json!({"done": true})),
    }
}

pub(super) fn configure_grid(agent: &mut Agent, options: app_link::GridOptions) -> Result<Value> {
    let request = if options == app_link::GridOptions::default() {
        Request::State
    } else {
        Request::ConfigureGrid(options)
    };
    let showing = agent.ask_app(&request)?;
    if let Some(problem) = showing.problem {
        return Err(anyhow!(problem));
    }
    let grid = showing
        .screen
        .and_then(|s| s.grid)
        .context("Open the New UI grid first")?;
    Ok(json!(grid))
}

pub(super) fn show_in_app(agent: &mut Agent, args: Show) -> Result<Value> {
    let showing = agent.ask_app(&args.request(&agent.catalog)?)?;
    let name = |id: &i64| -> Result<Value> {
        let asset = agent.catalog.get(*id)?;
        Ok(json!([id, asset.map(|a| a.display_name())]))
    };
    let mut out = json!({"open_photo": showing.open.as_ref().map(name).transpose()?});
    out["screen"] = json!(showing.screen);
    if !showing.selected.is_empty() {
        let rows = showing.selected.iter().map(name).collect::<Result<_>>()?;
        out["selected"] = shorten(rows);
    }
    if !showing.on_screen.is_empty() {
        let rows = showing.on_screen.iter().map(name).collect::<Result<_>>()?;
        out["grid_shows_in_reading_order"] = shorten(rows);
    }
    if let Some(problem) = showing.problem {
        out["problem"] = json!(problem);
    }
    Ok(out)
}
