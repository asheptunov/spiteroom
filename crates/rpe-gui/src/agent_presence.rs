//! Say which catalog this app has open, so an agent works on that one.
use super::*;
use rpe_catalog::open_apps::{self, Entry, OpenApp};
use std::sync::{Arc, Mutex};

/// Whether the user lets agents work with Spiteroom at all.
pub(crate) const ALLOWED: &str = "agents_allowed";

struct Presence {
    entry: Entry,
    catalog: PathBuf,
    focused: bool,
    used: u64,
}

type Shared = Arc<Mutex<Presence>>;

pub(crate) fn allowed(app: &RpeApp) -> bool {
    let saved = app.settings_flow.settings.extra.get(ALLOWED);
    saved.and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Only the real app does this, so tests and tools never answer to an agent.
pub(crate) fn start(ctx: &egui::Context) {
    crate::ui_agents::connect::start(ctx);
    if let Some(folder) = open_apps::folder() {
        announce(ctx, &folder);
    }
}

fn announce(ctx: &egui::Context, folder: &Path) {
    match Entry::new(folder) {
        Ok(entry) => {
            let presence = Presence {
                entry,
                catalog: PathBuf::new(),
                focused: false,
                used: 0,
            };
            let shared: Shared = Arc::new(Mutex::new(presence));
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("agent presence"), shared));
        }
        Err(e) => crate::logging::log_line(format!("agents can't find this app: {e}")),
    }
}

pub(super) fn update(app: &RpeApp, ctx: &egui::Context, catalog: &Path) {
    let shared = ctx.data(|d| d.get_temp::<Shared>(egui::Id::new("agent presence")));
    let Some(mut now) = shared.as_ref().and_then(|s| s.lock().ok()) else {
        return;
    };
    let focused = ctx.input(|i| i.focused);
    if (focused && !now.focused) || now.catalog != catalog {
        now.used = open_apps::now();
        now.catalog = catalog.to_path_buf();
    }
    now.focused = focused;
    let open = OpenApp {
        catalog: now.catalog.clone(),
        agents: allowed(app),
        used: now.used,
    };
    // A failed save is tried again on the next frame.
    let _ = now.entry.say(open);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_finds_the_catalog_and_whether_it_may_use_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photos.rpedb");
        let open = dir.path().join("open");
        let mut app = RpeApp::new(Catalog::open(&path).unwrap());
        app.settings_flow.settings = Default::default();
        app.settings_flow.settings_path = Some(dir.path().join("settings.json"));
        let ctx = egui::Context::default();
        announce(&ctx, &open);
        let frame = |app: &mut RpeApp, focused| {
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| poll(app, &ui.ctx().clone()));
            open_apps::list(&open).remove(0)
        };
        let first = frame(&mut app, false);
        assert_eq!((&first.catalog, first.agents), (&path, false));
        crate::ui_preview_choice::save(&mut app, ALLOWED, true);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let second = frame(&mut app, false);
        assert_eq!((second.agents, second.used), (true, first.used));
        assert!(
            frame(&mut app, true).used > first.used,
            "the user came back"
        );
    }
}
