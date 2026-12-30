use crate::a11y_harness::{launch, settle, App};
use crate::agent_requests::carry_out;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use egui_kittest::kittest::Queryable;
use rpe_catalog::app_link::{Request, Showing};

/// Ask as an agent would, at the start of a frame.
fn ask(h: &mut App, request: Request) -> Showing {
    let ctx = h.ctx.clone();
    // The frame the harness is about to draw.
    let showing = carry_out(h.state_mut(), &ctx, request);
    settle(h);
    showing
}

fn command(name: &str) -> Request {
    Request::Command(name.into())
}

fn panel(name: &str, open: bool) -> Request {
    let name = name.into();
    Request::Panel { name, open }
}

#[test]
fn every_command_is_one_an_agent_may_use() {
    for name in ["delete", "feedback", "crop", "import", ""] {
        assert!(super::command(name).is_none(), "{name}");
    }
}

#[test]
fn commands_do_what_their_keys_do() {
    for preview in crate::a11y_harness::UIS {
        let mut h = launch(app_in_develop().0, preview);
        assert!(ask(&mut h, command("undo")).problem.is_some());
        let before = h.state().develop.working().orientation;
        assert_eq!(ask(&mut h, command("rotate_right")).problem, None);
        let turned = h.state().develop.working().orientation;
        assert_ne!(turned, before);
        settle(&mut h);
        assert_eq!(h.state().develop.working().orientation, turned, "once");
        assert_eq!(ask(&mut h, command("undo")).problem, None);
        assert_eq!(h.state().develop.working().orientation, before);
        assert!(ask(&mut h, command("delete-photos")).problem.is_some());
        ask(&mut h, Request::Grid);
        assert!(ask(&mut h, command("zoom_in")).problem.is_some());
        ask(&mut h, command("select_all"));
        assert!(!h.state().session.selection().is_empty());
    }
}

#[test]
fn panels_open_and_close_by_name() {
    let mut h = launch(app_in_develop().0, true);
    let pinned = |h: &App, name| crate::v2_glass::panel_open(&h.ctx, true, name);
    for name in ["adjust", "histogram"] {
        assert_eq!(ask(&mut h, panel(name, true)).problem, None);
    }
    assert!(pinned(&h, "adjust") && pinned(&h, "histogram"));
    ask(&mut h, panel("adjust", false));
    assert!(!pinned(&h, "adjust") && pinned(&h, "histogram"));
    // Named for what they show: the strip of photos, and ratings with details.
    ask(&mut h, panel("photos", true));
    settle(&mut h);
    assert!(h.state().review.grid.strip_shown(&h.ctx));
    assert!(h.query_by_label("Reset rating").is_none());
    ask(&mut h, panel("info", true));
    settle(&mut h);
    assert!(h.query_by_label("Reset rating").is_some());
    // The other view's panels aren't here.
    assert!(ask(&mut h, panel("browse", true)).problem.is_some());
    let mut h = launch(app_in_develop().0, false);
    assert!(ask(&mut h, panel("adjust", true)).problem.is_some());
}

#[test]
fn the_grid_scrolls_and_says_what_it_shows() {
    let mut h = launch(app_with_photos(400).0, true);
    ask(&mut h, Request::Grid);
    let shows = |h: &mut App, screens| {
        assert_eq!(ask(h, Request::Scroll(screens)).problem, None);
        for _ in 0..4 {
            settle(h);
        }
        ask(h, Request::State).on_screen
    };
    let top = shows(&mut h, 0);
    let order = h.state().selection_order();
    assert_eq!(top.first(), order.first());
    assert!(top.len() < order.len());
    let next = shows(&mut h, 1);
    assert!(next[0] != top[0] && top.contains(&next[0]), "one screen");
    let end = shows(&mut h, 1_000_000);
    assert_eq!(end.last(), order.last());
    assert_eq!(shows(&mut h, -1_000_000), top);
    ask(&mut h, Request::Open(order[0]));
    assert!(ask(&mut h, Request::Scroll(1)).problem.is_some());
    assert!(ask(&mut h, Request::State).on_screen.is_empty());
}

#[test]
fn look_reports_the_workspace_and_hides_the_grid_behind_dialogs() {
    let mut h = launch(app_with_photos(6).0, true);
    ask(&mut h, Request::Grid);
    let state = ask(&mut h, Request::State);
    let screen = state.screen.unwrap();
    assert_eq!(screen.view, "grid");
    assert!(screen.new_ui && screen.tool.is_none());
    let id = state.on_screen[0];
    h.state_mut().open_export_dialog_for(vec![id]);
    let covered = ask(&mut h, Request::State);
    assert_eq!(covered.screen.unwrap().dialog.as_deref(), Some("export"));
    assert!(covered.on_screen.is_empty());
    h.state_mut().export_flow.dialog = None;
    ask(&mut h, Request::Open(id));
    ask(&mut h, panel("adjust", true));
    let screen = ask(&mut h, Request::State).screen.unwrap();
    assert_eq!(screen.view, "photo");
    assert_eq!(screen.tool.as_deref(), Some("edit"));
    assert!(screen.panels.iter().any(|name| name == "adjust"));
    h.state_mut()
        .set_develop_tool_mode(crate::DevelopToolMode::Crop);
    assert_eq!(
        ask(&mut h, Request::State).screen.unwrap().tool.as_deref(),
        Some("crop")
    );
}

#[test]
fn grid_filters_and_sort_follow_the_view_without_selecting_matches() {
    use rpe_catalog::app_link::{GridFilter, GridOptions};
    let (mut app, ids) = app_with_photos(8);
    for &id in &ids[1..4] {
        let cull = &mut app.asset_mut(id).unwrap().cull;
        cull.rating = 4;
        cull.flag = rpe_catalog::Flag::Pick;
        cull.label = rpe_catalog::ColorLabel::Red;
        cull.tags = vec!["Sunset".into()];
    }
    let mut h = launch(app, true);
    let options = GridOptions {
        filter: Some(GridFilter {
            stars: Some(3),
            flag: Some("pick".into()),
            label: Some("red".into()),
            tag: Some("sunset".into()),
            ..Default::default()
        }),
        sort_by: Some("filename".into()),
        order: Some("desc".into()),
        ..Default::default()
    };
    let update = Request::ConfigureGrid(options);
    assert!(ask(&mut h, update.clone()).problem.is_some());
    ask(&mut h, Request::Grid);
    ask(&mut h, Request::Select(vec![ids[2]]));
    let result = ask(&mut h, update);
    assert_eq!(result.problem, None);
    let grid = result.screen.unwrap().grid.unwrap();
    assert_eq!(grid.matching, 3);
    assert_eq!(
        grid.options.filter.unwrap().comparison.as_deref(),
        Some("at_least")
    );
    let look = ask(&mut h, Request::State);
    assert_eq!(look.selected, vec![ids[2]]);
    assert_eq!(look.on_screen, vec![ids[3], ids[2], ids[1]]);
    let invalid = GridOptions {
        filter: Some(GridFilter::default()),
        order: Some("invalid".into()),
        ..Default::default()
    };
    assert!(ask(&mut h, Request::ConfigureGrid(invalid))
        .problem
        .is_some());
    assert_eq!(ask(&mut h, Request::State).on_screen, look.on_screen);
    let empty = GridOptions {
        filter: Some(GridFilter {
            stars: Some(5),
            ..Default::default()
        }),
        ..Default::default()
    };
    ask(&mut h, Request::ConfigureGrid(empty));
    let state = ask(&mut h, Request::State);
    assert!(state.on_screen.is_empty() && state.selected.is_empty());
    assert_eq!(state.screen.unwrap().grid.unwrap().matching, 0);
    let clear = GridOptions {
        filter: Some(GridFilter::default()),
        ..Default::default()
    };
    ask(&mut h, Request::ConfigureGrid(clear));
    assert_eq!(
        ask(&mut h, Request::State).on_screen,
        ids.iter().rev().copied().collect::<Vec<_>>()
    );
    let grouped = GridOptions {
        group_by: Some("rating".into()),
        group_order: Some("desc".into()),
        ..Default::default()
    };
    let result = ask(&mut h, Request::ConfigureGrid(grouped));
    assert_eq!(result.problem, None);
    assert_eq!(
        h.state().browse.grouping(),
        (
            Some(rpe_catalog::GroupBy::Rating),
            rpe_catalog::SortOrder::Desc
        )
    );
    let state = ask(&mut h, Request::State);
    let options = state.screen.unwrap().grid.unwrap().options;
    assert_eq!(options.group_by.as_deref(), Some("rating"));
    assert_eq!(options.order.as_deref(), Some("desc"));
    assert_eq!(state.on_screen, h.state().selection_order());
    assert_ne!(
        state.on_screen,
        ids.iter().rev().copied().collect::<Vec<_>>()
    );
}

#[test]
fn filtered_grid_scrolls_in_sort_order_and_rejects_classic() {
    use rpe_catalog::app_link::{GridFilter, GridOptions};
    let update = Request::ConfigureGrid(GridOptions {
        filter: Some(GridFilter {
            stars: Some(0),
            ..Default::default()
        }),
        sort_by: Some("filename".into()),
        order: Some("desc".into()),
        ..Default::default()
    });
    for new_ui in [false, true] {
        let mut h = launch(app_with_photos(140).0, new_ui);
        ask(&mut h, Request::Grid);
        let reply = ask(&mut h, update.clone());
        assert_eq!(reply.problem.is_none(), new_ui);
        if new_ui {
            let order = h.state().selection_order();
            ask(&mut h, Request::Scroll(1_000_000));
            for _ in 0..4 {
                settle(&mut h);
            }
            let look = ask(&mut h, Request::State);
            assert!(!look.on_screen.is_empty() && order.ends_with(&look.on_screen));
        }
    }
}

#[test]
fn compare_inactive_versions_restores_grid_and_selection_without_switching() {
    use rpe_catalog::app_link::VersionComparisonMode::{Overlay, Split, Wipe};
    let (mut app, ids) = app_with_photos(3);
    let photo = ids[1];
    let first = app
        .session
        .catalog
        .active_develop_version(photo)
        .unwrap()
        .id;
    let second = app
        .session
        .catalog
        .create_develop_version(photo)
        .unwrap()
        .id;
    let active = app.session.catalog.create_develop_version(photo).unwrap();
    app.reload_assets();
    let mut h = launch(app, true);
    ask(&mut h, Request::Select(vec![ids[0], ids[2]]));
    let before = ask(&mut h, Request::State);
    let versions = [first, second];
    for mode in [Split, Wipe, Overlay] {
        let response = ask(
            &mut h,
            Request::CompareVersions {
                id: photo,
                versions,
                mode: Some(mode),
            },
        );
        assert_eq!(response.problem, None);
        let state = ask(&mut h, Request::State);
        let screen = state.screen.unwrap();
        assert_eq!(screen.view, "compare");
        let pair = screen.comparing_versions.unwrap();
        assert_eq!((pair.id, pair.versions, pair.mode), (photo, versions, mode));
        assert!(state.open.is_none() && state.on_screen.is_empty() && screen.grid.is_none());
        assert_eq!(state.selected, before.selected);
        assert_eq!(
            h.state()
                .session
                .catalog
                .active_develop_version(photo)
                .unwrap(),
            active
        );
    }
    assert!(ask(&mut h, Request::Open(ids[0])).problem.is_some());
    let bad = ask(
        &mut h,
        Request::CompareVersions {
            id: photo,
            versions: [first, -1],
            mode: None,
        },
    );
    assert!(bad.problem.is_some());
    assert_eq!(
        bad.screen.unwrap().comparing_versions.unwrap().versions,
        versions
    );
    assert_eq!(ask(&mut h, Request::CloseVersionComparison).problem, None);
    let back = ask(&mut h, Request::State);
    assert_eq!(back.screen, before.screen);
    assert_eq!(back.selected, before.selected);
    assert_eq!(back.on_screen, before.on_screen);
    assert_eq!(
        h.state()
            .session
            .catalog
            .active_develop_version(photo)
            .unwrap(),
        active
    );
}

#[test]
fn version_comparison_from_an_editor_keeps_history_and_escapes_to_that_photo() {
    use rpe_catalog::app_link::VersionComparisonMode::Overlay;
    let (mut app, ids) = app_with_photos(2);
    let photo = ids[0];
    let first = app.develop.working_version.unwrap();
    app.create_version();
    let second = app.develop.working_version.unwrap();
    let mut h = launch(app, true);
    let before = ask(&mut h, Request::State);
    let versions = [first, second];
    let response = ask(
        &mut h,
        Request::CompareVersions {
            id: photo,
            versions,
            mode: Some(Overlay),
        },
    );
    assert_eq!(response.problem, None);
    assert_eq!(
        response
            .screen
            .unwrap()
            .comparing_versions
            .unwrap()
            .versions,
        versions
    );
    assert_eq!(
        ask(&mut h, Request::State)
            .screen
            .unwrap()
            .comparison
            .as_deref(),
        Some("overlay")
    );
    assert_eq!(crate::version_compare::active(h.state()), Some(first));
    assert_eq!(
        ask(&mut h, Request::CloseVersionComparison).screen,
        before.screen
    );
    let reverse = ask(
        &mut h,
        Request::CompareVersions {
            id: photo,
            versions: [second, first],
            mode: None,
        },
    );
    assert_eq!(reverse.problem, None);
    crate::a11y_harness::press(&mut h, egui::Key::Escape);
    let back = ask(&mut h, Request::State);
    assert_eq!(back.open, before.open);
    assert_eq!(back.screen, before.screen);
    assert_eq!(h.state().develop.working_version, Some(second));
}

#[test]
fn missing_or_foreign_versions_do_not_open_comparison() {
    for new_ui in [true, false] {
        let (mut app, ids) = app_with_photos(2);
        let first = app.develop.working_version.unwrap();
        let foreign = app
            .session
            .catalog
            .active_develop_version(ids[1])
            .unwrap()
            .id;
        app.create_version();
        let second = app.develop.working_version.unwrap();
        let mut h = launch(app, new_ui);
        for other in [foreign, -1, first, second] {
            let result = ask(
                &mut h,
                Request::CompareVersions {
                    id: ids[0],
                    versions: [first, other],
                    mode: None,
                },
            );
            assert_eq!(result.problem.is_none(), new_ui && other == second);
        }
    }
}
