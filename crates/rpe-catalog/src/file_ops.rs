//! Filesystem primitives that never overwrite or delete a file by mistake.
//!
//! * [`rename_noreplace`] moves a file to a free name and refuses, atomically,
//!   if anything already holds that name.
//! * [`FileIdentity`] records which file a path meant, so a later step can check
//!   that the path still means the same file before it moves or deletes it.
//! * [`PendingFile`] writes a new file under a private name and publishes it
//!   under a free one, cleaning up only what it created.
//!
//! Renames, imports and future library moves share these rules, so keep
//! catalog and interface concerns out of this module.

mod atomic;
mod claim;
mod identity;
mod publish;
mod remove;
mod rename;

#[cfg(target_os = "linux")]
#[path = "file_ops/linux.rs"]
mod sys;
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "file_ops/darwin.rs"]
mod sys;
#[cfg(windows)]
#[path = "file_ops/windows.rs"]
mod sys;

pub use identity::{same_file, CheckDepth, FileIdentity, IdentityMatch, Recheck};
pub use publish::{
    is_partial_name, OnCollision, PendingFile, Publication, PublishError, PublishedFile,
};
pub use remove::{remove_if_same, Removal};
pub(crate) use rename::folded;
pub use rename::{rename_noreplace, RenameError};
pub(crate) use sys::sync_parent;
