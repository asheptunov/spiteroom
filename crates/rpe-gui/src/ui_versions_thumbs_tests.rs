use super::*;
use egui_kittest::{kittest::Queryable, Harness};

fn job(bank: &Shared, n: u64) -> Job {
    Job {
        bank: Arc::downgrade(bank),
        catalog: None,
        ctx: Context::default(),
        key: Id::new(n),
        path: "missing.arw".into(),
        recipe: Default::default(),
        frame: 0,
        limit: 320,
    }
}

#[test]
fn an_idle_timeout_cannot_strand_a_job_sent_at_the_same_moment() {
    let bank = Shared::default();
    let mut step = 0;
    serve(&Arc::downgrade(&bank), || {
        step += 1;
        match step {
            1 => {
                bank.lock().unwrap().pending.push(Id::new(1_u64));
                Err(RecvTimeoutError::Timeout)
            }
            2 => Ok(job(&bank, 1)),
            _ => Err(RecvTimeoutError::Timeout),
        }
    });
    let bank = bank.lock().unwrap();
    assert!(bank.pending.is_empty(), "the slot was released");
    assert_eq!(bank.images.len(), 1);
}

#[test]
fn failing_previews_release_their_slot_and_stay_bounded() {
    let bank = Shared::default();
    let mut next = 0;
    serve(&Arc::downgrade(&bank), || {
        next += 1;
        if next > 300 {
            return Err(RecvTimeoutError::Disconnected);
        }
        bank.lock().unwrap().pending.push(Id::new(next));
        Ok(job(&bank, next))
    });
    let bank = bank.lock().unwrap();
    assert!(bank.pending.is_empty());
    assert_eq!(bank.images.len(), 192);
}

#[test]
fn dcp_recovery_discards_failed_thumbnails_and_detaches_pending_jobs() {
    let ctx = Context::default();
    let key = Id::new("versions thumbnails");
    let bank = Shared::default();
    bank.lock().unwrap().images.push_back(Entry {
        key: Id::new(1),
        recipe: Default::default(),
        texture: None,
    });
    let worker = Arc::downgrade(&bank);
    ctx.data_mut(|d| d.insert_temp(key, bank));
    assert!(worker.upgrade().is_some());
    crate::ui_versions::invalidate_thumbnails(&ctx);
    assert!(worker.upgrade().is_none());
    assert!(ctx.data(|d| d.get_temp::<Shared>(key)).is_none());
}

#[test]
fn versions_and_snapshots_have_labelled_previews_and_actions() {
    let (mut app, _) = crate::smoke_helpers::app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Versions);
    let primary = app.develop.develop_versions[0].name.clone();
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::new("gallery"), true));
            app.versions_controls(ui);
        },
        app,
    );
    // Thumbnail work can keep requesting frames while these controls are usable.
    h.set_size(egui::vec2(345., 800.));
    h.run_steps(8);
    h.get_by_label(&format!("Preview {primary}"));
    h.ctx
        .data_mut(|d| d.insert_temp(Id::new("new version"), true));
    h.run_steps(8);
    assert_eq!(h.state().develop.develop_versions.len(), 2);
    h.get_by_label("Snapshots").click();
    h.run_steps(8);
    h.state_mut().snapshot_name_input = "Sunlight".into();
    h.get_by_label("Create snapshot").click();
    h.run_steps(8);
    for label in [
        "Preview Sunlight",
        "Sunlight",
        "Delete  (Sunlight)",
        "Restore  (Sunlight)",
    ] {
        h.get_by_label(label);
    }
    h.get_by_label("Delete  (Sunlight)").click();
    h.run_steps(8);
    assert!(h.state().develop.develop_snapshots.is_empty());
}
