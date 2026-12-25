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
3. Open the same catalog in Spiteroom to watch the changes arrive.
4. Ask for something:
   - "What's in this catalog?"
   - "Cull the bursts from Saturday. Show me the plan first."
   - "Fix photos that are clearly too dark or noisy, and leave the rest."
   - "Give me three different looks for photo 12."
   - "Undo the last thing you did."

## What it can't do

- Delete, move, rename, export or write any photo file. No such tool exists.
  Rejecting a photo only sets its flag.
- Change anything without a plan. The planning tools return a plan, and only
  `apply_plan` carries one out. The agent is told to ask you first, but it is
  the agent's own approval settings that enforce this.
- Replace your edits. Every edit becomes a new Develop version.
- Replace a flag, rating or label you set. A burst where you flagged or rated
  any frame is left alone.
- Overwrite newer work. A photo you changed after the plan was made is skipped.
- Upgrade a catalog's format, which could lock out your installed Spiteroom.

The catalog is backed up to `<catalog>.agent/backups` before the first change in
each session, and the last three are kept. Every applied plan can be undone. Undo
keeps anything you changed since, and leaves the agent's versions in the version
list because nothing here deletes.

## How it judges photos

No image leaves the computer and the agent never sees one. It gets file names,
folder paths, camera data and measurements, which go to whichever AI service
runs the agent.

- **Culling** compares fine detail between frames taken within a second of each
  other by the same camera. It can't tell closed eyes, a bad expression, or
  which subject matters. A sharp background can hide a blurred subject. In very
  grainy bursts it keeps blurry frames, because grain looks like fine detail.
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
| `crates/rpe-gui/src/agent_watch.rs` | Showing changes in the open app |
| `<catalog>.agent/` | Measurements and applied plans for one catalog |

The open app looks for outside changes only when the `<catalog>.agent` folder
exists. It waits while you are dragging, typing, cropping, masking or have an
unsaved edit.
