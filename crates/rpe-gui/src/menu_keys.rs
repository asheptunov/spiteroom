//! Arrow keys inside an open menu (#603). egui moves focus to the nearest
//! control in that direction on the whole screen, so it can leave the menu for
//! something hidden behind it. Here it only visits the menu's own items.
use egui::{Context, Event, Id, Key, LayerId, Modifiers, Order, Popup, RawInput, Rect, Ui};

#[derive(Default)]
pub(crate) struct MenuKeys {
    /// A menu was open last pass and its focused item does not use arrows.
    active: bool,
    pressed: Option<Key>,
}

struct Item {
    id: Id,
    rect: Rect,
    layer: LayerId,
    /// Sliders and text fields sense dragging and use the arrows themselves.
    takes_arrows: bool,
}

impl egui::Plugin for MenuKeys {
    fn debug_name(&self) -> &'static str {
        "menu keys"
    }

    fn input_hook(&mut self, input: &mut RawInput) {
        if !self.active {
            return;
        }
        input.events.retain(|event| match event {
            Event::Key {
                key: key @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight),
                pressed: true,
                modifiers: Modifiers::NONE,
                ..
            } => {
                self.pressed = Some(*key);
                false
            }
            _ => true,
        });
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let key = self.pressed.take();
        let ctx = ui.ctx();
        let layers: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
        let menu = layers
            .iter()
            .rposition(|l| l.order == Order::Foreground && Popup::is_id_open(ctx, l.id));
        let Some(menu) = menu else {
            self.active = false;
            return;
        };
        let focused = ctx.memory(|m| m.focused()).and_then(|id| item(ctx, id));
        // A submenu is a layer above the menu that opened it.
        let inside = focused.filter(|f| layers[menu..].contains(&f.layer));
        self.active = inside.as_ref().is_none_or(|f| !f.takes_arrows);
        if let Some(key) = key.filter(|_| self.active) {
            let layer = inside.as_ref().map_or(layers[menu], |f| f.layer);
            if let Some(next) = next(&items(ctx, layer), inside.as_ref(), key) {
                ctx.memory_mut(|m| m.request_focus(next));
                ctx.request_repaint();
            }
        }
    }
}

fn item(ctx: &Context, id: Id) -> Option<Item> {
    ctx.viewport(|v| v.this_pass.widgets.get(id).copied())
        .map(|w| Item {
            id,
            rect: w.rect,
            layer: w.layer_id,
            takes_arrows: w.sense.senses_drag(),
        })
}

/// What Tab would reach in one layer, except the layer's own background.
fn items(ctx: &Context, layer: LayerId) -> Vec<Item> {
    let background = layer.id.with("move");
    ctx.viewport(|v| {
        v.this_pass
            .widgets
            .get_layer(layer)
            .filter(|w| w.enabled && w.sense.is_focusable() && w.id != background)
            .map(|w| Item {
                id: w.id,
                rect: w.rect,
                layer,
                takes_arrows: w.sense.senses_drag(),
            })
            .collect()
    })
}

/// The nearest item in the direction of `key`. Up and Down wrap around.
fn next(items: &[Item], from: Option<&Item>, key: Key) -> Option<Id> {
    let by = |score: &dyn Fn(&Item) -> f32| {
        items
            .iter()
            .filter(|i| from.is_none_or(|f| f.id != i.id))
            .min_by(|a, b| score(a).total_cmp(&score(b)))
            .map(|i| i.id)
    };
    let nearest = |ahead: &dyn Fn(&Item) -> f32, across: &dyn Fn(&Item) -> f32| {
        items
            .iter()
            .filter(|i| ahead(i) > 0.)
            .min_by(|a, b| {
                let score = |i: &Item| ahead(i) + across(i) * 0.01;
                score(a).total_cmp(&score(b))
            })
            .map(|i| i.id)
    };
    let Some(from) = from else {
        return match key {
            Key::ArrowDown => by(&|i| i.rect.top()),
            Key::ArrowUp => by(&|i| -i.rect.bottom()),
            _ => None,
        };
    };
    let (at, half) = (from.rect.center(), from.rect.size() * 0.5);
    let dx = |i: &Item| (i.rect.center().x - at.x).abs();
    let same_row = |i: &Item| (i.rect.center().y - at.y).abs() < half.y;
    match key {
        Key::ArrowDown => {
            nearest(&|i| i.rect.center().y - at.y - half.y, &dx).or_else(|| by(&|i| i.rect.top()))
        }
        Key::ArrowUp => nearest(&|i| at.y - half.y - i.rect.center().y, &dx)
            .or_else(|| by(&|i| -i.rect.bottom())),
        Key::ArrowRight => nearest(
            &|i| {
                if same_row(i) {
                    i.rect.center().x - at.x
                } else {
                    0.
                }
            },
            &|_| 0.,
        ),
        _ => nearest(
            &|i| {
                if same_row(i) {
                    at.x - i.rect.center().x
                } else {
                    0.
                }
            },
            &|_| 0.,
        ),
    }
}

#[cfg(test)]
#[path = "menu_keys_tests.rs"]
mod tests;
