//! Narrow, offline reader for a standalone color look with one embedded table.
mod table;

use super::{validate_curve, HsvTable};
use crate::{CoreError, Result};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

const META: &str = "adobe:ns:meta/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

fn invalid(reason: &str) -> CoreError {
    CoreError::Decode(format!("XMP look: {reason}"))
}

/// A fixed-strength creative look for scene-referred SDR color processing.
/// This XMP contains no camera matrix. Its suggested base name may refer to
/// several distinct DCPs, even on a single camera.
#[derive(Debug, Clone)]
pub struct CreativeLook {
    pub name: String,
    /// Lowercase hexadecimal metadata identifier, not a file identity.
    pub uuid: String,
    /// A descriptive hint only. Never use this to select a DCP or a path.
    pub base_profile: String,
    pub table: HsvTable,
    /// Normalized composite PV2012 knots. This is separate from a DCP curve.
    pub tone_curve: Vec<[f32; 2]>,
}

impl CreativeLook {
    /// Callers reading a file can stop at one byte past this limit.
    pub const MAX_BYTES: usize = 4 * 1024 * 1024;

    /// Read one explicitly selected XMP look, capped even if the file grows.
    pub fn read(path: &Path) -> Result<Self> {
        Self::parse(&Self::read_bytes(path)?)
    }

    /// Read one snapshot for hashing, validation and local registration.
    pub fn read_bytes(path: &Path) -> Result<Vec<u8>> {
        let file = std::fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("expected a regular file"));
        }
        let mut bytes = Vec::new();
        file.take(Self::MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > Self::MAX_BYTES {
            return Err(invalid("look exceeds 4 MiB"));
        }
        Ok(bytes)
    }

    /// Parse a standalone UTF-8 look without resolving files or external entities.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > Self::MAX_BYTES {
            return Err(invalid("look exceeds 4 MiB"));
        }
        let xml = std::str::from_utf8(bytes).map_err(|_| invalid("expected UTF-8"))?;
        // roxmltree reserves capacity from raw '<' and '=' counts before
        // applying nodes_limit. '=' also occurs in the radix-85 payload.
        if xml.matches('<').count() > 4096
            || xml.matches('=').count() > 65536
            || xml.split_ascii_whitespace().count() > 16384
            || xml.contains("<!DOCTYPE")
        {
            return Err(invalid("unsupported or excessive XML markup"));
        }
        let doc = Document::parse_with_options(
            xml,
            ParsingOptions {
                nodes_limit: 4096,
                ..Default::default()
            },
        )
        .map_err(|_| invalid("invalid XML"))?;
        let root = doc.root_element();
        if !root.has_tag_name((META, "xmpmeta"))
            || root
                .attributes()
                .any(|a| a.namespace() != Some(META) || a.name() != "xmptk")
        {
            return Err(invalid("expected standalone XMP"));
        }
        let rdf = child(root, "RDF")?;
        let desc = child(rdf, "Description")?;
        let uuid = hex(desc, "UUID")?;
        let base_profile = label(required(desc, "CameraProfile")?)?;
        let id = hex(desc, "LookTable")?;
        let payload = attributes(desc, id)?;
        let mut seen = HashSet::new();
        let mut name = None;
        let mut tone_curve = None;
        for node in elements(desc)? {
            let key = node.tag_name().name();
            if node.tag_name().namespace() != Some(CRS)
                || !seen.insert(key)
                || node.attributes().len() != 0
            {
                return Err(invalid("duplicate or unsupported look field"));
            }
            match key {
                "Name" => name = Some(label(localized(node)?)?),
                "ShortName" | "SortName" | "Group" | "Description" => {
                    localized(node)?;
                }
                "ToneCurvePV2012" => tone_curve = Some(curve(node)?),
                "ToneCurvePV2012Red" | "ToneCurvePV2012Green" | "ToneCurvePV2012Blue" => {
                    if curve(node)? != [[0., 0.], [1., 1.]] {
                        return Err(invalid("channel curves unsupported"));
                    }
                }
                _ => return Err(invalid("unsupported look adjustment")),
            }
        }
        Ok(Self {
            name: name.ok_or_else(|| invalid("missing look name"))?,
            uuid: uuid.to_ascii_lowercase(),
            base_profile,
            tone_curve: tone_curve.ok_or_else(|| invalid("missing composite curve"))?,
            table: table::parse(payload, id)?,
        })
    }
}

fn required<'a>(node: Node<'a, '_>, key: &str) -> Result<&'a str> {
    node.attribute((CRS, key))
        .ok_or_else(|| invalid("missing required look attribute"))
}

fn hex<'a>(node: Node<'a, '_>, key: &str) -> Result<&'a str> {
    let s = required(node, key)?;
    if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("invalid identifier"));
    }
    Ok(s)
}

fn label(s: &str) -> Result<String> {
    if s.trim().is_empty() || s.len() > 512 || s.chars().any(char::is_control) {
        return Err(invalid("invalid name"));
    }
    Ok(s.trim().to_owned())
}

fn attributes<'a>(node: Node<'a, '_>, id: &str) -> Result<&'a str> {
    let mut table = None;
    for attr in node.attributes() {
        let (key, value) = (attr.name(), attr.value());
        if attr.namespace() == Some(RDF) && key == "about" && value.is_empty() {
            continue;
        }
        if attr.namespace() != Some(CRS) {
            return Err(invalid("unexpected attribute namespace"));
        }
        match key {
            "PresetType"
            | "UUID"
            | "CameraProfile"
            | "LookTable"
            | "SupportsAmount"
            | "SupportsColor"
            | "SupportsNormalDynamicRange"
            | "SupportsSceneReferred" => {}
            "SupportsMonochrome" | "SupportsOutputReferred" | "ConvertToGrayscale"
                if value.eq_ignore_ascii_case("false") => {}
            "HasSettings" if value.eq_ignore_ascii_case("true") => {}
            "CameraModelRestriction" if value.is_empty() => {}
            "SupportsHighDynamicRange"
                if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") => {}
            "Cluster" | "Copyright" | "ContactInfo" | "Version" | "ProcessVersion" => {}
            _ if key
                .strip_prefix("Table_")
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(id))
                && table.is_none() =>
            {
                table = Some(value)
            }
            _ => return Err(invalid("unsupported or ambiguous look attribute")),
        }
    }
    if required(node, "PresetType")? != "Look"
        || !required(node, "SupportsAmount")?.eq_ignore_ascii_case("false")
        || !required(node, "SupportsColor")?.eq_ignore_ascii_case("true")
        || !required(node, "SupportsNormalDynamicRange")?.eq_ignore_ascii_case("true")
        || !required(node, "SupportsSceneReferred")?.eq_ignore_ascii_case("true")
    {
        return Err(invalid(
            "expected fixed-strength scene-referred SDR color look",
        ));
    }
    table.ok_or_else(|| invalid("missing embedded look table"))
}

fn elements<'a, 'b>(node: Node<'a, 'b>) -> Result<impl Iterator<Item = Node<'a, 'b>>> {
    if node
        .children()
        .any(|c| c.is_text() && !c.text().unwrap_or_default().trim().is_empty())
    {
        return Err(invalid("unexpected XML text"));
    }
    Ok(node.children().filter(Node::is_element))
}

fn child<'a, 'b>(node: Node<'a, 'b>, key: &str) -> Result<Node<'a, 'b>> {
    let mut children = elements(node)?;
    let only = children
        .next()
        .filter(|n| n.has_tag_name((RDF, key)))
        .ok_or_else(|| invalid("missing RDF element"))?;
    if children.next().is_some() || (key != "Description" && only.attributes().len() != 0) {
        return Err(invalid("ambiguous RDF element"));
    }
    Ok(only)
}

fn item<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    if !node.has_tag_name((RDF, "li")) || node.children().any(|c| !c.is_text()) {
        return Err(invalid("expected plain RDF item"));
    }
    Ok(node.text().unwrap_or_default())
}

fn localized<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    let mut labels = HashSet::new();
    let mut default = None;
    for entry in elements(child(node, "Alt")?)? {
        let text = item(entry)?;
        let lang = entry
            .attribute((XML, "lang"))
            .ok_or_else(|| invalid("missing label language"))?;
        if entry.attributes().len() != 1 || !labels.insert(lang.to_ascii_lowercase()) {
            return Err(invalid("ambiguous localized label"));
        }
        if lang.eq_ignore_ascii_case("x-default") {
            default = Some(text);
        }
    }
    default.ok_or_else(|| invalid("missing default label"))
}

fn curve(node: Node<'_, '_>) -> Result<Vec<[f32; 2]>> {
    let mut points = Vec::new();
    for entry in elements(child(node, "Seq")?)? {
        let point = item(entry)?;
        if entry.attributes().len() != 0 {
            return Err(invalid("unexpected curve attribute"));
        }
        let (x, y) = point
            .split_once(',')
            .ok_or_else(|| invalid("invalid curve point"))?;
        let unit = |s: &str| {
            s.trim()
                .parse::<u8>()
                .map(|n| n as f32 / 255.)
                .map_err(|_| invalid("invalid curve coordinate"))
        };
        points.push([unit(x)?, unit(y)?]);
    }
    validate_curve(&points)?;
    Ok(points)
}
