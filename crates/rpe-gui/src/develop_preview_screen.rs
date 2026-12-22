use super::*;

type Photo = (
    RenderedImage,
    Option<Vec<u8>>,
    Option<(usize, RenderedMaskCoverage)>,
);

/// Fit and native windows use the same two outputs. Only the photo gets a
/// screen transform. Scopes and sampled edits always use the original sRGB.
pub(super) fn photo(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Option<rpe_core::render::viewport::Window>,
    req: &Request,
) -> rpe_core::Result<Option<Photo>> {
    let cancel = Some(req.cancel.as_ref());
    // A queued request may outlive the selected mask. A deleted mask
    // suppresses the overlay only, never the photo.
    if let Some(index) = req.mask_overlay.filter(|&i| i < settings.masks.len()) {
        use rpe_core::render::{render_mask_preview, viewport, OutputTransform};
        let transform = req.screen.as_ref().map(converter);
        let output = transform.as_ref().map(|f| f as &OutputTransform<'_>);
        let preview = match window {
            Some(w) => viewport::render_mask_checked(
                renderer,
                head,
                raw,
                settings,
                (w, index),
                output,
                cancel,
            ),
            None => render_mask_preview(renderer, head, raw, settings, index, output, cancel),
        }?;
        return Ok(preview.map(|p| (p.image, p.screen.map(|s| s.rgba), Some((index, p.coverage)))));
    }
    if let Some(transform) = &req.screen {
        let pair = rpe_core::render::render_preview_pair(
            renderer,
            head,
            raw,
            settings,
            window,
            &converter(transform),
            cancel,
        )?;
        return Ok(pair.map(|(image, display)| (image, Some(display.rgba), None)));
    }
    let image = match window {
        Some(w) => {
            rpe_core::render::viewport::render_checked(renderer, head, raw, settings, w, cancel)
        }
        None => renderer.render_working_checked(head, raw, settings, cancel),
    }?;
    Ok(image.map(|image| (image, None, None)))
}

/// A screen change supersedes even a queued response to the same recipe.
/// Clear both dormant and active lanes before poll can accept that response.
pub(crate) fn set_screen(preview: &mut LivePreview, transform: Option<rpe_icc::Transform>) {
    if let Some(cancel) = preview.cancel.take() {
        cancel.store(true, Ordering::Relaxed);
    }
    preview.generation = preview.generation.wrapping_add(1);
    preview.in_flight = false;
    preview.invalidate();
    preview.texture = None;
    preview.shown = None;
    preview.shown_rgba = None;
    preview.native = Default::default();
    preview.shown_downsample = None;
    preview.shown_mask_overlay = None;
    preview.histogram = None;
    preview.status.error = None;
    preview.status.screen = transform;
}

pub(super) fn converter(
    transform: &rpe_icc::Transform,
) -> impl Fn(&[f32], &mut [f32]) -> rpe_core::Result<()> + Sync + '_ {
    move |src, dst| {
        transform
            .apply(src, dst)
            .map_err(|e| rpe_core::CoreError::OutputColor(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::headless;
    use super::*;

    #[test]
    fn switch_cancels_a_stale_response_and_bypasses_resolution_reuse() {
        let (mut lane, requests, responses) = headless();
        let path = Path::new("input.dng");
        let ctx = Context::default();
        let update = |p: &mut LivePreview| {
            p.update(
                &ctx,
                1,
                1,
                path,
                &DevelopSettings::default(),
                PreviewOptions {
                    downsample: Some(2),
                    ..Default::default()
                },
            );
        };
        update(&mut lane);
        let old = requests.recv().unwrap();
        let send = |generation| {
            let image = RenderedImage {
                width: 1,
                height: 1,
                rgba: vec![20, 25, 30, 255],
            };
            let hist = image.histogram(256);
            responses
                .send(Response {
                    generation,
                    result: Ok(native::Frame::Whole((image, hist, 1, None, None), (1, 1))),
                    render_ms: 1.,
                    finished: true,
                    status_only: false,
                    short_white: None,
                    denoise: DenoiseStatus::Off,
                })
                .unwrap();
        };
        send(old.generation);
        update(&mut lane);
        assert!(lane.texture_for(1, 1, path).is_some());
        send(old.generation);
        let profile =
            rpe_icc::Profile::from_bytes(&moxcms::ColorProfile::new_srgb().encode().unwrap())
                .unwrap();
        set_screen(
            &mut lane,
            Some(
                rpe_icc::Transform::display(&profile, rpe_icc::Intent::RelativeColorimetric)
                    .unwrap(),
            ),
        );
        assert!(old.cancel.load(Ordering::Relaxed));
        update(&mut lane);
        assert!(lane.texture_for(1, 1, path).is_none());
        assert!(lane.rgba_for(1, 1, path).is_none());
        let managed = requests.recv().unwrap();
        assert!(managed.screen.is_some());
        lane.status.pending = Some(recovery::Pending::for_request(
            &managed,
            DenoiseAction::Retry(None),
        ));
        update(&mut lane);
        assert!(requests.recv().unwrap().screen.is_some());
        set_screen(&mut lane, None);
        update(&mut lane);
        assert!(requests.recv().unwrap().screen.is_none());
    }
}
