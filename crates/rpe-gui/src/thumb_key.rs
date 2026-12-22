//! What names a thumbnail.

use super::*;

/// What a thumbnail is wanted for. Both the catalogued surfaces (keyed by
/// asset id) and the import dialog (keyed by path, since there is no id before
/// import) go through one queue and one cache.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum ThumbKey {
    /// A catalogued asset. The path is part of the key so a relinked or
    /// replaced file never shows the previous file's thumbnail.
    Asset(AssetId, PathBuf),
    /// A later frame of a roll file. The first frame is [`Self::Asset`].
    Frame(AssetId, PathBuf, u32),
    /// A file not (yet) in the catalog — the import dialog's grid.
    Path(PathBuf),
}

impl ThumbKey {
    pub(crate) fn asset(asset: &Asset) -> Self {
        match asset.frame_index {
            0 => Self::Asset(asset.id, asset.path.clone()),
            frame => Self::Frame(asset.id, asset.path.clone(), frame),
        }
    }

    /// The file to decode. Every variant carries one.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Asset(_, path) | Self::Frame(_, path, _) | Self::Path(path) => path,
        }
    }

    /// The frame of [`Self::path`] to decode.
    pub(crate) fn frame(&self) -> u32 {
        match self {
            Self::Frame(_, _, frame) => *frame,
            Self::Asset(..) | Self::Path(_) => 0,
        }
    }
}
