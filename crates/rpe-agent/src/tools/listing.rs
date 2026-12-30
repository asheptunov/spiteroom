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
        "crop": super::crop::schema(),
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
            "configure_grid",
            "Filter and sort the grid",
            "Read the visible New UI grid with {} or change its view within the current folder, import or album. Omitted sections stay unchanged. A filter replaces all filter criteria, combined with AND. Use filter:{} to clear them, sort_by:capture_time and order:asc to reset sorting, group_by:none to ungroup. Sorting is within groups. This does not select matches. Use show_in_app look or view_grid afterwards for visible photos.",
            true,
            object(json!({
                "filter": object(json!({
                    "stars":{"type":"integer","minimum":0,"maximum":5,"description":"Defaults to at least this many stars. 0 means unrated only."},
                    "comparison":{"type":"string","enum":["at_least","exactly","at_most","greater","less","not_equal"]},
                    "flag":{"type":"string","enum":["pick","reject","none"]},
                    "label":{"type":"string","enum":["red","yellow","green","blue","purple","none"]},
                    "tag":{"type":"string","minLength":1}
                }), &[]),
                "sort_by":{"type":"string","enum":["capture_time","import_time","filename","rating","iso","focal_length"]},
                "order":{"type":"string","enum":["asc","desc"]},
                "group_by":{"type":"string","enum":["none","date","rating","label","flag","make","model","lens","tag","folder","import"]},
                "group_order":{"type":"string","enum":["asc","desc"]}
            }), &[]),
        ),
        tool(
            "show_in_app",
            "Show in the app",
            "See or change what the open app shows. look: the screen view, editing tool, panels, dialog, what is selected and which photos the grid shows, in reading order. open: one photo. next, previous: \
             step from the open photo. grid: back to all photos. select: select photos in the grid. \
             review: step through just these photos. scroll_up, scroll_down: move the grid by most of a screen. \
             top, bottom: the ends of the grid.",
            false,
            object(
                json!({
                    "action": {"type": "string", "enum": ["look", "open", "next", "previous", "grid", "select", "review", "scroll_up", "scroll_down", "top", "bottom"]},
                    "photos": photos,
                }),
                &["action"],
            ),
        ),
        tool(
            "export_photos",
            "Export photos",
            "Export full-resolution JPEGs through the open app. Omit ids for the open photo. Omit folder and subfolder for the saved destination. For a one-time destination use an absolute existing folder, or just a subfolder beside each original. The app asks for approval unless the default is already approved. Existing files get unique names. Call export_status with the returned export_id instead of resubmitting.",
            true,
            object(json!({"ids":ids, "folder":{"type":"string","minLength":1}, "subfolder":{"type":"string","minLength":1,"description":"One new or existing folder name, without path separators"}}), &[]),
        ),
        tool(
            "export_status",
            "Check export",
            concat!(
                "Check the latest requested export. While awaiting approval ask the user to review Export in ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                ". For exporting, wait before checking again. Report failures and cancellations."
            ),
            false,
            object(json!({"export_id":{"type":"string","minLength":1}}), &["export_id"]),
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
            "list_camera_looks",
            "List camera looks",
            "List built-in profiles and registered local camera profiles and creative looks for one photo, with reasons for unavailable choices. Omit id for the open photo. Use the returned look ID to apply a choice.",
            false,
            object(json!({"id":{"type":"integer"}}), &[]),
        ),
        tool(
            "apply_camera_look",
            "Apply a camera look",
            "Apply a look from list_camera_looks to one photo. Omit id for the open photo. Set plan to true to preview with view_photos before applying the plan. The edit is undoable. Local camera profiles require V2; creative looks require a compatible local camera profile.",
            true,
            object(json!({"id":{"type":"integer"}, "look":{"type":"string"}, "version":{"type":"string","enum":["auto","new","current"],"description":"Leave out to preserve the user's existing edit in its own version"}, "plan":{"type":"boolean"}}), &["look"]),
        ),
        tool(
            "app_command",
            "Use a control in the app",
            "Press one of the app's controls. open_panel and close_panel need a panel. With a photo open the panels are \
             info (rating and photo details), photos, histogram, adjust, versions and detail. In the grid they are browse, filter, properties and review. \
             before_after, zoom_toggle, fullscreen and clipping_warnings each switch between on and off. \
             undo and redo step through the user's own history. copy_edits asks the user what to copy, and paste_edits pastes it onto the open or selected photos.",
            true,
            object(
                json!({
                    "command": {"type": "string", "enum": [
                        "open_panel", "close_panel", "before_after", "zoom_in", "zoom_out", "zoom_toggle", "fullscreen",
                        "clipping_warnings", "undo", "redo", "back", "forward", "select_all", "copy_edits", "paste_edits",
                        "rotate_left", "rotate_right", "mirror_horizontal", "mirror_vertical"
                    ]},
                    "panel": {"type": "string", "enum": [
                        "info", "photos", "histogram", "adjust", "versions", "detail", "browse", "filter", "properties", "review"
                    ]},
                }),
                &["command"],
            ),
        ),
        tool(
            "mark_photos",
            "Rate, flag, label or tag",
            "Set a flag, rating, label, tag or collection the user asked for, right away. Up to 10 photos. \
             Leave ids out for the photo open in the app. Replaces what was set before.",
            true,
            object(
                json!({
                    "ids": ids,
                    "flag": {"type": "string", "enum": ["pick", "reject", "none"]},
                    "rating": {"type": "integer", "minimum": 0, "maximum": 5},
                    "label": {"type": "string", "enum": ["none", "red", "yellow", "green", "blue", "purple"]},
                    "add_tag": {"type": "string"},
                    "add_to_collection": {"type": "string", "description": "Created if it doesn't exist"},
                }),
                &[],
            ),
        ),
        tool(
            "show_version",
            "Choose a version",
            "List a photo's versions, or switch it to one by name. Leave id out for the photo open in the app. \
             Use compare_versions to display two versions together.",
            true,
            object(json!({"id": {"type": "integer"}, "name": {"type": "string"}}), &[]),
        ),
        tool(
            "compare_versions",
            "Compare two versions",
            "Open two different Develop versions of the same photo in the New UI. Use version IDs from inspect_photos or show_version. Set mode to overlay, wipe or split, with split as the default. Put the open edit second to keep editing it during comparison. Other pairs open read-only. Repeat open to change mode. Close returns to the previous view.",
            false,
            object(json!({
                "action":{"type":"string","enum":["open","close"]},
                "id":{"type":"integer","description":"Photo ID, required when opening"},
                "versions":{"type":"array","items":{"type":"integer"},"minItems":2,"maxItems":2,"uniqueItems":true,"description":"Two version IDs, required when opening"},
                "mode":{"type":"string","enum":["overlay","wipe","split"]}
            }), &["action"]),
        ),
        tool(
            "use_v2",
            "Use V2 image processing",
            concat!(
                "Switch photos to V2, ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                "'s newer color, noise and detail processing. Leave photos out for the photo open \
             in the app. Slider values stay, but the photo can look different. A photo the user edited keeps that version \
             and gets another called V2. More than 10 photos return a plan."
            ),
            true,
            object(
                json!({
                    "photos": photos,
                    "upgrade_catalog": {"type": "boolean", "description": "Only after the user agrees to use V2 for this catalog. The tool says when that is needed"},
                }),
                &[],
            ),
        ),
        tool(
            "view_grid",
            "See the visible grid",
            "See only the photos visible in the New UI grid, in reading order. Up to 40 small previews per page. Each goes to the AI service and requires photo previews to be enabled. For screen state without images use show_in_app with look.",
            false,
            object(json!({"offset":{"type":"integer","minimum":0}}), &[]),
        ),
        tool(
            "browse_photos",
            "Look through photos",
            concat!(
                "See up to 40 photos at a time as tiny pictures, to find something by how it looks, such as a pose, a place or a subject. \
             Narrow the photos down first if you can. Each picture is sent to the AI service. \
             Works only if the user has turned previews on in ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                "'s settings."
            ),
            false,
            object(
                json!({"photos": photos, "offset": {"type": "integer", "minimum": 0}}),
                &[],
            ),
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
            "Camera settings, current edits, version_details (IDs and names), and measured sharpness and brightness for up to 40 photos.",
            false,
            object(json!({"ids": ids}), &["ids"]),
        ),
        tool(
            "view_photos",
            "See photos",
            concat!(
                "See small pictures of up to 6 photos as they look now, with edits, masks and crop. Leave ids out for the \
             photo open in the app. With plan_id, see up to 6 proposed Develop edits, including alternative looks, before applying that plan. \
             Use it when you need to see: to place a mask, judge a look, or compare faces and \
             moments. Skip it for simple requests such as a bit brighter. Each picture is sent to the AI service, \
             so look only at photos the request is about. Too small to judge fine focus or noise. \
             Works only if the user has turned previews on in ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                "'s settings."
            ),
            false,
            object(json!({"ids": {"type": "array", "items": {"type": "integer"}, "minItems": 1, "maxItems": 6}, "plan_id": {"type": "string", "description": "See the planned edits for these photos without applying the plan"}}), &[]),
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
