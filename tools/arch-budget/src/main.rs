//! Checks the architecture budgets described in `docs/architecture-budgets.md`
//! and ratchets the recorded debt in `arch-budget.toml`.
//!
//! ```text
//! arch-budget [--root DIR] [--manifest FILE] [--baseline FILE] [--fix] [--issue N]
//! ```
//!
//! Exit codes match `scripts/ci-local.sh`: 0 clean, 1 budget failure, 2 usage.

mod checks;
mod config;
mod ratchet;
mod report;
mod scan;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Result};

use crate::config::{Baseline, Config};

struct Args {
    root: PathBuf,
    manifest: PathBuf,
    baseline: Option<PathBuf>,
    fix: bool,
    issue: u32,
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("arch-budget: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool> {
    let args = parse_args()?;
    let workspace = scan::scan(&args.root)?;
    let cfg = Config::load(&args.manifest)?;
    let violations = checks::run(&workspace, &cfg);

    // A checker that scanned nothing passes everything, and would do it
    // silently. Say what was actually measured.
    println!(
        "arch-budget: scanned {} crates, {} files, {} types under {}",
        workspace.crates.len(),
        workspace.files.len(),
        workspace.types.len(),
        args.root.display()
    );

    if args.fix {
        // Every entry needs `issue = <N>` (P9), and `0` is how "none" is
        // spelled — so silently defaulting to it would have `--fix` author a
        // manifest that the very next run rejects as UNLINKED. Refuse up
        // front, and only when there is actually something to invent.
        let known: BTreeSet<&str> = cfg.debt.iter().map(|d| d.id.as_str()).collect();
        let invented: Vec<&str> = violations
            .iter()
            .map(|v| v.id.as_str())
            .filter(|id| !known.contains(id))
            .collect();
        if args.issue == 0 && !invented.is_empty() {
            bail!(
                "--fix needs --issue N: {} new entr{} have no issue to inherit ({})",
                invented.len(),
                if invented.len() == 1 { "y" } else { "ies" },
                invented.join(", ")
            );
        }
        let text = report::render_manifest(&args.manifest, &cfg, &violations, args.issue)?;
        std::fs::write(&args.manifest, text)?;
        println!(
            "arch-budget: rewrote {} to the {} violation(s) present now",
            args.manifest.display(),
            violations.len()
        );
        return Ok(true);
    }

    let baseline = match &args.baseline {
        Some(p) => Some(Baseline::load(p)?),
        None => None,
    };
    let outcome = ratchet::compare(&violations, &cfg, baseline.as_ref());
    report::print(&outcome, &cfg, &violations, args.baseline.is_none());
    Ok(outcome.is_clean())
}

fn parse_args() -> Result<Args> {
    let mut root: Option<PathBuf> = None;
    let mut manifest: Option<PathBuf> = None;
    let mut baseline = None;
    let mut fix = false;
    let mut issue = 0;

    let mut argv = std::env::args().skip(1);
    while let Some(arg) = argv.next() {
        let mut value = |name: &str| -> Result<String> {
            argv.next()
                .ok_or_else(|| anyhow::anyhow!("{name} requires a value"))
        };
        match arg.as_str() {
            "--root" => root = Some(value("--root")?.into()),
            "--manifest" => manifest = Some(value("--manifest")?.into()),
            "--baseline" => baseline = Some(PathBuf::from(value("--baseline")?)),
            "--issue" => issue = value("--issue")?.parse()?,
            "--fix" => fix = true,
            "-h" | "--help" => {
                println!("{}", HELP);
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other}"),
        }
    }

    let root = match root {
        Some(r) => r,
        // Default to the repo this tool is vendored into: tools/arch-budget/..
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    let manifest = manifest.unwrap_or_else(|| root.join("arch-budget.toml"));
    if fix && baseline.is_some() {
        bail!("--fix rewrites the manifest; it cannot be combined with --baseline");
    }
    Ok(Args {
        root,
        manifest,
        baseline,
        fix,
        issue,
    })
}

const HELP: &str = "\
arch-budget — enforce docs/architecture-budgets.md

  --root DIR        workspace root to scan   [default: the repo this tool lives in]
  --manifest FILE   budgets + debt list      [default: <root>/arch-budget.toml]
  --baseline FILE   the manifest as of the merge base; enables the
                    append-forbidden check
  --fix             rewrite the manifest's [[debt]] list to exactly the
                    violations present now (issue numbers are preserved)
  --issue N         issue number for entries --fix has to invent; required
                    when --fix would create an entry that has none to inherit
";
