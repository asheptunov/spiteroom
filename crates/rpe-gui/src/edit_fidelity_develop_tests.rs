//! #528: what Develop shows, and which late renders it refuses. Requests are
//! captured and rendered by the real worker on this thread, so the test decides
//! when each answer arrives.

use std::sync::mpsc::{self, Receiver, Sender};

use super::tests::headless;
use super::worker::{worker_loop_cached, Caches};
use super::*;
use crate::edit_fidelity_fixture::*;

const ID: AssetId = 1;

/// The worker's answers to one captured request.
fn serve(request: Request) -> Vec<Response> {
    let (tx, rx) = mpsc::channel();
    let (results, responses) = mpsc::channel();
    tx.send(request).unwrap();
    drop(tx);
    worker_loop_cached(rx, results, Context::default(), Caches::default());
    responses.try_iter().collect()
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
