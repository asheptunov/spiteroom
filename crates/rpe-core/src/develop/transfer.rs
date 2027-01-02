//! Shared Develop recipe selection and paste semantics.
use super::{keep_v2_options, offers_v2_switch, uses_v2_0, DevelopSettings, Profile};
use std::sync::Arc;
#[derive(Clone)]
pub struct Recipe {
    pub source: Arc<DevelopSettings>,
    pub selected: u32,
}
impl Recipe {
    pub fn includes_local_profile(&self) -> bool {
        // Profile is the first toggle in groups! below.
        self.selected & 1 != 0 && matches!(self.source.profile, Profile::Dcp(_))
    }
}
macro_rules! groups {
 ($($label:literal => [$($field:ident),+]),+) => {
 pub const LABELS:&[&str]=&[$($label),+];
 impl Recipe {
 fn apply_fields(&self,to:&mut DevelopSettings){
 let mut bit=1;
 $(if self.selected & bit !=0 {$(to.$field=self.source.$field.clone();)+}bit<<=1;)+
 debug_assert_eq!(bit,1<<LABELS.len());
 }
 pub fn changed(&self)->u32{
 let defaults=crate::develop::reset_defaults(&self.source);
 let mut flags=0;let mut bit=1;
 $(if false $(|| self.source.$field!=defaults.$field)+ {flags|=bit;}bit<<=1;)+
 debug_assert_eq!(bit,1<<LABELS.len());
 flags
 }
 }
 }
}
groups! {"Profile"=>[profile,creative_look,dcp_camera_tone,dcp_highlights,dcp_camera_boundary,dcp_preserve_hue],"White balance"=>[white_balance],"Exposure"=>[exposure],"Contrast"=>[contrast],"Highlights"=>[highlights],"Shadows"=>[shadows],"Whites"=>[whites],"Blacks"=>[blacks],"Vibrance"=>[vibrance,smooth_vibrance],"Saturation"=>[saturation],"Color grading"=>[color_grade],"Dehaze"=>[dehaze,spatial_dehaze,scene_haze,scene_dehaze],"Sharpening"=>[sharpen,float_sharpen],"Manual noise reduction"=>[color_nr,color_detail,color_smoothness,luma_nr,luma_detail,luma_contrast],"AI noise reduction"=>[ai_denoise],"Crop and straighten"=>[crop],"Orientation"=>[orientation],"Masks and local edits"=>[masks],"Adaptive tone"=>[adaptive_tone,adaptive_tone_version],"Recover fine detail"=>[edge_demosaic]}
impl Recipe {
    pub fn apply(&self, to: &mut DevelopSettings) {
        // A paste never upgrades a process or plants hidden tuning in V1.
        let before = to.clone();
        self.apply_fields(to);
        let edge = std::mem::replace(&mut to.edge_demosaic, before.edge_demosaic);
        if to.process_version != self.source.process_version {
            to.luma_detail = before.luma_detail;
            to.luma_contrast = before.luma_contrast;
            to.color_detail = before.color_detail;
            to.color_smoothness = before.color_smoothness;
        }
        if to.process_version == self.source.process_version
            && uses_v2_0(to) == uses_v2_0(&self.source)
        {
            to.set_edge_demosaic(edge);
        } else {
            keep_v2_options(to, &before);
        }
        let selected = |name: &str| {
            LABELS
                .iter()
                .enumerate()
                .any(|(i, label)| *label == name && self.selected & (1 << i) != 0)
        };
        if selected("Profile") {
            if to.process_version != crate::ProcessVersion::V2
                || !matches!(to.profile, Profile::Dcp(_))
            {
                to.creative_look = None;
            }
            // Choosing a different profile also clears a previous wide edit.
            // Copying Linear to V1 never opts the destination into V2.
            let space = if self.source.uses_wide_linear()
                && to.process_version == crate::ProcessVersion::V2
            {
                self.source.working_space
            } else {
                crate::color::WorkingSpace::LinearSrgb
            };
            to.set_working_space(space);
        }
        if selected("Masks and local edits") && to.process_version == crate::ProcessVersion::V1 {
            // A blend percentage has no equivalent absolute strength on V1.
            for m in &mut to.masks {
                m.adjustments.smooth_vibrance = false;
                if m.adjustments.blend_noise {
                    m.adjustments.blend_noise = false;
                    m.adjustments.noise = 0.;
                }
            }
        }
        if selected("AI noise reduction") && uses_v2_0(to) {
            // V2.0 only has the earlier Denoise blend, which leaves the manual
            // sliders alone.
            let prior = to.ai_denoise.prior_manual.take();
            if let Some([luma, color]) = prior.filter(|_| selected("Manual noise reduction")) {
                (to.luma_nr, to.color_nr) = (luma, color);
            }
        }
        if selected("Masks and local edits")
            && to.masks.iter().any(|mask| mask.adjustments.noise > 0.)
        {
            crate::develop::use_current_noise_filters(to);
        } else if selected("Manual noise reduction") {
            to.mark_color_nr_edit();
            to.mark_luma_nr_edit();
        }
    }
}
pub const SECTIONS: &[&str] = &["Light", "Color", "Detail", "Crop and rotate", "Masks"];

fn group(label: &str) -> &'static str {
    match label {
        "Exposure" | "Contrast" | "Highlights" | "Shadows" | "Whites" | "Blacks"
        | "Adaptive tone" => "Light",
        "Profile" | "White balance" | "Vibrance" | "Saturation" | "Color grading" | "Dehaze" => {
            "Color"
        }
        "Sharpening" | "Manual noise reduction" | "AI noise reduction" | "Recover fine detail" => {
            "Detail"
        }
        "Crop and straighten" | "Orientation" => "Crop and rotate",
        "Masks and local edits" => "Masks",
        _ => unreachable!("all copy settings must have a section"),
    }
}

/// The switches that this edit still has. The others are part of its version.
pub fn offered(source: &DevelopSettings) -> u32 {
    let hidden = |label: &str| match label {
        "Adaptive tone" => !offers_v2_switch(source, source.adaptive_tone),
        "Recover fine detail" => !offers_v2_switch(source, source.edge_demosaic),
        _ => false,
    };
    LABELS
        .iter()
        .enumerate()
        .filter(|(_, label)| !hidden(label))
        .fold(0, |bits, (i, _)| bits | (1 << i))
}

pub fn group_bits(title: &str) -> u32 {
    LABELS
        .iter()
        .enumerate()
        .filter(|(_, label)| group(label) == title)
        .fold(0, |bits, (i, _)| bits | (1 << i))
}
