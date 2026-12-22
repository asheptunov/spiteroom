//! `rpe` — command-line driver for the Spiteroom engine.
//!
//! This is intentionally a thin shell over `rpe-core` + `rpe-catalog`: it's our
//! headless test surface and the reference "view" until a GUI exists. Every
//! command maps directly onto engine/catalog operations.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};

mod color_output;
mod denoise_render;
mod develop_v2;
use rpe_catalog::{
    group, Catalog, ColorLabel, Filter, Flag, FolderFilter, GroupBy, ImportFilter, QuerySpec,
    RelinkOptions, RelinkSearch, RelinkTarget, RollPolicy, SortKey, SortOrder,
};
use rpe_core::render::{Renderer, StageStatus};
use rpe_core::{CpuRenderer, DevelopSettings, ParityOptions, Profile, RenderParams, WhiteBalance};

#[derive(Parser)]
#[command(name = "rpe", version, about = "Spiteroom engine CLI")]
struct Cli {
    /// Path to the catalog database.
    #[arg(long, global = true, default_value = "catalog.rpedb")]
    catalog: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import RAW files from a directory into the catalog.
    Import {
        dir: PathBuf,
        /// Only scan the top level (no subdirectories).
        #[arg(long)]
        no_recursive: bool,
        /// How to handle multi-frame roll files (burst CR3s):
        /// unpack every frame as its own asset, keep only the first, or skip.
        #[arg(long, value_enum, default_value_t = RollArg::Unpack)]
        rolls: RollArg,
        /// Copy files into this folder first and catalogue the copies
        /// (Lightroom's Copy; default is Add — reference files in place).
        #[arg(long, value_name = "DIR")]
        copy_to: Option<PathBuf>,
        /// With --copy-to: put copies directly in the folder instead of the
        /// default dated YYYY/YYYY-MM-DD/ layout.
        #[arg(long, requires = "copy_to")]
        flat: bool,
        /// Extract each frame of an unpacked burst/roll into its own standalone
        /// DNG so per-frame delete is safe (costs ~N× storage). Only takes
        /// effect with --rolls=unpack. In Add mode the superseded original is
        /// moved to the Trash after every frame is verified; in Copy mode the
        /// frames land in --copy-to and the source is left untouched.
        #[arg(long)]
        extract_frames: bool,
    },
    /// Catalog maintenance: info, integrity checks, backups, and recovery.
    Catalog {
        #[command(subcommand)]
        action: CatalogAction,
    },
    /// Re-check originals on disk and flag any that are now missing (or have
    /// reappeared). Never reads pixels or modifies originals.
    Rescan,
    /// Re-point missing originals to moved/renamed copies, matched by content hash.
    Relink(RelinkArgs),
    /// List catalogued assets, with optional filtering and sorting.
    List(ListArgs),
    /// Show full metadata + develop settings for one asset.
    Info { id: i64 },
    /// List import events (newest first), with counts and source folders.
    Imports,
    /// Group assets by an attribute and print counts.
    Groups {
        /// One of: date, rating, label, flag, make, model, lens, tag, folder, import.
        by: String,
    },
    /// Catalog summary statistics.
    Stats,
    /// Set a star rating (0-5).
    Rate { id: i64, stars: u8 },
    /// Set the pick/reject flag (pick | reject | none).
    Flag { id: i64, flag: String },
    /// Set a color label (none | red | yellow | green | blue | purple).
    Label { id: i64, label: String },
    /// Add or remove a tag.
    Tag {
        id: i64,
        /// add | rm
        action: String,
        tag: String,
    },
    /// Set (or clear) the free-text note.
    Note {
        id: i64,
        /// Note text; omit to clear.
        text: Option<String>,
    },
    /// View or change develop settings.
    Develop {
        #[command(subcommand)]
        action: DevelopAction,
    },
    /// Show the render plan and histogram, and optionally save a PNG or JPEG.
    Render {
        id: i64,
        /// Number of histogram bins.
        #[arg(long, default_value_t = 32)]
        bins: usize,
        /// Save the developed photo as a PNG or JPEG.
        #[arg(long)]
        out: Option<PathBuf>,
        #[command(flatten)]
        color: color_output::Options,
        /// Cap the rendered image's longer side (downsamples for speed). With
        /// no value the image is rendered at full resolution.
        #[arg(long)]
        max_dim: Option<usize>,
    },
    /// Render a RAW file directly (no catalog) and score its parity against a
    /// reference render (e.g. a Lightroom export of the same RAW). Reports a
    /// CIELAB difference split into tone (ΔL*) and color (Δa*b*) components.
    #[command(allow_negative_numbers = true)]
    Parity {
        /// Path to the source RAW file.
        raw: PathBuf,
        /// Path to the reference render (sRGB image, e.g. a Lightroom JPEG).
        reference: PathBuf,
        /// Develop adjustments as `field=value` (repeatable), e.g.
        /// `--set exposure=1.0 --set contrast=50`. Fields: exposure, contrast,
        /// highlights, shadows, whites, blacks, vibrance, saturation, dehaze,
        /// grade_shadows_hue/sat/luma, grade_midtones_hue/sat/luma,
        /// grade_highlights_hue/sat/luma, grade_global_hue/sat/luma,
        /// grade_blending, grade_balance,
        /// sharpen_amount, sharpen_radius, sharpen_detail, sharpen_masking,
        /// color_nr, luma_nr, temperature, tint, profile
        /// (camera|monochrome|linear). Omit for a defaults render.
        #[arg(long = "set", value_name = "FIELD=VALUE")]
        set: Vec<String>,
        /// Longer side both images are resized to before comparison.
        #[arg(long, default_value_t = 512)]
        compare_dim: u32,
        /// Write a grayscale ΔE heatmap (brighter = larger difference) here.
        #[arg(long)]
        diff: Option<PathBuf>,
    },
}

#[derive(Args)]
struct RelinkArgs {
    /// Search this replacement folder recursively. Omit when using --file.
    #[arg(value_name = "DIR")]
    dir: Option<PathBuf>,
    /// Hash this replacement file. With fan-out enabled, also search its parent folder.
    #[arg(long, value_name = "FILE")]
    file: Option<PathBuf>,
    /// Only recover missing assets currently under this catalog folder path.
    #[arg(long, value_name = "OLD_DIR")]
    folder: Option<PathBuf>,
    /// Only recover this missing asset unless fan-out is enabled.
    #[arg(long, value_name = "ID")]
    asset: Option<i64>,
    /// Do not recover sibling folders/photos found near the selected replacement.
    #[arg(long)]
    no_fan_out: bool,
}

#[derive(Args)]
struct ListArgs {
    /// Sort key: capture | import | rating | filename | iso | focal.
    #[arg(long, default_value = "capture")]
    sort: String,
    /// Sort descending.
    #[arg(long)]
    desc: bool,
    #[arg(long)]
    min_rating: Option<u8>,
    #[arg(long)]
    flag: Option<String>,
    #[arg(long)]
    label: Option<String>,
    #[arg(long)]
    tag: Option<String>,
    #[arg(long)]
    make: Option<String>,
    #[arg(long)]
    model: Option<String>,
    /// Only edited photos.
    #[arg(long)]
    edited: bool,
    /// Only photos with missing originals.
    #[arg(long)]
    missing: bool,
    /// Only photos in this folder or one of its subfolders.
    #[arg(long, value_name = "DIR")]
    folder: Option<PathBuf>,
    /// Only photos from this import event (see `rpe imports`).
    #[arg(long, value_name = "ID", conflicts_with = "untracked")]
    import: Option<i64>,
    /// Only photos with no import event (from before import tracking).
    #[arg(long)]
    untracked: bool,
}

#[derive(Subcommand)]
enum CatalogAction {
    /// Show the catalog's path, schema version, asset count, and known
    /// backups. Reads the file directly rather than opening it, so it works
    /// even on a corrupt or newer-schema catalog.
    Info,
    /// Run an integrity check: quick by default (every-open checks), or
    /// `--deep` for the slower on-demand check plus per-row validation.
    /// Prints any findings and exits 1 if the catalog isn't clean.
    Check {
        #[arg(long)]
        deep: bool,
    },
    /// Take a manual backup now and print its path.
    Backup,
    /// List known backups, newest first.
    Backups,
    /// Restore the catalog from a backup (default: the newest one). The
    /// existing file, if any, is moved aside rather than deleted. Refuses to
    /// clobber a catalog that currently opens clean unless `--force`d.
    Restore {
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
}

// clap constructs this command enum once at startup. Keeping the scalar Set
// arguments inline makes its generated help and destructuring straightforward;
// boxing individual flags would only trade a small, bounded stack value for
// parser complexity.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum DevelopAction {
    /// Print current develop settings.
    Show { id: i64 },
    /// Reset all develop settings to defaults.
    Reset { id: i64 },
    /// Set one or more adjustments (only provided values change).
    #[command(allow_negative_numbers = true)]
    Set {
        id: i64,
        /// Base profile: `camera` (default look), `monochrome` (B&W), or
        /// `linear` (no base look).
        #[arg(long)]
        profile: Option<Profile>,
        /// Copy a matching local camera profile beside the catalog and use it for this V2 edit.
        #[arg(long, value_name = "FILE", conflicts_with = "profile")]
        dcp: Option<PathBuf>,
        /// Use Camera default brightness and contrast with a V2 local profile that has no tone curve.
        #[arg(long)]
        camera_tone: Option<bool>,
        /// Preserve the profile’s hues when applying Camera tone. Enabling this also turns on Camera tone.
        #[arg(long)]
        preserve_profile_hue: Option<bool>,
        /// Use V2 for this edit. The first use updates the catalog after a backup.
        #[arg(long)]
        upgrade_v2: bool,
        #[command(flatten)]
        v2: develop_v2::Options,
        #[arg(long)]
        exposure: Option<f32>,
        #[arg(long)]
        contrast: Option<f32>,
        #[arg(long)]
        highlights: Option<f32>,
        #[arg(long)]
        shadows: Option<f32>,
        #[arg(long)]
        whites: Option<f32>,
        #[arg(long)]
        blacks: Option<f32>,
        #[arg(long)]
        vibrance: Option<f32>,
        #[arg(long)]
        saturation: Option<f32>,
        #[arg(long)]
        dehaze: Option<f32>,
        /// Shadow Color Grading hue, 0-360 degrees.
        #[arg(long)]
        grade_shadows_hue: Option<f32>,
        /// Shadow Color Grading saturation, 0-100.
        #[arg(long)]
        grade_shadows_sat: Option<f32>,
        /// Shadow Color Grading luminance, -100 to 100.
        #[arg(long)]
        grade_shadows_luma: Option<f32>,
        /// Midtone Color Grading hue, 0-360 degrees.
        #[arg(long)]
        grade_midtones_hue: Option<f32>,
        /// Midtone Color Grading saturation, 0-100.
        #[arg(long)]
        grade_midtones_sat: Option<f32>,
        /// Midtone Color Grading luminance, -100 to 100.
        #[arg(long)]
        grade_midtones_luma: Option<f32>,
        /// Highlight Color Grading hue, 0-360 degrees.
        #[arg(long)]
        grade_highlights_hue: Option<f32>,
        /// Highlight Color Grading saturation, 0-100.
        #[arg(long)]
        grade_highlights_sat: Option<f32>,
        /// Highlight Color Grading luminance, -100 to 100.
        #[arg(long)]
        grade_highlights_luma: Option<f32>,
        /// Whole-image Color Grading hue, 0-360 degrees.
        #[arg(long)]
        grade_global_hue: Option<f32>,
        /// Whole-image Color Grading saturation, 0-100.
        #[arg(long)]
        grade_global_sat: Option<f32>,
        /// Whole-image Color Grading luminance, -100 to 100.
        #[arg(long)]
        grade_global_luma: Option<f32>,
        /// Color Grading overlap between tonal bands, 0-100.
        #[arg(long)]
        grade_blending: Option<f32>,
        /// Color Grading tonal balance, -100 to 100.
        #[arg(long)]
        grade_balance: Option<f32>,
        /// Sharpening amount, 0-150 (default 40, Lightroom capture sharpening).
        #[arg(long)]
        sharpen_amount: Option<f32>,
        /// Sharpening radius in full-res pixels, 0.5-3.0.
        #[arg(long)]
        sharpen_radius: Option<f32>,
        /// Sharpening detail (halo suppression vs texture), 0-100.
        #[arg(long)]
        sharpen_detail: Option<f32>,
        /// Sharpening edge mask threshold, 0-100 (0 sharpens everywhere).
        #[arg(long)]
        sharpen_masking: Option<f32>,
        /// Color noise reduction, 0-100 (default 25).
        #[arg(long)]
        color_nr: Option<f32>,
        /// Luminance noise reduction, 0-100 (default 0).
        #[arg(long)]
        luma_nr: Option<f32>,
        /// Enable or disable AI denoise.
        #[arg(long)]
        ai_denoise: Option<bool>,
        /// AI denoise amount, 0-100 (default 50 when enabled).
        #[arg(long)]
        ai_denoise_amount: Option<f32>,
        /// Custom white-balance temperature in Kelvin.
        #[arg(long)]
        wb_temp: Option<f32>,
        /// Custom white-balance tint (green/magenta).
        #[arg(long)]
        wb_tint: Option<f32>,
        /// Reset white balance to as-shot.
        #[arg(long)]
        wb_asshot: bool,
    },
}

fn main() -> Result<()> {
    if let Some(result) = rpe_ai::denoise_worker::entry() {
        return result.map_err(anyhow::Error::msg);
    }
    let cli = Cli::parse();
    let cmd = cli.command;

    // Parity operates on file paths directly — no catalog needed.
    if let Command::Parity {
        raw,
        reference,
        set,
        compare_dim,
        diff,
    } = cmd
    {
        return cmd_parity(&raw, &reference, &set, compare_dim, diff.as_deref());
    }

    // Catalog maintenance operates on the file directly for `info`/`backups`/
    // `restore` (which must work on a corrupt or not-yet-existing catalog);
    // `check`/`backup` open normally. None of this goes through the
    // unconditional open below.
    if let Command::Catalog { action } = cmd {
        return cmd_catalog(&cli.catalog, action);
    }

    let catalog = open_catalog(&cli.catalog)?;

    match cmd {
        Command::Import {
            dir,
            no_recursive,
            rolls,
            copy_to,
            flat,
            extract_frames,
        } => {
            let handling = match copy_to {
                Some(dest) => rpe_catalog::FileHandling::Copy { dest, dated: !flat },
                None => rpe_catalog::FileHandling::Add,
            };
            let options = rpe_catalog::ImportOptions {
                rolls: rolls.into(),
                handling,
                extract_frames,
            };
            cmd_import(&catalog, &dir, !no_recursive, options)
        }
        Command::Rescan => cmd_rescan(&catalog),
        Command::Relink(args) => cmd_relink(&catalog, &args),
        Command::List(args) => cmd_list(&catalog, &args),
        Command::Info { id } => cmd_info(&catalog, id),
        Command::Imports => cmd_imports(&catalog),
        Command::Groups { by } => cmd_groups(&catalog, &by),
        Command::Stats => cmd_stats(&catalog),
        Command::Rate { id, stars } => {
            catalog.set_rating(id, stars)?;
            println!("asset {id}: rating = {}", stars.min(5));
            Ok(())
        }
        Command::Flag { id, flag } => {
            let f = Flag::parse(&flag).ok_or_else(|| anyhow!("invalid flag '{flag}'"))?;
            catalog.set_flag(id, f)?;
            println!("asset {id}: flag = {flag}");
            Ok(())
        }
        Command::Label { id, label } => {
            let l = ColorLabel::parse(&label).ok_or_else(|| anyhow!("invalid label '{label}'"))?;
            catalog.set_label(id, l)?;
            println!("asset {id}: label = {}", l.as_str());
            Ok(())
        }
        Command::Tag { id, action, tag } => {
            match action.as_str() {
                "add" => catalog.add_tag(id, &tag)?,
                "rm" | "remove" => catalog.remove_tag(id, &tag)?,
                other => return Err(anyhow!("invalid tag action '{other}' (use add|rm)")),
            }
            println!("asset {id}: tags = {:?}", catalog.tags_for(id)?);
            Ok(())
        }
        Command::Note { id, text } => {
            catalog.set_notes(id, text.as_deref())?;
            println!(
                "asset {id}: note {}",
                if text.is_some() { "set" } else { "cleared" }
            );
            Ok(())
        }
        Command::Develop { action } => cmd_develop(&catalog, action),
        Command::Render {
            id,
            bins,
            out,
            max_dim,
            color,
        } => cmd_render(&catalog, id, bins, out.as_deref(), max_dim, color),
        Command::Parity { .. } => unreachable!("handled before catalog open"),
        Command::Catalog { .. } => unreachable!("handled before catalog open"),
    }
}

/// CLI-facing mirror of [`RollPolicy`] (clap needs a local ValueEnum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum RollArg {
    Unpack,
    First,
    Skip,
}

impl From<RollArg> for RollPolicy {
    fn from(a: RollArg) -> Self {
        match a {
            RollArg::Unpack => RollPolicy::Unpack,
            RollArg::First => RollPolicy::First,
            RollArg::Skip => RollPolicy::Skip,
        }
    }
}

fn cmd_import(
    catalog: &Catalog,
    dir: &Path,
    recursive: bool,
    options: rpe_catalog::ImportOptions,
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
    // In-place originals fully superseded by per-frame DNGs: move them to the
    // Trash (recoverable), matching the GUI's Delete-from-Disk. Skip any that
    // have gone missing (e.g. an unplugged volume) rather than erroring.
    for container in &report.replaced_containers {
        if !container.exists() {
            println!("  skipped (unreachable) {}", container.display());
            continue;
        }
        match trash::delete(container) {
            Ok(()) => println!("  trashed original {}", container.display()),
            Err(e) => println!("  WARN could not trash {}: {e}", container.display()),
        }
    }
    for (path, reason) in &report.failed {
        println!("  FAILED {}: {reason}", path.display());
    }
    Ok(())
}

fn open_catalog(path: &Path) -> Result<Catalog> {
    Catalog::open(path).with_context(|| format!("opening catalog {}", path.display()))
}

fn cmd_catalog(path: &Path, action: CatalogAction) -> Result<()> {
    match action {
        CatalogAction::Info => cmd_catalog_info(path),
        CatalogAction::Check { deep } => cmd_catalog_check(path, deep),
        CatalogAction::Backup => cmd_catalog_backup(path),
        CatalogAction::Backups => cmd_catalog_backups(path),
        CatalogAction::Restore { from, force } => cmd_catalog_restore(path, from, force),
    }
}

fn cmd_catalog_info(path: &Path) -> Result<()> {
    println!("catalog: {}", path.display());
    if !path.exists() {
        println!("  (no catalog at this path yet)");
    } else {
        match rpe_catalog::peek(path) {
            Ok(info) => {
                println!("  schema version : {}", info.schema_version);
                match info.asset_count {
                    Some(n) => println!("  assets         : {n}"),
                    None => println!("  assets         : unknown (no assets table)"),
                }
            }
            Err(e) => println!("  (failed to read: {e})"),
        }
    }
    print_backups(&rpe_catalog::list_backups(path)?);
    Ok(())
}

fn cmd_catalog_check(path: &Path, deep: bool) -> Result<()> {
    // A successful open() has already run (and passed) the quick check, so
    // there's nothing further to do for the non-deep case.
    let catalog = open_catalog(path)?;
    if !deep {
        println!("catalog is clean (quick check)");
        return Ok(());
    }
    let report = catalog.check_deep()?;
    if report.is_clean() {
        println!("catalog is clean (deep check)");
        return Ok(());
    }
    println!("{} finding(s) (deep check):", report.findings.len());
    for f in &report.findings {
        let severity = match f.severity {
            rpe_catalog::Severity::Warning => "warning",
            rpe_catalog::Severity::Error => "error",
        };
        match f.asset_id {
            Some(id) => println!("  [{severity}] asset {id}: {}", f.message),
            None => println!("  [{severity}] {}", f.message),
        }
    }
    Err(anyhow!("{} integrity finding(s)", report.findings.len()))
}

fn cmd_catalog_backup(path: &Path) -> Result<()> {
    let catalog = open_catalog(path)?;
    let info = catalog.backup(rpe_catalog::BackupReason::Manual)?;
    println!("backed up to {}", info.path.display());
    Ok(())
}

fn cmd_catalog_backups(path: &Path) -> Result<()> {
    print_backups(&rpe_catalog::list_backups(path)?);
    Ok(())
}

fn cmd_catalog_restore(path: &Path, from: Option<PathBuf>, force: bool) -> Result<()> {
    let backup_path = match from {
        Some(p) => p,
        None => {
            rpe_catalog::list_backups(path)?
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("no backups found for {}", path.display()))?
                .path
        }
    };
    // Only refuse over an *existing* catalog that opens clean — restoring
    // into a path with no catalog yet (e.g. the original was deleted
    // outright) is always allowed.
    if !force && path.exists() {
        if let Ok(cat) = Catalog::open(path) {
            drop(cat); // Windows: every Connection must close before the file move below.
            return Err(anyhow!(
                "catalog {} currently opens clean; use --force to restore over it",
                path.display()
            ));
        }
    }
    let aside = rpe_catalog::restore_backup(path, &backup_path)?;
    println!("restored {} from {}", path.display(), backup_path.display());
    println!("previous catalog moved to {}", aside.display());
    Ok(())
}

fn print_backups(backups: &[rpe_catalog::BackupInfo]) {
    if backups.is_empty() {
        println!("  backups        : none");
        return;
    }
    println!("  backups        : {} known (newest first)", backups.len());
    for b in backups {
        println!(
            "    {:<12} {}  ({} ago)  {}",
            b.reason.as_str(),
            b.created_at_display(),
            format_age(b.age_seconds()),
            b.path.display()
        );
    }
}

fn format_age(secs: i64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    if days > 0 {
        return format!("{days}d {hours}h");
    }
    let minutes = (secs % 3_600) / 60;
    if hours > 0 {
        return format!("{hours}h {minutes}m");
    }
    format!("{minutes}m")
}

fn cmd_rescan(catalog: &Catalog) -> Result<()> {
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
    Ok(())
}

fn cmd_relink(catalog: &Catalog, args: &RelinkArgs) -> Result<()> {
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
    Ok(())
}

fn cmd_list(catalog: &Catalog, args: &ListArgs) -> Result<()> {
    let filter = Filter {
        min_rating: args.min_rating,
        flag: args.flag.as_deref().and_then(Flag::parse),
        label: args.label.as_deref().and_then(ColorLabel::parse),
        tag: args.tag.clone(),
        make: args.make.clone(),
        model: args.model.clone(),
        edited: if args.edited { Some(true) } else { None },
        missing: if args.missing { Some(true) } else { None },
        folder: args.folder.clone().map(FolderFilter::Known),
        import: match (args.import, args.untracked) {
            (Some(id), _) => Some(ImportFilter::Known(id)),
            (None, true) => Some(ImportFilter::Untracked),
            (None, false) => None,
        },
    };
    let sort_key =
        SortKey::parse(&args.sort).ok_or_else(|| anyhow!("invalid sort key '{}'", args.sort))?;
    let order = if args.desc {
        SortOrder::Desc
    } else {
        SortOrder::Asc
    };

    // Push filter + sort into SQL (see `Catalog::query`) so this scales to
    // catalogs too large to load fully in memory.
    let spec = QuerySpec {
        filter,
        sort: Some((sort_key, order)),
        page: None,
    };
    let assets = catalog.query(&spec)?;

    if assets.is_empty() {
        println!("(no matching assets)");
        return Ok(());
    }
    println!(
        "{:>4}  {:<22} {:<19} {:<14} {:>5} {:<6} {:<8} {:<6}",
        "ID", "FILENAME", "CAPTURED", "CAMERA", "STARS", "FLAG", "LABEL", "EDITED"
    );
    for a in &assets {
        println!(
            "{:>4}  {:<22} {:<19} {:<14} {:>5} {:<6} {:<8} {:<6}",
            a.id,
            truncate(&a.display_name(), 22),
            a.captured_at.as_deref().unwrap_or("-"),
            truncate(&a.metadata.model, 14),
            stars(a.cull.rating),
            flag_str(a.cull.flag),
            a.cull.label.as_str(),
            if a.is_edited() { "yes" } else { "-" },
        );
    }
    println!("\n{} asset(s)", assets.len());
    Ok(())
}

fn cmd_info(catalog: &Catalog, id: i64) -> Result<()> {
    let a = catalog
        .get(id)?
        .ok_or_else(|| anyhow!("asset {id} not found"))?;
    let m = &a.metadata;
    println!("Asset {id}");
    println!("  path        : {}", a.path.display());
    println!("  filename    : {}", a.filename);
    if a.frame_index > 0 {
        println!("  frame       : {} (of a roll file)", a.frame_index);
    }
    println!("  imported    : {}", a.imported_at);
    println!("  missing     : {}", a.missing);
    println!("  size        : {:.1} MB", a.file_size as f64 / 1.0e6);
    println!("  hash        : {}", a.content_hash);
    println!("  -- metadata --");
    println!("  camera      : {} {}", m.make, m.model);
    println!("  lens        : {}", m.lens.as_deref().unwrap_or("-"));
    println!(
        "  captured    : {}",
        a.captured_at.as_deref().unwrap_or("-")
    );
    println!(
        "  exposure    : {} s  f/{}  ISO {}  {} mm",
        m.shutter_display().unwrap_or_else(|| "-".into()),
        m.aperture
            .map(|a| format!("{a:.1}"))
            .unwrap_or_else(|| "-".into()),
        m.iso.map(|i| i.to_string()).unwrap_or_else(|| "-".into()),
        m.focal_length
            .map(|f| format!("{f:.0}"))
            .unwrap_or_else(|| "-".into()),
    );
    println!(
        "  sensor      : {} x {} ({:.1} MP), {} bit",
        m.width,
        m.height,
        m.megapixels(),
        m.bits_per_sample
    );
    let (cw, ch) = m.cfa_dims();
    println!(
        "  cfa         : {} ({cw}x{ch}){}",
        if m.cfa_pattern.is_empty() {
            "-"
        } else {
            &m.cfa_pattern
        },
        if m.is_renderable() {
            ""
        } else if m.cpp != 1 {
            "  [preview-only: subsampled sRAW/linear — not a mosaic]"
        } else {
            "  [preview-only: render not yet supported]"
        },
    );
    println!(
        "  levels      : black {:?}, white {}",
        m.black_levels, m.white_level
    );
    println!("  wb_coeffs   : {:?}", m.wb_coeffs);
    println!("  orientation : {:?}", m.orientation);
    if let Some(gps) = m.gps {
        println!("  gps         : {:.6}, {:.6}", gps.latitude, gps.longitude);
    }
    println!("  -- cull --");
    println!("  rating      : {}", stars(a.cull.rating));
    println!("  flag        : {}", flag_str(a.cull.flag));
    println!("  label       : {}", a.cull.label.as_str());
    println!("  tags        : {:?}", a.cull.tags);
    println!("  note        : {}", a.cull.notes.as_deref().unwrap_or("-"));
    println!("  -- develop --");
    print_develop(&a.develop);
    Ok(())
}

fn cmd_imports(catalog: &Catalog) -> Result<()> {
    let imports = catalog.list_imports()?;
    let untracked = catalog.count_untracked()?;
    if imports.is_empty() && untracked == 0 {
        println!("(no imports recorded)");
        return Ok(());
    }
    println!(
        "{:>4}  {:<19} {:<30} {:>6}",
        "ID", "STARTED", "SOURCE", "COUNT"
    );
    for i in &imports {
        println!(
            "{:>4}  {:<19} {:<30} {:>6}",
            i.id,
            i.started_at.get(..19).unwrap_or(&i.started_at),
            truncate(i.source.as_deref().unwrap_or("-"), 30),
            i.asset_count
        );
    }
    if untracked > 0 {
        println!("(untracked): {untracked}");
    }
    Ok(())
}

fn cmd_groups(catalog: &Catalog, by: &str) -> Result<()> {
    let group_by = GroupBy::parse(by).ok_or_else(|| anyhow!("invalid group key '{by}'"))?;
    let groups = group(catalog.all_assets()?, group_by);
    if groups.is_empty() {
        println!("(catalog is empty)");
        return Ok(());
    }
    println!("Grouped by {by}:");
    for g in &groups {
        println!("  {:<24} {:>4}", g.key, g.assets.len());
    }
    Ok(())
}

fn cmd_stats(catalog: &Catalog) -> Result<()> {
    let assets = catalog.all_assets()?;
    let total = assets.len();
    let edited = assets.iter().filter(|a| a.is_edited()).count();
    let picks = assets.iter().filter(|a| a.cull.flag == Flag::Pick).count();
    let rejects = assets
        .iter()
        .filter(|a| a.cull.flag == Flag::Reject)
        .count();
    let rated = assets.iter().filter(|a| a.cull.rating > 0).count();
    let missing = assets.iter().filter(|a| a.missing).count();
    println!("Catalog: summary ({total} asset(s))");
    println!("  edited   : {edited}");
    println!("  rated    : {rated}");
    println!("  picks    : {picks}");
    println!("  rejects  : {rejects}");
    println!("  missing  : {missing}");
    Ok(())
}

fn cmd_develop(catalog: &Catalog, action: DevelopAction) -> Result<()> {
    match action {
        DevelopAction::Show { id } => {
            let a = catalog
                .get(id)?
                .ok_or_else(|| anyhow!("asset {id} not found"))?;
            println!("Asset {id} develop settings:");
            print_develop(&a.develop);
            Ok(())
        }
        DevelopAction::Reset { id } => {
            let mut settings = catalog
                .get(id)?
                .ok_or_else(|| anyhow!("asset {id} not found"))?
                .develop;
            settings.reset();
            catalog.update_develop(id, &settings)?;
            println!("asset {id}: develop settings reset");
            Ok(())
        }
        DevelopAction::Set {
            id,
            profile,
            dcp,
            camera_tone,
            preserve_profile_hue,
            upgrade_v2,
            v2,
            exposure,
            contrast,
            highlights,
            shadows,
            whites,
            blacks,
            vibrance,
            saturation,
            dehaze,
            grade_shadows_hue,
            grade_shadows_sat,
            grade_shadows_luma,
            grade_midtones_hue,
            grade_midtones_sat,
            grade_midtones_luma,
            grade_highlights_hue,
            grade_highlights_sat,
            grade_highlights_luma,
            grade_global_hue,
            grade_global_sat,
            grade_global_luma,
            grade_blending,
            grade_balance,
            sharpen_amount,
            sharpen_radius,
            sharpen_detail,
            sharpen_masking,
            color_nr,
            luma_nr,
            ai_denoise,
            ai_denoise_amount,
            wb_temp,
            wb_tint,
            wb_asshot,
        } => {
            let a = catalog
                .get(id)?
                .ok_or_else(|| anyhow!("asset {id} not found"))?;
            let mut d = a.develop;
            if upgrade_v2 {
                d.upgrade_process();
            }
            if let Some(p) = profile {
                d.set_profile(p);
            }
            v2.apply(&mut d)?;
            let camera_tone = match (preserve_profile_hue, camera_tone) {
                (Some(true), Some(false)) => {
                    anyhow::bail!("Turn on Camera tone to preserve profile hues.")
                }
                (Some(true), _) => Some(true),
                _ => camera_tone,
            };
            if dcp.is_some() || camera_tone == Some(true) {
                if d.process_version != rpe_core::ProcessVersion::V2 {
                    anyhow::bail!(
                        "Use --upgrade-v2 to enable a local camera profile for this edit."
                    );
                }
                if dcp.is_none() && !matches!(d.profile, Profile::Dcp(_)) {
                    return Err(rpe_catalog::dcp::ProfileError::NoSelection.into());
                }
                let catalog_path = catalog
                    .path()
                    .context("A local camera profile needs an on-disk catalog.")?;
                let metadata = rpe_core::probe_frame(&a.path, a.frame_index as usize)?;
                let input = rpe_core::raw::dcp_input(&a.path, &metadata)?;
                rpe_catalog::dcp::ProfileStore::for_catalog(catalog_path).select(
                    &mut d,
                    &input,
                    dcp.as_deref(),
                    camera_tone,
                )?;
            } else if camera_tone == Some(false) {
                // Turning it off must work with an offline RAW or missing profile.
                d.dcp_camera_tone = false;
            }
            if let Some(enabled) = preserve_profile_hue {
                d.dcp_preserve_hue = enabled;
            }
            if let Some(v) = exposure {
                d.exposure = v;
            }
            if let Some(v) = contrast {
                d.contrast = v;
            }
            if let Some(v) = highlights {
                d.highlights = v;
            }
            if let Some(v) = shadows {
                d.shadows = v;
            }
            if let Some(v) = whites {
                d.whites = v;
            }
            if let Some(v) = blacks {
                d.blacks = v;
            }
            if let Some(v) = vibrance {
                d.vibrance = v;
            }
            if let Some(v) = saturation {
                d.saturation = v;
            }
            if let Some(v) = dehaze {
                d.dehaze = v;
            }
            for (name, value) in [
                ("grade_shadows_hue", grade_shadows_hue),
                ("grade_shadows_sat", grade_shadows_sat),
                ("grade_shadows_luma", grade_shadows_luma),
                ("grade_midtones_hue", grade_midtones_hue),
                ("grade_midtones_sat", grade_midtones_sat),
                ("grade_midtones_luma", grade_midtones_luma),
                ("grade_highlights_hue", grade_highlights_hue),
                ("grade_highlights_sat", grade_highlights_sat),
                ("grade_highlights_luma", grade_highlights_luma),
                ("grade_global_hue", grade_global_hue),
                ("grade_global_sat", grade_global_sat),
                ("grade_global_luma", grade_global_luma),
                ("grade_blending", grade_blending),
                ("grade_balance", grade_balance),
            ] {
                if let Some(value) = value {
                    let known = d.set_slider(name, value);
                    debug_assert!(known);
                }
            }
            if let Some(v) = sharpen_amount {
                d.sharpen.amount = v;
            }
            if let Some(v) = sharpen_radius {
                d.sharpen.radius = v;
            }
            if let Some(v) = sharpen_detail {
                d.sharpen.detail = v;
            }
            if let Some(v) = sharpen_masking {
                d.sharpen.masking = v;
            }
            if let Some(v) = color_nr {
                d.set_slider("color_nr", v);
            }
            if let Some(v) = luma_nr {
                d.set_slider("luma_nr", v);
            }
            if let Some(v) = ai_denoise {
                d.ai_denoise.enabled = v;
            }
            if let Some(v) = ai_denoise_amount {
                d.ai_denoise.amount = v;
            }
            if wb_asshot {
                d.white_balance = WhiteBalance::AsShot;
            } else {
                if let Some(t) = wb_temp {
                    d.white_balance = d.white_balance.with_temperature(t);
                }
                if let Some(t) = wb_tint {
                    d.white_balance = d.white_balance.with_tint(t);
                }
            }
            catalog.update_develop(id, &d)?;
            println!("asset {id}: develop updated");
            print_develop(&d);
            Ok(())
        }
    }
}

fn cmd_render(
    catalog: &Catalog,
    id: i64,
    bins: usize,
    out_path: Option<&Path>,
    max_dim: Option<usize>,
    color: color_output::Options,
) -> Result<()> {
    let profile = color.prepare(out_path)?;
    let a = catalog
        .get(id)?
        .ok_or_else(|| anyhow!("asset {id} not found"))?;
    println!("Decoding {} ...", a.path.display());
    let decoded = rpe_core::decode_frame(&a.path, a.frame_index as usize)
        .with_context(|| format!("decoding {}", a.path.display()))?;
    if !decoded.metadata.is_renderable() {
        if decoded.metadata.cpp != 1 {
            eprintln!(
                "warning: file decodes to {} components/pixel (sRAW/linear), \
                 not a CFA mosaic; the demosaic pipeline can't develop it and \
                 output will be wrong.",
                decoded.metadata.cpp,
            );
        } else {
            eprintln!(
                "warning: CFA pattern '{}' isn't fully supported by the render \
                 pipeline yet; output may be approximate.",
                decoded.metadata.cfa_pattern,
            );
        }
    }
    let mut renderer =
        rpe_catalog::dcp::renderer_for(catalog.path(), &decoded, &a.path, &a.develop)?;
    renderer.histogram_bins = bins;
    let params = match max_dim {
        Some(d) => RenderParams::for_max_dim(&decoded, d),
        None => RenderParams::full(),
    };
    let mut effective = a.develop.clone();
    effective.ai_denoise.enabled &= effective.ai_denoise.amount > 0.0;
    let plate = effective
        .ai_denoise
        .enabled
        .then(|| denoise_render::plate(&renderer, &decoded, &params))
        .transpose()?;
    let out = if let Some(profile) = &profile {
        renderer.render_with_output(
            &decoded,
            &effective,
            &params,
            plate,
            Some(&|src, dst| profile.convert(src, dst)),
        )?
    } else if plate.is_some() {
        renderer.render_with_ai_plate(&decoded, &effective, &params, plate)?
    } else {
        renderer.render(&decoded, &effective, &params)?
    };

    if let Some(path) = out_path {
        color_output::write(path, &out.image, profile)
            .with_context(|| format!("writing {}", path.display()))?;
        println!(
            "wrote {} ({}x{})",
            path.display(),
            out.image.width,
            out.image.height
        );
    }

    println!(
        "\nRender pipeline ({} x {}):",
        out.image.width, out.image.height
    );
    for step in &out.plan.steps {
        let mark = match step.status {
            StageStatus::Implemented => "[x]",
            StageStatus::Planned => "[ ]",
        };
        println!("  {mark} {:<20} {}", format!("{:?}", step.stage), step.note);
    }

    println!(
        "\nHistogram ({} bins, {} samples):",
        out.histogram.bins.len(),
        out.histogram.total_samples
    );
    print_histogram(&out.histogram.bins);
    println!("  peak bin: {}", out.histogram.peak_bin());
    Ok(())
}

fn cmd_parity(
    raw: &Path,
    reference: &Path,
    set: &[String],
    compare_dim: u32,
    diff: Option<&Path>,
) -> Result<()> {
    let mut settings = DevelopSettings::default();
    apply_set(&mut settings, set)?;

    println!("Decoding {} ...", raw.display());
    let decoded = rpe_core::decode(raw).with_context(|| format!("decoding {}", raw.display()))?;
    let out = CpuRenderer::default().render(&decoded, &settings, &RenderParams::full())?;

    println!("Loading reference {} ...", reference.display());
    let ref_img = image::open(reference)
        .with_context(|| format!("loading reference {}", reference.display()))?
        .to_rgb8();

    let opts = ParityOptions { compare_dim };
    // Aligning (decode→resize→Lab) is the dominant cost, so compute the report
    // and the optional heatmap from a single pass.
    let (r, diff_img) = match diff {
        Some(_) => {
            let (r, d) = rpe_core::parity::compare_with_diff(&out.image, &ref_img, &opts);
            (r, Some(d))
        }
        None => (rpe_core::parity::compare(&out.image, &ref_img, &opts), None),
    };
    println!(
        "\nParity ({}x{} render vs {}x{} reference, compared at {}x{}):",
        out.image.width,
        out.image.height,
        ref_img.width(),
        ref_img.height(),
        r.compare_width,
        r.compare_height,
    );
    println!(
        "  ΔE  mean / p95 / max : {:.2} / {:.2} / {:.2}",
        r.delta_e_mean, r.delta_e_p95, r.delta_e_max
    );
    println!("  tone  (ΔL*   RMS)    : {:.2}", r.luma_rms);
    println!("  color (Δa*b* RMS)    : {:.2}", r.chroma_rms);

    if let (Some(path), Some(img)) = (diff, diff_img) {
        img.save(path)
            .with_context(|| format!("writing diff {}", path.display()))?;
        println!("wrote ΔE heatmap {}", path.display());
    }
    Ok(())
}

/// Apply `field=value` develop overrides (from repeated `--set`) onto `settings`.
fn apply_set(settings: &mut DevelopSettings, set: &[String]) -> Result<()> {
    for entry in set {
        let (field, value) = entry
            .split_once('=')
            .ok_or_else(|| anyhow!("--set expects field=value, got '{entry}'"))?;
        let field = field.trim();
        if field == "profile" {
            settings.set_profile(value.parse().map_err(|e: String| anyhow!(e))?);
            continue;
        }
        let v: f32 = value
            .trim()
            .parse()
            .with_context(|| format!("parsing value in --set '{entry}'"))?;
        if !settings.set_slider(field, v) {
            return Err(anyhow!("unknown --set field '{field}'"));
        }
    }
    Ok(())
}

// ---- formatting helpers ------------------------------------------------

fn print_develop(d: &DevelopSettings) {
    if d.is_identity() {
        println!("  (default / no edits)");
        return;
    }
    if d.process_version == rpe_core::ProcessVersion::V2 {
        println!("  process       : V2");
        develop_v2::show(d);
    }
    if d.profile != Profile::default() {
        println!("  profile       : {}", d.profile);
        if d.dcp_camera_tone && matches!(d.profile, Profile::Dcp(_)) {
            println!("  camera tone   : on");
            if d.dcp_preserve_hue {
                println!("  preserve hue  : on");
            }
        }
    }
    match d.white_balance {
        WhiteBalance::AsShot => println!("  white balance : as-shot"),
        WhiteBalance::Custom { temperature, tint } => {
            println!("  white balance : {temperature:.0}K, tint {tint:+.0}")
        }
    }
    let f = |label: &str, v: f32| {
        if v != 0.0 {
            println!("  {label:<13} : {v:+.1}");
        }
    };
    f("exposure", d.exposure);
    f("contrast", d.contrast);
    f("highlights", d.highlights);
    f("shadows", d.shadows);
    f("whites", d.whites);
    f("blacks", d.blacks);
    f("vibrance", d.vibrance);
    f("saturation", d.saturation);
    f("dehaze", d.dehaze);
    if !d.color_grade.is_identity() {
        for (name, wheel) in [
            ("shadows", d.color_grade.shadows),
            ("midtones", d.color_grade.midtones),
            ("highlights", d.color_grade.highlights),
            ("global", d.color_grade.global),
        ] {
            if wheel.sat != 0.0 || wheel.luma != 0.0 {
                println!(
                    "  grade {name:<6} : hue {:.0}, saturation {:.0}, luminance {:+.0}",
                    wheel.hue, wheel.sat, wheel.luma
                );
            }
        }
        println!(
            "  grade bands    : blending {:.0}, balance {:+.0}",
            d.color_grade.blending, d.color_grade.balance
        );
    }
    if d.sharpen != rpe_core::Sharpen::default() {
        let s = d.sharpen;
        println!(
            "  sharpen       : amount {:.0}, radius {:.1}, detail {:.0}, masking {:.0}",
            s.amount, s.radius, s.detail, s.masking
        );
    }
    let defaults = DevelopSettings::default();
    if (d.color_nr, d.luma_nr) != (defaults.color_nr, defaults.luma_nr) {
        println!(
            "  noise reduce  : Color {:.0}, Luminance {:.0}",
            d.color_nr, d.luma_nr
        );
    }
    if d.ai_denoise.enabled {
        println!(
            "  AI denoise     : enabled, amount {:.0}",
            d.ai_denoise.amount
        );
    }
    if let Some(c) = d.crop {
        if !c.is_full_frame() {
            println!(
                "  crop          : {:.2}x{:.2} @ {:+.1}°",
                c.width, c.height, c.angle
            );
        }
    }
}

fn print_histogram(bins: &[u32]) {
    let max = bins.iter().copied().max().unwrap_or(1).max(1);
    const BLOCKS: &[char] = &[' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let line: String = bins
        .iter()
        .map(|&b| {
            let level = (b as f64 / max as f64 * (BLOCKS.len() - 1) as f64).round() as usize;
            BLOCKS[level.min(BLOCKS.len() - 1)]
        })
        .collect();
    println!("  {line}");
}

fn stars(n: u8) -> String {
    let n = n.min(5) as usize;
    format!("{}{}", "★".repeat(n), "·".repeat(5 - n))
}

fn flag_str(f: Flag) -> &'static str {
    match f {
        Flag::Pick => "pick",
        Flag::Reject => "reject",
        Flag::Unflagged => "-",
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_apply_set_reaches_both_noise_reduction_amounts() {
        let mut settings = DevelopSettings::default();
        apply_set(
            &mut settings,
            &["color_nr=60".to_string(), "luma_nr=35".to_string()],
        )
        .unwrap();
        assert_eq!((settings.color_nr, settings.luma_nr), (60.0, 35.0));
    }

    #[test]
    fn parity_apply_set_reaches_color_grading() {
        let mut settings = DevelopSettings::default();
        apply_set(
            &mut settings,
            &[
                "grade_shadows_hue=205".to_string(),
                "grade_shadows_sat=60".to_string(),
                "grade_shadows_luma=-8".to_string(),
                "grade_blending=35".to_string(),
                "grade_balance=12".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(settings.color_grade.shadows.hue, 205.0);
        assert_eq!(settings.color_grade.shadows.sat, 60.0);
        assert_eq!(settings.color_grade.shadows.luma, -8.0);
        assert_eq!(settings.color_grade.blending, 35.0);
        assert_eq!(settings.color_grade.balance, 12.0);
    }
}
