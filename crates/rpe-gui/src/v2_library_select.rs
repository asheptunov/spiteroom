//! Gallery activation uses target identity, so two quick clicks on adjacent
//! photos cannot count as opening the second one.
use super::*;
use crate::ui_versions::thumbs::Size;
use egui::{Id, Rect, Response, Ui};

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

pub(crate) fn compare_button(app: &mut RpeApp, ui: &mut Ui) {
    if let [a, b] = app.session.selection() {
        if !comparing(app)
            && ui
                .button("Compare")
                .on_hover_text("Compare the two selected photos")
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
        if crate::denoise_selection::button(app, ui) {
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
    use crate::ui_preview::comparison;
    let id = Id::new(("gallery comparison", pair));
    let compare = comparison::mode(ui.ctx(), id);
    let original = compare.shell == ComparisonShell::Split
        && !ui.ctx().text_edit_focused()
        && !crate::input_owner::dialog_open(app, ui.ctx())
        && ui.input(|i| {
            app.settings_flow
                .keymap
                .action_active(InputContext::Develop, i, Action::HoldBefore)
        });
    let sides = [0, 1].map(|index| {
        let asset = app
            .asset(pair[index])
            .expect("gallery validated both photos");
        let image = if original {
            preview(ui, index, asset.path.clone(), asset.frame_index)
                .get()
                .cloned()
        } else {
            let size = if index == 0 {
                Size::Compare
            } else {
                Size::CompareRight
            };
            crate::ui_versions::thumbs::edited(ui, app, asset, size, true)
        };
        let error = matches!(image, Some(None)).then(|| {
            if original {
                "Original preview unavailable".into()
            } else {
                crate::edited_thumb::UNAVAILABLE.into()
            }
        });
        let texture = image.flatten();
        let full = texture.as_ref().map_or_else(
            || asset_preview_full_size(asset),
            egui::TextureHandle::size_vec2,
        );
        let label = if original {
            format!("{} · Before", asset.display_name())
        } else {
            asset.display_name()
        };
        comparison::Side {
            label,
            texture,
            full,
            error,
        }
    });
    if let Some(index) = comparison::pair(app, ui, id, sides, false) {
        ui.data_mut(|d| d.insert_temp(Id::new("gallery activation rect"), ui.max_rect()));
        app.session.select_single(pair[index]);
        app.review.pair = None;
        app.session.enter_module(Module::Develop);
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
