//! The Library filter criteria and the GUI's display labels for the engine's
//! sort/group keys. Split from [`crate::library_browse`] so neither file
//! exceeds the architecture budgets; `LibraryBrowse` owns *instances* of
//! these, and is the only thing that mutates them.

use rpe_catalog::{Asset, ColorLabel, Flag, FolderFilter, GroupBy, ImportFilter, SortKey};

/// One active Library sidebar selection. `None` (not part of this enum —
/// see [`crate::library_browse::LibraryBrowse`]) means "All Photos". The sidebar has
/// one section per variant; selecting a row in either section replaces
/// whatever was active, so folder and import selections are mutually
/// exclusive by construction.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LibraryFilter {
    Folder(FolderFilter),
    Import(ImportFilter),
    Album {
        #[serde(default)]
        collection: Option<i64>,
        name: String,
        #[serde(skip)]
        ids: std::collections::BTreeSet<i64>,
    },
}

impl LibraryFilter {
    pub fn matches(&self, asset: &Asset) -> bool {
        match self {
            LibraryFilter::Album { ids, .. } => ids.contains(&asset.id),
            LibraryFilter::Folder(f) => f.matches(asset),
            LibraryFilter::Import(f) => f.matches(asset),
        }
    }
}

/// Display label for a [`SortKey`] in the Library sort control (#8). The
/// engine's `SortKey::parse` is for CLI text, not UI display, so the GUI owns
/// its own labels here.
pub fn sort_key_label(key: SortKey) -> &'static str {
    match key {
        SortKey::CaptureTime => "Capture time",
        SortKey::ImportTime => "Import time",
        SortKey::Rating => "Rating",
        SortKey::Filename => "Filename",
        SortKey::Iso => "ISO",
        SortKey::FocalLength => "Focal length",
    }
}

/// Display label for a [`GroupBy`] (or no grouping) in the Library group
/// control (#8). Mirrors [`sort_key_label`] — the engine owns keying, the GUI
/// owns display strings.
pub fn group_by_label(group_by: Option<GroupBy>) -> &'static str {
    match group_by {
        None => "None",
        Some(GroupBy::Date) => "Date",
        Some(GroupBy::Rating) => "Rating",
        Some(GroupBy::Label) => "Color",
        Some(GroupBy::Flag) => "Flag",
        Some(GroupBy::Make) => "Make",
        Some(GroupBy::Model) => "Model",
        Some(GroupBy::Lens) => "Lens",
        Some(GroupBy::Tag) => "Tag",
        Some(GroupBy::Folder) => "Folder",
        Some(GroupBy::Import) => "Import",
    }
}

/// Rating half of the Library filter bar: a star count read through a
/// comparator — Lightroom's ≥ / = / ≤ filter modes — plus an explicit
/// "unrated only" for finding photos that still need culling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RatingFilter {
    AtLeast(u8),
    Exactly(u8),
    AtMost(u8),
    Greater(u8),
    Less(u8),
    NotEqual(u8),
    Unrated,
}

/// How a star click in the filter bar reads. Mirrors Lightroom's comparator
/// toggle, including its default of ≥ ("rated N or more").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RatingOp {
    #[default]
    AtLeast,
    Exactly,
    AtMost,
    Greater,
    Less,
    NotEqual,
}

impl RatingOp {
    pub fn apply(self, stars: u8) -> RatingFilter {
        match self {
            RatingOp::AtLeast => RatingFilter::AtLeast(stars),
            RatingOp::Exactly => RatingFilter::Exactly(stars),
            RatingOp::AtMost => RatingFilter::AtMost(stars),
            RatingOp::Greater => RatingFilter::Greater(stars),
            RatingOp::Less => RatingFilter::Less(stars),
            RatingOp::NotEqual => RatingFilter::NotEqual(stars),
        }
    }

    /// Toggle order matches Lightroom's comparator menu: ≥ → = → ≤.
    pub fn cycle(self) -> Self {
        match self {
            RatingOp::AtLeast => RatingOp::Exactly,
            RatingOp::Exactly => RatingOp::AtMost,
            RatingOp::AtMost | RatingOp::Greater | RatingOp::Less | RatingOp::NotEqual => {
                RatingOp::AtLeast
            }
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            RatingOp::AtLeast => "≥",
            RatingOp::Exactly => "=",
            RatingOp::AtMost => "≤",
            RatingOp::Greater => ">",
            RatingOp::Less => "<",
            RatingOp::NotEqual => "≠",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            RatingOp::AtLeast => "at least",
            RatingOp::Exactly => "exactly",
            RatingOp::AtMost => "at most",
            RatingOp::Greater => "more than",
            RatingOp::Less => "less than",
            RatingOp::NotEqual => "not equal to",
        }
    }
}

/// Star/flag/label/tag criteria from the filter bar above the Library grid.
/// Orthogonal to the sidebar's folder/import selection ([`LibraryFilter`]): a
/// photo must match both, so "3+ stars in this folder" composes naturally.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct CullFilter {
    pub rating: Option<RatingFilter>,
    pub flag: Option<Flag>,
    /// Exact match, mirroring `rpe_catalog::Filter` (#8). `Some(ColorLabel::None)`
    /// is a legitimate choice: "show only unlabeled photos".
    pub label: Option<ColorLabel>,
    /// Case-insensitive match against one of an asset's tags, mirroring
    /// `rpe_catalog::Filter::matches`'s `eq_ignore_ascii_case`.
    pub tag: Option<String>,
}

impl CullFilter {
    pub fn is_active(&self) -> bool {
        self.rating.is_some() || self.flag.is_some() || self.label.is_some() || self.tag.is_some()
    }

    pub fn matches(&self, asset: &Asset) -> bool {
        let rating_ok = match self.rating {
            None => true,
            Some(RatingFilter::AtLeast(n)) => asset.cull.rating >= n,
            Some(RatingFilter::Exactly(n)) => asset.cull.rating == n,
            Some(RatingFilter::AtMost(n)) => asset.cull.rating <= n,
            Some(RatingFilter::Greater(n)) => asset.cull.rating > n,
            Some(RatingFilter::Less(n)) => asset.cull.rating < n,
            Some(RatingFilter::NotEqual(n)) => asset.cull.rating != n,
            Some(RatingFilter::Unrated) => asset.cull.rating == 0,
        };
        let tag_ok = self
            .tag
            .as_deref()
            .is_none_or(|tag| asset.cull.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)));
        rating_ok
            && tag_ok
            && self.flag.is_none_or(|f| asset.cull.flag == f)
            && self.label.is_none_or(|l| asset.cull.label == l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_catalog::SortOrder;

    #[test]
    fn labels_cover_every_sort_key_and_group_by() {
        for key in SortKey::ALL {
            assert!(!sort_key_label(key).is_empty());
        }
        assert_eq!(group_by_label(None), "None");
        for by in GroupBy::ALL {
            assert!(!group_by_label(Some(by)).is_empty());
        }
    }

    #[test]
    fn rating_op_cycles_and_renders_like_lightroom() {
        assert_eq!(RatingOp::default(), RatingOp::AtLeast);
        assert_eq!(RatingOp::AtLeast.cycle(), RatingOp::Exactly);
        assert_eq!(RatingOp::Exactly.cycle(), RatingOp::AtMost);
        assert_eq!(RatingOp::AtMost.cycle(), RatingOp::AtLeast);
        assert_eq!(RatingOp::AtLeast.apply(3), RatingFilter::AtLeast(3));
        assert_eq!(RatingOp::Exactly.apply(3), RatingFilter::Exactly(3));
        assert_eq!(RatingOp::AtMost.apply(3), RatingFilter::AtMost(3));
        for op in [RatingOp::AtLeast, RatingOp::Exactly, RatingOp::AtMost] {
            assert!(!op.symbol().is_empty());
            assert!(!op.describe().is_empty());
        }
        // Silence the unused-import lint if SortOrder stops being needed.
        let _ = SortOrder::Asc;
    }

    #[test]
    fn cull_filter_is_active_covers_every_criterion() {
        assert!(!CullFilter::default().is_active());
        for f in [
            CullFilter {
                rating: Some(RatingFilter::Unrated),
                ..CullFilter::default()
            },
            CullFilter {
                flag: Some(Flag::Pick),
                ..CullFilter::default()
            },
            CullFilter {
                label: Some(ColorLabel::None),
                ..CullFilter::default()
            },
            CullFilter {
                tag: Some("x".into()),
                ..CullFilter::default()
            },
        ] {
            assert!(f.is_active());
        }
    }
}
