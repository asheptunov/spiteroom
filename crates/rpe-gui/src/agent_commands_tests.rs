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
