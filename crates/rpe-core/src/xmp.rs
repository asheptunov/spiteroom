//! XMP sidecar read/write for Lightroom interop (issue #14).
//!
//! Lightroom (and other raw editors) store per-photo ratings and develop
//! settings in a sidecar `<name>.xmp` file next to the raw. This module maps
//! between that on-disk XMP/RDF and our in-memory [`DevelopSettings`], plus a
//! star rating and color label, so edits round-trip in and out of a Lightroom
//! workflow.
//!
//! ## Scope (v1)
//!
//! Mapped: star rating (`xmp:Rating`), color label (`xmp:Label`), white balance
//! (`crs:WhiteBalance` + `crs:Temperature`/`crs:Tint`), the 2012-process tone
//! and color sliders (`crs:Exposure2012`, `crs:Contrast2012`,
//! `crs:Highlights2012`, `crs:Shadows2012`, `crs:Whites2012`, `crs:Blacks2012`,
//! `crs:Vibrance`, `crs:Saturation`), `crs:Dehaze`, the Detail-panel sharpening
//! (`crs:Sharpness`, `crs:SharpenRadius`, `crs:SharpenDetail`,
//! `crs:SharpenEdgeMasking`), global Color Grading (`crs:SplitToning*` and
//! `crs:ColorGrade*`), the crop rectangle (`crs:HasCrop` +
//! `crs:CropTop`/`Left`/`Bottom`/`Right`/`CropAngle`), and orientation
//! (`tiff:Orientation`).
//!
//! Not yet mapped: the base-look [`Profile`](crate::develop::Profile) (Camera /
//! Monochrome / Linear has no clean single-tag Lightroom equivalent), local
//! adjustments, and tone curves. These are left at their defaults on read and
//! omitted on write.
//!
//! ## Robustness
//!
//! Sidecars are user-supplied, so parsing uses [`roxmltree`] (a bounded,
//! read-only DOM parser) and is tolerant: unknown tags are ignored, and both
//! the attribute form (`crs:Exposure2012="+1.50"`) and the element form
//! (`<crs:Exposure2012>+1.50</crs:Exposure2012>`) that Lightroom emits are
//! accepted.

use std::path::{Path, PathBuf};

use crate::develop::{Crop, DevelopSettings, Sharpen, WhiteBalance};
use crate::metadata::Orientation;

/// XMP namespace URIs we read and write.
const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
const NS_CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const NS_TIFF: &str = "http://ns.adobe.com/tiff/1.0/";

/// Errors from reading or writing an XMP sidecar.
#[derive(Debug, thiserror::Error)]
pub enum XmpError {
    #[error("xmp i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("xmp parse error: {0}")]
    Parse(String),
}

impl From<roxmltree::Error> for XmpError {
    fn from(e: roxmltree::Error) -> Self {
        XmpError::Parse(e.to_string())
    }
}

/// Metadata carried in an XMP sidecar: a star rating, a color label, and the
/// develop settings.
///
/// Rating and label are format-neutral scalars (a `u8` and a `String`) so that
/// callers map their own catalog types — e.g. `rpe-catalog`'s `CullState` — on
/// and off this struct without `rpe-core` depending on the catalog.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct XmpSidecar {
    /// Star rating, 0..=5 (`xmp:Rating`). `None` when the sidecar has no rating.
    pub rating: Option<u8>,
    /// Color label (`xmp:Label`), e.g. `"Red"`. `None` when absent.
    pub label: Option<String>,
    /// Develop settings mapped to/from the Lightroom `crs:` namespace. Fields
    /// with no sidecar value keep their [`DevelopSettings::default`].
    pub develop: DevelopSettings,
}

/// The conventional sidecar path for an image: the same directory and stem with
/// a `.xmp` extension (Lightroom's default, e.g. `IMG_0001.CR2` →
/// `IMG_0001.xmp`).
pub fn sidecar_path(image_path: &Path) -> PathBuf {
    image_path.with_extension("xmp")
}

impl XmpSidecar {
    /// Read and parse a sidecar file.
    pub fn read(path: &Path) -> Result<Self, XmpError> {
        let text = std::fs::read_to_string(path)?;
        Self::from_xmp(&text)
    }

    /// Serialize and write this sidecar to `path`, replacing any existing file.
    pub fn write(&self, path: &Path) -> Result<(), XmpError> {
        std::fs::write(path, self.to_xmp())?;
        Ok(())
    }

    /// Parse an XMP document into a sidecar. Unknown properties are ignored;
    /// recognized ones are read from either an attribute or a child element on
    /// any `rdf:Description` node.
    pub fn from_xmp(text: &str) -> Result<Self, XmpError> {
        let doc = roxmltree::Document::parse(text)?;
        let props = collect_props(&doc);

        let mut out = XmpSidecar {
            develop: DevelopSettings::default(),
            ..Default::default()
        };

        out.rating = props.get(NS_XMP, "Rating").and_then(parse_u8_rating);
        out.label = props
            .get(NS_XMP, "Label")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let d = &mut out.develop;

        // White balance: only Custom carries temp/tint. Any value other than an
        // explicit "As Shot" (or a missing WhiteBalance with a temperature) is
        // treated as Custom.
        let wb_mode = props.get(NS_CRS, "WhiteBalance").map(str::trim);
        let temp = props.get(NS_CRS, "Temperature").and_then(parse_f32);
        let tint = props.get(NS_CRS, "Tint").and_then(parse_f32);
        let is_as_shot = matches!(wb_mode, Some(m) if m.eq_ignore_ascii_case("As Shot"));
        if !is_as_shot && (temp.is_some() || tint.is_some()) {
            let (seed_t, seed_i) = WhiteBalance::AsShot.custom_components();
            d.white_balance = WhiteBalance::Custom {
                temperature: temp.unwrap_or(seed_t),
                tint: tint.unwrap_or(seed_i),
            };
        }

        if let Some(v) = props.get(NS_CRS, "Exposure2012").and_then(parse_f32) {
            d.exposure = v;
        }
        if let Some(v) = props.get(NS_CRS, "Contrast2012").and_then(parse_f32) {
            d.contrast = v;
        }
        if let Some(v) = props.get(NS_CRS, "Highlights2012").and_then(parse_f32) {
            d.highlights = v;
        }
        if let Some(v) = props.get(NS_CRS, "Shadows2012").and_then(parse_f32) {
            d.shadows = v;
        }
        if let Some(v) = props.get(NS_CRS, "Whites2012").and_then(parse_f32) {
            d.whites = v;
        }
        if let Some(v) = props.get(NS_CRS, "Blacks2012").and_then(parse_f32) {
            d.blacks = v;
        }
        if let Some(v) = props.get(NS_CRS, "Vibrance").and_then(parse_f32) {
            d.vibrance = v;
        }
        if let Some(v) = props.get(NS_CRS, "Saturation").and_then(parse_f32) {
            d.saturation = v;
        }
        if let Some(v) = props.get(NS_CRS, "Dehaze").and_then(parse_f32) {
            d.dehaze = v;
        }
        macro_rules! grade_prop {
            ($tag:literal, $target:expr) => {
                if let Some(value) = props.get(NS_CRS, $tag).and_then(parse_f32) {
                    $target = value;
                }
            };
        }
        grade_prop!("SplitToningShadowHue", d.color_grade.shadows.hue);
        grade_prop!("SplitToningShadowSaturation", d.color_grade.shadows.sat);
        grade_prop!("SplitToningHighlightHue", d.color_grade.highlights.hue);
        grade_prop!(
            "SplitToningHighlightSaturation",
            d.color_grade.highlights.sat
        );
        grade_prop!("SplitToningBalance", d.color_grade.balance);
        grade_prop!("ColorGradeMidtoneHue", d.color_grade.midtones.hue);
        grade_prop!("ColorGradeMidtoneSat", d.color_grade.midtones.sat);
        grade_prop!("ColorGradeShadowLum", d.color_grade.shadows.luma);
        grade_prop!("ColorGradeMidtoneLum", d.color_grade.midtones.luma);
        grade_prop!("ColorGradeHighlightLum", d.color_grade.highlights.luma);
        grade_prop!("ColorGradeGlobalHue", d.color_grade.global.hue);
        grade_prop!("ColorGradeGlobalSat", d.color_grade.global.sat);
        grade_prop!("ColorGradeGlobalLum", d.color_grade.global.luma);
        grade_prop!("ColorGradeBlending", d.color_grade.blending);

        // Sharpening: only override fields the sidecar actually carries so a
        // partial sidecar keeps the capture-sharpening defaults elsewhere.
        let mut sharpen = Sharpen::default();
        let mut saw_sharpen = false;
        if let Some(v) = props.get(NS_CRS, "Sharpness").and_then(parse_f32) {
            sharpen.amount = v;
            saw_sharpen = true;
        }
        if let Some(v) = props.get(NS_CRS, "SharpenRadius").and_then(parse_f32) {
            sharpen.radius = v;
            saw_sharpen = true;
        }
        if let Some(v) = props.get(NS_CRS, "SharpenDetail").and_then(parse_f32) {
            sharpen.detail = v;
            saw_sharpen = true;
        }
        if let Some(v) = props.get(NS_CRS, "SharpenEdgeMasking").and_then(parse_f32) {
            sharpen.masking = v;
            saw_sharpen = true;
        }
        if saw_sharpen {
            d.sharpen = sharpen;
        }

        // Crop: only when HasCrop is true.
        let has_crop = props
            .get(NS_CRS, "HasCrop")
            .map(parse_bool)
            .unwrap_or(false);
        if has_crop {
            let left = props
                .get(NS_CRS, "CropLeft")
                .and_then(parse_f32)
                .unwrap_or(0.0);
            let top = props
                .get(NS_CRS, "CropTop")
                .and_then(parse_f32)
                .unwrap_or(0.0);
            let right = props
                .get(NS_CRS, "CropRight")
                .and_then(parse_f32)
                .unwrap_or(1.0);
            let bottom = props
                .get(NS_CRS, "CropBottom")
                .and_then(parse_f32)
                .unwrap_or(1.0);
            let angle = props
                .get(NS_CRS, "CropAngle")
                .and_then(parse_f32)
                .unwrap_or(0.0);
            d.crop = Some(Crop {
                x: left,
                y: top,
                width: (right - left).max(0.0),
                height: (bottom - top).max(0.0),
                angle,
            });
        }

        // Orientation override.
        if let Some(v) = props.get(NS_TIFF, "Orientation").and_then(parse_u16) {
            d.orientation = Some(Orientation::from_exif(v));
        }

        Ok(out)
    }

    /// Serialize this sidecar to a Lightroom-compatible XMP document. Recognized
    /// properties are written as attributes on a single `rdf:Description`.
    pub fn to_xmp(&self) -> String {
        let mut attrs: Vec<String> = Vec::new();

        if let Some(r) = self.rating {
            attrs.push(format!("   xmp:Rating=\"{r}\""));
        }
        if let Some(ref label) = self.label {
            attrs.push(format!("   xmp:Label=\"{}\"", xml_escape(label)));
        }

        let d = &self.develop;
        match d.white_balance {
            WhiteBalance::AsShot => {
                attrs.push("   crs:WhiteBalance=\"As Shot\"".to_string());
            }
            WhiteBalance::Custom { temperature, tint } => {
                attrs.push("   crs:WhiteBalance=\"Custom\"".to_string());
                attrs.push(format!("   crs:Temperature=\"{}\"", fmt_int(temperature)));
                attrs.push(format!("   crs:Tint=\"{}\"", fmt_signed_int(tint)));
            }
        }

        attrs.push(format!(
            "   crs:Exposure2012=\"{}\"",
            fmt_signed_f2(d.exposure)
        ));
        attrs.push(format!(
            "   crs:Contrast2012=\"{}\"",
            fmt_signed_int(d.contrast)
        ));
        attrs.push(format!(
            "   crs:Highlights2012=\"{}\"",
            fmt_signed_int(d.highlights)
        ));
        attrs.push(format!(
            "   crs:Shadows2012=\"{}\"",
            fmt_signed_int(d.shadows)
        ));
        attrs.push(format!(
            "   crs:Whites2012=\"{}\"",
            fmt_signed_int(d.whites)
        ));
        attrs.push(format!(
            "   crs:Blacks2012=\"{}\"",
            fmt_signed_int(d.blacks)
        ));
        attrs.push(format!(
            "   crs:Vibrance=\"{}\"",
            fmt_signed_int(d.vibrance)
        ));
        attrs.push(format!(
            "   crs:Saturation=\"{}\"",
            fmt_signed_int(d.saturation)
        ));
        attrs.push(format!("   crs:Dehaze=\"{}\"", fmt_signed_int(d.dehaze)));

        if !d.color_grade.is_identity() {
            let grade = &d.color_grade;
            attrs.extend([
                format!(
                    "   crs:SplitToningShadowHue=\"{}\"",
                    fmt_int(grade.shadows.hue)
                ),
                format!(
                    "   crs:SplitToningShadowSaturation=\"{}\"",
                    fmt_int(grade.shadows.sat)
                ),
                format!(
                    "   crs:SplitToningHighlightHue=\"{}\"",
                    fmt_int(grade.highlights.hue)
                ),
                format!(
                    "   crs:SplitToningHighlightSaturation=\"{}\"",
                    fmt_int(grade.highlights.sat)
                ),
                format!(
                    "   crs:SplitToningBalance=\"{}\"",
                    fmt_signed_int(grade.balance)
                ),
                format!(
                    "   crs:ColorGradeMidtoneHue=\"{}\"",
                    fmt_int(grade.midtones.hue)
                ),
                format!(
                    "   crs:ColorGradeMidtoneSat=\"{}\"",
                    fmt_int(grade.midtones.sat)
                ),
                format!(
                    "   crs:ColorGradeShadowLum=\"{}\"",
                    fmt_signed_int(grade.shadows.luma)
                ),
                format!(
                    "   crs:ColorGradeMidtoneLum=\"{}\"",
                    fmt_signed_int(grade.midtones.luma)
                ),
                format!(
                    "   crs:ColorGradeHighlightLum=\"{}\"",
                    fmt_signed_int(grade.highlights.luma)
                ),
                format!(
                    "   crs:ColorGradeGlobalHue=\"{}\"",
                    fmt_int(grade.global.hue)
                ),
                format!(
                    "   crs:ColorGradeGlobalSat=\"{}\"",
                    fmt_int(grade.global.sat)
                ),
                format!(
                    "   crs:ColorGradeGlobalLum=\"{}\"",
                    fmt_signed_int(grade.global.luma)
                ),
                format!("   crs:ColorGradeBlending=\"{}\"", fmt_int(grade.blending)),
            ]);
        }

        attrs.push(format!(
            "   crs:Sharpness=\"{}\"",
            fmt_int(d.sharpen.amount)
        ));
        attrs.push(format!(
            "   crs:SharpenRadius=\"{}\"",
            fmt_f1(d.sharpen.radius)
        ));
        attrs.push(format!(
            "   crs:SharpenDetail=\"{}\"",
            fmt_int(d.sharpen.detail)
        ));
        attrs.push(format!(
            "   crs:SharpenEdgeMasking=\"{}\"",
            fmt_int(d.sharpen.masking)
        ));

        match d.crop {
            Some(c) => {
                attrs.push("   crs:HasCrop=\"True\"".to_string());
                attrs.push(format!("   crs:CropTop=\"{}\"", fmt_f6(c.y)));
                attrs.push(format!("   crs:CropLeft=\"{}\"", fmt_f6(c.x)));
                attrs.push(format!("   crs:CropBottom=\"{}\"", fmt_f6(c.y + c.height)));
                attrs.push(format!("   crs:CropRight=\"{}\"", fmt_f6(c.x + c.width)));
                attrs.push(format!("   crs:CropAngle=\"{}\"", fmt_signed_f2(c.angle)));
            }
            None => attrs.push("   crs:HasCrop=\"False\"".to_string()),
        }

        if let Some(o) = d.orientation {
            attrs.push(format!("   tiff:Orientation=\"{}\"", o.to_exif()));
        }

        let attrs = attrs.join("\n");
        format!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\n\
  <rdf:Description rdf:about=\"\"\n\
   xmlns:xmp=\"{NS_XMP}\"\n\
   xmlns:crs=\"{NS_CRS}\"\n\
   xmlns:tiff=\"{NS_TIFF}\"\n\
{attrs}>\n\
  </rdf:Description>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n"
        )
    }
}

/// A namespace-aware bag of `(namespace URI, local name) -> value` gathered from
/// every `rdf:Description` in the document, reading both attributes and simple
/// child elements.
struct Props {
    map: std::collections::HashMap<(String, String), String>,
}

impl Props {
    fn get(&self, ns: &str, local: &str) -> Option<&str> {
        self.map
            .get(&(ns.to_string(), local.to_string()))
            .map(String::as_str)
    }
}

fn collect_props(doc: &roxmltree::Document) -> Props {
    let mut map = std::collections::HashMap::new();
    for desc in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Description")
    {
        // Attribute form: crs:Exposure2012="+1.50".
        for attr in desc.attributes() {
            if let Some(ns) = attr.namespace() {
                map.insert(
                    (ns.to_string(), attr.name().to_string()),
                    attr.value().to_string(),
                );
            }
        }
        // Element form: <crs:Exposure2012>+1.50</crs:Exposure2012>.
        for child in desc.children().filter(roxmltree::Node::is_element) {
            if let Some(ns) = child.tag_name().namespace() {
                if let Some(text) = child.text() {
                    map.insert(
                        (ns.to_string(), child.tag_name().name().to_string()),
                        text.to_string(),
                    );
                }
            }
        }
    }
    Props { map }
}

// --- value parsing (tolerant of Lightroom's "+1.50" / "True" formatting) ---

fn parse_f32(s: &str) -> Option<f32> {
    s.trim().trim_start_matches('+').parse::<f32>().ok()
}

fn parse_u16(s: &str) -> Option<u16> {
    s.trim().parse::<u16>().ok()
}

fn parse_u8_rating(s: &str) -> Option<u8> {
    // Lightroom rejects flag is Rating="-1"; clamp to the 0..=5 star range.
    let v = s.trim().parse::<i32>().ok()?;
    Some(v.clamp(0, 5) as u8)
}

fn parse_bool(s: &str) -> bool {
    matches!(s.trim(), "True" | "true" | "1")
}

// --- value formatting (match Lightroom's conventions) ---

/// Whole number, no sign (e.g. temperature `5500`, sharpness `40`).
fn fmt_int(v: f32) -> String {
    format!("{}", v.round() as i64)
}

/// Whole number with an explicit `+`/`-` sign (Lightroom slider convention).
fn fmt_signed_int(v: f32) -> String {
    let r = v.round() as i64;
    format!("{r:+}")
}

/// Two decimals with an explicit sign (e.g. exposure `+1.50`).
fn fmt_signed_f2(v: f32) -> String {
    format!("{v:+.2}")
}

/// One decimal, unsigned (e.g. sharpen radius `1.0`).
fn fmt_f1(v: f32) -> String {
    format!("{v:.1}")
}

/// Six decimals, unsigned (crop coordinates).
fn fmt_f6(v: f32) -> String {
    format!("{v:.6}")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
#[path = "xmp_tests.rs"]
mod tests;
