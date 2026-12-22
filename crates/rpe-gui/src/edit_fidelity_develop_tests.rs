//! #528: what Develop shows, and which late renders it refuses. Requests are
//! captured and rendered by the real worker on this thread, so the test decides
//! when each answer arrives.

use std::sync::mpsc::{self, Receiver, Sender};

use super::tests::headless;
use super::worker::{worker_loop_cached, Caches};
use super::*;
use crate::edit_fidelity_fixture::*;
use rpe_core::RenderedImage;

const ID: AssetId = 1;

/// The worker's answers to one captured request.
fn serve(request: Request) -> Vec<Response> {
    let (tx, rx) = mpsc::channel();
    let (results, responses) = mpsc::channel();
    tx.send(request).unwrap();
    // The request channel stays open until the final answer: a worker whose
    // UI has gone away stops after the proxy pass.
    let worker = std::thread::spawn(move || {
        worker_loop_cached(rx, results, Context::default(), Caches::default())
    });
    let mut answers: Vec<Response> = Vec::new();
    while !answers.last().is_some_and(|response| response.finished) {
        answers.push(responses.recv().expect("an answer"));
    }
    drop(tx);
    worker.join().unwrap();
    answers
}

struct Develop {
    preview: LivePreview,
    requests: Receiver<Request>,
    replies: Sender<Response>,
    ctx: Context,
    path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

fn develop() -> Develop {
    let dir = tempfile::tempdir().unwrap();
    let path = photo(dir.path());
    let (preview, requests, replies) = headless();
    Develop {
        preview,
        requests,
        replies,
        ctx: Context::default(),
        path,
        _dir: dir,
    }
}

impl Develop {
    fn update(
        &mut self,
        id: AssetId,
        version: i64,
        settings: &DevelopSettings,
        mask: Option<usize>,
    ) {
        self.preview.update(
            &self.ctx,
            id,
            version,
            &self.path,
            settings,
            PreviewOptions {
                mask_overlay: mask,
                ..Default::default()
            },
        );
    }

    fn deliver(&mut self, responses: Vec<Response>) {
        for response in responses {
            self.replies.send(response).unwrap();
        }
    }

    #[track_caller]
    fn assert_shown(&self, id: AssetId, version: i64, settings: &DevelopSettings) {
        let full = reference(&self.path, settings);
        let (w, h, rgba) = self
            .preview
            .rgba_for(id, version, &self.path)
            .expect("shown");
        assert_shows((w, h), rgba, (full.width, full.height), &full, FULL);
    }
}

#[test]
fn develop_shows_the_working_edit_in_fit_crop_and_masks() {
    let mut d = develop();
    let recipe = first_version();
    let uncropped = DevelopSettings {
        crop: None,
        ..recipe.clone()
    };
    for (settings, mask) in [(&recipe, None), (&uncropped, None), (&recipe, Some(0))] {
        d.update(ID, 1, settings, mask);
        let request = d.requests.try_recv().unwrap();
        d.deliver(serve(request));
        d.update(ID, 1, settings, mask);
        d.assert_shown(ID, 1, settings);
    }
    assert!(d.preview.mask_coverage_for(ID, 1, &d.path, 0).is_some());
}

/// The worker's answer to the latest request, kept for comparison and then
/// accepted by the preview.
fn answer(d: &mut Develop, ask: impl Fn(&mut Develop)) -> native::Frame {
    ask(d);
    let request = d.requests.try_recv().unwrap();
    let mut responses = serve(request);
    let last = responses.pop().expect("an answer");
    let generation = last.generation;
    let frame = last.result.expect("rendered");
    let again = Response {
        generation,
        result: Ok(clone_frame(&frame)),
        ..last
    };
    d.deliver(vec![again]);
    ask(d);
    frame
}

fn clone_frame(frame: &native::Frame) -> native::Frame {
    match frame {
        native::Frame::Whole(output, size) => native::Frame::Whole(output.clone(), *size),
        native::Frame::Patch(image, window, screen, mask) => {
            native::Frame::Patch(image.clone(), *window, screen.clone(), mask.clone())
        }
    }
}

/// The full-size render in the color of the file and of a managed display.
fn references(path: &Path, settings: &DevelopSettings) -> (RenderedImage, RenderedImage) {
    let file = reference(path, settings);
    let transform = display_p3();
    let convert = screen::converter(&transform);
    let raw = rpe_core::decode(path).unwrap();
    let display = rpe_core::CpuRenderer::default()
        .render_with_output(
            &raw,
            settings,
            &rpe_core::RenderParams::full(),
            None,
            Some(&convert),
        )
        .unwrap()
        .image;
    assert_ne!(display.rgba, file.rgba);
    (file, display)
}

fn display_p3() -> rpe_icc::Transform {
    let bytes = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    let profile = rpe_icc::Profile::from_bytes(&bytes).unwrap();
    rpe_icc::Transform::display(&profile, rpe_icc::Intent::RelativeColorimetric).unwrap()
}

/// The largest channel difference between `pixels` and the same region of `full`.
fn region_error(pixels: &[u8], (x, y, w, h): native::Window, full: &RenderedImage) -> u8 {
    assert_eq!(pixels.len(), w * h * 4);
    (0..h)
        .flat_map(|row| {
            let expected = &full.rgba[((y + row) * full.width + x) * 4..][..w * 4];
            pixels[row * w * 4..][..w * 4]
                .iter()
                .zip(expected)
                .map(|(a, b)| a.abs_diff(*b))
        })
        .max()
        .unwrap()
}

#[test]
fn fit_and_one_to_one_match_the_full_render_with_noise_reduction_on_a_managed_display() {
    let mut d = develop();
    d.path = enlarged_photo(d._dir.path(), 2);
    let settings = DevelopSettings {
        luma_nr: 60.,
        color_nr: 60.,
        ..first_version()
    };
    let (file, display) = references(&d.path, &settings);
    let without_nr = reference(&d.path, &first_version());
    assert_ne!(file.rgba, without_nr.rgba, "noise reduction is in effect");
    let full = egui::vec2(file.width as f32, file.height as f32);
    screen::set_screen(&mut d.preview, Some(display_p3()));
    let ask = |downsample, visible| {
        let settings = settings.clone();
        move |d: &mut Develop| {
            d.preview.update(
                &d.ctx,
                ID,
                1,
                &d.path,
                &settings,
                PreviewOptions {
                    downsample: Some(downsample),
                    visible,
                    ..Default::default()
                },
            );
        }
    };

    // Fit: half size.
    let fit = answer(&mut d, ask(2, None));
    let native::Frame::Whole((image, _, scale, _, device), size) = fit else {
        panic!("Fit draws the whole photo");
    };
    assert_eq!((scale, size), (2, (file.width, file.height)));
    let dims = (file.width / 2, file.height / 2);
    assert_shows(
        (image.width, image.height),
        &image.rgba,
        dims,
        &file,
        REDUCED,
    );
    let device = device.expect("screen pixels");
    assert_shows(dims, &device, dims, &display, REDUCED);

    // 1:1: a window of the full-size photo.
    let visible = ((300, 500, 80, 80), full);
    let zoomed = answer(&mut d, ask(1, Some(visible)));
    let native::Frame::Patch(image, window, device, _) = zoomed else {
        panic!("1:1 draws a window");
    };
    assert!(window.2 < file.width && window.3 < file.height);
    let error = region_error(&image.rgba, window, &file);
    assert!(error <= 1, "1:1 differs from the full render by {error}");
    let error = region_error(&device.expect("screen pixels"), window, &display);
    assert!(error <= 1, "1:1 on screen differs by {error}");
    let base = d.preview.texture_for(ID, 1, &d.path).expect("shown").id();
    let photo = egui::Rect::from_min_size(egui::Pos2::ZERO, full);
    let (_, drawn) = native::patch_for(&d.preview, base, photo).expect("drawn");
    let (x, y, w, h) = window;
    assert_eq!(
        (drawn.min, drawn.size()),
        (
            egui::pos2(x as f32, y as f32),
            egui::vec2(w as f32, h as f32)
        )
    );
}

/// Ask for `before`, then for `after`; answer the first request last.
fn late_answer_is_ignored(after: (AssetId, i64, DevelopSettings)) {
    let mut d = develop();
    let before = first_version();
    d.update(ID, 1, &before, None);
    let old = d.requests.try_recv().unwrap();
    let (id, version, settings) = after;
    d.update(id, version, &settings, None);
    let new = d.requests.try_recv().unwrap();
    assert!(old.cancel.load(Ordering::Relaxed));
    // A worker may already have finished before it saw the cancellation.
    old.cancel.store(false, Ordering::Relaxed);
    let old = serve(old);
    assert!(!old.is_empty());
    let new = serve(new);
    d.deliver(new);
    d.update(id, version, &settings, None);
    d.deliver(old);
    d.update(id, version, &settings, None);
    d.assert_shown(id, version, &settings);
}

#[test]
fn a_late_render_is_ignored_after_navigation() {
    late_answer_is_ignored((ID + 1, 2, second_version()));
}

#[test]
fn a_late_render_is_ignored_after_a_version_switch() {
    late_answer_is_ignored((ID, 2, second_version()));
}

#[test]
fn a_late_render_is_ignored_after_an_edit_or_undo() {
    // Undo reaches the preview as another change of settings.
    late_answer_is_ignored((ID, 1, second_version()));
}

#[test]
fn another_photo_or_version_never_shows_the_previous_render() {
    let mut d = develop();
    let recipe = first_version();
    d.update(ID, 1, &recipe, None);
    let request = d.requests.try_recv().unwrap();
    d.deliver(serve(request));
    d.update(ID, 1, &recipe, None);
    d.assert_shown(ID, 1, &recipe);
    assert!(d.preview.texture_for(ID + 1, 2, &d.path).is_none());
    assert!(d.preview.texture_for(ID, 2, &d.path).is_none());
}
