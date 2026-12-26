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
                "Spiteroom didn't answer. It may be closed, minimized or showing another catalog"
            )
        })
    }

    pub(super) fn show_in_app(&mut self, args: Show) -> Result<Value> {
        let showing = self.ask_app(&args.request(&self.catalog)?)?;
        let name = |id: &i64| -> Result<Value> {
            let asset = self.catalog.get(*id)?;
            Ok(json!([id, asset.map(|a| a.display_name())]))
        };
        let mut out = json!({"open_photo": showing.open.as_ref().map(name).transpose()?});
        if showing.selected.len() > 1 {
            let rows = showing.selected.iter().map(name).collect::<Result<_>>()?;
            out["selected"] = shorten(rows);
        }
        if let Some(problem) = showing.problem {
            out["problem"] = json!(problem);
        }
        Ok(out)
    }
}
