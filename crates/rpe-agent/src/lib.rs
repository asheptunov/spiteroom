//! # rpe-agent
//!
//! Lets an AI agent work on a Spiteroom catalog without being able to do harm.
//!
//! - Tools that change anything only return a [`plan::Plan`]. A separate step
//!   applies it, so the user can see what would happen first.
//! - Nothing here can delete, move, rename or write a photo file.
//! - A picture is handed over only by `view_photos`, small, without metadata,
//!   and only after the user turns previews on.
//! - The user's own edits are kept. An edit to a photo they have worked on goes
//!   into a new Develop version, unless they ask for the current one.
//! - Flags, ratings and labels the user has already set are kept.
//! - Each applied plan is recorded and can be undone.
//!
//! See `docs/AGENT-ACCESS.md`.

pub mod baseline;
pub mod cull;
pub mod journal;
pub mod masks;
pub mod mcp;
pub mod measure;
pub mod pixels;
pub mod plan;
pub mod select;
pub mod session;
pub mod sliders;
#[cfg(test)]
mod testing;
pub mod tools;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Where this keeps its records for a catalog: a folder beside it.
pub fn folder_for(catalog: &Path) -> PathBuf {
    rpe_catalog::external::agent_folder(catalog)
}

/// Replace a file completely or not at all.
pub(crate) fn write_file(file: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("couldn't create {}", folder.display()))?;
    }
    let draft = file.with_extension("tmp");
    std::fs::write(&draft, bytes)
        .and_then(|()| std::fs::rename(&draft, file))
        .with_context(|| format!("couldn't save {}", file.display()))
}
