//! Gallery activation uses target identity, so two quick clicks on adjacent
//! photos cannot count as opening the second one.
use super::*;
use crate::ui_versions::thumbs::Size;
use egui::{Color32, Id, Rect, Response, Ui};
use tiles::Collection;

pub(crate) fn selected(app: &RpeApp) -> usize {
    app.session.selection_len()
}
pub(crate) fn comparing(app: &RpeApp) -> bool {
    app.review.pair.is_some()
}
pub(crate) fn source(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp(Id::new("gallery activation rect")))
}

pub(super) fn opens(ui: &Ui, response: &Response, id: AssetId, collection: bool) -> bool {
    let key = Id::new("gallery activation");
    let (now, touch, modified) = ui.input(|i| {
        (
            i.time,
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Touch {
                        phase: egui::TouchPhase::End,
                        ..
                    }
                )
            }),
            i.modifiers.command || i.modifiers.shift,
        )
    });
    let target = (id, collection);
    let previous = ui.data_mut(|d| d.remove_temp::<((AssetId, bool), f64)>(key));
    if modified {
        return false;
    }
    // Coalesced input may contain both releases in the same frame. Count
    // primary releases only inside this tile, never another tile's click.
    let paired = ui.input(|i| {
        i.events
            .iter()
            .filter(|e| {
                matches!(e, egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed: false, ..
            } if response.rect.contains(*pos))
            })
            .take(2)
            .count()
            == 2
    });
    let open = paired
        || touch
        || (response.clicked() && !response.clicked_by(egui::PointerButton::Primary))
        || previous.is_some_and(|(old, time)| old == target && now - time <= 0.48);
    ui.data_mut(|d| {
        if !open {
            d.insert_temp(key, (target, now));
        }
        d.insert_temp(Id::new("gallery activation rect"), response.rect);
    });
    open
}

pub(super) fn select_groups(
    app: &mut RpeApp,
    groups: &[Collection],
    current: &Collection,
    shift: bool,
    toggle: bool,
) {
    let anchor = app
        .review
        .anchor
        .and_then(|a| groups.iter().position(|g| g.filter == a));
    let clicked = groups
        .iter()
        .position(|g| g.filter == current.filter)
        .unwrap_or(0);
    if let Some(start) = anchor.filter(|_| shift) {
        app.session.select(
            groups[start.min(clicked)..=start.max(clicked)]
                .iter()
                .flat_map(|g| g.ids.iter().copied()),
        );
        return;
    }
    app.review.anchor = Some(current.filter);
    if toggle {
        let mut ids: std::collections::HashSet<_> =
            app.session.selection().iter().copied().collect();
        let add = !ids.contains(&current.ids[0]);
        for id in &current.ids {
            if add {
                ids.insert(*id);
            } else {
                ids.remove(id);
            }
        }
        app.session.select(
            groups
                .iter()
                .flat_map(|g| g.ids.iter().copied())
                .filter(|id| ids.contains(id)),
        );
    } else {
        app.session.select(current.ids.iter().copied());
    }
}

pub(super) fn collection(
    app: &mut RpeApp,
    ui: &Ui,
    groups: &[Collection],
    group: &Collection,
    response: &Response,
) {
    let mut open = false;
    if sweep::activate(
        app,
        ui,
        response,
        group.ids[0],
        sweep::Items::Collections(groups),
    ) {
        let m = ui.input(|i| i.modifiers);
        select_groups(app, groups, group, m.shift, m.command);
        // Two collections can share a cover photo.
        open = opens(ui, response, response.id.value() as i64, true);
        crate::cull_toast::action(ui.ctx(), || {
            if open {
                "Open collection"
            } else {
                "Select collection"
            }
            .into()
        });
    }
    response.context_menu(|ui| {
        crate::v2::menu(ui);
        if ui.button("Open collection").clicked() {
            open = true;
            ui.close();
        }
        if ui.button("Rename collection…").clicked() {
            app.review.add = Some(albums::Dialog::Name(
                Some(group.filter),
                group.name.clone(),
                vec![],
            ));
            ui.close();
        }
        let targets = if app.session.is_selected(group.ids[0]) {
            app.session.selection()
        } else {
            group.ids.as_slice()
        };
        let count = targets.len();
        if ui.button(format!("Review {count} photos")).clicked() {
            let ids = targets.to_vec();
            review::start(app, ids);
            ui.close();
        } else if ui.button(format!("Export {count} photos…")).clicked() {
            app.open_export_dialog_for(targets.to_vec());
            ui.close();
        }
    });
    if open {
        ui.data_mut(|d| d.insert_temp(Id::new("gallery activation rect"), response.rect));
        app.session.select_single(group.ids[0]);
        albums::open(app, group);
    }
}

pub(crate) fn compare_button(app: &mut RpeApp, ui: &mut Ui) {
    if let [a, b] = app.session.selection() {
        if !comparing(app)
            && ui
                .button("Compare")
                .on_hover_text("Compare two edited photos side by side")
                .clicked()
        {
            app.review.pair = Some([*a, *b]);
            close(ui.ctx());
        }
    }
}

pub(super) fn actions(app: &mut RpeApp, ui: &mut Ui) {
    if selected(app) == 0 {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} selected", selected(app)));
        compare_button(app, ui);
        if ui.button("Export…").clicked() {
            app.open_export_dialog();
            close(ui.ctx());
        }
    });
    ui.separator();
}

// Use the same original previews as Library. Decode away from input and
// retain just the most recent pair, independently of the thumbnail cache.
type Ready = std::sync::Arc<std::sync::OnceLock<Option<egui::TextureHandle>>>;
#[derive(Clone)]
struct Preview {
    path: PathBuf,
    frame: u32,
    texture: Ready,
}

type Job = Box<dyn FnOnce() + Send>;
type Decode = fn(&std::path::Path, u32) -> Option<rpe_core::PreviewImage>;

fn preview(ui: &Ui, slot: usize, path: PathBuf, frame: u32) -> Ready {
    preview_with(
        ui.ctx(),
        slot,
        (path, frame),
        textures::decode_thumb,
        |job| {
            std::thread::Builder::new()
                .name("gallery-preview".into())
                .spawn(job)
                .is_ok()
        },
    )
}

/// At most one decode per side runs at a time. A side whose photo changed again
/// meanwhile shows nothing until that decode ends, then asks for the newest.
fn preview_with(
    ctx: &egui::Context,
    slot: usize,
    (path, frame): (PathBuf, u32),
    decode: Decode,
    spawn: impl FnOnce(Job) -> bool,
) -> Ready {
    let key = Id::new(("comparison", slot));
    if let Some(p) = ctx.data(|d| d.get_temp::<Preview>(key)) {
        if p.path == path && p.frame == frame {
            return p.texture;
        }
        if p.texture.get().is_none() {
            return Ready::default();
        }
    }
    let texture = Ready::default();
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            Preview {
                path: path.clone(),
                frame,
                texture: texture.clone(),
            },
        )
    });
    let dst = texture.clone();
    let ctx = ctx.clone();
    let job = Box::new(move || {
        // A panic must still finish this side, or it never decodes again.
        let pixels = std::panic::catch_unwind(|| {
            decode(&path, frame).map(|p| textures::downscale(&p, 1600))
        })
        .ok()
        .flatten();
        if std::sync::Arc::strong_count(&dst) > 1 {
            let result = pixels.map(|p| {
                textures::rgba_to_texture(
                    &ctx,
                    "comparison",
                    [p.width as usize, p.height as usize],
                    &p.rgba,
                )
            });
            let _ = dst.set(result);
            ctx.request_repaint();
        }
    });
    if !spawn(job) {
        let _ = texture.set(None);
    }
    texture
}

pub(super) fn compare(app: &mut RpeApp, ui: &mut Ui, pair: [AssetId; 2]) {
    let bounds = ui.max_rect();
    let split = bounds.width() > bounds.height();
    let before = !ui.ctx().text_edit_focused()
        && ui.input(|i| {
            app.settings_flow
                .keymap
                .action_active(InputContext::Develop, i, Action::HoldBefore)
        });
    let toggle = ui.id().with(("comparison before", pair));
    let pinned = ui.data(|d| d.get_temp::<bool>(toggle).unwrap_or(false));
    let pressed = !ui.ctx().text_edit_focused()
        && ui.input(|i| {
            app.settings_flow
                .keymap
                .actions(InputContext::Develop, i)
                .contains(&Action::ToggleBeforeAfter)
        });
    if pressed {
        ui.data_mut(|d| d.insert_temp(toggle, !pinned));
    }
    let before = before || (pinned ^ pressed);
    for (index, id) in pair.into_iter().enumerate() {
        let Some(asset) = app.asset(id) else {
            continue;
        };
        let original;
        let developed;
        let texture = if before {
            original = preview(ui, index, asset.path.clone(), asset.frame_index);
            original.get()
        } else {
            developed = crate::ui_versions::thumbs::edited(ui, app, asset, Size::Compare, true);
            developed.as_ref()
        };
        let mut rect = bounds;
        if split {
            if index == 0 {
                rect.max.x = bounds.center().x - 6.;
            } else {
                rect.min.x = bounds.center().x + 6.;
            }
        } else if index == 0 {
            rect.max.y = bounds.center().y - 6.;
        } else {
            rect.min.y = bounds.center().y + 6.;
        }
        let paint = ui.painter_at(rect);
        let name = if before {
            format!("Before · {}", asset.display_name())
        } else {
            asset.display_name()
        };
        paint.text(
            rect.center_bottom(),
            egui::Align2::CENTER_BOTTOM,
            &name,
            egui::FontId::proportional(15.),
            Color32::LIGHT_GRAY,
        );
        rect.max.y -= 28.;
        if let Some(Some(tex)) = texture {
            let size = tex.size_vec2() * zoom::fit_scale(tex.size_vec2(), rect.size());
            paint.image(
                tex.id(),
                Rect::from_center_size(rect.center(), size),
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
        } else {
            paint.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                match texture {
                    Some(_) if before => "Original preview unavailable",
                    Some(_) => crate::edited_thumb::UNAVAILABLE,
                    None => "Loading…",
                },
                egui::FontId::proportional(15.),
                Color32::LIGHT_GRAY,
            );
        }
        let response = ui.interact(rect, ui.id().with(("comparison", id)), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Open {name}"),
            )
        });
        if response.clicked() {
            ui.data_mut(|d| d.insert_temp(Id::new("gallery activation rect"), response.rect));
            app.session.select_single(id);
            app.review.pair = None;
            app.session.enter_module(Module::Develop);
        }
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn comparison_keeps_one_decode_per_side_and_survives_a_panic() {
        let ctx = egui::Context::default();
        let decode: Decode = |_, _| panic!("injected decoder panic");
        let mut jobs: Vec<Job> = Vec::new();
        let ask = |name: &str, jobs: &mut Vec<Job>| {
            preview_with(&ctx, 0, (name.into(), 0), decode, |job| {
                jobs.push(job);
                true
            })
        };
        let first = ask("a.arw", &mut jobs);
        for n in 0..100 {
            ask(&format!("{n}.arw"), &mut jobs);
        }
        assert_eq!(jobs.len(), 1, "one decode while the first is running");
        jobs.remove(0)();
        assert!(first.get().is_some(), "a panic still finishes the side");
        ask("99.arw", &mut jobs);
        assert_eq!(jobs.len(), 1, "then the photo now selected");
    }
}
