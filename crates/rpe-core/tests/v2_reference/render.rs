//! Renders one saved edit the way export or the preview does.

use std::{collections::HashMap, io::Write, sync::Arc};

use flate2::{write::ZlibEncoder, Compression};
use rawler::rawsource::RawSource;
use rpe_core::dcp::ResolvedProfile;
use rpe_core::dcp::{
    CameraInput, CameraProfile, CameraWhite, CreativeLook, LookId, ProfileId, ResolvedLook,
};
use rpe_core::{
    test_support, AiPlate, CpuRenderer, DecodedRaw, DevelopSettings, Profile, RenderParams,
    RenderedImage,
};

use super::cases::{LOOK_ID, PROFILE_ID};
use super::scene;

#[derive(Default)]
pub struct Sources(HashMap<String, DecodedRaw>);

impl Sources {
    fn get(&mut self, name: &str) -> &DecodedRaw {
        self.0
            .entry(name.into())
            .or_insert_with(|| scene::scene(name))
    }

    /// A fingerprint of the input samples, so a changed scene is reported as
    /// such and not as a rendering change.
    pub fn input_hash(&mut self, name: &str) -> String {
        let samples = &self.get(name).samples;
        super::store::hash(samples.iter().flat_map(|v| v.to_le_bytes()))
    }

    pub fn render(&mut self, scene: &str, view: &str, saved: &str) -> RenderedImage {
        let raw = self.get(scene);
        let edit = DevelopSettings::from_json(saved).expect("saved edit loads");
        let mut renderer = CpuRenderer::default();
        if matches!(edit.profile, Profile::Dcp(_)) {
            renderer.dcp = Some(Arc::new(profile(raw)));
        }
        if edit.creative_look.is_some() {
            renderer.creative_look = Some(Arc::new(look()));
        }
        let (kind, args) = view.split_once(':').unwrap_or((view, ""));
        let args: Vec<usize> = args.split(',').filter_map(|v| v.parse().ok()).collect();
        let params = match kind {
            "full" => RenderParams::full(),
            "fit" | "preview" => RenderParams::for_max_dim(raw, args[0]),
            "region" | "preview-region" => {
                RenderParams::for_region(args[0], args[1], args[2], args[3])
            }
            _ => panic!("unknown view {view}"),
        };
        let ai = edit.ai_denoise.requested();
        if kind.starts_with("preview") {
            // The app keeps this head and re-runs only the tail on each edit.
            let mut head = renderer
                .working_image_for_settings(raw, &params, &edit, None)
                .expect("not cancelled");
            if ai {
                let plate = plate(head.width, head.height, params.downsample);
                assert!(renderer.set_ai_plate(&mut head, Some(plate)));
            }
            renderer
                .render_working_checked(&head, raw, &edit, None)
                .expect("renders")
                .expect("not cancelled")
        } else {
            let plate = ai.then(|| {
                assert_eq!(kind, "full", "AI cases use full or preview views");
                plate(raw.width, raw.height, 1)
            });
            renderer
                .render_with_ai_plate(raw, &edit, &params, plate)
                .expect("renders")
                .image
        }
    }
}

/// A synthetic camera profile, characterized for the scene's white balance.
/// No file is read, so only the renderer decides the pixels.
fn profile(raw: &DecodedRaw) -> ResolvedProfile {
    let [r, g, b, _] = raw.metadata.wb_coeffs;
    let white = CameraWhite::Neutral([g / r, 1.0, g / b]);
    let input = CameraInput::new("Test Camera".into(), white);
    let profile = CameraProfile::parse(&test_support::dcp_pair().1).expect("profile");
    let id = ProfileId::from_sha256(PROFILE_ID);
    ResolvedProfile::new(id, profile, input, raw).expect("profile fits")
}

/// The clean scene, averaged to the preview's scale.
fn plate(width: usize, height: usize, downsample: usize) -> AiPlate {
    let ds = downsample.max(1);
    let rgb = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width * ds, i / width * ds);
            let mut sum = [0_u32; 3];
            for j in 0..ds * ds {
                let px = (x + j % ds).min(scene::WIDTH - 1);
                let py = (y + j / ds).min(scene::HEIGHT - 1);
                let p = scene::clean_camera(px, py);
                for c in 0..3 {
                    sum[c] += u32::from(p[c]);
                }
            }
            sum.map(|v| (v / (ds * ds) as u32) as u16)
        })
        .collect();
    AiPlate::new(width, height, rgb).expect("plate size")
}

/// A synthetic creative look with a small hue, saturation and value table.
fn look() -> ResolvedLook {
    let mut table = Vec::new();
    for word in [0_u32, 1, 2, 2, 2] {
        table.extend(word.to_le_bytes());
    }
    for i in 0..8 {
        let value = if i % 2 == 0 { 1.0 } else { 0.8 };
        for v in [i as f32 * 3.0 - 6.0, 1.0 - 0.05 * i as f32, value] {
            table.extend(v.to_le_bytes());
        }
    }
    table.extend(1_u32.to_le_bytes());
    let mut zip = ZlibEncoder::new(
        (table.len() as u32).to_le_bytes().to_vec(),
        Compression::default(),
    );
    zip.write_all(&table).expect("compress");
    let alphabet = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\
        .-:+=^!/*?`'|()[]{}@%$#";
    let mut payload = String::new();
    for group in zip.finish().expect("compress").chunks(4) {
        let mut bytes = [0; 4];
        bytes[..group.len()].copy_from_slice(group);
        let mut word = u32::from_le_bytes(bytes);
        for _ in 0..=group.len() {
            payload.push(alphabet[(word % 85) as usize] as char);
            word /= 85;
        }
    }
    let key = format!("{:X}", RawSource::new_from_slice(&table).digest());
    let xml = format!(
        r#"<m:xmpmeta xmlns:m="adobe:ns:meta/" m:xmptk="test">
  <r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
   <r:Description r:about="" xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/"
   c:PresetType="Look" c:UUID="ABCDEF0123456789ABCDEF0123456789"
   c:SupportsAmount="False" c:SupportsColor="True" c:SupportsMonochrome="False"
   c:SupportsHighDynamicRange="True" c:SupportsNormalDynamicRange="True"
   c:SupportsSceneReferred="True" c:SupportsOutputReferred="False"
   c:CameraModelRestriction="" c:ConvertToGrayscale="False"
   c:HasSettings="True" c:CameraProfile="Synthetic base" c:LookTable="{key}"
   c:Table_{key}="{payload}">
    <c:Name><r:Alt><r:li xml:lang="x-default">Reference look</r:li></r:Alt></c:Name>
    <c:Group><r:Alt><r:li xml:lang="x-default">Tests</r:li></r:Alt></c:Group>
    <c:ToneCurvePV2012><r:Seq>
      <r:li>0, 0</r:li><r:li>112, 99</r:li><r:li>255, 255</r:li>
    </r:Seq></c:ToneCurvePV2012>
   </r:Description>
  </r:RDF>
 </m:xmpmeta>"#
    );
    let look = CreativeLook::parse(xml.as_bytes()).expect("look parses");
    ResolvedLook::new(LookId::from_sha256(LOOK_ID), look)
}
