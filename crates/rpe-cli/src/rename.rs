//! `rpe rename`, and reporting on renames that were interrupted.
use anyhow::{bail, Context, Result};
use rpe_catalog::{
    rename::{self, Options, Pending, Recovery, Request},
    Catalog,
};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct Args {
    /// Photos and their new names, without the extension. For example, 12=Beach
    #[arg(value_name = "ID=NAME", value_parser = pair, required_unless_present = "dismiss")]
    renames: Vec<(i64, String)>,
    /// Report problems without renaming anything.
    #[arg(long)]
    check: bool,
    /// Also rename photos that changed since import.
    #[arg(long)]
    allow_changed: bool,
    /// Stop tracking an unfinished rename and leave its files as they are.
    #[arg(long, value_name = "RECORD", conflicts_with = "renames")]
    dismiss: Option<String>,
}

fn pair(text: &str) -> Result<(i64, String), String> {
    let (id, name) = text.split_once('=').ok_or("expected ID=NAME")?;
    let id = id.trim().parse().map_err(|_| "expected a photo ID")?;
    Ok((id, name.into()))
}

/// Open the catalog and report interrupted renames that this settled.
pub fn open(path: &Path) -> Result<Catalog> {
    let (catalog, report) = Catalog::open_with_report(path)
        .with_context(|| format!("opening catalog {}", path.display()))?;
    report_recovery(&report.renames);
    Ok(catalog)
}

fn report_recovery(recovery: &Recovery) {
    let list = |title: &str, files: &[(PathBuf, PathBuf)]| {
        for (from, to) in files {
            eprintln!("{title}: {} -> {}", from.display(), to.display());
        }
    };
    list("finished an interrupted rename", &recovery.finished);
    list("undid an interrupted rename", &recovery.undone);
    for path in &recovery.lost {
        eprintln!("changed by another application: {}", path.display());
    }
    recovery.pending.iter().for_each(report_pending);
}

fn report_pending(pending: &Pending) {
    eprintln!("unfinished rename {}: {}", pending.id, pending.problem);
    for (from, to) in &pending.files {
        eprintln!("  {} -> {}", from.display(), to.display());
    }
    eprintln!(
        "  Any rpe command retries it. To stop tracking it, run: rpe rename --dismiss {}",
        pending.id
    );
}

pub fn run(catalog: &Catalog, args: &Args) -> Result<()> {
    if let Some(id) = &args.dismiss {
        rename::dismiss(catalog, id).with_context(|| format!("no unfinished rename {id}"))?;
        println!("no longer tracking {id}");
        return Ok(());
    }
    let mut requests = Vec::new();
    for (id, name) in &args.renames {
        let asset = catalog
            .get(*id)?
            .with_context(|| format!("no photo with ID {id}"))?;
        requests.push(Request::with_stem(&asset.path, name).with_context(|| format!("{id}"))?);
    }
    let failed = rename::check(catalog, &requests)?;
    for failure in &failed {
        eprintln!("{}: {}", failure.path.display(), failure.problem);
    }
    if !failed.is_empty() {
        bail!("nothing was renamed");
    }
    if args.check {
        println!("{} can be renamed", photos(requests.len()));
        return Ok(());
    }
    let options = Options {
        allow_changed: args.allow_changed,
    };
    let outcome = rename::rename(catalog, &requests, options, &mut |progress| {
        if progress.total > 1 {
            eprintln!("renamed {} of {}", progress.done, photos(progress.total));
        }
        true
    })?;
    for renamed in &outcome.renamed {
        println!("{} -> {}", renamed.from.display(), renamed.to.display());
    }
    for failure in &outcome.failed {
        eprintln!("{}: {}", failure.path.display(), failure.problem);
    }
    outcome.pending.iter().for_each(report_pending);
    if !outcome.failed.is_empty() || !outcome.pending.is_empty() {
        bail!(
            "{} renamed, {} not renamed, {} unfinished",
            outcome.renamed.len(),
            outcome.failed.len(),
            outcome.pending.len()
        );
    }
    Ok(())
}

fn photos(count: usize) -> String {
    format!("{count} photo{}", if count == 1 { "" } else { "s" })
}
