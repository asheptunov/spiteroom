//! `arch-budget.toml` — the budgets and the debt ratchet.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub budgets: Budgets,
    #[serde(default)]
    pub layering: Layering,
    /// Known violations, one `[[debt]]` table each. The *set of `id`s* is the
    /// ratchet: it may shrink, never grow (see `ratchet::check_append`).
    #[serde(default)]
    pub debt: Vec<DebtItem>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budgets {
    pub methods_per_type: usize,
    pub impl_lines_per_type: usize,
    pub fields_per_type: usize,
    /// P2 only bites types that also have behavior; a plain data record with
    /// no methods is not a god object.
    pub fields_exempt_at_or_below_methods: usize,
    pub production_lines_per_file: usize,
    pub total_lines_per_file: usize,
    pub test_sibling_lines: usize,
    pub inline_test_module_lines: usize,
    pub main_rs_lines: usize,
    pub crate_fan_out: usize,
}

impl Budgets {
    /// Every budget as `(name, value)`. The ratchet compares two manifests
    /// field by field through this, so a new budget is covered by adding one
    /// line here rather than by remembering a second site.
    pub fn entries(&self) -> Vec<(&'static str, usize)> {
        vec![
            ("methods_per_type", self.methods_per_type),
            ("impl_lines_per_type", self.impl_lines_per_type),
            ("fields_per_type", self.fields_per_type),
            (
                "fields_exempt_at_or_below_methods",
                self.fields_exempt_at_or_below_methods,
            ),
            ("production_lines_per_file", self.production_lines_per_file),
            ("total_lines_per_file", self.total_lines_per_file),
            ("test_sibling_lines", self.test_sibling_lines),
            ("inline_test_module_lines", self.inline_test_module_lines),
            ("main_rs_lines", self.main_rs_lines),
            ("crate_fan_out", self.crate_fan_out),
        ]
    }
}

/// The manifest as of the merge base, read for the two things the ratchet
/// needs from it: the set of debt ids, and the budget numbers.
///
/// Deliberately **not** the strict `Config` schema. The baseline is a *past*
/// file, so parsing it with today's required fields would mean that adding or
/// renaming a budget hard-aborts every open PR — each one is compared against
/// an old manifest that cannot satisfy the new schema. Unknown keys are
/// ignored and missing ones simply do not participate.
#[derive(Debug, Default, Deserialize)]
pub struct Baseline {
    #[serde(default)]
    budgets: BTreeMap<String, toml::Value>,
    #[serde(default)]
    pub debt: Vec<BaselineDebt>,
}

#[derive(Debug, Deserialize)]
pub struct BaselineDebt {
    pub id: String,
}

impl Baseline {
    /// `None` when the budget did not exist at the merge base, or was not an
    /// integer — in both cases there is no "before" to have loosened from.
    pub fn budget(&self, name: &str) -> Option<usize> {
        let raw = self.budgets.get(name)?.as_integer()?;
        usize::try_from(raw).ok()
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layering {
    /// Crate name -> layer rank. An internal dependency must sit at a strictly
    /// lower rank than the crate that declares it, which is what forbids both
    /// cycles and upward edges without enumerating pairs.
    #[serde(default)]
    pub ranks: BTreeMap<String, u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebtItem {
    /// Stable identity of the violation, exactly as the checker prints it.
    pub id: String,
    /// P9: debt is named, dated, and linked. An entry with no issue is a
    /// review failure, so the field is required rather than defaulted.
    pub issue: u32,
    /// Magnitude ("189 methods / 20"). Documentation only — free to shrink,
    /// nothing regenerates when it does.
    ///
    /// Never read: `--fix` always rewrites it from the live measurement, and
    /// the checker deliberately ignores magnitude. It exists so the field
    /// round-trips through `deny_unknown_fields` instead of being rejected.
    #[allow(dead_code)]
    #[serde(default)]
    pub note: String,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }
}
