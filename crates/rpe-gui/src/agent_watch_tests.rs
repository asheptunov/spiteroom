use super::*;
use crate::smoke_helpers::fake_asset_n;
use rpe_catalog::{external::agent_folder, management, AssetId, Catalog, DevelopAction, Flag};

struct Fixture {
    _dir: tempfile::TempDir,
    app: RpeApp,
    ctx: egui::Context,
    agent: Catalog,
    id: AssetId,
    time: f64,
}

/// The app open on a photo, and an agent connected to the same catalog.
fn fixture(agent_has_worked_here: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photos.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
    if agent_has_worked_here {
        std::fs::create_dir(agent_folder(&path)).unwrap();
    }
    let mut app = RpeApp::new(catalog);
    app.session.set_active(id);
    app.sync_working();
    app.develop.history.settled = app.develop.working().clone();
    let mut f = Fixture {
        _dir: dir,
        app,
        ctx: egui::Context::default(),
        agent: management::connect(&path).unwrap(),
        id,
        time: 0.0,
    };
    f.wait();
    f
}

impl Fixture {
    /// Let enough time pass to notice a change and see that it has settled.
    fn wait(&mut self) {
        for _ in 0..3 {
            self.time += 5.0;
            let input = egui::RawInput {
                time: Some(self.time),
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let _ = ctx.run_ui(input, |ui| poll(&mut self.app, &ui.ctx().clone()));
        }
    }

    fn agent_edits(&self) -> rpe_catalog::DevelopVersionId {
        let version = self.agent.create_develop_version(self.id).unwrap();
        let mut settings = version.develop.clone();
        settings.exposure = 1.5;
        self.agent
            .commit_develop(version.id, &settings, DevelopAction::ExternalUpdate)
            .unwrap();
        version.id
    }

    fn flag(&self) -> Flag {
        self.app.asset(self.id).unwrap().cull.flag
    }
}

#[test]
fn the_open_app_shows_what_the_agent_did() {
    let mut f = fixture(true);
    f.agent.set_flag(f.id, Flag::Pick).unwrap();
    let version = f.agent_edits();
    f.wait();
    assert_eq!(f.flag(), Flag::Pick);
    assert_eq!(f.app.develop.working_version, Some(version));
    assert_eq!(f.app.develop.working().exposure, 1.5);
}

#[test]
fn an_edit_in_progress_is_not_interrupted_or_lost() {
    let mut f = fixture(true);
    let mine = f.app.develop.working_version;
    f.app.develop.working_mut().contrast = 30.0;
    f.agent_edits();
    f.wait();
    assert_eq!(f.app.develop.working_version, mine);
    assert_eq!(f.app.develop.working().contrast, 30.0);

    f.app.commit_edit();
    f.wait();
    assert_eq!(f.app.develop.working().exposure, 1.5);
    let versions = f.agent.develop_versions(f.id).unwrap();
    assert_eq!(
        versions[0].develop.contrast, 30.0,
        "saved to the user's own version"
    );
    assert_eq!(versions[1].develop.contrast, 0.0);
}

#[test]
fn a_catalog_no_agent_has_used_is_not_watched() {
    let mut f = fixture(false);
    f.agent.set_flag(f.id, Flag::Pick).unwrap();
    f.wait();
    assert_eq!(f.flag(), Flag::Unflagged);
}

/// Otherwise an app nobody is touching would never show the first agent's work.
#[test]
fn an_idle_app_asks_to_be_woken_even_before_an_agent_has_worked_here() {
    for agent_has_worked_here in [false, true] {
        let mut f = fixture(agent_has_worked_here);
        let ctx = egui::Context::default();
        let mut wake = std::time::Duration::MAX;
        // The first frames of a new context always ask for another one at once.
        for time in [100.0, 200.0, 300.0, 400.0] {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| poll(&mut f.app, &ui.ctx().clone()));
            wake = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert!(wake.as_secs_f64() <= IDLE, "{wake:?}");
    }
}

/// New UI gives focus to photos and buttons, which is not typing.
#[test]
fn a_focused_photo_or_button_does_not_hold_back_changes() {
    let mut f = fixture(true);
    let ctx = f.ctx.clone();
    f.agent_edits();
    for _ in 0..3 {
        f.time += 5.0;
        let input = egui::RawInput {
            time: Some(f.time),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            ui.button("Photo").request_focus();
            poll(&mut f.app, &ui.ctx().clone());
        });
    }
    assert!(ctx.memory(|m| m.focused()).is_some());
    assert_eq!(f.app.develop.working().exposure, 1.5);
}

#[test]
fn a_change_to_the_version_on_screen_shows_and_can_be_undone_in_the_app() {
    let mut f = fixture(true);
    let version = f.app.develop.working_version.unwrap();
    let mut settings = f.app.develop.working().clone();
    settings.exposure = 0.5;
    f.agent
        .commit_develop(version, &settings, DevelopAction::ExternalUpdate)
        .unwrap();
    f.wait();
    assert_eq!(f.app.develop.working().exposure, 0.5);
    assert_eq!(&f.app.develop.history.settled, f.app.develop.working());
    f.app.undo();
    let saved = f.agent.active_develop_version(f.id).unwrap();
    assert_eq!(saved.develop.exposure, 0.0);
}

impl Fixture {
    /// Ask as the agent does, from outside, while the app keeps drawing.
    fn ask(&mut self, request: Request) -> Showing {
        let path = self.agent.path().unwrap().to_path_buf();
        let asked = std::thread::spawn(move || {
            rpe_catalog::app_link::ask(&path, &request, std::time::Duration::from_secs(20))
        });
        while !asked.is_finished() {
            self.wait();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        asked.join().unwrap().unwrap().unwrap()
    }
}

#[test]
fn an_agent_can_open_step_select_and_go_back() {
    let mut f = fixture(true);
    let ids: Vec<_> = (2..5)
        .map(|n| f.agent.insert_asset(&fake_asset_n(n)).unwrap())
        .collect();
    let showing = f.ask(Request::Open(ids[0]));
    assert_eq!(
        (showing.open, showing.problem),
        (Some(ids[0]), None),
        "even a photo added a moment ago"
    );
    let order = f.app.selection_order();
    let at = order.iter().position(|id| *id == ids[0]).unwrap();
    assert_eq!(f.ask(Request::Next).open, order.get(at + 1).copied());
    assert_eq!(f.ask(Request::Previous).open, Some(ids[0]));

    let showing = f.ask(Request::Select(vec![ids[0], ids[2], 999]));
    assert_eq!((showing.open, showing.selected.len()), (None, 2));
    assert!(showing.problem.unwrap().starts_with("1 of"));
    assert!(f.ask(Request::Next).problem.is_some(), "no photo is open");
    assert!(f.ask(Request::Open(999)).problem.is_some());
}

#[test]
fn a_request_does_not_pull_the_user_out_of_a_crop() {
    let mut f = fixture(true);
    f.app.session.enter_module(Module::Develop);
    f.app.set_develop_tool_mode(DevelopToolMode::Crop);
    let showing = f.ask(Request::Grid);
    assert_eq!(showing.open, Some(f.id));
    assert!(showing.problem.is_some());
    assert!(f.app.canvas.crop().is_some());
}

/// Each frame replaces the wake-up asked for by the last one.
#[test]
fn a_frame_drawn_between_looks_keeps_the_next_one_scheduled() {
    let mut f = fixture(true);
    let ctx = f.ctx.clone();
    let mut wake = std::time::Duration::MAX;
    for _ in 0..4 {
        f.time += 0.01;
        let input = egui::RawInput {
            time: Some(f.time),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| poll(&mut f.app, &ui.ctx().clone()));
        wake = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    }
    assert!(wake.as_secs_f64() <= EVERY, "{wake:?}");
}
