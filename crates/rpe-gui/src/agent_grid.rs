//! Bridge the New UI Filter panel and the agent without storing another view.
use super::*;
use crate::library_filter::RatingOp;
use rpe_catalog::app_link::{GridFilter, GridOptions, GridState};

fn direction(order: SortOrder) -> String {
    match order {
        SortOrder::Asc => "asc",
        SortOrder::Desc => "desc",
    }
    .into()
}

fn parse_order(order: Option<&str>, current: SortOrder) -> Result<SortOrder, String> {
    match order {
        None => Ok(current),
        Some("asc") => Ok(SortOrder::Asc),
        Some("desc") => Ok(SortOrder::Desc),
        _ => Err("Use asc or desc".into()),
    }
}

fn criteria(filter: &CullFilter) -> GridFilter {
    let (stars, comparison) = match filter.rating {
        Some(RatingFilter::AtLeast(n)) => (Some(n), Some("at_least")),
        Some(RatingFilter::AtMost(n)) => (Some(n), Some("at_most")),
        Some(RatingFilter::Exactly(n)) => (Some(n), Some("exactly")),
        Some(RatingFilter::Less(n)) => (Some(n), Some("less")),
        Some(RatingFilter::Greater(n)) => (Some(n), Some("greater")),
        Some(RatingFilter::NotEqual(n)) => (Some(n), Some("not_equal")),
        Some(RatingFilter::Unrated) => (Some(0), None),
        None => (None, None),
    };
    GridFilter {
        stars,
        comparison: comparison.map(String::from),
        flag: filter.flag.map(|flag| {
            match flag {
                Flag::Unflagged => "none",
                Flag::Pick => "pick",
                Flag::Reject => "reject",
            }
            .into()
        }),
        label: filter.label.map(|label| label.as_str().into()),
        tag: filter.tag.clone(),
    }
}

pub(super) fn state(app: &RpeApp) -> GridState {
    let (key, order) = app.browse.sort();
    let (group, group_order) = app.browse.grouping();
    let scope = match app.browse.library_filter() {
        None => "library",
        Some(LibraryFilter::Folder(_)) => "folder",
        Some(LibraryFilter::Album { .. }) => "album",
        Some(LibraryFilter::Import(_)) => "import",
    };
    GridState {
        matching: app.browse.visible_count(&app.assets),
        scope: scope.into(),
        options: GridOptions {
            filter: Some(criteria(app.browse.cull_filter())),
            sort_by: Some(
                match key {
                    SortKey::CaptureTime => "capture_time",
                    SortKey::ImportTime => "import_time",
                    SortKey::Rating => "rating",
                    SortKey::Filename => "filename",
                    SortKey::Iso => "iso",
                    SortKey::FocalLength => "focal_length",
                }
                .into(),
            ),
            order: Some(direction(order)),
            group_by: Some(
                match group {
                    None => "none",
                    Some(GroupBy::Date) => "date",
                    Some(GroupBy::Rating) => "rating",
                    Some(GroupBy::Label) => "label",
                    Some(GroupBy::Flag) => "flag",
                    Some(GroupBy::Make) => "make",
                    Some(GroupBy::Model) => "model",
                    Some(GroupBy::Lens) => "lens",
                    Some(GroupBy::Tag) => "tag",
                    Some(GroupBy::Folder) => "folder",
                    Some(GroupBy::Import) => "import",
                }
                .into(),
            ),
            group_order: Some(direction(group_order)),
        },
    }
}

fn parse_filter(f: GridFilter) -> Result<(CullFilter, RatingOp), String> {
    let op = match f.comparison.as_deref() {
        None => RatingOp::default(),
        Some(_) if f.stars.is_none() => return Err("Specify stars with comparison".into()),
        Some("at_least") => RatingOp::AtLeast,
        Some("at_most") => RatingOp::AtMost,
        Some("exactly") => RatingOp::Exactly,
        Some("greater") => RatingOp::Greater,
        Some("less") => RatingOp::Less,
        Some("not_equal") => RatingOp::NotEqual,
        _ => return Err("Unknown rating comparison".into()),
    };
    let rating = match f.stars {
        None => None,
        Some(0) if f.comparison.is_none() => Some(RatingFilter::Unrated),
        Some(n @ 1..=5) => Some(op.apply(n)),
        _ => return Err("Use 1 to 5 stars, or 0 without a comparison for unrated".into()),
    };
    if f.tag.as_ref().is_some_and(|s| s.trim().is_empty()) {
        return Err("Specify a nonempty tag".into());
    }
    let flag = f
        .flag
        .map(|s| Flag::parse(&s).ok_or("Unknown flag"))
        .transpose()?;
    let label = f
        .label
        .map(|s| {
            ColorLabel::parse(&s)
                .filter(|_| !s.is_empty())
                .ok_or("Unknown label")
        })
        .transpose()?;
    Ok((
        CullFilter {
            rating,
            flag,
            label,
            tag: f.tag,
        },
        op,
    ))
}

pub(super) fn apply(app: &mut RpeApp, options: GridOptions) -> Result<(), String> {
    // Validate the whole request before changing any part of the user's view.
    let filter = options.filter.map(parse_filter).transpose()?;
    let (key, order) = app.browse.sort();
    let sort = options
        .sort_by
        .map(|s| SortKey::parse(&s).ok_or("Unknown sort key"))
        .transpose()?
        .unwrap_or(key);
    let order = parse_order(options.order.as_deref(), order)?;
    let (group, group_order) = app.browse.grouping();
    let group = match options.group_by.as_deref() {
        None => group,
        Some("none") => None,
        Some(s) => Some(GroupBy::parse(s).ok_or("Unknown grouping")?),
    };
    let group_order = parse_order(options.group_order.as_deref(), group_order)?;
    if let Some((filter, op)) = filter {
        app.browse.set_rating_op(op);
        if &filter != app.browse.cull_filter() {
            app.set_cull_filter(filter);
            v2_library::keep_visible(app);
            app.review.pair = None;
        }
    }
    if (sort, order) != app.browse.sort() {
        app.set_sort(sort, order);
    }
    if group != app.browse.grouping().0 {
        app.set_group_by(group);
    }
    if group_order != app.browse.grouping().1 {
        app.set_group_order(group_order);
    }
    Ok(())
}
