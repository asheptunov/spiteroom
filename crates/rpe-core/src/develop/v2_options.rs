//! The V2 improvements that had a switch each, and which edits start with them.
//!
//! An edit made since 0.6.1 starts with all of them on. An edit from 0.6.0
//! keeps what it was saved with, and its reset still turns them off.

use super::{
    set_spatial_dehaze, supports_smooth_vibrance, uses_v2_0, DevelopSettings, ProcessVersion,
};

/// Turn every V2 improvement on. Does nothing to V1 and V2.0 edits.
pub fn use_v2_improvements(edit: &mut DevelopSettings) {
    if edit.process_version != ProcessVersion::V2 || uses_v2_0(edit) {
        return;
    }
    edit.set_adaptive_tone(true);
    edit.set_fixed_recovery(true);
    set_spatial_dehaze(edit, true);
    edit.smooth_vibrance = true;
    edit.set_edge_demosaic(true);
    edit.float_sharpen = true;
}

/// Whether Develop needs to offer a switch for an improvement. Newer edits
/// have it built in, so only one that lacks it can still turn it on.
pub fn offers_v2_switch(edit: &DevelopSettings, on: bool) -> bool {
    edit.process_version == ProcessVersion::V2 && (uses_v2_0(edit) || !on)
}

/// Keep the improvements `before` had. A paste between edits that don't share
/// a V2 version changes sliders, never how the photo is processed.
pub fn keep_v2_options(edit: &mut DevelopSettings, before: &DevelopSettings) {
    edit.adaptive_tone = before.adaptive_tone;
    edit.adaptive_tone_version = before.adaptive_tone_version;
    edit.spatial_dehaze = before.spatial_dehaze;
    edit.scene_haze = before.scene_haze;
    edit.scene_dehaze = before.scene_dehaze;
    edit.smooth_vibrance = before.smooth_vibrance;
    edit.edge_demosaic = before.edge_demosaic;
    edit.float_sharpen = before.float_sharpen;
}

/// Whether a mask uses the gentler Vibrance. V2.0 chose it for each mask.
/// Newer edits use it in every mask when the photo does.
pub fn smooths_mask_vibrance(edit: &DevelopSettings, mask: bool) -> bool {
    supports_smooth_vibrance(edit) && (mask || (edit.smooth_vibrance && !uses_v2_0(edit)))
}
