# Letting an AI agent work in Spiteroom

An AI agent such as Claude can find, rate and edit photos in the open catalog,
and use the app's own controls. The agent runs `rpe-mcp`, a small program that
speaks the Model Context Protocol (MCP), which lets an agent call tools from
another program. This feature is a preview (#643): it is off until you turn it on,
and it can still change.

## Try it

Work on a copy of a catalog until you trust it. The copy still points at your
original photo files, and nothing here writes to those.

1. Build both programs into the same folder:
   `cargo build --release -p rpe-gui -p rpe-agent`
2. Open Spiteroom, then Settings > AI agents, and select "Connect" next to your agent.
   This also turns on "Let AI agents work with Spiteroom".
3. Start a new session in the agent and ask for something:
   - "What's in this catalog?"
   - "Cull the bursts from Saturday. Show me the plan first."
   - "Open the next photo and make it a bit warmer."
   - "What am I adjusting right now?"
   - "Show only my picks with at least four stars, newest first."
   - "Find the dog among the photos on my screen."
   - "Show me the histogram."
   - "Show me a square crop with the horizon straightened."
   - "Which camera looks work with this photo? Preview monochrome."
   - "Select the bird and brighten it. Brush the branch out of the mask."
   - "Find the photo where the dog is lying flat."
   - "Rate this one five stars."
   - "Switch this photo to V2."
   - "Undo the last thing you did."

An agent can read the current view, selection, open panels, editing tool and dialog without a screenshot. In New UI, it can also read the visible grid in order. Use `configure_grid` to filter, sort or group photos within the current view. An empty filter clears the criteria and keeps the current sort. Filtering does not select the matching photos.

Subject selection runs locally. If the model is missing, use Select Subject in Spiteroom to review the download first. The agent can still paint a brush mask without that model.

Finding photos by how they look needs photo previews, which have their own switch
on the same page.

### How Connect works

It runs the agent's own command, so that program keeps its settings in order:

| Agent | Command |
| --- | --- |
| Claude Code, in the terminal or the desktop app | `claude mcp add --scope user spiteroom -- <path>/rpe-mcp` |
| Codex and the ChatGPT desktop app | `codex mcp add spiteroom -- <path>/rpe-mcp` |
| Antigravity | `agy mcp add spiteroom <path>/rpe-mcp` |

An agent whose command isn't installed is shown as "Not installed", with a button
that opens its download page. For any other agent, the page shows the usual
`mcpServers` settings with a copy button.

### Which catalog it works on

`rpe-mcp` follows the Spiteroom window you used last. Open another catalog and the
next request goes there. An agent that still holds photo ids or a plan from the
earlier catalog is refused once and told to look again. Several windows and several
agents can be open at the same time.

For development, `rpe-mcp <path>/copy.rpedb` stays on one catalog whether or not an
app has it open. It ignores the "Let AI agents work with Spiteroom" switch.

## Comparing versions

In New UI, try “Compare the two versions of this photo side by side” or
“Show me a wipe between Original and Portrait”. Ask to close the comparison
to return. An agent can use `show_version` to find both IDs, then
`compare_versions` to open the pair. Put the edit already open in Develop
second to keep adjusting it. Other pairs open read-only.

## Exporting JPEGs

Ask for “Export this photo” or “Export my picks into a Proofs subfolder”.
Spiteroom saves each full-resolution JPEG beside its original by default. In
File > Export, choose a different folder or enter a subfolder name. Exporting
from that dialog remembers the destination for this catalog. Use Save as for
a single custom filename.

The first agent export opens the Export dialog. Turn on “Allow future exports
here” before exporting to approve this destination for the catalog. Change
that permission under Settings > AI agents. Changing the saved destination
requires fresh approval. A different folder suggested in chat needs confirmation
for that export only. The app adds a number to avoid replacing an existing file.

`export_photos` returns an export ID. Use `export_status` to check the latest
request, including the number exported, up to 40 output paths and 10 errors.
These details go to the agent's AI service. Exporting needs no photo previews.
Undo applies to catalog edits and cannot remove exported files.

## What it can't do

- Delete, move, rename or write to an original photo.
  Rejecting a photo only sets its flag.
- Change many photos without a plan. For culls and edits to more than 10 photos,
  Spiteroom returns a plan and changes nothing until the agent calls
  `apply_plan`. Spiteroom can't tell whether you saw the plan. The agent is told
  to ask you first, and an agent that asks before each tool call lets you stop
  `apply_plan` there. If yours never asks, it could apply a plan on its own.
  Edits you ask for on up to 10 photos are made right away.
- Replace your edits unasked. If you have edited a photo, the agent makes one new
  version and carries on in it. An unedited photo is edited as it is. Ask for the
  current version or a new one to choose yourself.
- Replace a flag, rating or label you set, unless you ask for that photo. A burst where you flagged or rated
  any frame is left alone.
- Overwrite newer work. A photo you changed after the plan was made is skipped.
- Turn on V2, Spiteroom's newer image processing, before you agree. The first V2 photo
  upgrades the catalog, and older versions of Spiteroom can't open it afterwards.
  When you ask for V2, the agent asks you in the chat whether that is all right. If
  you say no, nothing changes. If you say yes, new photos and photos without edits
  use V2 too, as they do when you agree in the app. Undo doesn't reverse that part.
- Scroll, open panels or copy edits in Classic UI, the older of Spiteroom's two
  interfaces.

To undo, ask the agent ("Undo the last thing you did"), or use Undo or Versions in
Develop for the photo on screen. To stop an agent, select "Disconnect" next to it in
Settings > AI agents. To stop all of them at once, turn off "Let AI agents work with
Spiteroom" there. The next request is refused.

The catalog is backed up to `<catalog>.agent/backups` before the first change in
each session, and the last three are kept. Every edit and applied plan can be
undone. Undo keeps anything you changed since, and leaves the agent's versions in the version
list because nothing here deletes.

## How it judges photos

The agent gets file names, folder paths, camera data and measurements. These go to
whichever AI service runs the agent.

**Previews are off until you turn them on.** In Spiteroom, open Settings > AI agents
and switch on "Let your AI agent see photo previews". `view_photos` can
then send small JPEGs to the same AI service, at most 1024 pixels on the longer
side and 6 at a time. Supply a `plan_id` to see a proposed edit or alternative
versions before applying them. `browse_photos` sends up to 40 photos at a time
at about 256 pixels. With the same permission, `view_grid` sends up to 40 small
previews of the visible grid in reading order. These pictures contain no camera data or
location. The agent is told to look only when a request needs it. The choice
applies to one catalog, takes effect at once, and a copied catalog starts with
previews off. It limits these tools only: an agent that can also read your files
or see your screen could still view photos that way.

Culling and baseline plans use measurements.

- **Culling** compares fine detail between frames taken within a second of each
  other by the same camera. If the camera moved to another view partway,
  each view is judged by itself. Only clearly soft frames are rejected, unless
  you ask to keep just the best few of each group. The plan can't tell closed eyes,
  a bad expression or which subject matters. With previews on, you can ask the
  agent to look. A sharp background can hide a blurred subject. In very grainy
  bursts it keeps blurry frames, because grain looks like fine detail.
- **Baseline edits** render each photo, measure brightness and noise, and adjust
  until the result is in range. Deliberately dark scenes are left dark. Coarse,
  blotchy color noise can go unnoticed.

## Where things are

| Path | What it holds |
| --- | --- |
| `crates/rpe-agent/src/tools.rs` | The tools and their answers |
| `crates/rpe-agent/src/session.rs` | Following the open catalog |
| `crates/rpe-agent/src/plan.rs` | The only code that changes photos in a catalog |
| `crates/rpe-agent/src/journal.rs` | The record of applied plans, and undo |
| `crates/rpe-agent/src/cull.rs`, `baseline.rs` | How photos are judged |
| `crates/rpe-agent/src/tools/previews.rs` | The only code that hands over a picture |
| `crates/rpe-agent/src/masks.rs` | Radial, linear, subject and brush masks |
| `crates/rpe-catalog/src/agent_sharing.rs` | What the user lets an agent send |
| `crates/rpe-catalog/src/open_apps.rs` | How open apps say which catalog they show |
| `crates/rpe-catalog/src/app_link.rs` | How an agent asks the open app to show something |
| `crates/rpe-gui/src/agent_watch.rs`, `agent_requests.rs` | Showing changes and carrying out requests in the open app |
| `crates/rpe-gui/src/ui_agents.rs`, `agent_connect.rs` | The settings page and Connect |
| `~/.spiteroom/open/` | One small file for each open app |
| `<catalog>.agent/` | Measurements and applied plans for one catalog |

An agent's first use of a catalog creates the `<catalog>.agent` folder next to it.
The open app looks for outside changes only when that folder exists. It waits while you are dragging, typing, cropping or have an unsaved edit.
A change to the version on screen can be undone there like your own edits.
