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
