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
    pub(super) cards: cards::Cards,
    pub(super) sweep: Option<sweep::Sweep>,
    queue: Vec<AssetId>,
    advance: bool,
    pub(crate) grid: super::cursor::Grid,
    bounds: std::cell::RefCell<Option<Bounds>>,
    undo: Vec<(AssetId, Action)>,
}

impl Review {
    pub(crate) fn reviewing(&self) -> bool {
        !self.queue.is_empty()
    }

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

/// Open one photo. A review it isn't part of ends.
pub(crate) fn open(app: &mut RpeApp, id: AssetId) {
    if !app.review.queue.contains(&id) {
        app.review.finish();
    }
    app.session.select_single(id);
    app.session.enter_module(Module::Develop);
}

pub(crate) fn start(app: &mut RpeApp, ids: Vec<AssetId>) {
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

/// Route both Rate buttons and keyboard decisions through the same queue.
pub(crate) fn apply_mark(app: &mut RpeApp, action: Action) {
    if !review_action(app, action) {
        apply(app, action);
        // A mark can move a photo out of a filtered gallery.
        if app.session.module() == Module::Library && app.browse.cull_filter().is_active() {
            super::keep_visible(app);
        }
    }
}

fn review_action(app: &mut RpeApp, action: Action) -> bool {
    if app.review.queue.is_empty() {
        return false;
    }
    let Some(id) = app.session.active_id() else {
        return false;
    };
    if app.cull_targets() != [id] {
        return false;
    }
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
    }
    // Choosing an existing flag or clearing an empty field is a review
    // decision too. A failed write must never move the user forward.
    let confirmed = matches!((action,previous),
        (Action::Flag(a),Action::Flag(b)) if a==b)
        || matches!(
            (action, previous),
            (Action::Rate(0), Action::Rate(0))
                | (
                    Action::Label(ColorLabel::None),
                    Action::Label(ColorLabel::None)
                )
        );
    if app.review.advance && (changed || confirmed) {
        step(app, 1);
    }
    true
}

fn undo(app: &mut RpeApp) {
    if let Some(&(id, previous)) = app.review.undo.last() {
        app.session.select_single(id);
        if history::take_back(app, id, previous) || history::mark_photos(app, &[id], previous) {
            app.review.undo.pop();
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

/// If the open photo is the lone target, remember where to go in the current
/// filmstrip order before the mark can remove it from that order.
pub(super) fn filtered_develop_neighbor(
    app: &RpeApp,
    ids: &[AssetId],
    mark: Action,
) -> Option<(AssetId, AssetId)> {
    let active = app.session.active_id()?;
    let filter = app.browse.cull_filter();
    let filtered_mark = match mark {
        Action::Rate(_) => filter.rating.is_some(),
        Action::Label(_) => filter.label.is_some(),
        _ => false,
    };
    if app.session.module() != Module::Develop
        || app.review.reviewing()
        || app.session.selection() != [active]
        || ids != [active]
        || !filtered_mark
    {
        return None;
    }
    let visible = app.visible_asset_ids();
    let index = visible.iter().position(|&id| id == active)?;
    let next = visible
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|i| visible.get(i)))?;
    Some((active, *next))
}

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
        // Undoing each decision here leaves nothing for Undo to repeat.
        assert!(!super::super::gallery_actions(&app)[0]);
        app.review.finish();
        assert!(!step(&mut app, 1));
        assert!(!review_action(&mut app, Action::Rate(1)));
    }

    #[test]
    fn review_keyboard_colors_advance_and_echo_the_actual_shortcut() {
        let (mut app, ids) = app_with_photos(6);
        start(&mut app, ids.clone());
        app.review.advance = true;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if !crate::v2::enabled(ui.ctx()) {
                    crate::v2::enable(ui.ctx(), true);
                }
                crate::v2::lenses::restore(
                    ui.ctx(),
                    crate::v2::lenses::Options {
                        action_feedback: true,
                        ..Default::default()
                    },
                );
                app.handle_keys(ui.ctx());
            },
            app,
        );
        for (i, key) in [
            egui::Key::Num6,
            egui::Key::Num7,
            egui::Key::Num8,
            egui::Key::Num9,
        ]
        .into_iter()
        .enumerate()
        {
            h.key_press(key);
            h.run();
            let app = h.state();
            assert_eq!(app.session.active_id(), Some(ids[i + 1]));
            assert_eq!(app.asset(ids[i]).unwrap().cull.label, LABELS[i].0);
            assert_eq!(
                app.cull_toast.shortcut,
                app.settings_flow
                    .keymap
                    .binding_label(InputContext::Develop, Action::Label(LABELS[i].0))
            );
        }
        apply_mark(h.state_mut(), Action::Flag(Flag::Unflagged));
        assert_eq!(h.state().session.active_id(), Some(ids[5]));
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

    #[test]
    fn filtered_develop_rating_advances_and_label_uses_previous_at_the_end() {
        let (mut app, ids) = app_with_photos(3);
        for &id in &ids {
            app.set_rating(id, 4);
            app.set_label(id, ColorLabel::Red);
        }
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::AtLeast(4)),
            label: Some(ColorLabel::Red),
            ..Default::default()
        });
        let order = app.visible_asset_ids();
        app.session.select_single(order[1]);
        app.session.enter_module(Module::Develop);

        apply_mark(&mut app, Action::Rate(2));
        assert_eq!(app.asset(order[1]).unwrap().cull.rating, 2);
        assert_eq!(app.session.active_id(), Some(order[2]));
        app.navigate(-1);
        assert_eq!(app.session.active_id(), Some(order[0]));
        app.navigate(1);
        assert_eq!(app.session.active_id(), Some(order[2]));
        apply_mark(&mut app, Action::Label(ColorLabel::Green));
        assert_eq!(app.asset(order[2]).unwrap().cull.label, ColorLabel::Green);
        assert_eq!(app.session.active_id(), Some(order[0]));

        apply_mark(&mut app, Action::Rate(2));
        assert!(app.visible_asset_ids().is_empty());
        assert_eq!(app.session.active_id(), Some(order[0]));
    }

    #[test]
    fn filtered_develop_batch_mark_keeps_the_existing_selection() {
        let (mut app, ids) = app_with_photos(3);
        app.set_cull_filter(CullFilter {
            rating: Some(RatingFilter::Unrated),
            ..Default::default()
        });
        app.session.select_single(ids[0]);
        app.session.enter_module(Module::Develop);
        app.session.select(ids[..2].to_vec());
        let active = app.session.active_id();
        apply_mark(&mut app, Action::Rate(4));
        assert_eq!(app.visible_asset_ids(), [ids[2]]);
        assert_eq!(app.session.selection(), &ids[..2]);
        assert_eq!(app.session.active_id(), active);
    }
}
