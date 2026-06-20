//! Filtering, sorting and grouping over catalogued assets. These drive what a
//! catalog/library view would show. Operates in memory over loaded [`Asset`]s
//! so grouping by arbitrary metadata stays simple; can move into SQL later if
//! catalogs grow large.

use crate::model::{Asset, ColorLabel, Flag};

/// Criteria for narrowing a set of assets. All set fields must match (AND).
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub min_rating: Option<u8>,
    pub flag: Option<Flag>,
    pub label: Option<ColorLabel>,
    pub tag: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    /// `Some(true)` = only edited, `Some(false)` = only unedited.
    pub edited: Option<bool>,
    pub missing: Option<bool>,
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
        true
    }
}

/// Apply a filter, returning the matching assets (consumes the input).
pub fn filter(assets: Vec<Asset>, f: &Filter) -> Vec<Asset> {
    assets.into_iter().filter(|a| f.matches(a)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    CaptureTime,
    ImportTime,
    Rating,
    Filename,
    Iso,
    FocalLength,
}

impl SortKey {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}

/// Sort assets in place.
pub fn sort(assets: &mut [Asset], key: SortKey, order: SortOrder) {
    assets.sort_by(|a, b| {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Date,
    Rating,
    Label,
    Flag,
    Make,
    Model,
    Lens,
    Tag,
}

impl GroupBy {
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
            _ => None,
        }
    }
}

/// A named group of assets.
#[derive(Debug, Clone)]
pub struct Group {
    pub key: String,
    pub assets: Vec<Asset>,
}

/// Partition assets into groups. Groups are returned sorted by key; an asset
/// with multiple tags appears in each of its tag groups.
pub fn group(assets: Vec<Asset>, by: GroupBy) -> Vec<Group> {
    use std::collections::BTreeMap;
    let mut map: BTreeMap<String, Vec<Asset>> = BTreeMap::new();

    for a in assets {
        let keys: Vec<String> = match by {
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
        };
        for k in keys {
            map.entry(k).or_default().push(a.clone());
        }
    }

    map.into_iter()
        .map(|(key, assets)| Group { key, assets })
        .collect()
}

fn non_empty(s: &str) -> String {
    if s.trim().is_empty() {
        "(unknown)".to_string()
    } else {
        s.to_string()
    }
}
