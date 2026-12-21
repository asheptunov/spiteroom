//! A session-local clipboard for the active version. Never write to the system clipboard.
use super::*;
use egui::{Context, Id, Ui};
use std::sync::Arc;
#[derive(Clone)]
struct Recipe {
    source: Arc<DevelopSettings>,
    selected: u32,
}
impl Recipe {
    fn includes_local_profile(&self) -> bool {
        // Profile is the first toggle in groups! below.
        self.selected & 1 != 0 && matches!(self.source.profile, Profile::Dcp(_))
    }
}
macro_rules! groups {
 ($($label:literal => [$($field:ident),+]),+) => {
 const LABELS:&[&str]=&[$($label),+];
 impl Recipe {
 fn apply_fields(&self,to:&mut DevelopSettings){
 let mut bit=1;
 $(if self.selected & bit !=0 {$(to.$field=self.source.$field.clone();)+}bit<<=1;)+
 debug_assert_eq!(bit,1<<LABELS.len());
 }
 fn changed(&self)->u32{
 let defaults=DevelopSettings::default();
 let mut flags=0;let mut bit=1;
 $(if false $(|| self.source.$field!=defaults.$field)+ {flags|=bit;}bit<<=1;)+
 debug_assert_eq!(bit,1<<LABELS.len());
 flags
 }
 }
 }
}
groups! {"Profile"=>[profile,dcp_camera_tone],"White balance"=>[white_balance],"Exposure"=>[exposure],"Contrast"=>[contrast],"Highlights"=>[highlights],"Shadows"=>[shadows],"Whites"=>[whites],"Blacks"=>[blacks],"Vibrance"=>[vibrance],"Saturation"=>[saturation],"Color grading"=>[color_grade],"Dehaze"=>[dehaze,spatial_dehaze],"Sharpening"=>[sharpen,float_sharpen],"Manual noise reduction"=>[color_nr,color_detail,color_smoothness,luma_nr,luma_detail,luma_contrast],"AI noise reduction"=>[ai_denoise],"Crop and straighten"=>[crop],"Orientation"=>[orientation],"Masks and local edits"=>[masks],"Adaptive tone"=>[adaptive_tone,adaptive_tone_version],"Recover fine detail"=>[edge_demosaic]}
impl Recipe {
    fn apply(&self, to: &mut DevelopSettings) {
        // A paste never upgrades a process or plants hidden tuning in V1.
        let original = (
            to.luma_detail,
            to.luma_contrast,
            to.color_detail,
            to.color_smoothness,
            to.adaptive_tone,
            to.adaptive_tone_version,
            to.edge_demosaic,
            to.spatial_dehaze,
            to.float_sharpen,
        );
        self.apply_fields(to);
        if to.process_version != self.source.process_version {
            (
                to.luma_detail,
                to.luma_contrast,
                to.color_detail,
                to.color_smoothness,
                to.adaptive_tone,
                to.adaptive_tone_version,
                to.edge_demosaic,
                to.spatial_dehaze,
                to.float_sharpen,
            ) = original;
        }
        let selected = |name: &str| {
            LABELS
                .iter()
                .enumerate()
                .any(|(i, label)| *label == name && self.selected & (1 << i) != 0)
        };
        if selected("Manual noise reduction")
            || (selected("Masks and local edits")
                && to.masks.iter().any(|mask| mask.adjustments.noise > 0.))
        {
            to.mark_color_nr_edit();
            to.mark_luma_nr_edit();
        }
    }
}
fn key() -> Id {
    Id::new("develop clipboard")
}
fn draft() -> Id {
    key().with("draft")
}
pub(crate) fn open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Recipe>(draft()).is_some())
}
fn source(app: &RpeApp, id: AssetId) -> Option<&DevelopSettings> {
    if app.develop.working_id == Some(id) {
        Some(app.develop.working())
    } else {
        app.asset(id).map(|a| &a.develop)
    }
}
pub(crate) fn menu(app: &mut RpeApp, ui: &mut Ui, id: AssetId) {
    let edited = source(app, id).is_some_and(|x| x != &DevelopSettings::default());
    let ready = ui.ctx().data(|d| d.get_temp::<Recipe>(key()).is_some());
    for (copy, label, enabled) in [(true, "Copy edits…", edited), (false, "Paste edits", ready)] {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            ui.close();
            run(app, ui.ctx(), id, copy);
        }
    }
}
pub(crate) fn run(app: &mut RpeApp, ctx: &Context, id: AssetId, copy: bool) {
    if copy {
        let Some(source) = source(app, id) else {
            return;
        };
        let mut r = Recipe {
            source: Arc::new(source.clone()),
            selected: 0,
        };
        r.selected = r.changed();
        if r.selected == 0 {
            app.status = "This photo has no edits to copy.".into();
            return;
        }
        ctx.data_mut(|d| d.insert_temp(draft(), r));
    } else if let Some(recipe) = ctx.data(|d| d.get_temp::<Recipe>(key())) {
        if app.mask_edit().is_some() || app.crop_edit().is_some() {
            app.status = "Finish cropping or masking before pasting edits.".into();
            return;
        }
        let targets = app.context_menu_targets(id);
        let mut changed = 0;
        let mut skipped = 0;
        let mut reason = String::new();
        for target in targets {
            let Some(old) = source(app, target) else {
                continue;
            };
            let mut next = old.clone();
            recipe.apply(&mut next);
            if &next == old {
                continue;
            }
            // Keep a photo unchanged if its requested profile cannot be applied.
            // Copying only sliders does not depend on the source profile.
            if recipe.includes_local_profile() {
                if let Err(error) = crate::ui_dcp::check(app, target, &next) {
                    skipped += 1;
                    reason = error;
                    continue;
                }
            }
            if app.develop.working_id == Some(target) {
                app.develop.replace_working(next, &mut app.canvas);
                app.stage_working(DevelopAction::Auto);
                app.commit_edit();
                if app
                    .asset(target)
                    .is_none_or(|a| &a.develop != app.develop.working())
                {
                    return;
                }
            } else {
                let result = app
                    .session
                    .catalog
                    .active_develop_version(target)
                    .and_then(|v| {
                        app.session
                            .catalog
                            .commit_develop(v.id, &next, DevelopAction::Auto)
                    });
                if let Err(err) = result {
                    app.status =
                        format!("Applied edits to {changed} photos before saving failed. {err}");
                    return;
                }
                if let Some(a) = app.asset_mut(target) {
                    a.develop = next;
                }
            }
            changed += 1;
        }
        app.status = if skipped == 0 {
            format!("Updated {changed} photos.")
        } else {
            format!("Updated {changed}. Skipped {skipped}. {reason} Copy without Profile to paste the other edits.")
        };
    } else {
        app.status = "Copy edits from a photo first.".into();
    }
}
pub(crate) fn dialog(ctx: &Context) {
    let Some(mut r) = ctx.data(|d| d.get_temp::<Recipe>(draft())) else {
        return;
    };
    let mut cancel = false;
    let mut copy = false;
    let modal = egui::Modal::new(draft()).show(ctx, |ui| {
        ui.set_width(345_f32.min((ctx.content_rect().width() - 64.).max(150.)));
        ui.horizontal(|ui| {
            ui.heading("Copy edits");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                cancel = v2::icon(ui, "Cancel", "close").clicked();
            });
        });
        ui.weak("Pasting will replace only the selected settings.");
        if r.includes_local_profile() {
            ui.weak("Only V2 photos from a matching camera can use this profile.");
        }
        egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 210.).clamp(85., 480.))
            .show(ui, |ui| {
                for (i, label) in LABELS.iter().enumerate() {
                    let bit = 1 << i;
                    let mut on = r.selected & bit != 0;
                    if v2::toggle(ui, &mut on, *label).changed() {
                        r.selected ^= bit;
                    }
                }
            });
        ui.horizontal(|ui| {
            cancel |= ui.button("Cancel").clicked();
            copy = ui
                .add_enabled(r.selected != 0, egui::Button::new("Copy edits"))
                .clicked();
        });
    });
    cancel |= modal.should_close();
    ctx.data_mut(|d| {
        if copy || cancel {
            d.remove::<Recipe>(draft());
            if copy && !cancel {
                d.insert_temp(key(), r);
            }
        } else {
            d.insert_temp(draft(), r);
        }
    });
}
#[test]
fn edge_demosaic_pastes_only_between_v2_versions() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    source.edge_demosaic = true;
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 0,
    };
    recipe.selected = recipe.changed();
    assert_eq!(
        recipe.selected,
        1 << LABELS
            .iter()
            .position(|&s| s == "Recover fine detail")
            .unwrap()
    );
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert!(!dst.edge_demosaic);
    dst.upgrade_process();
    recipe.apply(&mut dst);
    assert!(dst.uses_edge_demosaic());
    recipe.source = Arc::new(DevelopSettings::default());
    recipe.apply(&mut dst);
    assert!(dst.uses_edge_demosaic());
}

#[test]
fn float_sharpen_pastes_with_sharpening_only_between_v2_photos() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    source.float_sharpen = true;
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 0,
    };
    let sharpening = 1 << LABELS.iter().position(|&s| s == "Sharpening").unwrap();
    assert_eq!(recipe.changed(), sharpening);
    recipe.selected = sharpening;
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert!(!dst.float_sharpen);
    assert!(dst.upgrade_process());
    recipe.apply(&mut dst);
    assert!(dst.uses_float_sharpen());
    let mut legacy = DevelopSettings::default();
    legacy.sharpen.amount = 85.;
    recipe.source = Arc::new(legacy);
    recipe.apply(&mut dst);
    assert!(dst.uses_float_sharpen());
    assert_eq!(dst.sharpen.amount, 85.);
    recipe.source = Arc::new(DevelopSettings {
        process_version: rpe_core::ProcessVersion::V2,
        ..Default::default()
    });
    recipe.apply(&mut dst);
    assert!(!dst.float_sharpen);
}

#[test]
fn manual_noise_pastes_tuning_only_between_v2_photos() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    source.luma_nr = 65.;
    source.luma_detail = 81.;
    source.luma_contrast = 25.;
    source.color_detail = 67.;
    source.color_smoothness = 22.;
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 0,
    };
    recipe.selected = recipe.changed();
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert_eq!(
        (dst.luma_nr, dst.luma_detail, dst.luma_contrast),
        (65., 50., 0.)
    );
    assert!(dst.upgrade_process());
    assert_eq!((dst.color_detail, dst.color_smoothness), (50., 50.));
    dst.protect_color_fringes = false;
    dst.preserve_point_colors = false;
    dst.smooth_mottling = false;
    recipe.apply(&mut dst);
    assert!(dst.protect_color_fringes);
    assert!(dst.preserve_point_colors);
    assert!(dst.smooth_mottling);
    assert_eq!((dst.color_detail, dst.color_smoothness), (67., 22.));
    assert_eq!((dst.luma_detail, dst.luma_contrast), (81., 25.));
}

#[test]
fn selected_settings_preserve_unrelated_edits() {
    let mut recipe = Recipe {
        source: Arc::new(DevelopSettings {
            exposure: 1.,
            contrast: 20.,
            ..Default::default()
        }),
        selected: 0,
    };
    recipe.selected = recipe.changed() & !(1 << 3);
    let mut dst = DevelopSettings {
        contrast: -5.,
        ..Default::default()
    };
    recipe.apply(&mut dst);
    assert_eq!((dst.exposure, dst.contrast), (1., -5.));
}

#[test]
fn paste_updates_each_selected_photo() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(3);
    app.session.select_all(&ids[1..]);
    let ctx = egui::Context::default();
    let mut recipe = Recipe {
        source: Arc::new(DevelopSettings {
            exposure: 1.,
            ..Default::default()
        }),
        selected: 0,
    };
    recipe.selected = recipe.changed();
    ctx.data_mut(|d| d.insert_temp(key(), recipe));
    run(&mut app, &ctx, ids[1], false);
    assert_eq!(source(&app, ids[0]).unwrap().exposure, 0.);
    for id in &ids[1..] {
        assert_eq!(source(&app, *id).unwrap().exposure, 1., "{}", app.status);
    }
}

#[test]
fn adaptive_tone_paste_preserves_revision_only_within_v2() {
    let mut local = DevelopSettings::default();
    local.upgrade_process();
    local.set_adaptive_tone(true);
    let legacy = DevelopSettings {
        process_version: rpe_core::ProcessVersion::V2,
        protect_color_fringes: true,
        preserve_point_colors: true,
        smooth_mottling: true,
        adaptive_tone: true,
        ..Default::default()
    };
    let paste = |from: &DevelopSettings, to: &mut DevelopSettings| {
        Recipe {
            source: Arc::new(from.clone()),
            selected: 1
                << LABELS
                    .iter()
                    .position(|label| *label == "Adaptive tone")
                    .unwrap(),
        }
        .apply(to);
    };
    let mut dst = DevelopSettings::default();
    paste(&local, &mut dst);
    assert_eq!(dst, DevelopSettings::default());
    dst.upgrade_process();
    paste(&local, &mut dst);
    assert_eq!(dst, local);
    paste(&DevelopSettings::default(), &mut dst);
    assert_eq!(dst, local);
    let mut previous = local.clone();
    previous.adaptive_tone_version = rpe_core::AdaptiveToneVersion::LocalContrast;
    paste(&previous, &mut dst);
    assert_eq!(dst, previous);
    paste(&legacy, &mut dst);
    assert_eq!(dst, legacy);
    paste(&local, &mut dst);
    assert_eq!(
        dst.adaptive_tone_version,
        rpe_core::AdaptiveToneVersion::LocalContrastV2
    );
}
