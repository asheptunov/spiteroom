//! P1–P6 of `docs/architecture-budgets.md`, as rules over a scanned workspace.
//!
//! Every rule produces a `Violation` whose `id` is stable across runs and
//! across machines — that string is the ratchet's unit of identity, so it must
//! not embed a magnitude, a line number, or a platform path separator.

use std::collections::BTreeSet;

use crate::config::Config;
use crate::scan::Workspace;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub id: String,
    /// How far over budget. Never part of the identity.
    pub detail: String,
}

impl Violation {
    fn new(id: String, detail: String) -> Self {
        Self { id, detail }
    }
}

/// Whether a type breaches any of P1/P2. Shared with the ambiguity check so
/// the two can never disagree about what "over budget" means.
fn over_any_type_budget(ty: &crate::scan::TypeInfo, cfg: &Config) -> bool {
    let b = &cfg.budgets;
    ty.methods > b.methods_per_type
        || ty.impl_lines > b.impl_lines_per_type
        || (ty.methods > b.fields_exempt_at_or_below_methods && ty.fields > b.fields_per_type)
}

pub fn run(ws: &Workspace, cfg: &Config) -> Vec<Violation> {
    let b = &cfg.budgets;
    let mut out = Vec::new();
    let crate_names: BTreeSet<&str> = ws.crates.iter().map(|c| c.name.as_str()).collect();

    // ---- P1/P2: type surface and type state --------------------------------
    for ty in &ws.types {
        // `definitions == 0` is a trait impl for a foreign type: there is
        // nothing of ours to bound, so skipping is right and silent.
        //
        // `definitions > 1` means one crate-qualified name covers several
        // types and no count can be attributed to either. Two small private
        // structs that happen to share a name in different modules
        // (rpe-update's `RawRelease`) are legitimate, so that alone is not
        // reported. But skipping *unconditionally* would be an escape hatch:
        // adding a decoy definition next to a god object would delete its
        // budget entries. So ambiguity is tolerated only while the merged
        // counts are within budget — the moment hiding would gain something,
        // the ambiguity itself becomes the violation.
        if ty.definitions != 1 {
            if ty.definitions > 1 && over_any_type_budget(ty, cfg) {
                out.push(Violation::new(
                    format!("type-ambiguous:{}::{}", ty.krate, ty.name),
                    format!(
                        "{} definitions under one name, together over budget; \
                         budgets cannot be attributed ({})",
                        ty.definitions, ty.def_file
                    ),
                ));
            }
            continue;
        }
        let key = format!("{}::{}", ty.krate, ty.name);
        if ty.methods > b.methods_per_type {
            out.push(Violation::new(
                format!("type-methods:{key}"),
                format!(
                    "{} methods / {} ({})",
                    ty.methods, b.methods_per_type, ty.def_file
                ),
            ));
        }
        if ty.impl_lines > b.impl_lines_per_type {
            out.push(Violation::new(
                format!("type-impl-lines:{key}"),
                format!(
                    "{} impl lines / {} ({})",
                    ty.impl_lines, b.impl_lines_per_type, ty.def_file
                ),
            ));
        }
        if ty.methods > b.fields_exempt_at_or_below_methods && ty.fields > b.fields_per_type {
            out.push(Violation::new(
                format!("type-fields:{key}"),
                format!(
                    "{} fields / {} ({})",
                    ty.fields, b.fields_per_type, ty.def_file
                ),
            ));
        }
    }

    // ---- P4/P5: file size --------------------------------------------------
    for file in &ws.files {
        if file.is_test_sibling {
            // P5's carve-out: a sibling has no production lines to bound, and
            // a flat 600 would condemn the file P4 just mandated.
            if file.total_lines > b.test_sibling_lines {
                out.push(Violation::new(
                    format!("test-sibling-lines:{}", file.path),
                    format!("{} lines / {}", file.total_lines, b.test_sibling_lines),
                ));
            }
            continue;
        }
        if file.total_lines > b.total_lines_per_file {
            out.push(Violation::new(
                format!("file-total-lines:{}", file.path),
                format!("{} lines / {}", file.total_lines, b.total_lines_per_file),
            ));
        }
        if file.production_lines() > b.production_lines_per_file {
            out.push(Violation::new(
                format!("file-production-lines:{}", file.path),
                format!(
                    "{} production lines / {}",
                    file.production_lines(),
                    b.production_lines_per_file
                ),
            ));
        }
        if file.largest_inline_test > b.inline_test_module_lines {
            out.push(Violation::new(
                format!("inline-test-lines:{}", file.path),
                format!(
                    "{} lines in one inline #[cfg(test)] mod / {}",
                    file.largest_inline_test, b.inline_test_module_lines
                ),
            ));
        }
    }

    // ---- P3/P6: crate shape and layering -----------------------------------
    for krate in &ws.crates {
        if krate.has_bin && !krate.has_lib {
            out.push(Violation::new(
                format!("crate-missing-lib:{}", krate.name),
                "has a [[bin]] target and no [lib]".to_string(),
            ));
        }
        if let Some((path, lines)) = &krate.main_rs {
            if *lines > b.main_rs_lines {
                out.push(Violation::new(
                    format!("main-lines:{path}"),
                    format!("{lines} lines / {}", b.main_rs_lines),
                ));
            }
        }
        if krate.deps.len() > b.crate_fan_out {
            out.push(Violation::new(
                format!("crate-fan-out:{}", krate.name),
                format!("{} direct deps / {}", krate.deps.len(), b.crate_fan_out),
            ));
        }
        let own_rank = cfg.layering.ranks.get(&krate.name);
        for dep in &krate.deps {
            if !crate_names.contains(dep.as_str()) {
                continue;
            }
            // A rank is required for every workspace crate; an unranked crate
            // is a config gap, reported as its own violation rather than
            // silently skipped.
            let (Some(own), Some(dep_rank)) = (own_rank, cfg.layering.ranks.get(dep)) else {
                out.push(Violation::new(
                    format!("crate-layering-unranked:{}->{dep}", krate.name),
                    "no [layering.ranks] entry; add one".to_string(),
                ));
                continue;
            };
            if dep_rank >= own {
                out.push(Violation::new(
                    format!("crate-layering:{}->{dep}", krate.name),
                    format!(
                        "layer {own} depends on layer {dep_rank}; internal deps must point strictly down"
                    ),
                ));
            }
        }
    }

    out.sort();
    out
}

#[cfg(test)]
#[path = "checks_tests.rs"]
mod tests;
