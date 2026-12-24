//! Synthetic standalone XMPs. No installed profile or third-party data needed.
use flate2::{write::ZlibEncoder, Compression};
use rawler::rawsource::RawSource;
use rpe_core::dcp::{CreativeLook, Encoding};
use rpe_core::Renderer;
use std::io::Write;

fn table() -> Vec<u8> {
    let mut data = Vec::new();
    for word in [0u32, 1, 2, 2, 2] {
        data.extend(word.to_le_bytes());
    }
    for i in 0..8 {
        for v in [
            i as f32 - 2.,
            1. - 0.05 * i as f32,
            if i % 2 == 0 { 1. } else { 0.8 },
        ] {
            data.extend(v.to_le_bytes());
        }
    }
    data.extend(1u32.to_le_bytes());
    data
}

fn pack(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(
        (data.len() as u32).to_le_bytes().to_vec(),
        Compression::default(),
    );
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn encode(data: &[u8]) -> String {
    let alphabet =
        b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?`'|()[]{}@%$#";
    let mut result = String::new();
    for group in data.chunks(4) {
        let mut bytes = [0; 4];
        bytes[..group.len()].copy_from_slice(group);
        let mut word = u32::from_le_bytes(bytes);
        for _ in 0..=group.len() {
            result.push(alphabet[(word % 85) as usize] as char);
            word /= 85;
        }
    }
    result
}

fn id(data: &[u8]) -> String {
    format!("{:X}", RawSource::new_from_slice(data).digest())
}

const LABEL: &str =
    r#"<c:Name><r:Alt><r:li xml:lang="x-default">Test &amp; Look</r:li></r:Alt></c:Name>"#;
const POINT: &str = "<r:li>112, 99</r:li>";

fn xml(data: &[u8], payload: &str) -> String {
    let key = id(data);
    format!(
        r#"<m:xmpmeta xmlns:m="adobe:ns:meta/" m:xmptk="test">
  <r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
   <r:Description r:about="" xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/"
   c:PresetType="Look" c:UUID="ABCDEF0123456789ABCDEF0123456789"
   c:SupportsAmount="False" c:SupportsColor="True" c:SupportsMonochrome="False"
   c:SupportsHighDynamicRange="True" c:SupportsNormalDynamicRange="True"
   c:SupportsSceneReferred="True" c:SupportsOutputReferred="False"
   c:CameraModelRestriction="" c:ConvertToGrayscale="False"
   c:HasSettings="True" c:CameraProfile="Synthetic base" c:LookTable="{key}" c:Table_{key}="{payload}">
    {LABEL}
    <c:Group><r:Alt><r:li xml:lang="x-default">Tests</r:li></r:Alt></c:Group>
    <c:ToneCurvePV2012><r:Seq>
      <r:li>0, 0</r:li>{POINT}<r:li>255, 255</r:li>
    </r:Seq></c:ToneCurvePV2012>
    <c:ToneCurvePV2012Red><r:Seq>
      <r:li>0, 0</r:li><r:li>255, 255</r:li>
    </r:Seq></c:ToneCurvePV2012Red>
   </r:Description>
  </r:RDF>
 </m:xmpmeta>"#
    )
}

fn fixture(data: &[u8]) -> String {
    xml(data, &encode(&pack(data)))
}

fn reject(s: &str) {
    assert!(
        CreativeLook::parse(s.as_bytes()).is_err(),
        "accepted invalid look"
    );
}

#[test]
fn separates_camera_hint_from_normalized_curve_and_ordered_cells() {
    let s = fixture(&table());
    let look = CreativeLook::parse(s.as_bytes()).unwrap();
    assert_eq!(look.name, "Test & Look");
    assert_eq!(look.base_profile, "Synthetic base");
    assert_eq!(look.uuid, "abcdef0123456789abcdef0123456789");
    assert_eq!(
        look.tone_curve,
        [[0., 0.], [112. / 255., 99. / 255.], [1., 1.]]
    );
    assert_eq!(look.table.encoding, Encoding::Srgb);
    assert_eq!(look.table.dimensions, [2, 2, 2]);
    assert_eq!(look.table.cells.len(), 8);
    assert_eq!(look.table.cells[0], [-2., 1., 1.]);
    assert_eq!(look.table.cells[5], [3., 0.75, 0.8]);
    let mut linear = table();
    linear[116] = 0;
    assert_eq!(
        CreativeLook::parse(fixture(&linear).as_bytes())
            .unwrap()
            .table
            .encoding,
        Encoding::Linear
    );
}

#[test]
fn bounds_input_and_disables_indirection() {
    assert!(CreativeLook::parse(&[0xff]).is_err());
    assert!(CreativeLook::parse(&vec![0; CreativeLook::MAX_BYTES + 1]).is_err());
    for attack in ["<".repeat(4097), "=".repeat(65537), "a ".repeat(16385)] {
        reject(&attack);
    }
    let s = fixture(&table());
    reject(&format!("<!DOCTYPE m:xmpmeta>{s}"));
    reject(&format!(
        r#"<!DOCTYPE m:xmpmeta [<!ENTITY x SYSTEM "file:///ignored">]>{s}"#
    ));
    reject(&format!("{s}{s}"));
    reject(&s.replace(LABEL, &"<c:Name/>".repeat(3000)));
    reject(&s.replace(LABEL, &"<c:Name/> ".repeat(2500)));
}

#[test]
fn rejects_presets_unknown_adjustments_restrictions_and_ambiguity() {
    let s = fixture(&table());
    for (old, new) in [
        ("PresetType=\"Look\"", "PresetType=\"Normal\""),
        ("SupportsAmount=\"False\"", "SupportsAmount=\"True\""),
        ("SupportsColor=\"True\"", "SupportsColor=\"False\""),
        (
            "SupportsNormalDynamicRange=\"True\"",
            "SupportsNormalDynamicRange=\"False\"",
        ),
        (
            "SupportsSceneReferred=\"True\"",
            "SupportsSceneReferred=\"False\"",
        ),
        (
            "ConvertToGrayscale=\"False\"",
            "ConvertToGrayscale=\"True\"",
        ),
        (
            "CameraModelRestriction=\"\"",
            "CameraModelRestriction=\"Other\"",
        ),
        ("Synthetic base", " "),
        ("ABCDEF0123456789", "bad"),
        ("c:CameraProfile=", "c:Exposure2012=\"1\" c:CameraProfile="),
        ("c:CameraProfile=", "CameraProfile="),
        ("c:LookTable=", "c:Other="),
        ("c:SupportsAmount=\"False\"", ""),
        ("r:about=\"\"", "r:about=\"https://example.invalid/\""),
        ("<r:RDF ", "<r:RDF fake=\"a\" "),
        ("<m:xmpmeta ", "<m:xmpmeta ignore=\"yes\" "),
        (
            "</r:Description>",
            "<c:Sharpness>80</c:Sharpness></r:Description>",
        ),
        ("</r:RDF>", "<r:Description/></r:RDF>"),
        ("<c:Name>", "<c:Name fake=\"1\">"),
        ("Test &amp; Look", "<r:li>Nested</r:li>"),
        ("x-default", "fr"),
        (
            "</r:Alt>",
            "<r:li xml:lang=\"X-DEFAULT\">Other</r:li></r:Alt>",
        ),
        ("</r:Seq>", "text</r:Seq>"),
        ("<r:Seq>", "<r:Alt>"),
        (LABEL, ""),
    ] {
        let changed = s.replace(old, new);
        assert_ne!(s, changed);
        reject(&changed);
    }
    reject(&s.replace(LABEL, &LABEL.repeat(2)));
}

#[test]
fn rejects_missing_duplicate_or_invalid_curve_points() {
    let s = fixture(&table());
    for point in [
        "<r:li>128 64</r:li>",
        "<r:li>0, 48</r:li>",
        "<r:li>112, 256</r:li>",
        "<r:li>112, NaN</r:li>",
        "<r:li>112, 30, 50</r:li>",
        "<r:li fake=\"x\">112, 99</r:li>",
    ] {
        reject(&s.replace(POINT, point));
    }
    reject(&s.replace("0, 0", "1, 0"));
    reject(&s.replace("255, 255", "255, 254"));
    reject(&s.replace("ToneCurvePV2012Red", "ToneCurvePV2012"));
    reject(
        &s.replace("ToneCurvePV2012>", "ToneCurvePV2012Blue>")
            .replace(POINT, ""),
    );
    reject(&s.replace("</r:Seq>", &format!("{POINT}</r:Seq>")));
    let end = "<r:li>255, 255</r:li>";
    let insert = s.rfind(end).unwrap();
    let mut channel = s.clone();
    channel.insert_str(insert, POINT);
    reject(&channel);
}

#[test]
fn requires_one_matching_inline_payload_and_checks_fingerprint() {
    let data = table();
    let s = fixture(&data);
    let key = id(&data);
    let field = format!("c:Table_{key}=\"{}\"", encode(&pack(&data)));
    reject(&s.replace(&field, ""));
    reject(&s.replace(&field, r#"c:TableFile="file:///ignored""#));
    assert!(CreativeLook::parse(s.replace(&key, &key.to_lowercase()).as_bytes()).is_ok());
    reject(&s.replace(&field, &format!("{field} c:Table_other=\"a\"")));
    reject(&s.replace(
        &field,
        &format!("{field} c:Table_{}=\"a\"", key.to_ascii_lowercase()),
    ));
    reject(&s.replace(&key, "0123456789abcdef0123456789abcdef"));
}

#[test]
fn rejects_bad_digits_tails_and_overflow() {
    for text in ["", "0", "00", "000", "0000", "##", "#####", "~0000"] {
        reject(&xml(&table(), text));
    }
}

#[test]
fn requires_exact_zlib_stream_and_size() {
    let data = table();
    let p = pack(&data);
    for size in [0, 23, 119, 121, 1_000_000_000u32] {
        let mut changed = p.clone();
        changed[..4].copy_from_slice(&size.to_le_bytes());
        reject(&xml(&data, &encode(&changed)));
    }
    for end in [4, 6, p.len() - 4, p.len() - 1] {
        reject(&xml(&data, &encode(&p[..end])));
    }
    let mut extra = p.clone();
    extra.push(0);
    reject(&xml(&data, &encode(&extra)));
    reject(&xml(&data, &encode(&[p.as_slice(), &p[4..]].concat())));
    let mut corrupt = p;
    *corrupt.last_mut().unwrap() ^= 1;
    reject(&xml(&data, &encode(&corrupt)));
}

#[test]
fn rejects_bad_binary_even_with_matching_fingerprint() {
    for (offset, word) in [
        (0, 1u32),
        (4, 2),
        (8, 0),
        (8, u32::MAX),
        (12, 1),
        (16, 0),
        (16, 3),
        (20, 181f32.to_bits()),
        (20, f32::NAN.to_bits()),
        (24, (-1f32).to_bits()),
        (28, 0),
        (32, f32::INFINITY.to_bits()),
        (40, (-0.01f32).to_bits()),
        (116, 2),
    ] {
        let mut data = table();
        data[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        reject(&fixture(&data));
    }
    reject(&fixture(&table()[..119]));
    reject(&fixture(&[table(), vec![0; 4]].concat()));
}

#[test]
fn look_id_round_trips_and_creative_look_renders_consistently_across_scales_and_crops() {
    use rpe_core::dcp::{
        Calibration, CameraInput, CameraProfile, CameraWhite, LookId, ProfileId, ResolvedLook,
        ResolvedProfile,
    };
    use rpe_core::{
        CpuRenderer, DecodedRaw, DevelopSettings, ImageMetadata, ProcessVersion, Profile,
        RenderParams,
    };
    use std::sync::Arc;

    let lid = LookId::from_sha256([0xab; 32]);
    let s = lid.to_string();
    assert_eq!(s.len(), 64);
    assert_eq!(s.parse::<LookId>().unwrap(), lid);
    assert!(s.to_ascii_uppercase().parse::<LookId>().is_err());

    let look = CreativeLook::parse(fixture(&table()).as_bytes()).unwrap();
    let resolved_look = Arc::new(ResolvedLook::new(lid, look));
    let mut raw = DecodedRaw {
        width: 64,
        height: 48,
        samples: vec![0; 64 * 48],
        metadata: ImageMetadata {
            make: "Test".into(),
            model: "Camera".into(),
            lens: None,
            iso: Some(100),
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: rpe_core::Orientation::Normal,
            width: 64,
            height: 48,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 12,
            white_level: 4095,
            black_levels: vec![0.; 4],
            wb_coeffs: [1., 1., 1., 1.],
            color_matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        },
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    };
    for y in 0..48 {
        for x in 0..64 {
            let v = match (y % 2, x % 2) {
                (0, 0) => 2200 + (x * 15) as u16,
                (1, 1) => 700 + (y * 20) as u16,
                _ => 1400 + ((x + y) * 10) as u16,
            };
            raw.samples[y * 64 + x] = v.min(4095);
        }
    }
    let profile = CameraProfile {
        unique_camera_model: "Test Camera".into(),
        name: "Test Base".into(),
        copyright: None,
        calibration_signature: None,
        embed_policy: None,
        primary: Calibration {
            illuminant: 21,
            color_matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            forward_matrix: None,
            hue_sat_map: None,
        },
        secondary: None,
        baseline_exposure_offset: None,
        look_table: None,
        tone_curve: None,
    };
    let pid = ProfileId::from_sha256([0x11; 32]);
    let input = CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1., 1., 1.]));
    let resolved_dcp = Arc::new(ResolvedProfile::new(pid, profile, input, &raw).unwrap());

    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.sharpen.amount = 0.;
    edit.color_nr = 0.;
    edit.set_profile(Profile::Dcp(pid));
    edit.dcp_camera_tone = true;

    let cpu_base = CpuRenderer {
        dcp: Some(Arc::clone(&resolved_dcp)),
        ..Default::default()
    };
    let base_img = cpu_base
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;

    edit.creative_look = Some(lid);
    // Missing creative look fails closed.
    assert!(cpu_base.render(&raw, &edit, &RenderParams::full()).is_err());

    let cpu_look = CpuRenderer {
        dcp: Some(resolved_dcp),
        creative_look: Some(resolved_look),
        ..Default::default()
    };
    let full = cpu_look
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;
    assert_ne!(full.rgba, base_img.rgba);

    // Cropped region matches full-frame export bit-for-bit.
    let crop = cpu_look
        .render(&raw, &edit, &RenderParams::for_region(12, 8, 32, 24))
        .unwrap()
        .image;
    for (row, px) in crop.rgba.chunks_exact(32 * 4).enumerate() {
        let off = ((8 + row) * 64 + 12) * 4;
        assert_eq!(px, &full.rgba[off..off + 32 * 4]);
    }
    // Fit downsample succeeds without error.
    let fit = cpu_look
        .render(
            &raw,
            &edit,
            &RenderParams {
                downsample: 2,
                region: None,
            },
        )
        .unwrap()
        .image;
    assert_eq!((fit.width, fit.height), (32, 24));

    // Masks, custom white balance, and user sliders preserve the creative look
    // and match bit-for-bit between full export and 1:1 region renders.
    let mut masked = edit.clone();
    masked.white_balance = rpe_core::WhiteBalance::Custom {
        temperature: 5200.,
        tint: 8.,
    };
    masked.vibrance = 20.;
    let mut mask = rpe_core::Mask::from_geometry(rpe_core::MaskGeometry::Rect {
        min: [0.5, 0.],
        max: [1., 1.],
        feather: 0.,
    });
    mask.adjustments.exposure = 0.5;
    masked.masks.push(mask);
    let masked_full = cpu_look
        .render(&raw, &masked, &RenderParams::full())
        .unwrap()
        .image;
    let masked_crop = cpu_look
        .render(&raw, &masked, &RenderParams::for_region(12, 8, 32, 24))
        .unwrap()
        .image;
    for (row, px) in masked_crop.rgba.chunks_exact(32 * 4).enumerate() {
        let off = ((8 + row) * 64 + 12) * 4;
        assert_eq!(px, &masked_full.rgba[off..off + 32 * 4]);
    }
    assert_ne!(masked_full.rgba, full.rgba);

    // Switching away from DCP clears creative_look.
    edit.set_profile(Profile::Camera);
    assert!(edit.creative_look.is_none());
    // V1 rejects a creative_look even if forced into settings.
    let mut v1 = DevelopSettings {
        process_version: ProcessVersion::V1,
        creative_look: Some(lid),
        ..Default::default()
    };
    assert!(cpu_look.render(&raw, &v1, &RenderParams::full()).is_err());
    v1.creative_look = None;
}
