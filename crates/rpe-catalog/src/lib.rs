//! # rpe-catalog
//!
//! Cataloguing, persistence, importing, culling and querying on top of
//! `rpe-core`. A [`Catalog`] is a SQLite database of [`Asset`]s (pointers to
//! original RAW files plus cached metadata, non-destructive edits and cull
//! state). A [`Session`] models the headless interface stages a view binds to.

pub mod backup;
pub mod collections;
pub mod compatibility;
pub mod dcp;
pub mod error;
pub mod file_ops;
pub mod import;
pub mod integrity;
pub mod management;
mod migration;
pub mod model;
pub mod query;
pub mod rename;
pub mod rescan;
mod schema;
pub mod session;
pub mod store;

pub use backup::{list_backups, prune_backups, restore_backup, BackupInfo, BackupReason};
pub use error::{CatalogError, Result};
pub use import::{
    import_dir, import_dir_with, import_files, insert_probed, probe_files, scan_dir,
    split_new_paths, FileHandling, ImportBackend, ImportOptions, ImportReport, ProbePlan, ProbedFile, RollPolicy,
    ScanCandidate,
};
pub use integrity::{Finding, IntegrityReport, Severity};
pub use model::{
    Asset, AssetId, ColorLabel, CullState, DevelopAction, DevelopHistoryEntry, DevelopHistoryId,
    DevelopSnapshot, DevelopSnapshotId, DevelopVersion, DevelopVersionId, Flag, ImportId,
    SnapshotSource, VersionSummary,
};
pub use query::{
    filter, folder_tree, group, group_ids, group_ids_ordered, sort, Filter, FolderFilter,
    FolderNode, Group, GroupBy, ImportFilter, Page, QuerySpec, SortKey, SortOrder,
};
pub use rescan::{
    relink, relink_with, rescan, RelinkOptions, RelinkReport, RelinkSearch, RelinkTarget,
    RescanReport,
};
pub use session::{Module, Session};
pub use store::{
    peek, Catalog, CatalogPeek, ImportInfo, NewAsset, OpenReport, Removed, MAX_READABLE_SCHEMA,
    SCHEMA_VERSION,
};
