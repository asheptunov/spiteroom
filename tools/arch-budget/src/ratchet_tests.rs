use super::*;

const HEAD: &str = r#"
[budgets]
methods_per_type = 20
impl_lines_per_type = 400
fields_per_type = 15
fields_exempt_at_or_below_methods = 5
production_lines_per_file = 400
total_lines_per_file = 600
test_sibling_lines = 1000
inline_test_module_lines = 200
main_rs_lines = 50
crate_fan_out = 8
"#;

fn manifest(debt: &[(&str, u32)]) -> String {
    let mut text = HEAD.to_string();
    for (id, issue) in debt {
        text.push_str(&format!("\n[[debt]]\nid = {id:?}\nissue = {issue}\n"));
    }
    text
}

fn cfg(debt: &[(&str, u32)]) -> Config {
    Config::parse(&manifest(debt)).unwrap()
}

fn base(debt: &[(&str, u32)]) -> Baseline {
    Baseline::parse(&manifest(debt)).unwrap()
}

fn v(id: &str) -> Violation {
    Violation {
        id: id.to_string(),
        detail: "over".to_string(),
    }
}

#[test]
fn a_recorded_violation_is_clean() {
    let report = compare(&[v("a")], &cfg(&[("a", 373)]), Some(&base(&[("a", 373)])));
    assert!(report.is_clean());
}

#[test]
fn an_unrecorded_violation_fails() {
    let report = compare(&[v("a"), v("b")], &cfg(&[("a", 373)]), None);
    assert_eq!(report.new, vec![v("b")]);
}

#[test]
fn waiving_a_new_violation_in_the_same_commit_is_the_loophole_the_baseline_closes() {
    let before = base(&[("a", 373)]);
    let now = cfg(&[("a", 373), ("b", 373)]);
    // Without a baseline the waiver works — this is the check's whole reason
    // to exist.
    assert!(compare(&[v("a"), v("b")], &now, None).is_clean());
    let report = compare(&[v("a"), v("b")], &now, Some(&before));
    assert_eq!(report.appended, vec!["b".to_string()]);
    assert!(!report.is_clean());
}

#[test]
fn a_fixed_violation_must_be_removed_from_the_list() {
    let report = compare(&[], &cfg(&[("a", 373)]), Some(&base(&[("a", 373)])));
    assert_eq!(report.stale, vec!["a".to_string()]);
    assert!(!report.is_clean());
}

#[test]
fn removing_an_entry_is_always_allowed() {
    let before = base(&[("a", 373), ("b", 373)]);
    let report = compare(&[v("a")], &cfg(&[("a", 373)]), Some(&before));
    assert!(report.is_clean());
}

#[test]
fn an_entry_with_no_issue_fails_p9() {
    let report = compare(&[v("a")], &cfg(&[("a", 0)]), None);
    assert_eq!(report.unlinked, vec!["a".to_string()]);
}

#[test]
fn raising_a_budget_is_the_other_way_to_erase_debt_and_is_rejected() {
    // The waive-in-the-same-commit loophole has a twin: leave the debt list
    // alone and move the threshold instead. `main_rs_lines = 50 -> 20000` makes
    // every main-lines entry *stale*, and the stale report then instructs the
    // author to delete them.
    let before = base(&[("a", 373)]);
    let now = Config::parse(
        &manifest(&[("a", 373)]).replace("main_rs_lines = 50", "main_rs_lines = 20000"),
    )
    .unwrap();
    let report = compare(&[v("a")], &now, Some(&before));
    assert_eq!(
        report.loosened,
        vec!["main_rs_lines: 50 -> 20000".to_string()]
    );
    assert!(!report.is_clean());
}

#[test]
fn tightening_a_budget_is_always_allowed() {
    let before = base(&[("a", 373)]);
    let now =
        Config::parse(&manifest(&[("a", 373)]).replace("main_rs_lines = 50", "main_rs_lines = 40"))
            .unwrap();
    let report = compare(&[v("a")], &now, Some(&before));
    assert!(report.loosened.is_empty());
    assert!(report.is_clean());
}

#[test]
fn a_baseline_from_an_older_schema_still_parses() {
    // The baseline is a *past* manifest. If it were held to today's strict
    // schema, adding or renaming a budget would hard-abort every open PR.
    let older = Baseline::parse(
        "[budgets]\nmain_rs_lines = 50\nsome_budget_we_since_deleted = 3\n\n\
         [[debt]]\nid = \"a\"\nissue = 373\nnote = \"whatever\"\n",
    )
    .unwrap();
    assert_eq!(older.debt.len(), 1);
    assert_eq!(older.budget("main_rs_lines"), Some(50));
    assert_eq!(older.budget("crate_fan_out"), None);
}
