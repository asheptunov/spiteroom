use super::*;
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
    Undo,
    Redo,
    Previous,
    Next,
}
pub(super) const SIDES: [Side; 4] = [Side::Left, Side::Top, Side::Right, Side::Bottom];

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
impl Side {
    pub(super) fn direction(self) -> Self {
        match self {
            Self::Masks | Self::Versions => Self::Left,
            Self::Crop | Self::Detail => Self::Right,
            Self::Undo | Self::Redo => Self::Top,
            Self::Previous | Self::Next => Self::Bottom,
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
            Self::Crop if masking => "Crop · Whole image",
            Self::Crop => "Crop & Geometry",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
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
