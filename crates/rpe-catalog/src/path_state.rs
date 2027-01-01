use crate::{Catalog, Result};
use rusqlite::{params_from_iter, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const PATH_BATCH_SIZE: usize = 500;

/// Import discovery state of the first frame at an exact catalog path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathState {
    Absent,
    Visible,
    Hidden,
}

fn visibility(hidden: bool) -> PathState {
    if hidden {
        PathState::Hidden
    } else {
        PathState::Visible
    }
}

impl Catalog {
    /// Read the first frame's visibility directly, even if its edit data is
    /// damaged. Discovery should recognize an existing row and avoid duplicates.
    pub fn path_state(&self, path: &Path) -> Result<PathState> {
        let hidden = self
            .conn
            .query_row(
                "SELECT hidden FROM assets WHERE path = ?1 ORDER BY frame_index LIMIT 1",
                [path.to_string_lossy().as_ref()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(hidden.map_or(PathState::Absent, visibility))
    }

    /// Return one state per input, in the original order, including repeated
    /// paths. Match the same lossy SQLite path encoding used for insertion.
    pub fn path_states(&self, paths: &[PathBuf]) -> Result<Vec<PathState>> {
        let mut states = Vec::with_capacity(paths.len());
        for batch in paths.chunks(PATH_BATCH_SIZE) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let mut statement = self.conn.prepare_cached(&format!(
                "SELECT path, hidden FROM assets
                 WHERE path IN ({placeholders}) ORDER BY path, frame_index"
            ))?;
            let paths = batch.iter().map(|path| path.to_string_lossy());
            let mut rows = statement.query(params_from_iter(paths.clone()))?;
            let mut by_path = HashMap::with_capacity(batch.len());
            while let Some(row) = rows.next()? {
                by_path
                    .entry(row.get::<_, String>(0)?)
                    .or_insert(visibility(row.get(1)?));
            }
            states.extend(paths.map(|path| {
                by_path
                    .get(path.as_ref())
                    .copied()
                    .unwrap_or(PathState::Absent)
            }));
        }
        Ok(states)
    }
}
