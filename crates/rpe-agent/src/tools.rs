//! The tools an agent can call. Each takes and returns JSON.

mod app;
mod changes;
mod crop;
mod drafts;
mod edits;
mod export;
mod listing;
mod looking;
pub(crate) mod looks;
mod marks;
mod previews;
mod process;
mod subject;
mod versions;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use rpe_catalog::{Catalog, SCHEMA_VERSION};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

pub use listing::list;

use crate::measure::Measurements;
use crate::plan::Plan;

/// How long one call may spend measuring before it reports progress instead.
const TIME_LIMIT: Duration = Duration::from_secs(40);
/// Most photos or changes spelled out in one answer.
const SHOWN: usize = 40;
/// Largest number of changes in one plan.
const PLAN_LIMIT: usize = 5000;

pub struct Agent {
    catalog: Catalog,
    folder: PathBuf,
    measurements: Measurements,
    drafts: drafts::Drafts,
    plans: HashMap<String, Plan>,
    next_plan: u32,
    backed_up: bool,
    subject_loader: subject::Loader,
}

impl Agent {
    /// Open an existing catalog. Never creates or upgrades one: an upgrade could
    /// lock out the version of Spiteroom the user has installed.
    pub fn open(path: &Path) -> Result<Agent> {
        let found = rpe_catalog::peek(path)
            .with_context(|| format!("couldn't open the catalog {}", path.display()))?
            .schema_version;
        if !(SCHEMA_VERSION..=rpe_catalog::MAX_READABLE_SCHEMA).contains(&found) {
            return Err(anyhow!(
                "This catalog uses format {found}, and this build works with format {SCHEMA_VERSION}. \
                 Open it in a matching version of {} first, or use a copy.",
                rpe_core::brand::DISPLAY_NAME
            ));
        }
        let (catalog, _) = rpe_catalog::management::open_existing(path)?;
        let folder = crate::folder_for(path);
        std::fs::create_dir_all(&folder)?;
        Ok(Agent {
            measurements: Measurements::open(Some(&folder))?,
            catalog,
            folder,
            drafts: Default::default(),
            plans: HashMap::new(),
            next_plan: 1,
            backed_up: false,
            subject_loader: subject::installed,
        })
    }

    pub fn call(&mut self, tool: &str, args: Value) -> Result<Value> {
        match tool {
            "export_photos" => export::start(self, read(args)?),
            "export_status" => export::status(self, read(args)?),
            "library_overview" => looking::library_overview(self),
            "find_photos" => looking::find_photos(self, read(args)?),
            "view_grid" => previews::view_grid(self, read(args)?),
            "browse_photos" => previews::browse_photos(self, read(args)?),
            "inspect_photos" => looking::inspect_photos(self, read(args)?),
            "view_photos" => previews::view_photos(self, read(args)?),
            "plan_cull" => self.plan_cull(read(args)?),
            "plan_baseline_edits" => self.plan_baseline_edits(read(args)?),
            "plan_edits" => self.plan_edits(read(args)?),
            "edit_photos" => self.edit_photos(read(args)?),
            "list_camera_looks" => looks::list(self, read(args)?),
            "apply_camera_look" => looks::apply(self, read(args)?),
            "configure_grid" => app::configure_grid(self, read(args)?),
            "show_in_app" => app::show_in_app(self, read(args)?),
            "mark_photos" => marks::mark_photos(self, read(args)?),
            "use_v2" => process::use_v2(self, read(args)?),
            "compare_versions" => versions::compare_versions(self, read(args)?),
            "show_version" => versions::show_version(self, read(args)?),
            "app_command" => app::app_command(self, read(args)?),
            "plan_organize" => self.plan_organize(read(args)?),
            "apply_plan" => self.apply_plan(read(args)?),
            "list_batches" => self.list_batches(),
            "undo_batch" => self.undo_batch(read(args)?),
            other => Err(anyhow!("There is no tool called \"{other}\"")),
        }
    }

    /// Keep a plan for `apply_plan` and describe it.
    fn propose(&mut self, plan: Plan, mut about: Value) -> Result<Value> {
        if plan.items.len() > PLAN_LIMIT {
            return Err(anyhow!(
                "That would be {} changes. Choose fewer photos: the limit is {PLAN_LIMIT}.",
                plan.items.len()
            ));
        }
        about["changes"] = json!(plan.items.len());
        if plan.items.is_empty() {
            about["next"] = json!("Nothing to change.");
            return Ok(about);
        }
        let id = format!("plan-{}", self.next_plan);
        self.next_plan += 1;
        about["plan_id"] = json!(id);
        about["next"] = json!(
            "Nothing has changed yet. Sum this up for the user in a sentence or two, then call apply_plan once they agree."
        );
        self.plans.insert(id, plan);
        Ok(about)
    }

    /// One backup per session, before the first change.
    fn back_up_once(&mut self) -> Result<()> {
        if !self.backed_up {
            crate::journal::back_up(&self.catalog, &self.folder)
                .context("couldn't back up the catalog, so nothing was changed")?;
            self.backed_up = true;
        }
        Ok(())
    }
}

fn read<T: DeserializeOwned>(args: Value) -> Result<T> {
    let args = if args.is_null() { json!({}) } else { args };
    serde_json::from_value(args).map_err(|e| anyhow!("Those arguments don't fit this tool: {e}"))
}

/// The first few of a long list, and how many were left out.
fn shorten(mut items: Vec<Value>) -> Value {
    let more = items.len().saturating_sub(SHOWN);
    items.truncate(SHOWN);
    json!({"shown": items, "not_shown": more})
}

fn progress(done: usize, waiting: usize) -> Value {
    json!({
        "status": "working",
        "photos_done": done,
        "photos_left": waiting,
        "next": "Call this tool again with the same arguments to continue."
    })
}

#[cfg(test)]
#[path = "tools_direct_tests.rs"]
mod direct_tests;
#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
