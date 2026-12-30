//! Keep lightweight destinations, never copies of a catalog, preview or edit stack.
use super::*;
use egui::{Context, PointerButton};

#[derive(Clone, PartialEq, Eq)]
struct Place {
    collections: bool,
    filter: Option<LibraryFilter>,
    photo: Option<AssetId>,
    pair: Option<[AssetId; 2]>,
}
impl Place {
    fn read(app: &RpeApp) -> Self {
        Self {
            collections: app.review.collections,
            filter: app.browse.library_filter().cloned(),
            photo: (app.session.module() == Module::Develop)
                .then(|| app.session.active_id())
                .flatten(),
            pair: app.review.pair,
        }
    }
    fn same_view(&self, other: &Self) -> bool {
        self.filter == other.filter
            && self.collections == other.collections
            && self.pair == other.pair
            && self.photo.is_some() == other.photo.is_some()
    }
    fn restore(self, app: &mut RpeApp) {
        if app.browse.library_filter() != self.filter.as_ref() {
            app.set_library_filter(self.filter);
        }
        app.review.collections = self.collections;
        app.review.pair = self
            .pair
            .filter(|pair| pair.iter().all(|id| app.asset(*id).is_some()));
        if let Some(id) = self.photo.filter(|id| app.asset(*id).is_some()) {
            v2_library::cursor::show(app, id);
            app.session.enter_module(Module::Develop);
        } else {
            app.session.enter_module(Module::Library);
        }
    }
}

#[derive(Clone)]
enum Destination {
    Workspace(Place, Rect),
    Screen(bool),
}
#[derive(Clone, Default)]
struct Trail {
    forward: Vec<Destination>,
    current: Option<Place>,
    sources: Vec<Rect>,
    transition: Option<Motion>,
}
#[derive(Clone, Copy)]
struct Motion {
    start: f64,
    reverse: bool,
    source: Rect,
    photo: Option<AssetId>,
}

fn key(app: &RpeApp) -> Id {
    Id::new(("gallery navigation", app.session.catalog.path()))
}

pub(super) fn reset(ctx: &Context) {
    ctx.data_mut(|d| d.remove_by_type::<Trail>());
}

pub(super) fn can_forward(app: &RpeApp, ctx: &Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<bool>(Id::new("return screen")).is_some()
            || d.get_temp::<Trail>(key(app))
                .is_some_and(|h| !h.forward.is_empty())
    })
}

fn travel(app: &mut RpeApp, ctx: &Context, forward: bool) {
    if !forward && crate::version_compare::close(app) {
        return;
    }
    let k = key(app);
    let mut trail = ctx
        .data_mut(|d| d.remove_temp::<Trail>(k))
        .unwrap_or_default();
    let old = Place::read(app);
    let mut restored = None;
    if forward {
        if let Some(Destination::Workspace(next, source)) = trail.forward.pop() {
            restored = Some(source);
            next.restore(app);
        }
    } else if old.photo.is_some() {
        app.set_develop_tool_mode(DevelopToolMode::Edit);
        app.preview_state.filmstrip_mut().set_fullscreen(false);
        app.session.enter_module(Module::Library);
    } else {
        v2_library::back(app, ctx);
    }
    let new = Place::read(app);
    if old != new {
        ctx.data_mut(|d| {
            d.remove::<std::sync::Arc<Vec<(egui::TextureId, Rect)>>>(k.with("collage"))
        });
        let src = restored
            .or_else(|| v2_library::source(ctx))
            .unwrap_or_else(|| {
                Rect::from_center_size(ctx.content_rect().center(), vec2(160., 120.))
            });
        let source = if forward {
            trail.sources.push(src);
            src
        } else {
            let source = trail.sources.pop().unwrap_or(src);
            trail
                .forward
                .push(Destination::Workspace(old.clone(), source));
            if old.photo.is_none() && old.pair.is_none() && old.filter.is_some() {
                let tiles = v2_glass::outgoing(ctx);
                ctx.data_mut(|d| d.insert_temp(k.with("collage"), std::sync::Arc::new(tiles)));
            }
            source
        };
        trail.transition = Some(Motion {
            start: ctx.input(|i| i.time),
            reverse: !forward,
            source,
            photo: new.photo.or(old.photo),
        });
        trail.current = Some(new);
        v2_glass::close(ctx);
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(k, trail));
}

pub(super) fn back(app: &mut RpeApp, ctx: &Context) {
    travel(app, ctx, false);
}
pub(super) fn forward(app: &mut RpeApp, ctx: &Context) {
    let screen = ctx.data_mut(|d| {
        let trail = d.get_temp_mut_or_default::<Trail>(key(app));
        if let Some(Destination::Screen(settings)) = trail.forward.last().cloned() {
            trail.forward.pop();
            Some(settings)
        } else {
            None
        }
    });
    if let Some(settings) = screen {
        if settings {
            app.open_settings_overlay();
        } else {
            app.open_import_overlay();
        }
        return;
    }
    travel(app, ctx, true);
}

pub(super) fn begin(app: &mut RpeApp, ctx: &Context) {
    let k = key(app);
    let current = Place::read(app);
    let now = ctx.input(|i| i.time);
    let source = v2_library::source(ctx);
    ctx.data_mut(|d| {
        let screen = d.remove_temp::<bool>(Id::new("return screen"));
        let trail = d.get_temp_mut_or_default::<Trail>(k);
        if let Some(settings) = screen {
            trail.forward.clear();
            trail.forward.push(Destination::Screen(settings));
            trail.current = Some(current.clone());
        }
        if let Some(old) = &trail.current {
            if !current.same_view(old) {
                trail.forward.clear();
                if let Some(source) = source {
                    if trail.sources.len() == 12 {
                        trail.sources.remove(0);
                    }
                    trail.sources.push(source);
                    trail.transition = Some(Motion {
                        start: now,
                        reverse: false,
                        source,
                        photo: current.photo,
                    });
                }
            }
        }
        trail.current = Some(current);
    });
    if ctx.any_popup_open()
        || app.import_flow.overlay.is_some()
        || app.overlays.delete_prompt.is_some()
        || app.overlays.settings.is_some()
        || app.export_flow.dialog.is_some()
        || ctx.memory(|m| m.top_modal_layer().is_some())
    {
        return;
    }
    // Standard browser mouse buttons are fixed like middle-button pan.
    // The modifier keymap only models keyboard chords and drag modifiers.
    if ctx.input(|i| i.pointer.button_pressed(PointerButton::Extra1)) {
        back(app, ctx);
    } else if ctx.input(|i| i.pointer.button_pressed(PointerButton::Extra2)) {
        forward(app, ctx);
    }
}

pub(super) fn animate(app: &mut RpeApp, ui: &Ui, first: egui::layers::ShapeIdx, inner: Rect) {
    let ctx = ui.ctx();
    let k = key(app);
    let Some(m) = ctx.data_mut(|d| d.get_temp_mut_or_default::<Trail>(k).transition) else {
        return;
    };
    let t = ((ctx.input(|i| i.time) - m.start) / 0.29).clamp(0., 1.) as f32;
    if t >= 1. || !super::motion(ctx) {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Trail>(k).transition = None);
        return;
    }
    ctx.request_repaint();
    let t = 1. - (1. - t).powi(3);
    let target = if m.photo.is_some() {
        crate::ui_preview::photo_rect(ctx).unwrap_or(inner)
    } else {
        inner
    };
    let center = m.source.center().lerp(target.center(), t);
    let scale = egui::lerp(
        (m.source.width() / target.width().max(1.)).clamp(0.12, 1.)..=1.,
        t,
    );
    let transform = if m.reverse {
        egui::emath::TSTransform::new(
            m.source.center().to_vec2() * (-0.1 * (1. - t)),
            1. + 0.1 * (1. - t),
        )
    } else {
        egui::emath::TSTransform::new(center.to_vec2() - target.center().to_vec2() * scale, scale)
    };
    ctx.graphics_mut(|g| {
        let list = g.entry(ui.layer_id());
        list.transform_range(first, list.next_idx(), transform);
    });
    if m.reverse && m.photo.is_none() {
        type Collage = std::sync::Arc<Vec<(egui::TextureId, Rect)>>;
        if let Some(tiles) = ctx.data(|d| d.get_temp::<Collage>(k.with("collage"))) {
            let size = egui::lerp(1.0..=m.source.width() / inner.width().max(1.), t);
            let center = inner.center().lerp(m.source.center(), t);
            let alpha = (1. - t).sqrt();
            let bounds = Rect::from_center_size(center, inner.size() * size);
            ui.painter().rect_filled(
                bounds,
                6,
                super::workspace_frame(ctx).fill.gamma_multiply(alpha),
            );
            for &(tex, r) in tiles.iter() {
                let dest = Rect::from_center_size(
                    center + (r.center() - inner.center()) * size,
                    r.size() * size,
                );
                ui.painter().image(
                    tex,
                    dest,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    Color32::WHITE.gamma_multiply(alpha),
                );
            }
        }
    }
    if let Some(id) = m.photo {
        if app.asset(id).is_some() {
            // An edited photo flies as its edits or not at all.
            if let crate::edited_thumb::Tile::Image(tex) =
                crate::edited_thumb::tile(ui, app, id, false)
            {
                let p = if m.reverse { 1. - t } else { t };
                let fitted = tex.size_vec2() * zoom::fit_scale(tex.size_vec2(), inner.size());
                let size = fit_size(tex.size_vec2(), m.source.size()) * (1. - p) + fitted * p;
                let dest = Rect::from_center_size(m.source.center().lerp(inner.center(), p), size);
                let alpha = if m.reverse { (p * 4.).min(1.) } else { 1. - p };
                ui.painter().image(
                    tex.id(),
                    dest,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    Color32::WHITE.gamma_multiply(alpha),
                );
            }
        }
    }
}

#[test]
fn settings_forward_survives_back_through_photo() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(1);
    let ctx = Context::default();
    app.session.select_single(ids[0]);
    app.session.enter_module(Module::Develop);
    ctx.data_mut(|d| d.insert_temp(Id::new("return screen"), true));
    begin(&mut app, &ctx);
    back(&mut app, &ctx);
    forward(&mut app, &ctx);
    assert_eq!(app.session.module(), Module::Develop);
    forward(&mut app, &ctx);
    assert!(app.overlays.settings.is_some());
}
