use super::*;
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Gallery,
    Photo,
    Import,
}
impl From<bool> for Mode {
    fn from(photo: bool) -> Self {
        if photo {
            Self::Photo
        } else {
            Self::Gallery
        }
    }
}

impl Mode {
    pub(super) fn sides(self) -> &'static [Side] {
        match self {
            Self::Gallery => &SIDES,
            Self::Photo => &PHOTO,
            Self::Import => &SIDES[..4],
        }
    }
    // Gallery and Import render on different layers in the opening frame.
    pub(super) fn widget(self, side: Side) -> Id {
        if self == Self::Import {
            side.id().with("import")
        } else {
            side.id()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Side {
    Left,
    Top,
    Right,
    Bottom,
    Masks,
    Versions,
    Crop,
    Detail,
    Add,
    Undo,
    Redo,
    Previous,
    Next,
}
pub(super) const SIDES: [Side; 8] = [
    Side::Left,
    Side::Top,
    Side::Right,
    Side::Bottom,
    Side::Undo,
    Side::Redo,
    Side::Add,
    Side::Next,
];

pub(super) const PHOTO: [Side; 12] = [
    Side::Left,
    Side::Top,
    Side::Right,
    Side::Bottom,
    Side::Masks,
    Side::Versions,
    Side::Crop,
    Side::Detail,
    Side::Undo,
    Side::Redo,
    Side::Previous,
    Side::Next,
];
pub(super) fn panels() -> impl Iterator<Item = Side> {
    PHOTO[..8].iter().copied().chain([Side::Add])
}
impl Side {
    pub(super) fn switches_tool(self, cropping: bool, masking: bool) -> bool {
        (cropping
            && matches!(
                self,
                Self::Right | Self::Detail | Self::Masks | Self::Versions | Self::Left
            ))
            || (masking && matches!(self, Self::Versions | Self::Left))
    }

    pub(super) fn tooltip_only(self, hover_open: bool, cropping: bool, masking: bool) -> bool {
        !hover_open
            || self.action().is_some()
            || self == Self::Crop
            || (cropping && matches!(self.direction(), Self::Left | Self::Right))
            || (masking && matches!(self, Self::Versions | Self::Left))
    }
    pub(super) fn direction(self) -> Self {
        match self {
            Self::Masks | Self::Versions => Self::Left,
            Self::Crop | Self::Detail => Self::Right,
            Self::Undo | Self::Redo => Self::Top,
            Self::Previous | Self::Next | Self::Add => Self::Bottom,
            other => other,
        }
    }
    pub(super) fn action(self) -> Option<usize> {
        (self as usize).checked_sub(Self::Undo as usize)
    }
    pub(super) fn label(self, labels: [&str; 4], masking: bool) -> &str {
        match self {
            Self::Masks => "Masks",
            Self::Versions => "Versions",
            Self::Detail => "Detail",
            Self::Crop if masking => "Crop & Rotate · Whole image",
            Self::Crop => "Crop & Rotate",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Add => "Add",
            Self::Next if labels[0] == "Browse" => "Delete photos",
            Self::Previous => "Previous photo",
            Self::Next => "Next photo",
            other => labels[other as usize],
        }
    }

    pub(super) fn id(self) -> Id {
        Id::new(("v2 lens", self))
    }
    pub(super) fn anchor(self, outer: Rect, inner: Rect) -> Pos2 {
        let c = outer.center();
        match self {
            Self::Left => pos2((outer.left() + inner.left()) * 0.5, c.y),
            Self::Right => pos2((outer.right() + inner.right()) * 0.5, c.y),
            Self::Add => Self::Bottom.anchor(outer, inner),
            Self::Top => pos2(c.x, (outer.top() + inner.top()) * 0.5),
            Self::Bottom => pos2(c.x, (outer.bottom() + inner.bottom()) * 0.5),
            other => {
                let along = if matches!(
                    other,
                    Self::Masks | Self::Crop | Self::Undo | Self::Previous
                ) {
                    -67.
                } else {
                    67.
                };
                let dir = other.direction();
                dir.anchor(outer, inner)
                    + match dir {
                        Self::Left => vec2(4., along),
                        Self::Right => vec2(-4., along),
                        Self::Top => vec2(along, 4.),
                        _ => vec2(along, -4.),
                    }
            }
        }
    }
}
impl Reveal {
    pub(super) fn location(
        &self,
        ctx: &Context,
        side: Side,
        outer: Rect,
        inner: Rect,
        photo: bool,
    ) -> Pos2 {
        let mut at = side.anchor(outer, inner);
        let center = side.direction().anchor(outer, inner);
        let o = crate::v2::lenses::options(ctx);
        let mut delta = at - center;
        if !photo && side == Side::Bottom {
            delta = vec2(-67., -4.);
        }

        for x in [&mut delta.x, &mut delta.y] {
            if x.abs() == 4. {
                *x = x.signum() * o.depth as f32;
            }
            if x.abs() == 67. {
                *x = x.signum() * (67. + (o.size as f32 - 45.).max(0.));
            }
        }
        at = center + delta;
        if matches!(
            side,
            Side::Crop | Side::Detail | Side::Masks | Side::Versions
        ) {
            at = center + delta * arc_progress(ctx, photo);
        }
        if side.action().is_some() || (!photo && matches!(side, Side::Bottom | Side::Add)) {
            let distance: f32 = if !photo && side.direction() == Side::Top {
                250.
            } else if side.direction() == Side::Top {
                ctx.data(|d| {
                    d.get_temp::<f32>(Side::Top.id().with("scope width"))
                        .unwrap_or(320.)
                }) * 0.5
                    + 51.
            } else if !photo {
                320.
            } else {
                350.
            };
            let open = if !photo && side.direction() == Side::Bottom {
                (side != Side::Bottom && self.open(Side::Bottom))
                    || (side != Side::Add && self.open(Side::Add))
            } else {
                self.open(side.direction())
            };
            let t = ctx.animate_bool_with_time(
                side.id().with("spread"),
                open,
                if crate::v2::motion(ctx) { 0.18 } else { 0. },
            );
            let x = at.x - outer.center().x;
            if !photo && side == Side::Add {
                at.x -= distance.min(outer.width() * 0.5 - 30.) * t;
            } else {
                let edge = distance.min(outer.width() * 0.5 - 30.);
                at.x += x.signum() * (edge - x.abs()) * t;
            }
            let edge = distance.min(outer.width() * 0.5 - 30.);
            if edge < distance {
                at.y += if side.direction() == Side::Top {
                    t * 98.
                } else {
                    -t * 98.
                };
            }
        }
        at
    }
}
