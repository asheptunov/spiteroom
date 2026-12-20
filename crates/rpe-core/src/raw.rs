//! RAW loading. Wraps `rawler` and translates its types into our own domain
//! model ([`ImageMetadata`], [`DecodedRaw`]) so nothing above this module
//! depends on the decoder library.

use std::{collections::HashSet, path::Path, sync::OnceLock};

use rawler::{decoders::RawDecodeParams, rawsource::RawSource, RawImage, RawImageData};

use crate::error::{CoreError, Result};
use crate::metadata::{GpsCoord, ImageMetadata, Orientation};

#[path = "raw_dng.rs"]
mod dng;
pub use dng::dng_baseline_exposure;
#[path = "raw_dcp.rs"]
mod dcp;
pub use dcp::{dcp_input, probe_dcp_input};

/// Lower-cased set of file extensions we recognize as decodable RAWs, sourced
/// directly from the decoder backend so the catalog stays in lockstep with what
/// can actually be decoded (ARW, CR2/CR3, NEF, RAF, DNG, ORF, RW2, …).
///
/// Recognition here gates **import** — i.e. whether we catalog the file and pull
/// its metadata + embedded preview. Whether the *render pipeline* can fully
/// develop a given file's mosaic is a separate question, answered by
/// [`ImageMetadata::is_renderable`]; a file can be importable but not yet
/// fully renderable (e.g. a 4-color CYGM/RGBE sensor).
fn supported_extensions() -> &'static HashSet<String> {
    static EXTS: OnceLock<HashSet<String>> = OnceLock::new();
    EXTS.get_or_init(|| {
        rawler::decoders::supported_extensions()
            .iter()
            .map(|e| e.to_ascii_lowercase())
            .collect()
    })
}

/// Whether a path has an extension we attempt to decode (case-insensitive).
pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| supported_extensions().contains(&e.to_ascii_lowercase()))
        .unwrap_or(false)
}

/// A fully decoded RAW: domain metadata plus the demosaic-able sensor samples.
#[derive(Debug, Clone)]
pub struct DecodedRaw {
    pub metadata: ImageMetadata,
    pub width: usize,
    pub height: usize,
    /// One sample per photosite (CFA/Bayer mosaic), already in u16.
    pub samples: Vec<u16>,
    /// File-level DNG BaselineExposure in stops. Kept separate from the
    /// untouched sensor samples, profile compensation and user adjustments.
    pub dng_baseline_ev: Option<f32>,
    /// Lazily computed [`Self::as_shot_temp_tint`] (the CCT-model grid search
    /// is ~ms of work; renders re-run per slider tick, so cache per image).
    pub as_shot_estimate: OnceLock<(f32, f32)>,
}

impl DecodedRaw {
    /// The `(temperature K, tint)` the as-shot white balance reads as through
    /// the CCT model inversion ([`crate::color::estimate_temp_tint`]),
    /// computed once per image and cached.
    pub fn as_shot_temp_tint(&self) -> (f32, f32) {
        *self.as_shot_estimate.get_or_init(|| {
            let c = self.metadata.wb_coeffs;
            crate::color::estimate_temp_tint(&self.metadata.color_matrix, [c[0], c[1], c[2]])
        })
    }
}

/// Run a decoder-facing closure, converting decoder **panics** into decode
/// errors. `rawler`, like most binary parsers, can panic on truncated or
/// corrupt input (out-of-bounds slices, failed asserts); at this boundary a bad
/// *file* must surface as an error on that file — never abort the process or a
/// parallel import batch. (The default panic hook still prints to stderr; the
/// result is what matters for callers.)
fn catch_decoder_panic<T>(path: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        let msg = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".into());
        Err(CoreError::Decode(format!(
            "decoder panicked on {}: {msg}",
            path.display()
        )))
    })
}

/// Number of raw frames stored in the file. `1` for ordinary RAWs; `> 1` for
/// burst "roll" containers (e.g. a Canon R6 II RAW-burst CR3, which packs a
/// whole burst into one file as track samples). Frames are addressed by
/// 0-based index via [`probe_frame`] / [`decode_frame`].
pub fn frame_count(path: &Path) -> Result<usize> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    catch_decoder_panic(path, || {
        let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
        let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        decoder
            .raw_image_count()
            .map_err(|e| CoreError::Decode(e.to_string()))
    })
}

/// Read only metadata (incl. sensor specs) without decompressing pixel data.
/// Uses rawler's "dummy" decode path, so this stays cheap for bulk import.
/// Equivalent to [`probe_frame`] with frame 0 (the only frame, for non-rolls).
pub fn probe(path: &Path) -> Result<ImageMetadata> {
    probe_frame(path, 0)
}

/// [`probe`] for one frame of a multi-frame roll file (0-based; see
/// [`frame_count`]). Out-of-range frames surface as a decode error.
pub fn probe_frame(path: &Path, frame: usize) -> Result<ImageMetadata> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    catch_decoder_panic(path, || probe_inner(path, frame))
}

fn probe_inner(path: &Path, frame: usize) -> Result<ImageMetadata> {
    let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    probe_metadata(decoder.as_ref(), &src, frame)
}

fn probe_metadata(
    decoder: &dyn rawler::decoders::Decoder,
    src: &RawSource,
    frame: usize,
) -> Result<ImageMetadata> {
    let params = RawDecodeParams { image_index: frame };
    let md = decoder
        .raw_metadata(src, &params)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    // dummy=true: fills dimensions/cfa/levels/wb but skips pixel decompression.
    let raw = decoder
        .raw_image(src, &params, true)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    Ok(map_metadata(&md, &raw))
}

/// Fully decode a RAW, including sensor samples for the render pipeline.
/// Equivalent to [`decode_frame`] with frame 0 (the only frame, for non-rolls).
pub fn decode(path: &Path) -> Result<DecodedRaw> {
    decode_frame(path, 0)
}

/// [`decode`] for one frame of a multi-frame roll file (0-based; see
/// [`frame_count`]). Out-of-range frames surface as a decode error.
pub fn decode_frame(path: &Path, frame: usize) -> Result<DecodedRaw> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    catch_decoder_panic(path, || decode_inner(path, frame))
}

fn decode_inner(path: &Path, frame: usize) -> Result<DecodedRaw> {
    let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    let params = RawDecodeParams { image_index: frame };
    let md = decoder
        .raw_metadata(&src, &params)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    let raw = decoder
        .raw_image(&src, &params, false)
        .map_err(|e| CoreError::Decode(e.to_string()))?;

    let metadata = map_metadata(&md, &raw);
    let samples = match &raw.data {
        RawImageData::Integer(d) => d.clone(),
        // Float sensor data (rare) is scaled to u16 for a uniform downstream type.
        RawImageData::Float(d) => d.iter().map(|&f| (f * u16::MAX as f32) as u16).collect(),
    };

    Ok(DecodedRaw {
        metadata,
        width: raw.width,
        height: raw.height,
        samples,
        // Optional render metadata must never prevent decoding a legacy edit.
        dng_baseline_ev: dng::baseline_ev(decoder.as_ref()).unwrap_or(None),
        as_shot_estimate: OnceLock::new(),
    })
}

/// Software tag written into extracted DNGs.
pub const DNG_SOFTWARE: &str = "Spiteroom";

/// Extract one frame of a multi-frame roll (burst) file into a **standalone,
/// single-frame DNG** at `dst`, then verify the DNG is faithful — it must
/// decode to a single frame whose dimensions and every raw sensor sample match
/// the source frame exactly. On any failure (including an unfaithful result)
/// `dst` is removed and an error is returned, so a caller can safely delete the
/// original container only after this returns `Ok` for *every* frame.
///
/// The DNG stores the sensor mosaic losslessly (JPEG-92), so the round-trip is
/// bit-identical; the source file is only read, never modified. `frame` is the
/// 0-based index (see [`frame_count`]).
pub fn extract_frame_to_dng(src: &Path, frame: usize, dst: &Path) -> Result<()> {
    use rawler::dng::convert::{convert_raw_file, ConvertParams};
    use rawler::dng::{DngCompression, DngPhotometricConversion};

    if !src.exists() {
        return Err(CoreError::NotFound(src.to_path_buf()));
    }

    let params = ConvertParams {
        // Don't embed a compressed copy of the whole original — that would
        // defeat the point of splitting the burst and multiply storage.
        embedded: false,
        compression: DngCompression::Lossless,
        photometric_conversion: DngPhotometricConversion::Original,
        apply_scaling: false,
        // Embed a small preview JPEG + reduced-resolution thumbnail (both cheap
        // vs. the full mosaic). Without them the DNG is mosaic-only, so it shows
        // no image in Finder/Quick Look/Lightroom and our own grid has to
        // demosaic to render a thumbnail. rawler generates them from the frame's
        // raw data during the convert it already runs, so this costs little and
        // makes each extracted frame self-describing. The raw sensor samples are
        // untouched — `verify_faithful_dng` still asserts a bit-identical
        // round-trip.
        preview: true,
        thumbnail: true,
        index: frame,
        software: DNG_SOFTWARE.to_string(),
        ..Default::default()
    };

    let write = catch_decoder_panic(src, || {
        let mut out = std::io::BufWriter::new(std::fs::File::create(dst)?);
        convert_raw_file(src, &mut out, &params).map_err(|e| CoreError::Decode(e.to_string()))?;
        std::io::Write::flush(&mut out)?;
        Ok(())
    })
    .and_then(|()| verify_faithful_dng(src, frame, dst));

    if write.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    write
}

/// Confirm an extracted DNG faithfully reproduces `frame` of `src`: it decodes
/// to exactly one frame with the same dimensions and bit-identical samples.
fn verify_faithful_dng(src: &Path, frame: usize, dng: &Path) -> Result<()> {
    let n = frame_count(dng)?;
    if n != 1 {
        return Err(CoreError::Decode(format!(
            "extracted DNG {} has {n} frames, expected 1",
            dng.display()
        )));
    }
    let original = decode_frame(src, frame)?;
    let extracted = decode_frame(dng, 0)?;
    if (original.width, original.height) != (extracted.width, extracted.height) {
        return Err(CoreError::Decode(format!(
            "extracted DNG {}x{} does not match source frame {frame} {}x{}",
            extracted.width, extracted.height, original.width, original.height
        )));
    }
    if original.samples != extracted.samples {
        return Err(CoreError::Decode(format!(
            "extracted DNG {} is not a bit-identical copy of source frame {frame}",
            dng.display()
        )));
    }
    Ok(())
}

/// Translate rawler metadata + raw image into our domain [`ImageMetadata`].
fn map_metadata(md: &rawler::decoders::RawMetadata, raw: &RawImage) -> ImageMetadata {
    let exif = &md.exif;

    let iso = exif.iso_speed_ratings.map(u32::from).or(exif.iso_speed);

    let shutter_speed = exif.exposure_time.map(|r| r.n as f64 / r.d as f64);
    let aperture = exif.fnumber.map(|r| r.n as f64 / r.d as f64);
    let focal_length = exif.focal_length.map(|r| r.n as f64 / r.d as f64);

    let orientation = exif
        .orientation
        .map(Orientation::from_exif)
        .unwrap_or_default();

    let white_level = raw.whitelevel.0.iter().copied().max().unwrap_or(0);
    let black_levels = raw.blacklevel.as_vec();
    let wb_coeffs = sanitize_wb(raw.wb_coeffs);
    let color_matrix = map_color_matrix(raw);
    let rect = |r: rawler::imgop::Rect| [r.p.x as u32, r.p.y as u32, r.d.w as u32, r.d.h as u32];
    let active_area = raw.active_area.map(rect);
    let crop_area = raw.crop_area.map(rect);

    let gps = exif.gps.as_ref().and_then(|g| {
        let lat = dms_to_decimal(g.gps_latitude?, g.gps_latitude_ref.as_deref());
        let lon = dms_to_decimal(g.gps_longitude?, g.gps_longitude_ref.as_deref());
        Some(GpsCoord {
            latitude: lat,
            longitude: lon,
        })
    });

    ImageMetadata {
        make: md.make.clone(),
        model: md.model.clone(),
        lens: md.lens.as_ref().map(|l| l.lens_name.clone()),
        iso,
        shutter_speed,
        aperture,
        focal_length,
        captured_at: exif.date_time_original.as_deref().map(normalize_datetime),
        orientation,
        width: raw.width as u32,
        height: raw.height as u32,
        cfa_pattern: raw.camera.cfa.name.clone(),
        cpp: u8::try_from(raw.cpp).unwrap_or(u8::MAX),
        bits_per_sample: raw.bps as u8,
        white_level,
        black_levels,
        wb_coeffs,
        color_matrix,
        active_area,
        crop_area,
        gps,
        copyright: exif.copyright.clone(),
        artist: exif.artist.clone(),
    }
}

/// Extract the XYZ(D65)→camera color matrix. Prefers the D65-illuminant matrix,
/// falls back to any provided one, then to the (deprecated) `xyz_to_cam`. Bayer
/// sensors use the first three rows (one per camera-native channel).
fn map_color_matrix(raw: &RawImage) -> [[f32; 3]; 3] {
    use rawler::imgop::xyz::Illuminant;

    let from_map = raw
        .color_matrix
        .get(&Illuminant::D65)
        .or_else(|| raw.color_matrix.values().next());
    if let Some(flat) = from_map {
        if flat.len() >= 9 {
            return [
                [flat[0], flat[1], flat[2]],
                [flat[3], flat[4], flat[5]],
                [flat[6], flat[7], flat[8]],
            ];
        }
    }
    let x = raw.xyz_to_cam;
    [
        [x[0][0], x[0][1], x[0][2]],
        [x[1][0], x[1][1], x[1][2]],
        [x[2][0], x[2][1], x[2][2]],
    ]
}

/// Sanitize as-shot white-balance multipliers. Cameras like Sony store only
/// three values, leaving the second green (index 3) as `NaN`; treat it as equal
/// to the first green. Any remaining non-finite value falls back to 1.0 (no-op).
/// This also keeps the metadata JSON-serializable, since JSON has no `NaN`.
fn sanitize_wb(mut wb: [f32; 4]) -> [f32; 4] {
    if !wb[3].is_finite() {
        wb[3] = wb[1];
    }
    for c in &mut wb {
        if !c.is_finite() {
            *c = 1.0;
        }
    }
    wb
}

/// Convert EXIF "YYYY:MM:DD HH:MM:SS" into "YYYY-MM-DDTHH:MM:SS".
fn normalize_datetime(s: &str) -> String {
    if let Some((date, time)) = s.split_once(' ') {
        format!("{}T{}", date.replace(':', "-"), time)
    } else {
        s.to_string()
    }
}

/// Convert [deg, min, sec] rationals + hemisphere ref into signed decimal degrees.
fn dms_to_decimal(dms: [rawler::formats::tiff::Rational; 3], reference: Option<&str>) -> f64 {
    let to_f = |r: rawler::formats::tiff::Rational| r.n as f64 / r.d as f64;
    let decimal = to_f(dms[0]) + to_f(dms[1]) / 60.0 + to_f(dms[2]) / 3600.0;
    match reference {
        Some("S") | Some("W") => -decimal,
        _ => decimal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn recognizes_common_raw_formats_case_insensitively() {
        // M3 target formats plus the original ARW, in mixed case.
        for ext in [
            "arw", "ARW", "Cr3", "nef", "RAF", "dng", "cr2", "orf", "rw2",
        ] {
            let p = PathBuf::from(format!("/photos/IMG_0001.{ext}"));
            assert!(is_supported(&p), "expected {ext} to be supported");
        }
    }

    #[test]
    fn rejects_non_raw_and_extensionless() {
        for p in [
            "/photos/pic.jpg",
            "/photos/pic.png",
            "/photos/pic.txt",
            "/photos/README",
        ] {
            assert!(
                !is_supported(&PathBuf::from(p)),
                "expected {p} to be rejected"
            );
        }
    }

    #[test]
    fn decoder_panics_become_decode_errors() {
        // The panic boundary is what keeps one corrupt file from aborting a
        // whole (parallel) import batch — see import hardening (B6).
        let path = PathBuf::from("/photos/corrupt.arw");
        let r: Result<()> = catch_decoder_panic(&path, || panic!("index out of bounds: 42"));
        let msg = r.unwrap_err().to_string();
        assert!(msg.contains("corrupt.arw"), "path missing in: {msg}");
        assert!(
            msg.contains("index out of bounds"),
            "cause missing in: {msg}"
        );
        // Non-&str/String payloads still map to an error.
        let r: Result<()> = catch_decoder_panic(&path, || std::panic::panic_any(vec![1u8]));
        assert!(r.unwrap_err().to_string().contains("unknown panic"));
    }

    #[test]
    fn allowlist_matches_decoder_backend() {
        // The catalog's notion of "importable" must track exactly what the
        // decoder can actually open, so cataloging never promises more than
        // decode can deliver (and never less).
        let ours = supported_extensions();
        let backend: HashSet<String> = rawler::decoders::supported_extensions()
            .iter()
            .map(|e| e.to_ascii_lowercase())
            .collect();
        assert_eq!(ours, &backend);
    }
}
