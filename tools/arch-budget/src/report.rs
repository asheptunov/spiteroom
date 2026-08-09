//! Human-readable output, and the `--fix` rewrite of the debt list.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};

use crate::checks::Violation;
use crate::config::Config;
use crate::ratchet::Report;

pub fn print(report: &Report, cfg: &Config, violations: &[Violation], no_baseline: bool) {
    if report.is_clean() {
        println!(
            "arch-budget: OK — {} budget violation(s), all recorded in arch-budget.toml",
            violations.len()
        );
        if no_baseline {
            println!(
                "arch-budget: note — no --baseline given, so the append-forbidden check did not run"
            );
        }
        return;
    }

    if !report.new.is_empty() {
        println!("\nNEW budget violations ({}):", report.new.len());
        for v in &report.new {
            println!("  {}  [{}]", v.id, v.detail);
        }
        println!(
            "\n  Fix the code. Adding these to arch-budget.toml is not a fix — the\n  \
             append-forbidden check rejects a [[debt]] entry that was not already\n  \
             there at the merge base. See docs/architecture-budgets.md."
        );
    }

    if !report.appended.is_empty() {
        println!(
            "\nAPPENDED debt entries ({}) — the debt list may only shrink:",
            report.appended.len()
        );
        for id in &report.appended {
            println!("  {id}");
        }
        println!("\n  Remove these from arch-budget.toml and fix the violation instead.");
    }

    if !report.stale.is_empty() {
        println!(
            "\nSTALE debt entries ({}) — these are fixed, congratulations:",
            report.stale.len()
        );
        for id in &report.stale {
            println!("  {id}");
        }
        println!("\n  Delete them from arch-budget.toml (or run the tool with --fix).");
    }

    if !report.unlinked.is_empty() {
        println!(
            "\nUNLINKED debt entries ({}) — every entry needs `issue = <N>` (P9):",
            report.unlinked.len()
        );
        for id in &report.unlinked {
            println!("  {id}");
        }
    }

    if !report.loosened.is_empty() {
        println!(
            "\nLOOSENED budgets ({}) — a budget may only tighten:",
            report.loosened.len()
        );
        for change in &report.loosened {
            println!("  {change}");
        }
        println!(
            "\n  Raising a budget makes the entries it covers look fixed, so the\n  \
             stale report would then tell you to delete them. If a budget is\n  \
             genuinely wrong, change it in its own commit with the reasoning in\n  \
             docs/architecture-budgets.md."
        );
    }

    let waived = cfg.debt.len();
    println!(
        "\narch-budget: FAILED ({waived} entries recorded, {} found)",
        violations.len()
    );
}

/// Rewrite the manifest's `[[debt]]` section to exactly the current
/// violations, preserving the issue number of every entry that survives.
/// Everything above the first `[[debt]]` — budgets, layering, comments — is
/// kept byte-for-byte.
pub fn render_manifest(
    path: &Path,
    cfg: &Config,
    violations: &[Violation],
    default_issue: u32,
) -> Result<String> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    // The head is everything before the first `[[debt]]` *line*. Searching for
    // "\n[[debt]]" instead would miss a manifest whose very first line is
    // `[[debt]]` — the whole file would then be treated as head and every entry
    // would be written out a second time underneath itself.
    let head = match first_debt_offset(&text) {
        Some(i) => &text[..i],
        None => &text,
    };
    let known: BTreeMap<&str, u32> = cfg.debt.iter().map(|d| (d.id.as_str(), d.issue)).collect();

    let mut out = head.trim_end().to_string();
    out.push('\n');
    for v in violations {
        let issue = known.get(v.id.as_str()).copied().unwrap_or(default_issue);
        out.push_str(&format!(
            "\n[[debt]]\nid = {:?}\nissue = {issue}\nnote = {:?}\n",
            v.id, v.detail
        ));
    }
    Ok(out)
}

/// Byte offset of the first line that opens a `[[debt]]` table, or `None`.
///
/// Everything from there down is regenerated, so anything a future manifest
/// wants to keep must live *above* the debt list.
fn first_debt_offset(text: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("[[debt]]") {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
