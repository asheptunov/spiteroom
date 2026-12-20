use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use rpe_core::{export, CoreError, ExportFormat, RenderedImage, DEFAULT_JPEG_QUALITY};
use rpe_icc::{Intent, Profile, Transform, MAX_PROFILE_BYTES};

#[derive(Args, Debug)]
pub(super) struct Options {
    /// Convert to this local RGB ICC profile and embed it in the JPEG.
    #[arg(long, requires = "out", value_name = "ICC")]
    output_profile: Option<PathBuf>,
    /// Choose a rendering intent for the ICC profile. Defaults to relative colorimetric.
    #[arg(long, requires = "output_profile", value_enum)]
    intent: Option<Mode>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Mode {
    #[value(alias = "relative-colorimetric")]
    Relative,
    Perceptual,
}

pub(super) struct Prepared {
    bytes: Vec<u8>,
    transform: Transform,
}

impl Options {
    pub(super) fn prepare(self, output: Option<&Path>) -> Result<Option<Prepared>> {
        let Some(path) = self.output_profile else {
            return Ok(None);
        };
        if !output.is_some_and(is_jpeg) {
            bail!("Choose a .jpg or .jpeg file with --out to use an ICC profile.");
        }
        let file = std::fs::File::open(&path)
            .with_context(|| format!("Opening ICC profile {}", path.display()))?;
        if !file.metadata()?.is_file() {
            bail!("Choose an ICC profile file.");
        }
        let mut bytes = Vec::new();
        file.take(MAX_PROFILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let profile = Profile::from_bytes(&bytes)
            .with_context(|| format!("Reading ICC profile {}", path.display()))?;
        let intent = match self.intent.unwrap_or(Mode::Relative) {
            Mode::Relative => Intent::RelativeColorimetric,
            Mode::Perceptual => Intent::Perceptual,
        };
        let transform = Transform::output(&profile, intent)
            .with_context(|| format!("Preparing ICC profile {}", path.display()))?;
        Ok(Some(Prepared { bytes, transform }))
    }
}

impl Prepared {
    pub(super) fn convert(&self, source: &[f32], destination: &mut [f32]) -> rpe_core::Result<()> {
        self.transform
            .apply(source, destination)
            .map_err(|e| CoreError::OutputColor(e.to_string()))
    }
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"))
}

pub(super) fn write(path: &Path, image: &RenderedImage, profile: Option<Prepared>) -> Result<()> {
    if is_jpeg(path) {
        let quality = DEFAULT_JPEG_QUALITY;
        let jpeg = match profile {
            Some(p) => export::encode_profiled_jpeg(image, quality, p.bytes)?,
            None => export::encode(image, ExportFormat::Jpeg { quality })?,
        };
        // Never overwrite the original, profile or an earlier JPEG.
        std::fs::File::create_new(path)?.write_all(&jpeg)?;
    } else {
        image::save_buffer(
            path,
            &image.rgba,
            image.width as u32,
            image.height as u32,
            image::ColorType::Rgba8,
        )?;
    }
    Ok(())
}
