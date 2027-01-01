use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

pub(super) fn upload(
    ctx: &egui::Context,
    existing: Option<TextureHandle>,
    label: &str,
    size: [usize; 2],
    rgba: &[u8],
) -> TextureHandle {
    let image = ColorImage::from_rgba_unmultiplied(size, rgba);
    if let Some(mut texture) = existing {
        if texture.size() == size {
            // egui-wgpu reuses the Metal texture and its bind group for subimage writes.
            texture.set_partial([0, 0], image, TextureOptions::LINEAR);
        } else {
            texture.set(image, TextureOptions::LINEAR);
        }
        texture
    } else {
        ctx.load_texture(label, image, TextureOptions::LINEAR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_sized_uploads_keep_the_texture_allocation() {
        let ctx = egui::Context::default();
        let texture = upload(&ctx, None, "fit", [2, 1], &[0; 8]);
        let id = texture.id();
        let flush = || ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta;
        assert!(flush()
            .set
            .iter()
            .any(|(key, delta)| *key == id && delta.pos.is_none()));

        let texture = upload(&ctx, Some(texture), "fit", [2, 1], &[255; 8]);
        assert_eq!(texture.id(), id);
        assert!(flush()
            .set
            .iter()
            .any(|(key, delta)| *key == id && delta.pos == Some([0, 0])));

        let texture = upload(&ctx, Some(texture), "fit", [1, 1], &[255; 4]);
        assert_eq!(texture.id(), id);
        assert!(flush()
            .set
            .iter()
            .any(|(key, delta)| *key == id && delta.pos.is_none()));
    }
}
