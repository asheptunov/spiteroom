//! Which catalog the tools work on.
//!
//! An agent starts its server once and keeps it, while the user opens, closes
//! and switches catalogs. So each call looks at which app the user has open.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use rpe_catalog::open_apps;
use serde_json::{json, Value};

use crate::mcp::Tools;
use crate::tools::Agent;

const NOT_OPEN: &str = concat!(
    env!("RPE_BRAND_DISPLAY_NAME"),
    " isn't open. Ask the user to open it, then try again."
);
const TURNED_OFF: &str = concat!(
    "The user has turned off AI agents in ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    ". They can turn on \"Let AI agents work with ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    "\" in Settings, under AI agents."
);

pub enum Source {
    /// Always this catalog, open in an app or not.
    Fixed(PathBuf),
    /// Whatever the app the user used last has open. The folder is where apps
    /// say so.
    OpenApp(PathBuf),
}

pub struct Session {
    source: Source,
    current: Option<(PathBuf, Agent)>,
    /// The user has moved to another catalog since the agent last heard.
    moved: bool,
}

fn name(catalog: &Path) -> String {
    let stem = catalog.file_stem().unwrap_or_default();
    stem.to_string_lossy().into_owned()
}

/// Whether a call relies on something learned from the catalog before.
fn relies_on_earlier(tool: &str, args: &Value) -> bool {
    fn names_something(value: &Value) -> bool {
        match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                matches!(
                    key.as_str(),
                    "id" | "ids" | "plan_id" | "batch" | "export_id"
                ) || names_something(value)
            }),
            Value::Array(items) => items.iter().any(names_something),
            _ => false,
        }
    }
    tool == "undo_batch" || names_something(args)
}

impl Session {
    pub fn new(source: Source) -> Session {
        Session {
            source,
            current: None,
            moved: false,
        }
    }

    /// The catalog to use now, and the names of any others that are open.
    fn wanted(&self) -> Result<(PathBuf, Vec<String>)> {
        let folder = match &self.source {
            Source::Fixed(path) => return Ok((path.clone(), Vec::new())),
            Source::OpenApp(folder) => folder,
        };
        let open = open_apps::list(folder);
        let allowed: Vec<_> = open.iter().filter(|a| a.agents).collect();
        let first = allowed.first().ok_or_else(|| {
            anyhow!(if open.is_empty() {
                NOT_OPEN
            } else {
                TURNED_OFF
            })
        })?;
        let others = allowed.iter().filter(|a| a.catalog != first.catalog);
        let mut others: Vec<_> = others.map(|a| name(&a.catalog)).collect();
        others.dedup();
        Ok((first.catalog.clone(), others))
    }
}

impl Tools for Session {
    fn call(&mut self, tool: &str, args: Value) -> Result<Value> {
        let (path, others) = self.wanted()?;
        let mut news = false;
        if self.current.as_ref().is_none_or(|c| c.0 != path) {
            self.moved |= self.current.take().is_some();
            let agent = Agent::open(&path)?;
            self.current = Some((path.clone(), agent));
            news = true;
        }
        if std::mem::take(&mut self.moved) && relies_on_earlier(tool, &args) {
            return Err(anyhow!(
                "The user has switched to another catalog, \"{}\". Nothing was done. Ids, plans and batches \
                 from before belong to the other catalog, so look at this one first.",
                name(&path)
            ));
        }
        let (_, agent) = self.current.as_mut().context("no catalog is open")?;
        let mut out = agent.call(tool, args)?;
        if news {
            out["catalog"] = json!(name(&path));
            if !others.is_empty() {
                out["also_open_in_another_window"] = json!(others);
            }
        }
        Ok(out)
    }
}

/// One catalog, for as long as it lasts.
impl Tools for Agent {
    fn call(&mut self, tool: &str, args: Value) -> Result<Value> {
        Agent::call(self, tool, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_catalog::open_apps::{Entry, OpenApp};

    fn shows(entry: &mut Entry, catalog: &Path, agents: bool, used: u64) {
        let catalog = catalog.to_path_buf();
        let app = OpenApp {
            catalog,
            agents,
            used,
        };
        entry.say(app).unwrap();
    }

    #[test]
    fn calls_follow_the_app_the_user_used_last() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        std::fs::create_dir(&one).unwrap();
        std::fs::create_dir(&two).unwrap();
        let (first, catalog) = crate::testing::catalog(&one);
        crate::testing::add(&catalog, "a.CR3", "2026-05-01T10:00:00");
        let second = two.join("trip.rpedb");
        rpe_catalog::Catalog::open(&second).unwrap();

        let open = dir.path().join("open");
        let mut session = Session::new(Source::OpenApp(open.clone()));
        let mut call = |tool: &str, args: Value| session.call(tool, args);
        let error = |r: Result<Value>| r.unwrap_err().to_string();
        assert!(error(call("library_overview", json!({}))).contains("isn't open"));

        let mut app = Entry::new(&open).unwrap();
        shows(&mut app, &first, false, 1);
        assert!(error(call("library_overview", json!({}))).contains("turned off"));

        // Turning it on needs no new session.
        shows(&mut app, &first, true, 1);
        let seen = call("library_overview", json!({})).unwrap();
        assert_eq!(
            (&seen["photos"], &seen["catalog"]),
            (&json!(1), &json!("photos"))
        );
        let seen = call("library_overview", json!({})).unwrap();
        assert!(seen["catalog"].is_null(), "said once");

        // An id from the first catalog must not reach a photo in the second.
        shows(&mut app, &second, true, 2);
        let edit = json!({"ids": [1], "sliders": {"exposure": 1}});
        assert!(error(call("edit_photos", edit)).contains("\"trip\""));
        assert_eq!(call("library_overview", json!({})).unwrap()["photos"], 0);
        shows(&mut app, &first, true, 3);
        assert!(error(call("undo_batch", json!({}))).contains("Nothing was done"));
    }

    #[test]
    fn a_fixed_catalog_needs_no_app() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _catalog) = crate::testing::catalog(dir.path());
        let mut session = Session::new(Source::Fixed(path));
        assert_eq!(
            session.call("library_overview", json!({})).unwrap()["photos"],
            0
        );
    }
}
