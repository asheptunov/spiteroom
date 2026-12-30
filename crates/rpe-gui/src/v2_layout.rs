use super::*;
// Indexed by context (gallery, editor), then Side. Keep active hover state ephemeral.
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Layout {
    pins: [[bool; 8]; 2],
    // Keep the two fixed-width arrays compatible with existing settings.
    add_pinned: bool,
    /// Photos moved from the left lens to the bottom one, and Info with the
    /// ratings took its place (#690). Unset in layouts saved before that.
    #[serde(default)]
    photos_below: bool,
    add_size: Option<[f32; 2]>,
    sizes: [[Option<[f32; 2]>; 8]; 2],
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            pins: Default::default(),
            add_pinned: false,
            photos_below: true,
            add_size: None,
            sizes: Default::default(),
        }
    }
}
fn layout_key() -> Id {
    key().with("layout-v1")
}
impl Layout {
    pub(crate) fn current(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp(layout_key()).unwrap_or_default())
    }
    #[cfg(test)]
    fn info_and_photos_pinned(&self) -> [bool; 2] {
        [Side::Left, Side::Bottom].map(|side| self.pins[1][side as usize])
    }
    pub(crate) fn restore(mut self, ctx: &Context) {
        self.pins[0][4..].fill(false);
        self.pins[1][Side::Crop as usize] = false;
        if !std::mem::replace(&mut self.photos_below, true) {
            let (left, bottom) = (Side::Left as usize, Side::Bottom as usize);
            self.pins[1].swap(left, bottom);
            self.sizes[1][left] = None;
            self.sizes[1][bottom] = None;
        }
        // One panel to a side. A layout saved before Info moved to the left
        // can hold it there together with Masks or Versions.
        if self.pins[1][Side::Masks as usize] || self.pins[1][Side::Versions as usize] {
            self.pins[1][Side::Left as usize] = false;
        }
        ctx.data_mut(|d| {
            for (mode, sizes) in self.sizes.iter().enumerate() {
                for (&side, size) in PHOTO.iter().zip(sizes) {
                    let id = side.id().with(("panel dimensions", mode == 1));
                    if let Some([x, y]) = size {
                        d.insert_temp(id, vec2(x.clamp(180., 860.), y.clamp(90., 4000.)));
                    } else {
                        d.remove::<Vec2>(id);
                    }
                }
            }
            let id = Side::Add.id().with(("panel dimensions", false));
            if let Some([x, y]) = self.add_size {
                d.insert_temp(id, vec2(x.clamp(180., 860.), y.clamp(90., 4000.)));
            } else {
                d.remove::<Vec2>(id);
            }
            d.insert_temp(layout_key(), self);
            d.remove::<bool>(key().with("mode"));
        });
    }
}
/// Take the pins from the saved layout on the next frame.
pub(super) fn reload(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<bool>(key().with("mode")));
}
pub(super) fn enter(ctx: &Context, photo: bool, s: &mut Reveal) {
    let mode = key().with("mode");
    let changed = ctx.data_mut(|d| {
        let last = d.get_temp::<bool>(mode);
        d.insert_temp(mode, photo);
        last != Some(photo)
    });
    if changed {
        let l = Layout::current(ctx);
        s.pinned[..8].copy_from_slice(&l.pins[usize::from(photo)]);
        s.pinned[Side::Add as usize] = !photo && l.add_pinned;
        if photo && s.active == Some(Side::Add) {
            s.dismiss(Side::Add);
        }
    }
}
/// The state that the next pass over this screen starts from.
pub(super) fn upcoming(ctx: &Context, mode: Mode) -> Reveal {
    if mode == Mode::Import {
        return ctx
            .data(|d| d.get_temp(key().with("import")))
            .unwrap_or_default();
    }
    let photo = mode == Mode::Photo;
    let mut s = state(ctx);
    if ctx.data(|d| d.get_temp::<bool>(key().with("mode"))) != Some(photo) {
        let pins = Layout::current(ctx).pins[usize::from(photo)];
        s.pinned[..8].copy_from_slice(&pins);
    }
    s
}
pub(super) fn record(ctx: &Context, photo: bool, pins: [bool; 9]) {
    let mode = usize::from(photo);
    let mut layout = Layout::current(ctx);
    layout.pins[mode].copy_from_slice(&pins[..8]);
    if !photo {
        layout.add_pinned = pins[Side::Add as usize];
        layout.add_size = ctx.data(|d| {
            d.get_temp::<Vec2>(Side::Add.id().with(("panel dimensions", false)))
                .map(|v| [v.x, v.y])
        });
    }
    ctx.data_mut(|d| {
        for &side in &PHOTO[..8] {
            layout.sizes[mode][side as usize] = d
                .get_temp::<Vec2>(side.id().with(("panel dimensions", photo)))
                .map(|v| [v.x, v.y]);
        }
        d.insert_temp(layout_key(), layout);
    });
}
#[test]
fn older_layouts_keep_photos_and_ratings_pinned_where_they_moved() {
    let ctx = Context::default();
    let mut old = serde_json::to_value(Layout::default()).unwrap();
    old.as_object_mut().unwrap().remove("photos_below");
    old["pins"][1][Side::Left as usize] = true.into();
    old["sizes"][1][Side::Left as usize] = serde_json::json!([500., 700.]);
    let old: Layout = serde_json::from_value(old).unwrap();
    old.restore(&ctx);
    let moved = Layout::current(&ctx);
    assert_eq!(moved.info_and_photos_pinned(), [false, true]);
    assert!(moved.sizes[1][Side::Left as usize].is_none());
    // Only once.
    moved.restore(&ctx);
    let again = Layout::current(&ctx).info_and_photos_pinned();
    assert_eq!(again, [false, true]);
}
#[test]
fn separate_layouts_restore_and_reset() {
    let ctx = Context::default();
    let mut s = Reveal::default();
    let id = Side::Right.id().with(("panel dimensions", true));
    ctx.data_mut(|d| d.insert_temp(id, vec2(435., 260.)));
    s.pinned[2] = true;
    record(&ctx, true, s.pinned);
    let saved = Layout::current(&ctx);
    Layout::default().restore(&ctx);
    assert!(ctx.data(|d| d.get_temp::<Vec2>(id)).is_none());
    saved.restore(&ctx);
    enter(&ctx, false, &mut s);
    assert!(!s.open(Side::Right));
    enter(&ctx, true, &mut s);
    assert!(s.open(Side::Right));
    assert_eq!(ctx.data(|d| d.get_temp::<Vec2>(id)).unwrap().y, 260.);
}
