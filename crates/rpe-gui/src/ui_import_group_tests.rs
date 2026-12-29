use super::*;
use crate::import_flow::ImportFlow;
use egui_kittest::{kittest::Queryable, Harness};

fn sample() -> ImportOverlay {
    let mut flow = ImportFlow::new();
    flow.open();
    let mut ov = flow.overlay.unwrap();
    ov.rows = (0..3)
        .map(|i| {
            (
                rpe_catalog::ScanCandidate {
                    path: PathBuf::from(format!("card/{i}.ARW")),
                    file_size: 1,
                    already_imported: false,
                },
                true,
            )
        })
        .collect();
    ov
}
fn proposal() -> plan::Summary {
    plan::Summary {
        shoots: vec![plan::Shoot {
            date: "2026-08-07".into(),
            existing: None,
            start: "07:00".into(),
            end: "07:05".into(),
            hovered_time: None,
            members: vec![(1, 0), (0, 300)],
            count: 2,
        }],
        ..Default::default()
    }
}
#[test]
fn import_headers_collapse_and_rename_without_changing_checks() {
    let mut ov = sample();
    assert!(!ov.gallery.by_shoot(&ov));
    ov.organization.group = true;
    assert!(ov.gallery.by_shoot(&ov));
    let mut h = Harness::new_ui_state(
        |ui, ov: &mut ImportOverlay| {
            if !v2::enabled(ui.ctx()) {
                v2::enable(ui.ctx(), true);
            }
            ui.set_width(760.);
            let sections = shots(ov, proposal());
            ov.gallery.visible = sections.iter().map(|s| s.key).collect();
            controls(ui, ov);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(750., 66.), egui::Sense::hover());
            header(ui, rect, &mut ov.gallery, &sections[0]);
        },
        ov,
    );
    h.run_steps(5);
    h.get_by_label("Collapse all").click();
    h.run_steps(5);
    assert_eq!(h.state().gallery.closed.len(), 2);
    h.get_by_label("Expand all").click();
    h.run_steps(5);
    assert!(h.state().gallery.closed.is_empty());
    h.get_by_label("Rename shoot").click();
    h.run_steps(5);
    h.state_mut().gallery.editing.as_mut().unwrap().1 = "Morning".into();
    h.get_by_label("Save shoot name").click();
    h.run_steps(5);
    let state = h.state();
    assert_eq!(state.gallery.names[&vec![1, 0]].0, "Morning");
    assert!(state.rows.iter().all(|(_, checked)| *checked));
    let mut titles = state.gallery.titles(state);
    titles.track(vec![
        (state.rows[0].0.path.clone(), vec![41]),
        (state.rows[1].0.path.clone(), vec![42]),
    ]);
    assert_eq!(
        titles.requests,
        vec![("Morning".into(), None, vec![41, 42])]
    );
}
#[test]
fn import_new_membership_drops_old_names() {
    let mut ov = sample();
    ov.organization.group = true;
    ov.gallery.names.insert(vec![0, 1, 2], ("Old".into(), None));
    let rows = shots(&mut ov, proposal());
    assert!(ov.gallery.names.is_empty());
    assert!(ov.gallery.notice.is_some());
    assert_eq!(rows[0].ids, [1, 0]);
    assert_eq!(rows[1].ids, [2]);
    assert_eq!(rows[0].ticks, [0., 1.]);
}

#[test]
fn import_shoot_view_requires_automatic_grouping() {
    let mut ov = sample();
    ov.gallery.mode = Some(Mode::Shoots);
    assert!(!ov.gallery.by_shoot(&ov));
    ov.organization.group = true;
    assert!(ov.gallery.by_shoot(&ov));
    ov.organization.group = false;
    assert!(!ov.gallery.by_shoot(&ov));
}
