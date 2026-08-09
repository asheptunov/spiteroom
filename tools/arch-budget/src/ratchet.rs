//! The ratchet: identity may shrink, never grow.
//!
//! *Which* items are over budget lives in `arch-budget.toml`'s `[[debt]]`
//! entries. *How far* over lives in each entry's `note` and is documentation —
//! nothing regenerates when a violation gets smaller.
//!
//! Three failures, deliberately distinct:
//!
//! - **new** — a violation the code just introduced that is not in the file.
//!   Fixed by fixing the code.
//! - **appended** — a violation that *is* in the file, but was not in the file
//!   at the merge base. This is the loophole that makes the first check
//!   toothless (introduce the violation, waive it in the same commit), so it is
//!   checked against git rather than against the working tree.
//! - **stale** — an entry whose violation no longer exists. Not a regression;
//!   failing on it is what keeps the list honest and shrinking. One-line fix,
//!   or `--fix`.

//! - **loosened** — a budget number that went up. The debt list is only a
//!   ratchet if the thresholds it is measured against are one too: raising
//!   `main_rs_lines` to 20000 makes every entry it covers *stale*, and the
//!   stale report then cheerfully instructs the author to `--fix` them away.
//!   Checked against the merge base for the same reason `appended` is.

use std::collections::BTreeSet;

use crate::checks::Violation;
use crate::config::{Baseline, Config};

#[derive(Debug, Default)]
pub struct Report {
    pub new: Vec<Violation>,
    pub appended: Vec<String>,
    pub stale: Vec<String>,
    pub unlinked: Vec<String>,
    pub loosened: Vec<String>,
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.new.is_empty()
            && self.appended.is_empty()
            && self.stale.is_empty()
            && self.unlinked.is_empty()
            && self.loosened.is_empty()
    }
}

pub fn compare(violations: &[Violation], cfg: &Config, baseline: Option<&Baseline>) -> Report {
    let waived: BTreeSet<&str> = cfg.debt.iter().map(|d| d.id.as_str()).collect();
    let current: BTreeSet<&str> = violations.iter().map(|v| v.id.as_str()).collect();

    let mut report = Report::default();

    for v in violations {
        if !waived.contains(v.id.as_str()) {
            report.new.push(v.clone());
        }
    }
    for d in &cfg.debt {
        if !current.contains(d.id.as_str()) {
            report.stale.push(d.id.clone());
        }
        // P9: debt is named, dated, and linked. `issue = 0` is the only way to
        // express "no issue" once the field is required, so reject it here.
        if d.issue == 0 {
            report.unlinked.push(d.id.clone());
        }
    }
    if let Some(base) = baseline {
        let before: BTreeSet<&str> = base.debt.iter().map(|d| d.id.as_str()).collect();
        for id in &waived {
            if !before.contains(id) {
                report.appended.push((*id).to_string());
            }
        }
        for (name, now) in cfg.budgets.entries() {
            // A budget absent at the merge base is new, not loosened.
            if let Some(then) = base.budget(name) {
                if now > then {
                    report.loosened.push(format!("{name}: {then} -> {now}"));
                }
            }
        }
    }

    report.appended.sort();
    report.stale.sort();
    report.unlinked.sort();
    report.loosened.sort();
    report
}

#[cfg(test)]
#[path = "ratchet_tests.rs"]
mod tests;
