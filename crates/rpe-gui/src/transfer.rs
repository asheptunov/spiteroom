//! A session-local clipboard for the active version. Never write to the system clipboard.
use super::*;
use egui::{Context, Id, Ui};
use rpe_core::develop::transfer::{group_bits, offered, Recipe, LABELS, SECTIONS};
use std::sync::Arc;
#[path = "transfer_ai.rs"]
pub(crate) mod ai;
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
    let edited = source(app, id).is_some_and(|x| !x.is_identity());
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
        ai::remember_source(app, ctx, id);
        ctx.data_mut(|d| d.insert_temp(draft(), r));
    } else if let Some(recipe) = ctx.data(|d| d.get_temp::<Recipe>(key())) {
        if app.mask_edit().is_some() || app.crop_edit().is_some() {
            app.status = "Finish cropping or masking before pasting edits.".into();
            return;
        }
        let targets = app.context_menu_targets(id);
        let origin = ctx.data(|d| d.get_temp::<ai::Source>(key().with("source")));
        if ai::requires_recompute(app, &recipe, origin.as_ref(), &targets) {
            ai::start(app, ctx, &recipe, origin.as_ref(), targets);
            return;
        }
        if app.session.module() == Module::Develop
            && targets.len() > 1
            && app
                .develop
                .working_id
                .is_some_and(|active| targets.contains(&active))
            && app.develop.working() != &app.develop.history.settled
        {
            // A pending slider change needs its own saved state before the
            // batch takes a before snapshot of the active destination.
            app.commit_edit();
            if app.develop.working() != &app.develop.history.settled {
                return;
            }
        }
        let mut changed = 0;
        let mut skipped = 0;
        let mut pasted = Vec::new();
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
            let before = Box::new(old.clone());
            if app.develop.working_id == Some(target) {
                app.develop.replace_working(next, &mut app.canvas);
                app.stage_working(DevelopAction::Auto);
                app.commit_edit();
                if app
                    .asset(target)
                    .is_none_or(|a| &a.develop != app.develop.working())
                {
                    crate::v2_library::record_edits(app, pasted);
                    return;
                }
                if let Some(version) = app.develop.working_version {
                    pasted.push(crate::v2_library::Edit {
                        asset: target,
                        version,
                        before,
                        after: Box::new(app.develop.working().clone()),
                    });
                }
            } else {
                let result = app
                    .session
                    .catalog
                    .active_develop_version(target)
                    .and_then(|v| {
                        app.session
                            .catalog
                            .commit_develop(v.id, &next, DevelopAction::Auto)?;
                        Ok(v.id)
                    });
                match result {
                    Ok(version) => pasted.push(crate::v2_library::Edit {
                        asset: target,
                        version,
                        before,
                        after: Box::new(next.clone()),
                    }),
                    Err(err) => {
                        app.status = format!(
                            "Applied edits to {changed} photos before saving failed. {err}"
                        );
                        crate::v2_library::record_edits(app, pasted);
                        return;
                    }
                }
                if let Some(a) = app.asset_mut(target) {
                    a.develop = next;
                }
            }
            changed += 1;
        }
        crate::v2_library::record_edits(app, pasted);
        app.status = if skipped == 0 {
            format!("Updated {changed} photos.")
        } else {
            format!("Updated {changed}. Skipped {skipped}. {reason} Copy without Profile to paste the other edits.")
        };
    } else {
        app.status = "Copy edits from a photo first.".into();
    }
}
fn toggle_group(ui: &mut Ui, selected: &mut u32, bits: u32, label: &str) {
    let mut on = *selected & bits == bits;
    if v2::toggle(ui, &mut on, label).changed() {
        if on {
            *selected |= bits;
        } else {
            *selected &= !bits;
        }
    }
}

fn copy_section(ui: &mut Ui, title: &str, offered: u32, selected: &mut u32) {
    let bits = group_bits(title) & offered;
    let before = *selected;
    let mut header = before;
    v2::section_action(
        ui,
        title,
        false,
        |ui| {
            let width = (ui.available_width() - 34.).max(54.);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 34.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let total = bits.count_ones();
                    let count = (bits & header).count_ones();
                    toggle_group(ui, &mut header, bits, &format!("{count} of {total}"));
                },
            );
        },
        |ui| {
            for (i, label) in LABELS.iter().enumerate() {
                let bit = 1 << i;
                if bits & bit != 0 {
                    toggle_group(ui, selected, bit, label);
                }
            }
        },
    );
    // The header is painted after the body. Apply only a header click.
    if header != before {
        *selected = header;
    }
}

pub(crate) fn dialog(ctx: &Context) {
    let Some(mut r) = ctx.data(|d| d.get_temp::<Recipe>(draft())) else {
        return;
    };
    let offered = offered(&r.source);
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
        if r.includes_local_profile() {
            crate::v2::note(
                ui,
                "Only V2 photos from a matching camera can use this profile.",
            );
        }
        egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 260.).clamp(85., 480.))
            .show(ui, |ui| {
                for &title in SECTIONS {
                    copy_section(ui, title, offered, &mut r.selected);
                }
            });
        toggle_group(ui, &mut r.selected, offered, "Select all edits");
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
            ai::finish_source(d, copy && !cancel);
            if copy && !cancel {
                d.insert_temp(key(), r);
            }
        } else {
            d.insert_temp(draft(), r);
        }
    });
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
