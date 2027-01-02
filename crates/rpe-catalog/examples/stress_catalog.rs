//! Build the fixed catalog used by `scripts/stress/run.py` (#529).
//!
//! `cargo run --release -p rpe-catalog --example stress_catalog -- <out> <samples> [photos]`
//!
//! Writes `<out>/local/Spiteroom/catalog.rpedb`, the photos it points at and a
//! folder of uncatalogued files to import. Photos are hard links to copies of
//! the RAW fixtures, so 10,000 real files cost little disk. Every run with the
//! same inputs produces the same paths, edits and order.

use std::error::Error;
use std::path::{Path, PathBuf};

use rpe_catalog::{Catalog, NewAsset};
use rpe_core::{DevelopSettings, ImageMetadata};

/// The first two photos: the large edited RAWs the workload alternates between.
const LARGE: [&str; 2] = ["DSC00121.ARW", "DSC08132.ARW"];
/// Everything else cycles through these.
const BULK: [&str; 5] = [
    "canon.CR2",
    "canon_r6.CR3",
    "sigma_fp.DNG",
    "nikon_d2h.NEF",
    "fuji_xt1.RAF",
];
/// NTFS allows 1023 links to one file; start a new copy well before that.
const LINKS_PER_COPY: usize = 900;
const IMPORT_FILES: usize = 400;

struct Source {
    name: &'static str,
    metadata: ImageMetadata,
    copy: PathBuf,
    links: usize,
    copies: usize,
}

impl Source {
    fn open(samples: &Path, name: &'static str) -> Result<Self, Box<dyn Error>> {
        let original = samples.join(name);
        let metadata = rpe_core::decode(&original)?.metadata;
        Ok(Self {
            name,
            metadata,
            copy: PathBuf::new(),
            links: LINKS_PER_COPY,
            copies: 0,
        })
    }

    /// Link `target` to a private copy, never to the shared fixture itself.
    fn link(&mut self, samples: &Path, base: &Path, target: &Path) -> std::io::Result<()> {
        if self.links >= LINKS_PER_COPY {
            self.copy = base.join(format!("{}-{}", self.copies, self.name));
            std::fs::copy(samples.join(self.name), &self.copy)?;
            self.copies += 1;
            self.links = 0;
        }
        self.links += 1;
        std::fs::hard_link(&self.copy, target)
    }
}

/// Two in three photos are unedited; the rest vary so renders differ.
fn edits(n: usize) -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    if n < LARGE.len() || n.is_multiple_of(3) {
        settings.exposure = (n % 9) as f32 * 0.1 - 0.4;
        settings.contrast = (n % 5) as f32 * 0.05 + 0.05;
    }
    settings
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(out), Some(samples)) = (args.next(), args.next()) else {
        return Err("usage: stress_catalog <out> <samples> [photos]".into());
    };
    let photos: usize = args.next().map_or(Ok(10_000), |n| n.parse())?;
    let (out, samples) = (PathBuf::from(out), PathBuf::from(samples));
    if out.join("local").exists() {
        return Err("<out> already holds a catalog; choose an empty folder".into());
    }
    let base = out.join("base");
    let data = out.join("local").join("Spiteroom");
    let import = out.join("import-source");
    for dir in [&base, &data, &import] {
        std::fs::create_dir_all(dir)?;
    }

    let mut large = [
        Source::open(&samples, LARGE[0])?,
        Source::open(&samples, LARGE[1])?,
    ];
    let mut bulk = BULK
        .into_iter()
        .map(|name| Source::open(&samples, name))
        .collect::<Result<Vec<_>, _>>()?;

    let catalog = Catalog::open(data.join("catalog.rpedb"))?;
    let mut import_id = None;
    for n in 0..photos {
        if n.is_multiple_of(1_000) {
            import_id = Some(catalog.begin_import(Some(&out.join("photos")))?);
            println!("{n}/{photos}");
        }
        let source = match n {
            0 | 1 => &mut large[n],
            _ => &mut bulk[n % BULK.len()],
        };
        let folder = out.join("photos").join(format!("{:03}", n / 200));
        std::fs::create_dir_all(&folder)?;
        let extension = Path::new(source.name).extension().unwrap_or_default();
        let filename = format!("IMG_{n:05}.{}", extension.to_string_lossy());
        let path = folder.join(&filename);
        source.link(&samples, &base, &path)?;
        catalog.insert_asset(&NewAsset {
            file_size: std::fs::metadata(&path)?.len(),
            path,
            filename,
            content_hash: format!("stress-{n}"),
            captured_at: Some(format!(
                "2026-{:02}-{:02}T12:00:00",
                n / 1_000 % 12 + 1,
                n % 28 + 1
            )),
            metadata: source.metadata.clone(),
            develop: edits(n),
            frame_index: 0,
            import_id,
            roll_origin: None,
        })?;
    }

    if std::env::var_os("RPE_STRESS_IMPORT_SCROLL").is_some() {
        // Hard links have identical hashes, so they would exercise duplicate
        // detection rather than the cost of committing a stream of new photos.
        for n in 0..IMPORT_FILES {
            let pixels = vec![1000 + n as u16; 512 * 512];
            let dng = rpe_core::test_support::mosaic_dng(512, 512, &pixels);
            std::fs::write(import.join(format!("NEW_{n:04}.DNG")), dng)?;
        }
        println!("done: {photos} photos, {IMPORT_FILES} unique DNGs to import");
        return Ok(());
    }

    // The smallest fixture, so an import costs probing and not disk.
    let mut incoming = Source::open(&samples, "sigma_fp.DNG")?;
    incoming.copies = 1_000; // a name no catalogued copy uses
    for n in 0..IMPORT_FILES {
        incoming.link(&samples, &base, &import.join(format!("NEW_{n:04}.DNG")))?;
    }
    println!("done: {photos} photos, {IMPORT_FILES} to import");
    Ok(())
}
