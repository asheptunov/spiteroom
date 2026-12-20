//! Keep review decisions separate from develop undo. The queue is frozen
//! until review ends so a filter cannot drop an image during auto-advance.
use super::*;

type Bounds = (AssetId, usize, rpe_catalog::CullState, [bool; 2]);
#[derive(Default)]
pub(crate) struct Review {
    pub(super) add: Option<albums::Dialog>,
    pub(super) changes: history::History,
    pub(super) tags: tags::Editor,
    pub(crate) collections: bool,
    pub(crate) pair: Option<[AssetId; 2]>,
    pub(super) anchor: Option<albums::Key>,
    pub(super) sweep: Option<sweep::Sweep>,
    queue: Vec<AssetId>,
    advance: bool,
    bounds: std::cell::RefCell<Option<Bounds>>,
    undo: Vec<(AssetId, Action)>,
}

impl Review {
    pub(crate) fn tags_changed(&mut self) {
        self.tags.cached = None;
    }
    pub(crate) fn photos_removed(&mut self, assets: &crate::snapshot::AssetSnapshot) {
        self.changes.prune(assets);
        self.tags = Default::default();
    }
    pub(super) fn can_step(&self, app: &RpeApp, delta: isize) -> bool {
        let Some(id) = app.session.active_id() else {
            return false;
        };
        if self.queue.is_empty() {
            let Some(a) = app.asset(id) else { return false };
            let mut cache = self.bounds.borrow_mut();
            if let Some((active, n, cull, edges)) = cache.as_ref() {
                if *active == id && *n == app.assets.len() && *cull == a.cull {
                    return edges[usize::from(delta > 0)];
                }
            }
            let order = app.selection_order();
            let edges = [
                neighbor(&order, id, -1).is_some(),
                neighbor(&order, id, 1).is_some(),
            ];
            *cache = Some((id, app.assets.len(), a.cull.clone(), edges));
            edges[usize::from(delta > 0)]
        } else if delta < 0 {
            self.queue.first() != Some(&id)
        } else {
            self.queue.last() != Some(&id)
        }
    }

    pub(super) fn finish(&mut self) {
        self.bounds.get_mut().take();
        self.advance = false;
        self.queue.clear();
        self.undo.clear();
    }
    pub(super) fn order(&self, app: &RpeApp) -> Vec<AssetId> {
        if self.queue.is_empty() {
            app.selection_order()
        } else {
            self.queue.clone()
        }
    }
}

pub(super) fn start(app: &mut RpeApp, ids: Vec<AssetId>) {
    if let Some(&first) = ids.first() {
        app.review.finish();
        app.review.queue = ids;
        app.session.select_single(first);
        app.session.enter_module(Module::Develop);
    }
}

pub(crate) fn step(app: &mut RpeApp, delta: isize) -> bool {
    if app.review.queue.is_empty() {
        return false;
    }
    if let Some(next) = app
        .session
        .active_id()
        .and_then(|id| neighbor(&app.review.queue, id, delta))
    {
        app.session.select_single(next);
    }
    true
}

pub(crate) fn review_action(app: &mut RpeApp, action: Action) -> bool {
    if app.review.queue.is_empty() || app.session.selection_len() > 1 {
        return false;
    }
    let Some(id) = app.session.active_id() else {
        return false;
    };
    let Some(asset) = app.asset(id) else {
        return false;
    };
    let previous = match action {
        Action::Rate(_) => Action::Rate(asset.cull.rating),
        Action::Flag(_) => Action::Flag(asset.cull.flag),
        Action::Label(_) => Action::Label(asset.cull.label),
        _ => return false,
    };
    apply(app, action);
    let changed = app.asset(id).is_some_and(|a| match previous {
        Action::Rate(n) => a.cull.rating != n,
        Action::Flag(f) => a.cull.flag != f,
        Action::Label(l) => a.cull.label != l,
        _ => false,
    });
    if changed {
        app.review.undo.push((id, previous));
        if app.review.advance {
            step(app, 1);
        }
    }
    true
}

fn undo(app: &mut RpeApp) {
    if let Some((id, previous)) = app.review.undo.pop() {
        app.session.select_single(id);
        match previous {
            Action::Rate(n) => app.set_rating(id, n),
            Action::Flag(f) => app.set_flag(id, f),
            Action::Label(l) => app.set_label(id, l),
            _ => unreachable!(),
        }
    }
}

fn apply(app: &mut RpeApp, action: Action) {
    match action {
        Action::Rate(n) => {
            app.rate_selection(n);
        }
        Action::Flag(f) => app.flag_selection(f),
        Action::Label(l) => {
            app.label_selection(l);
        }
        _ => unreachable!(),
    }
}

pub(super) fn marks(app: &mut RpeApp, ui: &mut egui::Ui) {
    rate::evaluate(app, ui);
}
#[path = "v2_library_rate.rs"]
mod rate;
pub(super) use rate::{evaluate, filter_controls};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::app_with_photos;
    #[test]
    fn filtered_review_remains_stable_and_undo_targets_the_previous_frame() {
        let (mut app, ids) = app_with_photos(3);
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::Unrated),
            ..Default::default()
        });
        start(&mut app, ids.clone());
        app.review.advance = true;
        assert!(review_action(&mut app, Action::Rate(4)));
        assert_eq!(app.session.active_id(), Some(ids[1]));
        assert!(!app.visible_asset_ids().contains(&ids[0]));
        assert_eq!(app.review.order(&app), ids);
        assert!(review_action(&mut app, Action::Flag(Flag::Pick)));
        assert_eq!(app.session.active_id(), Some(ids[2]));
        undo(&mut app);
        assert_eq!(app.session.active_id(), Some(ids[1]));
        assert_eq!(app.asset(ids[1]).unwrap().cull.flag, Flag::Unflagged);
        undo(&mut app);
        assert_eq!(app.session.active_id(), Some(ids[0]));
        assert_eq!(app.asset(ids[0]).unwrap().cull.rating, 0);
        assert_eq!(app.visible_asset_ids().len(), 3);
        app.review.finish();
        assert!(!step(&mut app, 1));
        assert!(!review_action(&mut app, Action::Rate(1)));
    }

    #[test]
    fn collection_back_preserves_filters() {
        let (mut app, _) = app_with_photos(3);
        let ctx = egui::Context::default();
        app.session.enter_module(Module::Library);
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::Unrated),
            ..Default::default()
        });
        app.review.collections = true;
        let groups = tiles::collections(&app.visible_assets_ordered(), &app.imports);
        assert_eq!(groups.len(), 1);
        albums::open(&mut app, &groups[0]);
        assert_eq!(app.visible_asset_ids().len(), 3);
        back(&mut app, &ctx);
        assert_eq!(title(&app, &ctx).0, "Collections");
        back(&mut app, &ctx);
        assert_eq!(title(&app, &ctx).0, "Library");
        assert!(app.browse.cull_filter().is_active());
    }
}
