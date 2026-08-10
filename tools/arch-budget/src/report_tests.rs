use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const HEAD: &str = "# keep me\n[budgets]\nmethods_per_type = 20\nimpl_lines_per_type = 400\nfields_per_type = 15\nfields_exempt_at_or_below_methods = 5\nproduction_lines_per_file = 400\ntotal_lines_per_file = 600\ntest_sibling_lines = 1000\ninline_test_module_lines = 200\nmain_rs_lines = 50\ncrate_fan_out = 8\n";

fn temp_manifest(body: &str) -> std::path::PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "arch-budget-manifest-{}-{}.toml",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, body).unwrap();
    path
}

fn v(id: &str, detail: &str) -> Violation {
    Violation {
        id: id.to_string(),
        detail: detail.to_string(),
    }
}

#[test]
fn fix_preserves_the_head_and_existing_issue_numbers() {
    let body = format!("{HEAD}\n[[debt]]\nid = \"a\"\nissue = 373\nnote = \"99 / 20\"\n");
    let path = temp_manifest(&body);
    let cfg = Config::load(&path).unwrap();

    let out = render_manifest(&path, &cfg, &[v("a", "40 / 20"), v("b", "17 / 15")], 999).unwrap();

    assert!(out.starts_with("# keep me\n"), "{out}");
    // `a` survives, so it keeps its issue and takes the fresh magnitude.
    assert!(
        out.contains("id = \"a\"\nissue = 373\nnote = \"40 / 20\""),
        "{out}"
    );
    // `b` is new to the file, so it gets --issue.
    assert!(out.contains("id = \"b\"\nissue = 999"), "{out}");
    // And the rewritten file must still parse.
    let reparsed = Config::parse(&out).unwrap();
    assert_eq!(reparsed.debt.len(), 2);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn fix_drops_entries_whose_violation_is_gone() {
    let body =
        format!("{HEAD}\n[[debt]]\nid = \"a\"\nissue = 373\n\n[[debt]]\nid = \"b\"\nissue = 373\n");
    let path = temp_manifest(&body);
    let cfg = Config::load(&path).unwrap();

    let out = render_manifest(&path, &cfg, &[v("b", "x")], 0).unwrap();
    let reparsed = Config::parse(&out).unwrap();
    assert_eq!(
        reparsed
            .debt
            .iter()
            .map(|d| d.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b"]
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn fix_does_not_duplicate_when_debt_is_the_very_first_line() {
    // A head search for "\n[[debt]]" misses a table on line 1, treats the whole
    // file as head, and writes every entry out a second time underneath itself.
    let path = temp_manifest("[[debt]]\nid = \"a\"\nissue = 373\n");
    let cfg = Config::parse("[[debt]]\nid = \"a\"\nissue = 373\n");
    // The strict schema needs [budgets], so parse the pieces we need by hand.
    assert!(cfg.is_err());
    let out = super::first_debt_offset(&std::fs::read_to_string(&path).unwrap());
    assert_eq!(out, Some(0));

    let _ = std::fs::remove_file(&path);
}

#[test]
fn fix_regenerates_the_whole_debt_list_from_the_first_entry_down() {
    let body =
        format!("{HEAD}\n[[debt]]\nid = \"a\"\nissue = 373\n\n[[debt]]\nid = \"b\"\nissue = 373\n");
    let path = temp_manifest(&body);
    let cfg = Config::load(&path).unwrap();

    let out = render_manifest(&path, &cfg, &[v("a", "x")], 0).unwrap();
    assert_eq!(out.matches("[[debt]]").count(), 1, "{out}");
    assert!(out.starts_with("# keep me\n"), "{out}");

    let _ = std::fs::remove_file(&path);
}
