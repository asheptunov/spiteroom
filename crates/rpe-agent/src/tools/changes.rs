//! Tools that plan changes, and the two that make and undo them.

use std::collections::{BTreeMap, HashMap};

use anyhow::{anyhow, Result};
use rpe_catalog::{Asset, Flag};
use rpe_core::DevelopSettings;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{progress, shorten, Agent, TIME_LIMIT};
use crate::cull::{self, Outcome};
use crate::journal::{self, Batch};
use crate::pixels::{Noise, Tone};
use crate::plan::{self, Change, Item, Plan};
use crate::select::{flag, label, Selection};
use crate::sliders::{self, difference, number};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cull {
    #[serde(default)]
    photos: Selection,
    burst_gap_seconds: Option<f64>,
    reject_below_percent: Option<f32>,
    #[serde(default)]
    keep_only_best: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Baseline {
    #[serde(default)]
    photos: Selection,
    #[serde(default)]
    include_edited: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edits {
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    ids: Vec<i64>,
    name: String,
    sliders: BTreeMap<String, f32>,
    #[serde(default)]
    start_fresh: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Organize {
    photos: Selection,
    flag: Option<String>,
    rating: Option<u8>,
    label: Option<String>,
    add_tag: Option<String>,
    add_to_collection: Option<String>,
}

impl Organize {
    fn changes(&self) -> Result<Vec<Change>> {
        let mut changes = Vec::new();
        if let Some(to) = &self.flag {
            changes.push(Change::Flag(flag(to)?));
        }
        if let Some(to) = self.rating {
            if to > 5 {
                return Err(anyhow!("Ratings go from 0 to 5"));
            }
            changes.push(Change::Rating(to));
        }
        if let Some(to) = &self.label {
            changes.push(Change::Label(label(to)?));
        }
        for (text, make) in [
            (&self.add_tag, Change::Tag as fn(String) -> Change),
            (&self.add_to_collection, Change::Collection),
        ] {
            if let Some(name) = text.as_deref().map(str::trim) {
                if name.is_empty() {
                    return Err(anyhow!("A tag or collection needs a name"));
                }
                changes.push(make(name.into()));
            }
        }
        if changes.is_empty() {
            return Err(anyhow!(
                "Say what to change: flag, rating, label, tag or collection"
            ));
        }
        Ok(changes)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Apply {
    plan_id: String,
    #[serde(default)]
    except_ids: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Undo {
    batch: u32,
}

fn tone_json(t: Tone) -> Value {
    json!({"middle_brightness": number(t.median), "pure_white_percent": number(t.blown * 100.0)})
}

fn noise_json(n: Noise) -> Value {
    json!({"grain": number(n.luminance), "color_noise": number(n.color)})
}

fn skipped_json(skipped: Vec<(String, String)>) -> Value {
    shorten(
        skipped
            .into_iter()
            .map(|(p, why)| json!([p, why]))
            .collect(),
    )
}

impl Agent {
    pub(super) fn plan_cull(&mut self, args: Cull) -> Result<Value> {
        let defaults = cull::Options::default();
        let options = cull::Options {
            gap: args.burst_gap_seconds.unwrap_or(defaults.gap),
            reject_below: args
                .reject_below_percent
                .map_or(defaults.reject_below, |p| p / 100.0),
            keep_only_best: args.keep_only_best,
        };
        if !(0.0..=60.0).contains(&options.gap) || !(0.0..=0.95).contains(&options.reject_below) {
            return Err(anyhow!(
                "burst_gap_seconds must be from 0 to 60, and reject_below_percent from 0 to 95"
            ));
        }
        let photos = args.photos.photos(&self.catalog)?;
        let all: Vec<&Asset> = photos.iter().collect();
        let bursts = cull::bursts(&all, options.gap);
        let frames: Vec<&Asset> = bursts.iter().flatten().copied().collect();
        let measured = self.measurements.photos(&frames, TIME_LIMIT)?;
        if measured.waiting > 0 {
            return Ok(progress(frames.len() - measured.waiting, measured.waiting));
        }
        let names: HashMap<i64, &Asset> = frames.iter().map(|a| (a.id, *a)).collect();
        let (mut reviewed, mut unreadable) = (0, 0);
        let (mut items, mut shown) = (Vec::new(), Vec::new());
        for burst in &bursts {
            match cull::judge(burst, &measured.photos, options) {
                Outcome::AlreadyReviewed => reviewed += 1,
                Outcome::NotMeasured => unreadable += 1,
                Outcome::Judged(verdicts) => {
                    let mut rows = Vec::new();
                    for v in verdicts {
                        let asset = names[&v.id];
                        let decision = match v.flag {
                            Flag::Pick => "pick",
                            Flag::Reject => "reject",
                            Flag::Unflagged => "leave",
                        };
                        rows.push(json!([v.id, asset.display_name(), decision, v.reason]));
                        if v.flag != Flag::Unflagged {
                            items.push(Item::new(asset, Change::Flag(v.flag), v.reason));
                        }
                    }
                    shown.push(json!(rows));
                }
            }
        }
        let count = |to| {
            items
                .iter()
                .filter(|i| i.change == Change::Flag(to))
                .count()
        };
        let about = json!({
            "photos_checked": photos.len(),
            "bursts": bursts.len(),
            "picks": count(Flag::Pick),
            "rejects": count(Flag::Reject),
            "bursts_left_alone_because_already_reviewed": reviewed,
            "bursts_left_alone_because_a_photo_could_not_be_read": unreadable,
            "single_photos_not_judged": photos.len() - frames.len(),
            "bursts_best_frame_first": shorten(shown),
            "limits": "Judges fine detail and lost highlights only. It can't tell closed eyes, expressions or which subject matters.",
        });
        let title = "Cull bursts".to_string();
        self.propose(Plan { title, items }, about)
    }

    pub(super) fn plan_baseline_edits(&mut self, args: Baseline) -> Result<Value> {
        let mut photos = args.photos.photos(&self.catalog)?;
        let total = photos.len();
        photos.retain(|a| args.include_edited || !a.is_edited());
        let already_edited = total - photos.len();
        let waiting = self.drafts.work_out(&photos, &self.measurements)?;
        if waiting > 0 {
            return Ok(progress(photos.len() - waiting, waiting));
        }
        let (mut items, mut shown, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        let mut fine = 0;
        for asset in &photos {
            match self.drafts.get(asset.id) {
                Err(why) => failed.push((asset.display_name(), why.clone())),
                Ok(s) if s.settings == asset.develop => fine += 1,
                Ok(s) => {
                    shown.push(json!({
                        "id": asset.id,
                        "name": asset.display_name(),
                        "sliders": difference(&asset.develop, &s.settings),
                        "why": s.notes,
                        "tone": [tone_json(s.before), tone_json(s.after)],
                        "noise": [noise_json(s.noise_before), noise_json(s.noise_after)],
                    }));
                    let change = Change::Version {
                        name: "Agent baseline".into(),
                        settings: Box::new(s.settings.clone()),
                        show: true,
                    };
                    items.push(Item::new(asset, change, s.notes.join(". ")));
                }
            }
        }
        let about = json!({
            "photos_checked": photos.len(),
            "need_no_change": fine,
            "skipped_already_edited": already_edited,
            "could_not_read": skipped_json(failed),
            "edits": shorten(shown),
            "result": "Each edit becomes a new Develop version called Agent baseline. The current version is kept.",
        });
        let title = "Baseline edits".to_string();
        self.propose(Plan { title, items }, about)
    }

    pub(super) fn plan_edits(&mut self, args: Edits) -> Result<Value> {
        let mut uses: HashMap<i64, usize> = HashMap::new();
        for id in args.edits.iter().flat_map(|e| &e.ids) {
            *uses.entry(*id).or_default() += 1;
        }
        let (mut items, mut shown) = (Vec::new(), Vec::new());
        for edit in &args.edits {
            let name = edit.name.trim();
            if name.is_empty() || name.chars().count() > 60 {
                return Err(anyhow!("Give each edit a name of up to 60 characters"));
            }
            for id in &edit.ids {
                let asset = self
                    .catalog
                    .get(*id)?
                    .ok_or_else(|| anyhow!("There is no photo {id}"))?;
                let mut base = asset.develop.clone();
                if edit.start_fresh {
                    let plain = DevelopSettings::default();
                    for (slider, ..) in sliders::SLIDERS {
                        sliders::copy(&plain, &mut base, slider);
                    }
                }
                let settings = sliders::set(&base, &edit.sliders)?;
                shown.push(json!({
                    "id": id,
                    "name": asset.display_name(),
                    "version": name,
                    "sliders": difference(&asset.develop, &settings),
                }));
                let change = Change::Version {
                    name: name.into(),
                    settings: Box::new(settings),
                    // Several versions of one photo are choices, so none is chosen.
                    show: uses[id] == 1,
                };
                items.push(Item::new(&asset, change, name));
            }
        }
        let about = json!({
            "edits": shorten(shown),
            "result": "Each edit becomes a new Develop version. A photo with several new versions keeps showing its current one.",
        });
        let title = match args.edits.as_slice() {
            [one] => format!("Edit: {}", one.name.trim()),
            many => format!("{} edits", many.len()),
        };
        self.propose(Plan { title, items }, about)
    }

    pub(super) fn plan_organize(&mut self, args: Organize) -> Result<Value> {
        let changes = args.changes()?;
        let photos = args.photos.photos(&self.catalog)?;
        let (mut kept, mut items) = (0, Vec::new());
        for asset in &photos {
            for change in &changes {
                // The user's own choices are not for an agent to replace.
                let decided = match change {
                    Change::Flag(_) => asset.cull.flag != Flag::Unflagged,
                    Change::Rating(_) => asset.cull.rating > 0,
                    Change::Label(_) => asset.cull.label != Default::default(),
                    _ => false,
                };
                if decided {
                    kept += 1;
                } else {
                    items.push(Item::new(asset, change.clone(), "Requested"));
                }
            }
        }
        let names = photos.iter().map(|a| json!([a.id, a.display_name()]));
        let about = json!({
            "photos": shorten(names.collect()),
            "existing_flags_ratings_or_labels_kept": kept,
        });
        let title = "Organize photos".to_string();
        self.propose(Plan { title, items }, about)
    }

    pub(super) fn apply_plan(&mut self, args: Apply) -> Result<Value> {
        let mut plan = self
            .plans
            .get(&args.plan_id)
            .cloned()
            .ok_or_else(|| anyhow!("There is no plan \"{}\". Plan it again", args.plan_id))?;
        plan.items.retain(|i| !args.except_ids.contains(&i.id));
        if plan.items.is_empty() {
            return Err(anyhow!("That leaves nothing to change"));
        }
        self.back_up_once()?;
        let mut batch = Batch::start(&self.folder, &plan.title)?;
        // Used up even if it fails partway, so it can't be applied twice.
        self.plans.remove(&args.plan_id);
        let result = plan::apply(&self.catalog, &plan, &mut batch);
        let id = batch.id;
        let applied = result.map_err(|e| {
            let _ = batch.save();
            anyhow!("Stopped partway: {e:#}. Undo batch {id} to go back")
        })?;
        Ok(json!({
            "batch": id,
            "changed": applied.done,
            "skipped": skipped_json(applied.skipped),
            "undo": format!("Call undo_batch with batch {id} to reverse this."),
        }))
    }

    pub(super) fn list_batches(&mut self) -> Result<Value> {
        let rows = journal::list(&self.folder)?
            .into_iter()
            .rev()
            .map(|b| {
                json!({
                    "batch": b.id, "title": b.title, "applied": b.applied_at,
                    "changes": b.entries.len(), "undone": b.undone,
                })
            })
            .collect();
        Ok(json!({"batches": shorten(rows)}))
    }

    pub(super) fn undo_batch(&mut self, args: Undo) -> Result<Value> {
        let undone = journal::undo(&self.catalog, &self.folder, args.batch)?;
        Ok(json!({
            "restored": undone.restored,
            "skipped": skipped_json(undone.skipped),
            "versions_kept": undone.versions_kept,
            "note": "Agent versions stay in each photo's version list. Delete them in Spiteroom if you don't want them.",
        }))
    }
}
