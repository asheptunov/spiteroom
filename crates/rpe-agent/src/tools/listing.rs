//! What each tool is for, as the agent sees it.

use serde_json::{json, Value};

use crate::select;
use crate::sliders::SLIDERS;

fn tool(name: &str, title: &str, about: &str, writes: bool, schema: Value) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": about,
        "inputSchema": schema,
        "annotations": {
            "readOnlyHint": !writes,
            "destructiveHint": false,
            "openWorldHint": false,
        },
    })
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

pub fn list() -> Value {
    let photos = select::schema();
    let ids = json!({"type": "array", "items": {"type": "integer"}, "minItems": 1});
    let sliders: serde_json::Map<_, _> = SLIDERS
        .iter()
        .map(|(name, low, high, about)| {
            let about =
                json!({"type": "number", "minimum": low, "maximum": high, "description": about});
            (name.to_string(), about)
        })
        .collect();
    json!([
        tool(
            "library_overview",
            "Library overview",
            "Counts of photos, flags, folders, cameras, days and collections. Start here.",
            false,
            object(json!({}), &[]),
        ),
        tool(
            "find_photos",
            "Find photos",
            "Search the catalog. Returns ids, names and basic facts, 40 at a time.",
            false,
            object(
                json!({"photos": photos, "offset": {"type": "integer", "minimum": 0}}),
                &[],
            ),
        ),
        tool(
            "inspect_photos",
            "Inspect photos",
            "Camera settings, current edits and measured sharpness and brightness for up to 40 photos.",
            false,
            object(json!({"ids": ids}), &["ids"]),
        ),
        tool(
            "plan_cull",
            "Plan a cull",
            "Find bursts and suggest a pick and rejects in each by comparing sharpness. \
             Changes nothing. Bursts the user has already flagged or rated are left alone.",
            false,
            object(
                json!({
                    "photos": photos,
                    "burst_gap_seconds": {"type": "number", "description": "Longest pause within a burst. Default 1"},
                    "reject_below_percent": {"type": "number", "description": "Reject frames with less than this share of the best frame's detail. Default 60"},
                    "keep_only_best": {"type": "boolean", "description": "Also reject similar frames that are fine but not the best. Default false"},
                }),
                &[],
            ),
        ),
        tool(
            "plan_baseline_edits",
            "Plan baseline edits",
            "Work out a starting edit for each photo: fix exposure that is clearly off, recover highlights, \
             and set noise reduction to what each photo needs. Changes nothing. Takes a few seconds per photo. \
             Photos that already have edits are skipped unless include_edited is true.",
            false,
            object(
                json!({"photos": photos, "include_edited": {"type": "boolean"}}),
                &[],
            ),
        ),
        tool(
            "plan_edits",
            "Plan edits",
            "Propose slider values of your choice, each saved as a named new version. Use it for looks the user \
             describes. Give one photo several edits to offer variations. Changes nothing.",
            false,
            object(
                json!({"edits": {"type": "array", "minItems": 1, "items": object(
                    json!({
                        "ids": ids,
                        "name": {"type": "string", "description": "Version name the user will see, such as Warm evening"},
                        "sliders": {"type": "object", "properties": sliders, "additionalProperties": false},
                        "start_fresh": {"type": "boolean", "description": "Reset these sliders first instead of adjusting the current edit. Crop and masks stay"},
                    }),
                    &["ids", "name", "sliders"],
                )}}),
                &["edits"],
            ),
        ),
        tool(
            "plan_organize",
            "Plan organizing",
            "Propose a flag, rating, label, tag or collection for photos. Changes nothing. \
             Flags, ratings and labels the user has set are kept.",
            false,
            object(
                json!({
                    "photos": photos,
                    "flag": {"type": "string", "enum": ["pick", "reject"]},
                    "rating": {"type": "integer", "minimum": 1, "maximum": 5},
                    "label": {"type": "string", "enum": ["red", "yellow", "green", "blue", "purple"]},
                    "add_tag": {"type": "string"},
                    "add_to_collection": {"type": "string", "description": "Created if it doesn't exist"},
                }),
                &["photos"],
            ),
        ),
        tool(
            "apply_plan",
            "Apply a plan",
            "Carry out a plan after the user agrees. Photos changed since it was planned are skipped. \
             The catalog is backed up before the first change of a session.",
            true,
            object(
                json!({
                    "plan_id": {"type": "string"},
                    "except_ids": {"type": "array", "items": {"type": "integer"}, "description": "Photos to leave out"},
                }),
                &["plan_id"],
            ),
        ),
        tool(
            "list_batches",
            "List applied plans",
            "Plans applied to this catalog, newest first.",
            false,
            object(json!({}), &[]),
        ),
        tool(
            "undo_batch",
            "Undo an applied plan",
            "Put back what one applied plan changed. Anything the user changed since is left alone.",
            true,
            object(json!({"batch": {"type": "integer"}}), &["batch"]),
        ),
    ])
}
