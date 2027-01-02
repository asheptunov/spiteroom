//! # rpe-catalog
//!
//! Cataloguing, persistence, importing, culling and querying on top of
//! `rpe-core`. A [`Catalog`] is a SQLite database of [`Asset`]s (pointers to
//! original RAW files plus cached metadata, non-destructive edits and cull
//! state). A [`Session`] models the headless interface stages a view binds to.

pub mod agent_sharing;
pub mod app_link;
pub mod backup;
pub mod backup_summary;
pub mod batch;
pub mod collections;
pub mod compatibility;
mod copy_out;
pub mod dcp;
pub mod deletion;
pub mod denoise_attachment;
pub mod denoise_cache;
pub mod denoise_refs;
pub mod error;
pub mod external;
pub mod file_ops;
pub mod history;
pub mod import;
pub mod integrity;
mod library_locations;
pub use library_locations::{library_folder_tree, LibraryLocation};
pub mod look;
pub mod management;
mod migration;
pub mod model;
pub mod open_apps;
pub mod organization;
pub mod originals;
mod path_state;
mod photo_summary;
pub mod portable;
pub mod portable_session;
pub mod portable_snapshot;
pub mod query;
pub mod recycle_bin;
pub mod relink;
pub mod rename;
pub mod rescan;
mod restore_guard;
mod schema;
pub mod session;
pub mod shoots;
pub mod store;
pub use path_state::PathState;
pub use photo_summary::PhotoSummary;
pub mod trash;
pub mod v2_choice;
pub mod volume;

pub use backup::{list_backups, prune_backups, restore_backup, BackupInfo, BackupReason};
pub use backup_summary::{summarize_backup, BackupSummary};
pub use copy_out::{copy_files, CopyReport, Source};
pub use deletion::{
    delete_from_disk, delete_from_disk_with_events, delete_from_disk_with_progress, DeletionReport,
};
pub use error::{CatalogError, Result};
pub use history::{
    create_version_from_history, history_develop, history_steps, snapshot_names,
    snapshot_reference, version_names, version_reference, HistoryStep, NamedSnapshot, NamedVersion,
};
pub use import::{
    import_dir, import_dir_with, import_files, insert_probed, probe_files, scan_dir,
    split_new_paths, FileHandling, ImportBackend, ImportOptions, ImportReport, LeftBehind,
    ProbePlan, ProbedFile, RollPolicy, ScanCandidate, SystemBackend,
};
pub use integrity::{Finding, IntegrityReport, Severity};
pub use model::{
    Asset, AssetId, ColorLabel, CullState, DevelopAction, DevelopHistoryEntry, DevelopHistoryId,
    DevelopSnapshot, DevelopSnapshotId, DevelopVersion, DevelopVersionId, Flag, ImportId,
    SnapshotSource, VersionSummary,
};
pub use originals::{
    remove_bursts, review_burst, BurstOriginal, BurstRemoval, BurstRemovalReport, Consent,
};
pub use query::{
    filter, folder_tree, group, group_ids, group_ids_ordered, sort, Filter, FolderFilter,
    FolderNode, Group, GroupBy, ImportFilter, Page, QuerySpec, SortKey, SortOrder,
};
pub use relink::{relink, relink_with, RelinkOptions, RelinkReport, RelinkSearch, RelinkTarget};
pub use rescan::{rescan, RescanReport};
pub use restore_guard::{restore_blocker, RestoreBlocker};
pub use session::{Module, Session};
pub use store::{
    peek, Catalog, CatalogPeek, ImportInfo, NewAsset, OpenReport, Removed, MAX_READABLE_SCHEMA,
    SCHEMA_VERSION,
};
pub use trash::Trash;
