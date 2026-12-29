# Letting an AI agent work on a catalog

`rpe-mcp` lets an AI agent such as Claude Code search a Spiteroom catalog, cull
bursts and make edits. It uses the Model Context Protocol (MCP), which lets an
agent call tools from another program. This is an experiment (#643) and isn't
part of a release.

## Try it

Work on a copy of a catalog until you trust it. The copy still points at your
original photo files, and nothing here writes to those.

1. Build it: `cargo build --release -p rpe-agent`
2. Connect Claude Code, using full paths:
   `claude mcp add spiteroom -- <path>/rpe-mcp <path>/copy.rpedb`
3. Open the same catalog in Spiteroom to watch the changes arrive. To let the agent
   see photos, turn on previews in Settings, on the Catalog page.
4. Ask for something:
   - "What's in this catalog?"
   - "Cull the bursts from Saturday. Show me the plan first."
   - "Fix photos that are clearly too dark or noisy, and leave the rest."
   - "Open the next photo and make it a bit warmer."
   - "Darken everything around the bird."
   - "Which of these has the best expression?"
   - "Give me three different looks for photo 12."
   - "Undo the last thing you did."

## What it can't do

- Delete, move, rename, export or write any photo file. No such tool exists.
  Rejecting a photo only sets its flag.
- Change many photos without a plan. For culls and edits to more than 10 photos,
  the planning tools return a plan, and only `apply_plan` carries one out. The
  agent is told to ask you first, but it is the agent's own approval settings
  that enforce this. Edits you ask for on up to 10 photos are made right away.
- Replace your edits unasked. If you have edited a photo, the agent makes one new
  version and carries on in it. An unedited photo is edited as it is. Ask for the
  current version or a new one to choose yourself.
- Replace a flag, rating or label you set. A burst where you flagged or rated
  any frame is left alone.
- Overwrite newer work. A photo you changed after the plan was made is skipped.
- Upgrade a catalog's format, which could lock out your installed Spiteroom.

The catalog is backed up to `<catalog>.agent/backups` before the first change in
each session, and the last three are kept. Every edit and applied plan can be
undone. Undo keeps anything you changed since, and leaves the agent's versions in the version
list because nothing here deletes.

## How it judges photos

The agent gets file names, folder paths, camera data and measurements. These go to
whichever AI service runs the agent.

**Previews are off until you turn them on.** In Spiteroom, open the Catalog page in
Settings and switch on "Let your AI agent see photo previews". `view_photos` can
then send small JPEGs to the same AI service, at most 1024 pixels on the longer
side and 6 at a time. They show your edits and contain no camera data or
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
| `crates/rpe-agent/src/plan.rs` | The only code that changes a catalog |
| `crates/rpe-agent/src/journal.rs` | The record of applied plans, and undo |
| `crates/rpe-agent/src/cull.rs`, `baseline.rs` | How photos are judged |
| `crates/rpe-agent/src/tools/previews.rs` | The only code that hands over a picture |
| `crates/rpe-agent/src/masks.rs` | Radial and linear masks |
| `crates/rpe-catalog/src/agent_sharing.rs` | What the user lets an agent send |
| `crates/rpe-catalog/src/app_link.rs` | How an agent asks the open app to show something |
| `crates/rpe-gui/src/agent_watch.rs`, `agent_requests.rs` | Showing changes and carrying out requests in the open app |
| `<catalog>.agent/` | Measurements and applied plans for one catalog |

The open app looks for outside changes only when the `<catalog>.agent` folder
exists. It waits while you are dragging, typing, cropping or have an unsaved edit.
A change to the version on screen can be undone there like your own edits.
