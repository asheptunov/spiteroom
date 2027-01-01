//! #628: the Import grid follows the gallery's keys, and checks alone decide
//! what is imported.
use super::*;
use crate::a11y_harness::*;
use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;

const CTRL: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;

/// Import with `n` scanned files. Those in `known` are already in the catalog.
fn import(n: usize, known: &[usize]) -> App {
    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.import_flow.open();
    let ov = app.import_flow.overlay.as_mut().unwrap();
    ov.dir = "photos".into();
    ov.scan = crate::import_flow::ScanState::Done;
    ov.rows = (0..n)
        .map(|i| {
            let candidate = rpe_catalog::ScanCandidate {
                path: format!("{i}.ARW").into(),
                file_size: 1,
                already_imported: known.contains(&i),
            };
            (candidate, false)
        })
        .collect();
    launch(app, true)
}

fn highlights(h: &App) -> (Option<usize>, Vec<usize>) {
    let all = h.ctx.data(|d| d.get_temp::<Highlights>(key()));
    let all = all.unwrap_or_default();
    let mut ids = all.ids.clone();
    ids.sort_unstable();
    (all.picks.cursor(), ids)
}

fn checks(h: &App) -> Vec<usize> {
    let ov = h.state().import_flow.overlay.as_ref().unwrap();
    let rows = ov.rows.iter().enumerate();
    rows.filter_map(|(i, r)| r.1.then_some(i)).collect()
}

fn on(h: &App, i: usize) -> bool {
    h.query_by(|n| n.is_focused() && n.label().is_some_and(|l| l == format!("Highlight {i}.ARW")))
        .is_some()
}

#[test]
fn arrows_keep_the_highlight_and_carry_focus() {
    let mut h = import(8, &[]);
    press(&mut h, Key::ArrowRight);
    assert_eq!(highlights(&h), (Some(0), vec![]));
    assert!(on(&h, 0));
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, CTRL);
    assert_eq!(highlights(&h), (Some(3), vec![0, 1]));
    assert!(on(&h, 3));
    press(&mut h, Key::Space);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    assert_eq!(highlights(&h), (Some(4), vec![0, 1, 3, 4]));
    press_with(&mut h, Key::ArrowRight, SHIFT);
    assert_eq!(highlights(&h), (Some(5), vec![3, 4, 5]));
    assert!(checks(&h).is_empty(), "highlighting never checks");
}

#[test]
fn enter_checks_the_highlighted_group_or_the_photo_alone() {
    let mut h = import(6, &[]);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press(&mut h, Key::Enter);
    assert_eq!(checks(&h), [0, 1]);
    // Outside the group it is that photo only, like a click on its checkbox.
    press(&mut h, Key::End);
    press(&mut h, Key::Enter);
    assert_eq!(checks(&h), [0, 1, 5]);
    press(&mut h, Key::Home);
    press(&mut h, Key::Enter);
    assert_eq!(checks(&h), [5]);
    assert_eq!(highlights(&h).1, [0, 1]);
}

#[test]
fn escape_drops_the_highlight_first_and_keeps_the_place() {
    let mut h = import(6, &[]);
    press_with(&mut h, Key::A, CTRL);
    assert_eq!(highlights(&h).1.len(), 6);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Escape);
    assert_eq!(highlights(&h), (Some(1), vec![]));
    assert!(h.query_by_label("Stay in Import").is_none());
    press_with(&mut h, Key::ArrowRight, SHIFT);
    assert_eq!(highlights(&h).1, [1, 2]);
    press(&mut h, Key::Escape);
    press(&mut h, Key::Escape);
    h.get_by_label("Stay in Import");
}

#[test]
fn photos_already_in_the_catalog_are_passed_over() {
    let mut h = import(6, &[0, 2, 3, 5]);
    press(&mut h, Key::ArrowRight);
    assert_eq!(highlights(&h).0, Some(1));
    press_with(&mut h, Key::ArrowRight, SHIFT);
    assert_eq!(highlights(&h), (Some(4), vec![1, 4]));
    press(&mut h, Key::ArrowRight);
    assert_eq!(highlights(&h).0, Some(4));
    press(&mut h, Key::Home);
    assert_eq!(highlights(&h).0, Some(1));
    press(&mut h, Key::Enter);
    assert_eq!(checks(&h), [1, 4]);

    let mut h = import(3, &[0, 1, 2]);
    for key in [Key::ArrowRight, Key::Space, Key::Enter] {
        press(&mut h, key);
    }
    assert_eq!((highlights(&h), checks(&h)), ((None, vec![]), vec![]));
}

#[test]
fn clicks_and_drags_follow_the_same_rules() {
    let mut h = import(6, &[4]);
    let at: Vec<_> = (0..6)
        .map(|i| {
            let name = if i == 4 {
                "4.ARW. Skipped because this exact path is already in the catalog.".into()
            } else {
                format!("Highlight {i}.ARW")
            };
            h.get_by_label(&name).rect().center()
        })
        .collect();
    click_at(&mut h, at[1]);
    assert_eq!(highlights(&h), (Some(1), vec![1]));
    assert!(on(&h, 1), "a click leaves the keyboard there");
    press_with(&mut h, Key::ArrowRight, SHIFT);
    assert_eq!(highlights(&h).1, [1, 2]);
    drag(&mut h, &[at[2], at[3], at[4], at[5]]);
    assert_eq!(highlights(&h), (Some(5), vec![2, 3, 5]));
    drag(&mut h, &[at[0], at[1], at[2], at[1]]);
    assert_eq!(highlights(&h), (Some(1), vec![0, 1]));
    assert!(checks(&h).is_empty());
}

#[test]
fn a_far_photo_scrolls_into_view_and_keeps_focus() {
    let mut h = import(2000, &[]);
    press(&mut h, Key::End);
    assert_eq!(highlights(&h).0, Some(1999));
    assert!(on(&h, 1999));
    press_with(&mut h, Key::Home, SHIFT);
    assert!(on(&h, 0));
    assert_eq!(highlights(&h).1.len(), 2000);
    press(&mut h, Key::PageDown);
    let page = highlights(&h).0.unwrap();
    assert!(page > 5 && on(&h, page));
}

#[test]
fn a_panel_kept_open_narrows_the_grid_without_losing_the_place() {
    let mut h = import(300, &[]);
    let top = |h: &App| {
        let all = h.ctx.data(|d| d.get_temp::<Highlights>(key()));
        all.unwrap_or_default().top
    };
    for _ in 0..4 {
        press(&mut h, Key::PageDown);
    }
    settle(&mut h);
    let (cols, first, _) = top(&h);
    assert!(first > cols * 3, "{cols} {first}");
    click(&mut h, "Folders");
    settle(&mut h);
    assert_eq!(top(&h).1, first, "a quick look moves nothing");
    click(&mut h, "Keep open");
    settle(&mut h);
    let (fewer, now, _) = top(&h);
    assert!(fewer < cols);
    assert!(now.abs_diff(first) <= cols, "{first} became {now}");
}

#[test]
fn import_checkbox_tolerates_small_mouse_movement_inside_it() {
    let mut h = import(3, &[]);
    let checkbox = |label| {
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, label)
            .rect()
            .center()
    };
    let first = checkbox("0.ARW");
    let second = checkbox("1.ARW");
    drag(&mut h, &[first, first + vec2(8., 0.)]);
    assert_eq!(checks(&h), [0]);
    drag(&mut h, &[first, second]);
    assert_eq!(checks(&h), [0]);
    drag(&mut h, &[second + vec2(14., 0.), second + vec2(22., 0.)]);
    assert_eq!(checks(&h), [0], "release outside the checkbox");
    drag(&mut h, &[second, second + vec2(14., 0.), second]);
    assert_eq!(checks(&h), [0], "larger drag returned to the start");
    drag(&mut h, &[second; 6]);
    assert_eq!(checks(&h), [0], "long press");
}
