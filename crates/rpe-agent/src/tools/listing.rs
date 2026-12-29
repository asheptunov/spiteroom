//! What each tool is for, as the agent sees it.

use serde_json::{json, Value};

use crate::sliders::SLIDERS;
use crate::{masks, select};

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
    let edit = json!({
        "ids": ids,
        "sliders": {"type": "object", "properties": sliders, "additionalProperties": false, "description": "Values to set"},
        "adjust_by": {"type": "object", "additionalProperties": {"type": "number"}, "description": "Amounts to add to the current values, with the same slider names. Use it for requests like a bit brighter"},
        "masks": masks::schema(),
        "version": {
            "type": "string",
            "enum": ["auto", "new", "current"],
            "description": "Leave out unless the user says. auto keeps their edits in their own version and carries on in yours. new makes another version. current changes the version on screen even if the user edited it",
        },
        "name": {"type": "string", "description": "Name for a new version, such as Warm evening"},
        "start_fresh": {"type": "boolean", "description": "Reset the sliders first. Crop and masks stay"},
    });
    json!([
        tool(
            "show_in_app",
            "Show in the app",
            "See or change what the open app shows. look: what is open and selected. open: one photo. next, previous: \
             step from the open photo. grid: back to all photos. select: select photos in the grid. \
             review: step through just these photos.",
            false,
            object(
                json!({
                    "action": {"type": "string", "enum": ["look", "open", "next", "previous", "grid", "select", "review"]},
                    "photos": photos,
                }),
                &["action"],
            ),
        ),
        tool(
            "edit_photos",
            "Edit now",
            "Make an edit the user asked for right away, without a plan. Up to 10 photos. \
             Leave ids out to edit the photo open in the app.",
            true,
            object(edit.clone(), &[]),
        ),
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
            "view_photos",
            "See photos",
            "See small pictures of up to 6 photos as they look now, with edits, masks and crop. Leave ids out for the \
             photo open in the app. Use it when you need to see: to place a mask, judge a look, or compare faces and \
             moments. Skip it for simple requests such as a bit brighter. Each picture is sent to the AI service, \
             so look only at photos the request is about. Too small to judge fine focus or noise. \
             Works only if the user has turned previews on in Spiteroom's settings.",
            false,
            object(json!({"ids": {"type": "array", "items": {"type": "integer"}, "minItems": 1, "maxItems": 6}}), &[]),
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
                    "keep_best": {"type": "integer", "minimum": 1, "description": "Keep this many of the best frames in each group of similar frames and reject the rest, even if they are sharp. Use it when the user wants bursts thinned out. Without it only soft frames are rejected"},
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
            "Propose edits to many photos, or several looks for one photo: give the same photo more than one edit and \
             each becomes its own version. Changes nothing.",
            false,
            object(
                json!({"edits": {"type": "array", "minItems": 1, "items": object(edit, &["ids", "name"])}}),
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
            "Put back what one edit or applied plan changed. Leave batch out for the latest. Anything the user changed since is left alone.",
            true,
            object(json!({"batch": {"type": "integer"}}), &[]),
        ),
    ])
}
