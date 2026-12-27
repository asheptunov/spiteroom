# Spiteroom — documentation

A 10,000-ft view of how the editor is built. Start here, then drill into a
specific area. These docs describe the **shape** of the system (components, data
flow, algorithms) — not every function. For task tracking see
[`../TRACKER.md`](../TRACKER.md) and GitHub Issues; for contributing workflow see
[`../CONTRIBUTING.md`](../CONTRIBUTING.md).

| Doc | What it covers |
| --- | --- |
| [New UI](v2/README.md) | Workspace design, performance findings, implementation order and [V1 carryover tracker](v2/parity.xlsx). |
| [architecture.md](architecture.md) | Crate layout, the engine/view split, how a photo flows from disk to screen. |
| [accessibility-audit.md](accessibility-audit.md) | Undo, keyboard access and accessibility in both desktop UIs, and the desktop check script. |
| [render-pipeline.md](render-pipeline.md) | How a RAW mosaic becomes a viewable sRGB image: stages, data structures, algorithms. |
| [../docs/TESTING.md](../docs/TESTING.md) | Test layers, local CI, parity/micro gates, stress harness, and offline Lightroom corpus scorers. |
| [../docs/architecture-budgets.md](../docs/architecture-budgets.md) | Size/coupling budgets that keep files and types small, and the plan to pay off existing debt. |
| [../docs/CATALOG-COMPAT.md](../docs/CATALOG-COMPAT.md) | Catalog schema versioning, backups, integrity checks, and recovery. |
| [../docs/menu-bar-decision.md](../docs/menu-bar-decision.md) | Why the top-level menu bar is egui-drawn on every platform rather than native (#409). |
| [../docs/PANIC_RECOVERY.md](../docs/PANIC_RECOVERY.md) | Consented next-launch Rust panic reporting and the packaged Windows QA recipe. |
| [../docs/FEEDBACK.md](../docs/FEEDBACK.md) | Send Feedback: what is sent, delivery and retry, and how to try it against a local server. |
| [../docs/RELEASE_NOTES.md](../docs/RELEASE_NOTES.md) | Release-note audience, style, structure, platform language, and semantic review. |
| [../docs/RELEASING.md](../docs/RELEASING.md) | How app versions, changelog entries, and release artifacts are produced. |

> Keep these current as the code changes — they're the first point of contact
> for understanding the codebase, so a stale doc is worse than none.
