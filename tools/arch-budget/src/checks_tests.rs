use std::collections::BTreeSet;

use super::*;
use crate::scan::{CrateInfo, RustFile, TypeInfo, Workspace};

const BUDGETS: &str = r#"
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

[layering.ranks]
core = 0
gui = 1
"#;

fn cfg() -> Config {
    Config::parse(BUDGETS).unwrap()
}

fn ids(ws: &Workspace) -> BTreeSet<String> {
    run(ws, &cfg()).into_iter().map(|v| v.id).collect()
}

fn ws(files: Vec<RustFile>, types: Vec<TypeInfo>, crates: Vec<CrateInfo>) -> Workspace {
    Workspace {
        crates,
        files,
        types,
    }
}

fn rs(path: &str, total: usize, inline_test: usize, sibling: bool) -> RustFile {
    RustFile {
        path: path.to_string(),
        total_lines: total,
        inline_test_lines: inline_test,
        largest_inline_test: inline_test,
        is_test_sibling: sibling,
    }
}

fn krate(name: &str, deps: &[&str], has_lib: bool, main: Option<usize>) -> CrateInfo {
    CrateInfo {
        name: name.to_string(),
        has_lib,
        has_bin: main.is_some(),
        main_rs: main.map(|n| (format!("crates/{name}/src/main.rs"), n)),
        deps: deps.iter().map(|d| d.to_string()).collect(),
    }
}

#[test]
fn a_type_over_every_budget_reports_each_one_separately() {
    let t = TypeInfo {
        krate: "gui".into(),
        name: "App".into(),
        def_file: "crates/gui/src/main.rs".into(),
        definitions: 1,
        fields: 81,
        methods: 189,
        impl_lines: 8573,
    };
    let got = ids(&ws(vec![], vec![t], vec![]));
    assert!(got.contains("type-methods:gui::App"));
    assert!(got.contains("type-impl-lines:gui::App"));
    assert!(got.contains("type-fields:gui::App"));
}

#[test]
fn a_wide_data_record_with_no_behavior_is_exempt_from_the_field_budget() {
    let t = TypeInfo {
        krate: "core".into(),
        name: "DevelopSettings".into(),
        def_file: "crates/core/src/develop.rs".into(),
        definitions: 1,
        fields: 40,
        methods: 5,
        impl_lines: 20,
    };
    assert!(ids(&ws(vec![], vec![t], vec![])).is_empty());
}

#[test]
fn an_ambiguous_type_name_is_reported_rather_than_guessed_at_or_skipped() {
    let t = TypeInfo {
        krate: "core".into(),
        name: "Error".into(),
        def_file: "crates/core/src/a.rs".into(),
        definitions: 2,
        fields: 99,
        methods: 99,
        impl_lines: 9999,
    };
    // Not the three budget violations — the counts cannot be attributed. But
    // not silence either: a second definition of a name is otherwise a way to
    // delete a god object's entries without touching the god object.
    assert_eq!(
        ids(&ws(vec![], vec![t], vec![])),
        BTreeSet::from(["type-ambiguous:core::Error".to_string()])
    );
}

#[test]
fn a_trait_impl_for_a_foreign_type_is_skipped_silently() {
    let t = TypeInfo {
        krate: "core".into(),
        name: "PathBuf".into(),
        def_file: String::new(),
        definitions: 0,
        fields: 0,
        methods: 99,
        impl_lines: 9999,
    };
    assert!(ids(&ws(vec![], vec![t], vec![])).is_empty());
}

#[test]
fn a_test_sibling_gets_the_sibling_budget_and_no_production_budget() {
    let got = ids(&ws(
        vec![rs("crates/core/src/render_tests.rs", 900, 0, true)],
        vec![],
        vec![],
    ));
    assert!(got.is_empty(), "{got:?}");

    let got = ids(&ws(
        vec![rs("crates/core/src/render_tests.rs", 2496, 0, true)],
        vec![],
        vec![],
    ));
    assert_eq!(
        got,
        BTreeSet::from(["test-sibling-lines:crates/core/src/render_tests.rs".to_string()])
    );
}

#[test]
fn a_file_cannot_hide_behind_its_test_module() {
    // 700 total, 500 of them tests: under the production budget but over the
    // total budget, and the inline module is over P4 on its own.
    let got = ids(&ws(
        vec![rs("crates/core/src/big.rs", 700, 500, false)],
        vec![],
        vec![],
    ));
    assert!(got.contains("file-total-lines:crates/core/src/big.rs"));
    assert!(got.contains("inline-test-lines:crates/core/src/big.rs"));
    assert!(!got.contains("file-production-lines:crates/core/src/big.rs"));
}

#[test]
fn a_bin_without_a_lib_and_an_oversized_main_are_both_reported() {
    let got = ids(&ws(
        vec![],
        vec![],
        vec![krate("gui", &[], false, Some(10169))],
    ));
    assert!(got.contains("crate-missing-lib:gui"));
    assert!(got.contains("main-lines:crates/gui/src/main.rs"));
}

#[test]
fn internal_dependencies_must_point_strictly_down() {
    let got = ids(&ws(
        vec![],
        vec![],
        vec![
            krate("core", &["gui"], true, None),
            krate("gui", &["core"], true, None),
        ],
    ));
    // gui(1) -> core(0) is legal; core(0) -> gui(1) is not, and neither is any
    // same-rank edge.
    assert_eq!(
        got,
        BTreeSet::from(["crate-layering:core->gui".to_string()])
    );
}

#[test]
fn an_unranked_crate_is_a_config_gap_not_a_silent_pass() {
    let got = ids(&ws(
        vec![],
        vec![],
        vec![
            krate("gui", &["mystery"], true, None),
            krate("mystery", &[], true, None),
        ],
    ));
    assert!(got.contains("crate-layering-unranked:gui->mystery"));
}

#[test]
fn external_dependencies_count_toward_fan_out_but_not_layering() {
    let got = ids(&ws(
        vec![],
        vec![],
        vec![krate(
            "core",
            &["a", "b", "c", "d", "e", "f", "g", "h", "i"],
            true,
            None,
        )],
    ));
    assert_eq!(got, BTreeSet::from(["crate-fan-out:core".to_string()]));
}

#[test]
fn two_small_types_sharing_a_name_are_not_a_violation() {
    // rpe-update really does define a private `RawRelease` in both github.rs
    // and gitlab.rs. Nothing is hidden by that, so nothing is reported.
    let t = TypeInfo {
        krate: "update".into(),
        name: "RawRelease".into(),
        def_file: "crates/update/src/github.rs".into(),
        definitions: 2,
        fields: 4,
        methods: 0,
        impl_lines: 10,
    };
    assert!(ids(&ws(vec![], vec![t], vec![])).is_empty());
}
