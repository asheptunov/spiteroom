//! Filtering, sorting and grouping over catalogued assets. These drive what a
//! catalog/library view would show.
//!
//! The functions here ([`filter`], [`sort`], [`group`]) are the in-memory
//! reference semantics. For catalogs too large to load fully, [`crate::Catalog::query`]
//! runs the same [`Filter`]/sort/pagination against SQLite, pushing what it can
//! into a `WHERE`/`ORDER BY`/`LIMIT` and falling back to these functions for the
//! rest — so the two always agree. [`QuerySpec::apply`] is that shared oracle.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::model::{Asset, AssetId, ColorLabel, Flag, ImportId};

/// Criteria for narrowing a set of assets. All set fields must match (AND).
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub min_rating: Option<u8>,
    pub flag: Option<Flag>,
    pub label: Option<ColorLabel>,
    pub tag: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    /// Restrict to a folder subtree (or assets with no known parent folder).
    pub folder: Option<FolderFilter>,
    /// `Some(true)` = only edited, `Some(false)` = only unedited.
    pub edited: Option<bool>,
    pub missing: Option<bool>,
    /// Restrict to one import run (or assets with no import event).
    pub import: Option<ImportFilter>,
}

impl Filter {
    pub fn matches(&self, a: &Asset) -> bool {
        if let Some(min) = self.min_rating {
            if a.cull.rating < min {
                return false;
            }
        }
        if let Some(flag) = self.flag {
            if a.cull.flag != flag {
                return false;
            }
        }
        if let Some(label) = self.label {
            if a.cull.label != label {
                return false;
            }
        }
        if let Some(tag) = &self.tag {
            if !a.cull.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                return false;
            }
        }
        if let Some(make) = &self.make {
            if !a.metadata.make.eq_ignore_ascii_case(make) {
                return false;
            }
        }
        if let Some(model) = &self.model {
            if !a.metadata.model.eq_ignore_ascii_case(model) {
                return false;
            }
        }
        if let Some(folder) = &self.folder {
            if !folder.matches(a) {
                return false;
            }
        }
        if let Some(edited) = self.edited {
            if a.is_edited() != edited {
                return false;
            }
        }
        if let Some(missing) = self.missing {
            if a.missing != missing {
                return false;
            }
        }
        if let Some(import) = &self.import {
            if !import.matches(a) {
                return false;
            }
        }
        true
    }
}

/// Apply a filter, returning the matching assets (consumes the input).
pub fn filter(assets: Vec<Asset>, f: &Filter) -> Vec<Asset> {
    assets.into_iter().filter(|a| f.matches(a)).collect()
}

/// A folder selection used by catalog views.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FolderFilter {
    /// Assets whose parent folder is `path` or below it.
    Known(PathBuf),
    /// Assets whose path has no usable parent folder.
    Unknown,
}

impl FolderFilter {
    pub fn known(path: impl Into<PathBuf>) -> Self {
        FolderFilter::Known(path.into())
    }

    pub fn matches(&self, asset: &Asset) -> bool {
        self.matches_path(&asset.path)
    }

    /// Folder membership follows the catalog path independently of its availability.
    pub fn matches_path(&self, path: &Path) -> bool {
        let parent = photo_folder(path);
        match self {
            FolderFilter::Known(folder) => parent.is_some_and(|parent| parent.starts_with(folder)),
            FolderFilter::Unknown => parent.is_none(),
        }
    }
}

/// An import selection used by catalog views, mirroring [`FolderFilter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ImportFilter {
    /// Assets from one import run.
    Known(ImportId),
    /// Assets with no import event (legacy catalogs, or no known source).
    Untracked,
}

impl ImportFilter {
    pub fn matches(&self, asset: &Asset) -> bool {
        match self {
            ImportFilter::Known(id) => asset.import_id == Some(*id),
            ImportFilter::Untracked => asset.import_id.is_none(),
        }
    }
}

/// One row in the Library folder sidebar. Rows are sorted so parents appear
/// before descendants; `total_assets` is recursive so clicking a parent shows
/// all photos below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderNode {
    /// `None` is the explicit "(unknown folder)" bucket.
    pub path: Option<PathBuf>,
    pub label: String,
    pub depth: usize,
    pub direct_assets: usize,
    pub total_assets: usize,
    pub missing_assets: usize,
}

impl FolderNode {
    pub fn filter(&self) -> FolderFilter {
        match &self.path {
            Some(path) => FolderFilter::Known(path.clone()),
            None => FolderFilter::Unknown,
        }
    }

    /// A known folder with any missing original below it. Unknown folders are
    /// distinct from known-but-missing folders and never count as missing here.
    pub fn contains_missing(&self) -> bool {
        self.path.is_some() && self.missing_assets > 0
    }
}

/// Build a nested folder summary from asset paths. The catalog stores original
/// file paths, not mutable folder records, so folder organization is derived
/// from each asset's parent path and can be rebuilt cheaply for views.
pub fn folder_tree(assets: &[Asset]) -> Vec<FolderNode> {
    folder_tree_paths(
        assets
            .iter()
            .map(|asset| (asset.path.as_path(), asset.missing)),
    )
}

pub(crate) fn folder_tree_paths<'a>(
    paths: impl IntoIterator<Item = (&'a Path, bool)>,
) -> Vec<FolderNode> {
    #[derive(Default)]
    struct Counts {
        direct: usize,
        total: usize,
        missing: usize,
    }

    // Count per folder as spelled first. Views call this every frame, and
    // walking and comparing paths for each photo took 60 ms for 10,000 (#529).
    let mut unknown = Counts::default();
    let mut folders: Vec<(&Path, Counts)> = Vec::new();
    let mut seen: HashMap<&OsStr, usize> = HashMap::new();
    for (path, missing) in paths {
        let counts = match photo_folder(path) {
            None => &mut unknown,
            Some(folder) => {
                let index = *seen.entry(folder.as_os_str()).or_insert(folders.len());
                if index == folders.len() {
                    folders.push((folder, Counts::default()));
                }
                &mut folders[index].1
            }
        };
        counts.direct += 1;
        counts.total += 1;
        counts.missing += usize::from(missing);
    }

    let mut by_folder: BTreeMap<PathBuf, Counts> = BTreeMap::new();
    for (folder, own) in folders {
        by_folder.entry(folder.to_path_buf()).or_default().direct += own.direct;
        for ancestor in folder_ancestors(folder) {
            let counts = by_folder.entry(ancestor).or_default();
            counts.total += own.total;
            counts.missing += own.missing;
        }
    }

    let mut out: Vec<FolderNode> = by_folder
        .into_iter()
        .map(|(path, counts)| FolderNode {
            label: folder_label(&path),
            depth: folder_depth(&path),
            path: Some(path),
            direct_assets: counts.direct,
            total_assets: counts.total,
            missing_assets: counts.missing,
        })
        .collect();
    out.sort_by(|a, b| {
        a.path
            .as_ref()
            .map(|p| p.to_string_lossy().to_lowercase())
            .cmp(&b.path.as_ref().map(|p| p.to_string_lossy().to_lowercase()))
    });

    if unknown.total > 0 {
        out.push(FolderNode {
            path: None,
            label: "(unknown folder)".into(),
            depth: 0,
            direct_assets: unknown.direct,
            total_assets: unknown.total,
            missing_assets: unknown.missing,
        });
    }
    out
}

fn asset_folder(asset: &Asset) -> Option<&Path> {
    photo_folder(&asset.path)
}

fn photo_folder(path: &Path) -> Option<&Path> {
    path.parent().filter(|p| !p.as_os_str().is_empty())
}

fn folder_ancestors(folder: &Path) -> Vec<PathBuf> {
    let mut ancestors = Vec::new();
    let mut current = Some(folder);
    while let Some(path) = current {
        if has_named_component(path) {
            ancestors.push(path.to_path_buf());
        }
        current = path.parent().filter(|p| !p.as_os_str().is_empty());
    }
    ancestors
}

fn has_named_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::Normal(_)))
}

fn folder_label(path: &Path) -> String {
    path.file_name()
        .map(|f| f.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn folder_depth(path: &Path) -> usize {
    path.components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count()
        .saturating_sub(1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    CaptureTime,
    ImportTime,
    Rating,
    Filename,
    Iso,
    FocalLength,
}

impl SortKey {
    /// Every variant, in the order UIs should list them. A `match` would
    /// force call sites to update on a new variant; a hand-written list
    /// wouldn't, so this is the one array literal callers should copy from.
    pub const ALL: [SortKey; 6] = [
        SortKey::CaptureTime,
        SortKey::ImportTime,
        SortKey::Rating,
        SortKey::Filename,
        SortKey::Iso,
        SortKey::FocalLength,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "capture" | "capture_time" | "date" | "captured" => Some(SortKey::CaptureTime),
            "import" | "import_time" | "imported" => Some(SortKey::ImportTime),
            "rating" | "stars" => Some(SortKey::Rating),
            "filename" | "name" => Some(SortKey::Filename),
            "iso" => Some(SortKey::Iso),
            "focal" | "focal_length" => Some(SortKey::FocalLength),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    pub fn toggled(self) -> Self {
        match self {
            SortOrder::Asc => SortOrder::Desc,
            SortOrder::Desc => SortOrder::Asc,
        }
    }
}

/// Sort assets in place. Works on `[Asset]` or `[&Asset]` alike, so callers
/// that only need a re-ordered view (e.g. a GUI's filtered subset) can sort
/// borrows instead of cloning every matching asset.
pub fn sort<T: std::borrow::Borrow<Asset>>(assets: &mut [T], key: SortKey, order: SortOrder) {
    assets.sort_by(|a, b| {
        let (a, b) = (a.borrow(), b.borrow());
        let ord = match key {
            SortKey::CaptureTime => a.captured_at.cmp(&b.captured_at),
            SortKey::ImportTime => a.imported_at.cmp(&b.imported_at),
            SortKey::Rating => a.cull.rating.cmp(&b.cull.rating),
            SortKey::Filename => a.filename.to_lowercase().cmp(&b.filename.to_lowercase()),
            SortKey::Iso => a.metadata.iso.cmp(&b.metadata.iso),
            SortKey::FocalLength => cmp_opt_f64(a.metadata.focal_length, b.metadata.focal_length),
        };
        // Stable tie-break on filename so ordering is deterministic.
        let ord = ord.then_with(|| a.filename.cmp(&b.filename));
        match order {
            SortOrder::Asc => ord,
            SortOrder::Desc => ord.reverse(),
        }
    });
}

fn cmp_opt_f64(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GroupBy {
    Date,
    Rating,
    Label,
    Flag,
    Make,
    Model,
    Lens,
    Tag,
    Folder,
    Import,
}

impl GroupBy {
    /// Every variant, in the order UIs should list them. A `match` would
    /// force call sites to update on a new variant; a hand-written list
    /// wouldn't, so this is the one array literal callers should copy from.
    pub const ALL: [GroupBy; 10] = [
        GroupBy::Date,
        GroupBy::Rating,
        GroupBy::Label,
        GroupBy::Flag,
        GroupBy::Make,
        GroupBy::Model,
        GroupBy::Lens,
        GroupBy::Tag,
        GroupBy::Folder,
        GroupBy::Import,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "date" | "day" => Some(GroupBy::Date),
            "rating" | "stars" => Some(GroupBy::Rating),
            "label" | "color" => Some(GroupBy::Label),
            "flag" => Some(GroupBy::Flag),
            "make" => Some(GroupBy::Make),
            "model" | "camera" => Some(GroupBy::Model),
            "lens" => Some(GroupBy::Lens),
            "tag" | "tags" | "keyword" => Some(GroupBy::Tag),
            "folder" | "folders" | "directory" | "dir" => Some(GroupBy::Folder),
            "import" | "imports" => Some(GroupBy::Import),
            _ => None,
        }
    }

    /// The group key(s) one asset falls into under this dimension — the
    /// per-asset core of [`group`]. An asset can fall into multiple groups
    /// (e.g. one per tag under `GroupBy::Tag`); most dimensions produce
    /// exactly one key. Shared by `group` and the GUI's section builder so
    /// the two can't disagree on keying (#8).
    pub fn keys_for(self, a: &Asset) -> Vec<String> {
        match self {
            GroupBy::Date => vec![a
                .captured_at
                .as_deref()
                .map(|s| s.chars().take(10).collect())
                .unwrap_or_else(|| "(no date)".to_string())],
            GroupBy::Rating => vec![format!("{} star", a.cull.rating)],
            GroupBy::Label => vec![a.cull.label.as_str().to_string()],
            GroupBy::Flag => vec![match a.cull.flag {
                Flag::Pick => "pick",
                Flag::Reject => "reject",
                Flag::Unflagged => "unflagged",
            }
            .to_string()],
            GroupBy::Make => vec![non_empty(&a.metadata.make)],
            GroupBy::Model => vec![non_empty(&a.metadata.model)],
            GroupBy::Lens => vec![a
                .metadata
                .lens
                .clone()
                .unwrap_or_else(|| "(no lens)".to_string())],
            GroupBy::Tag => {
                if a.cull.tags.is_empty() {
                    vec!["(untagged)".to_string()]
                } else {
                    a.cull.tags.clone()
                }
            }
            GroupBy::Folder => vec![asset_folder(a)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(unknown folder)".to_string())],
            GroupBy::Import => vec![a
                .import_id
                .map(|id| format!("import {id}"))
                .unwrap_or_else(|| "(untracked)".to_string())],
        }
    }

    /// The inter-group sort rank for one of this dimension's display keys (as
    /// returned by [`keys_for`](Self::keys_for)) — the ascending-order
    /// position of that section among its siblings. Display strings and
    /// section order are different concerns: `Label`'s and `Flag`'s natural
    /// orders aren't alphabetical, and `Import`'s isn't lexical, so ordering
    /// by the display string (what `partition` did before #8 follow-up) put
    /// sections in the wrong order. This is the one ordering source shared by
    /// [`group`], [`group_ids`], and the GUI's section builder.
    ///
    /// Sentinel/empty buckets ("(no date)", "(untagged)", "none" label,
    /// "(untracked)", etc.) sort last in ascending order, matching Lightroom.
    fn order_key(self, key: &str) -> GroupOrderKey {
        match self {
            GroupBy::Label => GroupOrderKey::Rank(match key {
                "red" => 0,
                "yellow" => 1,
                "green" => 2,
                "blue" => 3,
                "purple" => 4,
                _ => u32::MAX, // "none" (Unlabeled) sorts last.
            }),
            GroupBy::Flag => GroupOrderKey::Rank(match key {
                "pick" => 0,
                "unflagged" => 1,
                _ => 2, // "reject"
            }),
            GroupBy::Rating => GroupOrderKey::Rank(
                key.split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(u32::MAX),
            ),
            GroupBy::Import => match key.strip_prefix("import ").and_then(|n| n.parse().ok()) {
                Some(id) => GroupOrderKey::Id(id),
                None => GroupOrderKey::Id(i64::MAX), // "(untracked)" sorts last.
            },
            // Date/Make/Model/Lens/Tag/Folder: the display string is already
            // the right order (chronological for Date, alphabetical for the
            // rest), but each dimension's one fixed sentinel must still be
            // pushed last explicitly — ASCII `(` sorts *before* letters and
            // digits, not after. Matched against the exact sentinel
            // `keys_for` emits (not a `starts_with('(')` heuristic), so a
            // real folder or tag name that happens to start with `(` isn't
            // mistaken for one.
            GroupBy::Date => GroupOrderKey::Display(key == "(no date)"),
            GroupBy::Make | GroupBy::Model => GroupOrderKey::Display(key == "(unknown)"),
            GroupBy::Lens => GroupOrderKey::Display(key == "(no lens)"),
            GroupBy::Tag => GroupOrderKey::Display(key == "(untagged)"),
            GroupBy::Folder => GroupOrderKey::Display(key == "(unknown folder)"),
        }
    }
}

/// Sort key for one group's display key, produced by [`GroupBy::order_key`].
/// `Display(is_sentinel)` falls back to ordering by the display string
/// itself, with sentinel ("(no date)", "(untagged)", ...) buckets pushed
/// after every non-sentinel one; the other variants let a dimension override
/// that with a semantic rank while still comparing against `Display`-ordered
/// dimensions via `(rank, display)` tuples in [`partition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupOrderKey {
    Rank(u32),
    Id(i64),
    Display(bool),
}

/// A named group of assets.
#[derive(Debug, Clone)]
pub struct Group {
    pub key: String,
    pub assets: Vec<Asset>,
}

/// Partition assets into groups, ordered ascending by [`GroupBy::order_key`].
/// An asset with multiple tags appears in each of its tag groups.
pub fn group(assets: Vec<Asset>, by: GroupBy) -> Vec<Group> {
    partition(&assets, by, SortOrder::Asc, |a| a.clone())
        .into_iter()
        .map(|(key, assets)| Group { key, assets })
        .collect()
}

/// Partition assets into `(key, ids)` sections, in the same order as
/// [`group`] (they share this function). Cheaper than `group` for callers
/// that only need ids, not owned/cloned assets — e.g. a GUI selecting a
/// section's thumbnails by id.
pub fn group_ids<T: std::borrow::Borrow<Asset>>(
    assets: &[T],
    by: GroupBy,
) -> Vec<(String, Vec<AssetId>)> {
    partition(assets, by, SortOrder::Asc, |a| a.id)
}

/// [`group_ids`], with the inter-group order reversed when `order` is
/// [`SortOrder::Desc`]. Within-section order is untouched either way — this
/// only flips which section heads the list.
pub fn group_ids_ordered<T: std::borrow::Borrow<Asset>>(
    assets: &[T],
    by: GroupBy,
    order: SortOrder,
) -> Vec<(String, Vec<AssetId>)> {
    partition(assets, by, order, |a| a.id)
}

/// Shared assembly core of [`group`]/[`group_ids`]/[`group_ids_ordered`]:
/// bucket `assets` by `by.keys_for`, then return buckets ordered by
/// `by.order_key` (ties broken by the display key), reversed when `order` is
/// `Desc`. `push` extracts whatever payload the caller wants to keep per
/// membership.
fn partition<T: std::borrow::Borrow<Asset>, U>(
    assets: &[T],
    by: GroupBy,
    order: SortOrder,
    push: impl Fn(&Asset) -> U,
) -> Vec<(String, Vec<U>)> {
    use std::collections::BTreeMap;
    let mut map: BTreeMap<String, Vec<U>> = BTreeMap::new();

    for a in assets {
        let a = a.borrow();
        for k in by.keys_for(a) {
            map.entry(k).or_default().push(push(a));
        }
    }

    let mut buckets: Vec<(String, Vec<U>)> = map.into_iter().collect();
    // `sort_by_cached_key` computes `order_key` once per bucket up front
    // instead of on every comparison `sort_by` would make — `Rating`/`Import`
    // parse their rank back out of the display string, so recomputing it
    // O(n log n) times would repeat that parsing for no reason. Ties (both
    // `Display`, or a `Rank`/`Id` collision) break on the display key so
    // order stays deterministic.
    buckets.sort_by_cached_key(|(key, _)| (by.order_key(key).rank(), key.clone()));
    if order == SortOrder::Desc {
        buckets.reverse();
    }
    buckets
}

impl GroupOrderKey {
    /// A total order over the three variants for use as a primary sort key;
    /// ties (including any two non-sentinel `Display` keys) fall through to
    /// comparing the display string itself in [`partition`].
    fn rank(self) -> i64 {
        match self {
            GroupOrderKey::Rank(r) => r as i64,
            GroupOrderKey::Id(id) => id,
            GroupOrderKey::Display(is_sentinel) => is_sentinel as i64,
        }
    }
}

fn non_empty(s: &str) -> String {
    if s.trim().is_empty() {
        "(unknown)".to_string()
    } else {
        s.to_string()
    }
}

/// A window (page) of a query result: skip `offset` matches, then take up to
/// `limit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub offset: usize,
    pub limit: usize,
}

/// A complete catalog query: [`Filter`], then an optional sort, then an optional
/// page.
///
/// `sort == None` means the catalog's default order — capture time ascending
/// with nulls last, then filename — the same order [`crate::Catalog::all_assets`]
/// returns.
#[derive(Debug, Clone, Default)]
pub struct QuerySpec {
    pub filter: Filter,
    pub sort: Option<(SortKey, SortOrder)>,
    pub page: Option<Page>,
}

impl QuerySpec {
    /// Evaluate this query in memory over `assets`: filter, then sort, then page.
    ///
    /// This is the reference semantics — the oracle that the SQL-backed
    /// [`crate::Catalog::query`] must reproduce. It is deliberately independent
    /// of the input order (an unsorted `sort` still imposes the default order),
    /// so the same result falls out regardless of how the rows were loaded.
    pub fn apply(&self, assets: Vec<Asset>) -> Vec<Asset> {
        let mut v = filter(assets, &self.filter);
        match self.sort {
            Some((key, order)) => sort(&mut v, key, order),
            None => v.sort_by(default_order),
        }
        match self.page {
            Some(p) => v.into_iter().skip(p.offset).take(p.limit).collect(),
            None => v,
        }
    }
}

/// The catalog's default order: capture time ascending with nulls last, then
/// filename (byte order). Mirrors `Catalog::all_assets`'s `ORDER BY`.
pub(crate) fn default_order(a: &Asset, b: &Asset) -> Ordering {
    // `false < true`, so a present capture time (is_none = false) sorts before a
    // missing one — nulls last.
    a.captured_at
        .is_none()
        .cmp(&b.captured_at.is_none())
        .then_with(|| a.captured_at.cmp(&b.captured_at))
        .then_with(|| a.filename.cmp(&b.filename))
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
