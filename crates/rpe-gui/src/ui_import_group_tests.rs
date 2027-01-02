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
            times: vec![],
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
            ov.gallery.visible = sections.iter().map(|s| s.collapse_key).collect();
            controls(ui, ov, true);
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
fn import_shoot_stays_collapsed_when_a_later_probe_adds_an_earlier_capture() {
    let mut ov = sample();
    ov.organization.group = true;
    let mut h = Harness::new_ui_state(
        |ui, (ov, finished): &mut (ImportOverlay, bool)| {
            let mut summary = proposal();
            if *finished {
                let shoot = &mut summary.shoots[0];
                shoot.members.insert(0, (2, -300));
                shoot.start = "06:55".into();
                shoot.count += 1;
            } else {
                summary.pending = 1;
            }
            let sections = shots(ov, summary);
            ov.gallery.visible = sections.iter().map(|s| s.collapse_key).collect();
            controls(ui, ov, true);
        },
        (ov, false),
    );
    h.run_steps(5);
    h.get_by_label("Collapse all").click();
    h.run_steps(5);
    h.get_by_label("Expand all");
    h.state_mut().1 = true;
    h.run_steps(5);
    h.get_by_label("Expand all").click();
    h.run_steps(5);
    h.get_by_label("Collapse all");
    assert!(h.state().0.rows.iter().all(|(_, checked)| *checked));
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
#[test]
fn import_rename_enter_confirms() {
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
            controls(ui, ov, true);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(750., 66.), egui::Sense::hover());
            header(ui, rect, &mut ov.gallery, &sections[0]);
        },
        ov,
    );
    h.run_steps(5);
    h.get_by_label("Rename shoot").click();
    h.run_steps(5);
    h.state_mut().gallery.editing.as_mut().unwrap().1 = "Morning".into();
    h.key_press(egui::Key::Enter);
    h.run_steps(5);
    let state = h.state();
    assert_eq!(state.gallery.names[&vec![1, 0]].0, "Morning");
    assert!(state.rows.iter().all(|(_, checked)| *checked));
}

#[test]
fn import_manual_boundaries_and_duplicate_names() {
    let mut ov = sample();
    ov.organization.group = true;
    let build = |ov: &mut ImportOverlay| {
        let mut summary = plan::Summary::default();
        plan::cluster(
            &mut summary,
            vec![
                (13000, "2026-07-11T23:10:00", 0),
                (100, "2026-07-11T19:51:00", 1),
                (3400, "2026-07-11T20:48:00", 2),
            ],
            ov,
        );
        shots(ov, summary)
    };
    let rows = build(&mut ov);
    assert_eq!(rows.len(), 2);
    ov.gallery.rename(&rows[0], "Studio".into());
    let rows = build(&mut ov);
    ov.gallery.rename(&rows[1], "Studio".into());
    let (a, b, name) = ov.gallery.edits.merge.take().unwrap();
    ov.gallery.join(a, b, name);
    ov.gap = 30;
    let rows = build(&mut ov);
    assert_eq!(rows[0].ids, [1, 2, 0]);
    assert_eq!(ov.gallery.names[&rows[0].ids].0, "Studio");
    ov.gallery.split_at(rows[0].key, 1);
    ov.gap = 240;
    let rows = build(&mut ov);
    assert_eq!(rows[0].ids, [1]);
    assert_eq!(rows[1].ids, [2, 0]);
    ov.gallery.reset_groups();
    assert_eq!(build(&mut ov).len(), 1);
    assert!(ov.rows.iter().all(|(_, on)| *on));
}

#[test]
fn import_split_menu_clicks_a_boundary_and_preserves_checks() {
    let mut ov = sample();
    ov.organization.group = true;
    let mut h = Harness::new_ui_state(
        |ui, ov: &mut ImportOverlay| {
            if !v2::enabled(ui.ctx()) {
                v2::enable(ui.ctx(), true);
            }
            let sections = shots(ov, proposal());
            let (r, _) = ui.allocate_exact_size(egui::vec2(700., 40.), egui::Sense::hover());
            header(ui, r, &mut ov.gallery, &sections[0]);
            let tile = ui.button("Second capture");
            ov.gallery.split_tile(ui, 0, &tile);
        },
        ov,
    );
    h.run_steps(8);
    h.get_by_label("Edit grouping").click();
    h.run_steps(8);
    h.get_by_label("Split before photo").click();
    h.run_steps(8);
    assert!(h.state().gallery.editing());
    h.get_by_label("Second capture").click();
    h.run_steps(8);
    assert_eq!(h.state().gallery.edits.groups.len(), 2);
    assert!(h.state().rows.iter().all(|(_, checked)| *checked));
}

#[test]
fn import_merge_from_menu_requires_confirmation() {
    let mut ov = sample();
    ov.organization.group = true;
    let mut h = Harness::new_ui_state(
        |ui, ov: &mut ImportOverlay| {
            if !v2::enabled(ui.ctx()) {
                v2::enable(ui.ctx(), true);
            }
            let mut summary = plan::Summary::default();
            plan::cluster(
                &mut summary,
                vec![
                    (13000, "2026-07-11T23:10:00", 0),
                    (100, "2026-07-11T19:51:00", 1),
                    (3400, "2026-07-11T20:48:00", 2),
                ],
                ov,
            );
            let sections = shots(ov, summary);
            controls(ui, ov, true);
            let (r, _) = ui.allocate_exact_size(egui::vec2(720., 40.), egui::Sense::hover());
            header(ui, r, &mut ov.gallery, &sections[0]);
            confirm(ui.ctx(), &mut ov.gallery);
        },
        ov,
    );
    h.run_steps(8);
    for action in ["Cancel", "Merge shoots"] {
        h.get_by_label("Edit grouping").click();
        h.run_steps(8);
        h.get_by_label("Merge with next").click();
        h.run_steps(8);
        assert!(h.state().gallery.edits.groups.is_empty());
        h.get_by_label(action).click();
        h.run_steps(8);
    }
    assert_eq!(h.state().gallery.edits.groups.len(), 3);
    h.get_by_label("Reset grouping").click();
    h.run_steps(8);
    assert!(h.state().gallery.edits.groups.is_empty());
}

#[test]
fn unavailable_organization_hides_shoot_grouping() {
    for available in [false, true] {
        let mut h = Harness::new_ui_state(
            move |ui, ov: &mut ImportOverlay| {
                if !v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), true);
                }
                ui.set_width(760.);
                controls(ui, ov, available);
            },
            sample(),
        );
        h.run_steps(5);
        h.get_by_role(egui::accesskit::Role::ComboBox).click();
        h.run_steps(5);
        assert_eq!(h.query_by_label("Shoots").is_some(), available);
        assert!(h.query_by_label("Source folder").is_some());
    }
}
