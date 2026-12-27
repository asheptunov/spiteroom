use super::*;
use crate::develop_preview::denoise_tests::{caches, request};
use rpe_core::test_support::plain_v2;

const PROXY: usize = 8;
const FIT: usize = 4;

fn v2() -> DevelopSettings {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit
}

/// A sensor treated as large.
fn large() -> worker::Caches {
    worker::Caches {
        quick_from: Some(0),
        ..caches(640, true)
    }
}

/// Cache the head this edit would leave behind at `scale`.
fn keep_head(cached: &mut worker::Caches, edit: &DevelopSettings, scale: usize) {
    let raw = Arc::clone(&cached.decoded.as_ref().unwrap().2);
    let params = RenderParams {
        downsample: scale,
        ..Default::default()
    };
    let head = CpuRenderer::default()
        .working_image_for_settings(&raw, &params, edit, None)
        .unwrap();
    cached.heads.push((1, scale, head));
}

fn stage(scale: usize, plain: bool, transient: bool) -> Stage {
    Stage {
        scale,
        plain,
        transient,
    }
}

#[test]
fn a_fitted_photo_shows_a_full_size_picture_until_fine_detail_is_ready() {
    let mut cached = large();
    let req = request(v2());
    let quick = [stage(PROXY, true, true), stage(FIT, true, true)];
    assert_eq!(stages(&cached, &req, PROXY, FIT, false), quick);
    // A small preview has no separate proxy, and still needn't wait.
    assert_eq!(stages(&cached, &req, FIT, FIT, false), quick[1..]);
    keep_head(&mut cached, &req.settings, FIT);
    assert_eq!(stages(&cached, &req, PROXY, FIT, false), quick[..1]);
}

#[test]
fn a_photo_opened_at_native_zoom_does_not_wait_for_its_surroundings() {
    let mut cached = large();
    let mut req = request(v2());
    req.window = Some((0, 0, 32, 32));
    let one = |cached: &worker::Caches, req: &Request| stages(cached, req, PROXY, 1, true);
    assert_eq!(one(&cached, &req), [stage(PROXY, true, false)]);
    req.mask_overlay = Some(0);
    assert_eq!(one(&cached, &req), [stage(PROXY, false, false)]);
    req.mask_overlay = None;
    keep_head(&mut cached, &req.settings, FIT);
    assert_eq!(one(&cached, &req), [stage(PROXY, false, false)]);
}

#[test]
fn small_sensors_and_edits_without_fine_detail_keep_one_proxy() {
    let small = request(v2());
    let proxy = [stage(PROXY, true, true)];
    assert_eq!(stages(&caches(640, true), &small, PROXY, FIT, false), proxy);
    let cached = large();
    let mut plain = DevelopSettings::default();
    plain_v2(&mut plain);
    for edit in [DevelopSettings::default(), plain] {
        let req = request(edit);
        assert_eq!(
            stages(&cached, &req, PROXY, FIT, false),
            [stage(PROXY, false, false)]
        );
        assert_eq!(stages(&cached, &req, FIT, FIT, false), []);
    }
}
