//! `rpe import` and `rpe relink`: run the catalog operation, report every file.

use std::path::Path;

use anyhow::{anyhow, Result};
use rpe_catalog::{
    BurstOriginal, Catalog, Consent, ImportOptions, RelinkOptions, RelinkSearch, RelinkTarget,
    Trash,
};

pub fn import(
    catalog: &Catalog,
    dir: &Path,
    recursive: bool,
    options: ImportOptions,
    trash_originals: bool,
) -> Result<()> {
    println!(
        "importing from {} (recursive={recursive})...",
        dir.display()
    );
    let rolls = options.rolls;
    let report = rpe_catalog::import_dir_with(catalog, dir, recursive, options)?;
    println!(
        "imported {}, skipped {} duplicate(s), {} failed",
        report.imported_count(),
        report.skipped_duplicates,
        report.failed.len()
    );
    if let Some(id) = report.import_id {
        println!("  import #{id} recorded");
    }
    if report.copied > 0 {
        println!("  {} file(s) copied to the destination", report.copied);
    }
    if report.rolls_detected > 0 {
        println!(
            "  {} roll file(s) detected ({:?}): {} frame(s) imported",
            report.rolls_detected, rolls, report.roll_frames_imported
        );
    }
    if report.rolls_extracted > 0 {
        println!(
            "  {} roll(s) extracted to per-frame DNGs",
            report.rolls_extracted
        );
    }
    for (path, reason) in &report.not_extracted {
        println!(
            "  WARN imported {} without separate DNGs: {reason}",
            path.display()
        );
    }
    finish_bursts(catalog, &report.extracted_bursts, trash_originals);
    for (path, reason) in &report.failed {
        println!("  FAILED {}: {reason}", path.display());
    }
    for (path, reason) in &report.left_behind {
        println!(
            "  WARN could not remove the unused file {}: {reason}",
            path.display()
        );
    }
    Ok(())
}

/// Originals stay put unless `--trash-originals` was given: that flag is the
/// person's consent.
fn finish_bursts(catalog: &Catalog, bursts: &[BurstOriginal], trash_originals: bool) {
    if bursts.is_empty() {
        return;
    }
    if !trash_originals {
        for burst in bursts {
            println!("  kept original {}", burst.path.display());
        }
        println!("  to move extracted originals to the Trash or Recycle Bin, import the folder again with --trash-originals");
        return;
    }
    let consent = Consent::given_by_user();
    let report =
        rpe_catalog::remove_bursts(catalog, bursts, consent, &mut Trash::new(move_to_trash));
    for path in &report.removed {
        println!("  trashed original {}", path.display());
    }
    for (path, reason) in &report.kept {
        println!("  WARN kept original {}: {reason}", path.display());
    }
}

/// `NsFileManager` rather than the crate's Finder default: it needs no
/// automation permission and never offers to delete permanently.
fn move_to_trash(path: &Path) -> std::result::Result<(), String> {
    #[cfg(target_os = "macos")]
    let result = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path)
    };
    #[cfg(not(target_os = "macos"))]
    let result = trash::delete(path);
    result.map_err(|e| e.to_string())
}

pub fn relink(catalog: &Catalog, args: &crate::RelinkArgs) -> Result<()> {
    let search = match (&args.dir, &args.file) {
        (Some(_), Some(_)) => return Err(anyhow!("use either <DIR> or --file, not both")),
        (Some(dir), None) => RelinkSearch::Directory(dir.clone()),
        (None, Some(file)) => RelinkSearch::File(file.clone()),
        (None, None) => return Err(anyhow!("relink requires <DIR> or --file <FILE>")),
    };
    let target = match (&args.folder, args.asset) {
        (Some(_), Some(_)) => return Err(anyhow!("use either --folder or --asset, not both")),
        (Some(folder), None) => RelinkTarget::Folder(folder.clone()),
        (None, Some(id)) => RelinkTarget::Asset(id),
        (None, None) => RelinkTarget::AllMissing,
    };
    let search_label = match &search {
        RelinkSearch::Directory(dir) => dir.display().to_string(),
        RelinkSearch::File(file) => file.display().to_string(),
    };
    let options = RelinkOptions {
        target,
        search,
        fan_out: !args.no_fan_out,
    };
    println!(
        "relinking missing originals from {} (fan-out={}) ...",
        search_label, options.fan_out
    );
    let report = rpe_catalog::relink_with(catalog, &options)?;
    println!(
        "relink: {} re-pointed, {} still missing, {} not searched, {} candidate(s) hashed",
        report.relinked.len(),
        report.still_missing.len(),
        report.not_searched,
        report.candidates_hashed
    );
    for (id, path) in &report.relinked {
        println!("  asset {id} -> {}", path.display());
    }
    for id in &report.still_missing {
        println!("  still missing: asset {id}");
    }
    for (id, path) in &report.already_used {
        println!(
            "  still missing: asset {id} ({} belongs to another photo)",
            path.display()
        );
    }
    for (id, paths) in &report.ambiguous {
        println!("  choose a file for asset {id} with `rpe relink --asset {id} --no-fan-out --file <FILE>`:");
        for path in paths {
            println!("    {}", path.display());
        }
    }
    Ok(())
}

pub fn rescan(catalog: &Catalog) -> Result<()> {
    let report = rpe_catalog::rescan(catalog)?;
    println!(
        "rescan: {} newly missing, {} recovered, {} unchanged",
        report.newly_missing.len(),
        report.recovered.len(),
        report.unchanged
    );
    for id in &report.newly_missing {
        println!("  missing   : asset {id}");
    }
    for id in &report.recovered {
        println!("  recovered : asset {id}");
    }
    for id in &report.replaced {
        println!("  missing   : asset {id} (the file with its name is not the one imported)");
    }
    for drive in &report.offline {
        println!("  offline   : {}", drive.display());
    }
    Ok(())
}
