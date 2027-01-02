//! User crop and orientation changes preserve recipe geometry on image content.

use crate::geometry::{apply_orientation_plane, remap_crop};
use crate::{Crop, DevelopSettings, MaskGeometry, Orientation};

/// Pin legacy mask coordinates to the crop in which they are currently expressed.
/// This is also needed before displaying an uncropped editing preview.
pub fn anchor_masks(settings: &mut DevelopSettings) {
    let anchor = settings.crop.unwrap_or_default();
    for component in settings
        .masks
        .iter_mut()
        .flat_map(|mask| &mut mask.components)
    {
        component.anchor.get_or_insert(anchor);
    }
}

/// Change the visible crop without moving masks whose legacy coordinates
/// are still expressed in the current crop.
pub fn set_recipe_crop(settings: &mut DevelopSettings, crop: Option<Crop>) {
    if settings.crop != crop {
        anchor_masks(settings);
        settings.crop = crop;
    }
}

/// Restore the camera orientation and full-frame crop while preserving masks.
pub fn reset_geometry(settings: &mut DevelopSettings) {
    let inverse = match settings.orientation.unwrap_or_default() {
        Orientation::Rotate90 => Orientation::Rotate270,
        Orientation::Rotate270 => Orientation::Rotate90,
        other => other, // All other D4 transforms are self-inverse.
    };
    orient_recipe(settings, inverse);
    settings.orientation = None;
    set_recipe_crop(settings, None);
}

/// Compose a user orientation override and preserve the content selected by
/// the crop and by every mask, including stored coverage rasters.
pub fn orient_recipe(settings: &mut DevelopSettings, delta: Orientation) {
    if delta == Orientation::Normal {
        return;
    }
    anchor_masks(settings);
    let current = settings.orientation.unwrap_or_default();
    let next = current.then(delta);
    settings.orientation = (next != Orientation::Normal).then_some(next);
    settings.crop = settings.crop.map(|crop| remap_crop(crop, delta));
    for component in settings
        .masks
        .iter_mut()
        .flat_map(|mask| &mut mask.components)
    {
        component.anchor = component.anchor.map(|crop| remap_crop(crop, delta));
        remap_geometry(&mut component.geometry, delta);
    }
}

fn point([x, y]: [f32; 2], delta: Orientation) -> [f32; 2] {
    let mapped = remap_crop(
        Crop {
            x,
            y,
            width: 0.0,
            height: 0.0,
            angle: 0.0,
        },
        delta,
    );
    [mapped.x, mapped.y]
}

fn remap_geometry(geometry: &mut MaskGeometry, delta: Orientation) {
    match geometry {
        MaskGeometry::Brush { strokes } => {
            for stamp in strokes.iter_mut().flat_map(|stroke| &mut stroke.points) {
                stamp.pos = point(stamp.pos, delta);
            }
        }
        MaskGeometry::Linear { start, end } => {
            *start = point(*start, delta);
            *end = point(*end, delta);
        }
        MaskGeometry::Radial { center, angle, .. } => {
            *center = point(*center, delta);
            let (sin, cos) = angle.to_radians().sin_cos();
            let (transpose, flip_x, flip_y) = delta.decompose();
            let (mut x, mut y) = if transpose { (sin, cos) } else { (cos, sin) };
            if flip_x {
                x = -x;
            }
            if flip_y {
                y = -y;
            }
            *angle = y.atan2(x).to_degrees();
        }
        MaskGeometry::Rect { min, max, .. } => {
            let [ax, ay] = point(*min, delta);
            let [bx, by] = point(*max, delta);
            *min = [ax.min(bx), ay.min(by)];
            *max = [ax.max(bx), ay.max(by)];
        }
        MaskGeometry::Raster {
            width,
            height,
            data,
            ..
        } => {
            remap_raster(width, height, data, delta);
        }
    }
}

fn remap_raster(width: &mut u32, height: &mut u32, data: &mut Vec<u8>, delta: Orientation) {
    let (w, h) = (*width as usize, *height as usize);
    let Some(len) = w.checked_mul(h) else {
        return;
    };
    if w == 0 || h == 0 || data.len() < len {
        return;
    }
    // The renderer uses the leading w*h coverage samples. Preserve any
    // trailing bytes in a legacy raster while transforming that coverage.
    let (mut mapped, nw, nh) = apply_orientation_plane(&data[..len], w, h, delta);
    mapped.extend_from_slice(&data[len..]);
    *width = nw as u32;
    *height = nh as u32;
    *data = mapped;
}

#[cfg(test)]
#[path = "orientation_edit_tests.rs"]
mod tests;
