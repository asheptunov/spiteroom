//! RAW loading. Wraps `rawler` and translates its types into our own domain
//! model ([`ImageMetadata`], [`DecodedRaw`]) so nothing above this module
//! depends on the decoder library.

use std::path::Path;

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;
use rawler::{RawImage, RawImageData};

use crate::error::{CoreError, Result};
use crate::metadata::{GpsCoord, ImageMetadata, Orientation};

/// File extensions we currently recognize as decodable RAWs. More formats will
/// be added here (and validated) as support grows.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["arw"];

/// Whether a path has an extension we attempt to decode.
pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SUPPORTED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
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
}

/// Read only metadata (incl. sensor specs) without decompressing pixel data.
/// Uses rawler's "dummy" decode path, so this stays cheap for bulk import.
pub fn probe(path: &Path) -> Result<ImageMetadata> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    let params = RawDecodeParams::default();
    let md = decoder
        .raw_metadata(&src, &params)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    // dummy=true: fills dimensions/cfa/levels/wb but skips pixel decompression.
    let raw = decoder
        .raw_image(&src, &params, true)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    Ok(map_metadata(&md, &raw))
}

/// Fully decode a RAW, including sensor samples for the render pipeline.
pub fn decode(path: &Path) -> Result<DecodedRaw> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    let params = RawDecodeParams::default();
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
    })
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
    let active_area = raw
        .active_area
        .map(|r| [r.p.x as u32, r.p.y as u32, r.d.w as u32, r.d.h as u32]);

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
        bits_per_sample: raw.bps as u8,
        white_level,
        black_levels,
        wb_coeffs,
        color_matrix,
        active_area,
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
