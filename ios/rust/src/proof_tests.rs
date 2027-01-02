use super::*;

fn srgb() -> Vec<u8> {
    moxcms::ColorProfile::new_srgb().encode().unwrap()
}

#[test]
fn invalid_replacement_preserves_current_proof() {
    let mut proof = Proof::default();
    let Ok(Prepared::Replace(selected)) =
        prepare_profile("RGB.icc".into(), &srgb(), Intent::RelativeColorimetric)
    else {
        panic!("valid RGB proof required");
    };
    assert!(proof.activate(selected));
    let ctx = egui::Context::default();
    proof.prepare(&ctx, |_| {
        prepare_profile("bad.icc".into(), &[0; 132], Intent::RelativeColorimetric)
    });
    for _ in 0..100 {
        if proof.pending.is_none() {
            break;
        }
        assert!(!proof.poll(&ctx));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(proof.error.is_some());
    assert_eq!(proof.choice.selected.as_ref().unwrap().name, "RGB.icc");
    assert!(proof.choice.transform().is_some());
}

fn one_intent_profile() -> Vec<u8> {
    use moxcms::{ColorProfile, LutDataType, LutStore, LutType, LutWarehouse, Matrix3d};
    fn table(color: [u16; 3]) -> LutWarehouse {
        let curve = LutStore::Store16([0, u16::MAX].repeat(3));
        LutWarehouse::Lut(LutDataType {
            num_input_channels: 3,
            num_output_channels: 3,
            num_clut_grid_points: 2,
            matrix: Matrix3d::IDENTITY,
            num_input_table_entries: 2,
            num_output_table_entries: 2,
            input_table: curve.clone(),
            clut_table: LutStore::Store16(color.repeat(8)),
            output_table: curve,
            lut_type: LutType::Lut16,
        })
    }
    let mut profile = ColorProfile::new_srgb();
    profile.lut_b_to_a_perceptual = Some(table([16384, 32768, 49152]));
    profile.lut_a_to_b_colorimetric = Some(table([0; 3]));
    profile.encode().unwrap()
}

#[test]
fn one_intent_profile_requires_explicit_confirmation() {
    let mut proof = Proof::default();
    let ctx = egui::Context::default();
    proof.prepare(&ctx, |_| {
        prepare_profile(
            "Output.icm".into(),
            &one_intent_profile(),
            Intent::RelativeColorimetric,
        )
    });
    for _ in 0..100 {
        if proof.pending.is_none() {
            break;
        }
        assert!(!proof.poll(&ctx));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(proof.choice.transform().is_none());
    let proposed = proof.offer.take().unwrap();
    assert_eq!(proposed.intent, Intent::Perceptual);
    proof.activate(proposed);
    assert!(proof.choice.transform().is_some());
    proof.choose_intent(&ctx, Intent::RelativeColorimetric);
    for _ in 0..100 {
        if proof.pending.is_none() {
            break;
        }
        assert!(!proof.poll(&ctx));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(proof.error.is_some());
    assert_eq!(proof.choice.intent(), Intent::Perceptual);
    assert!(proof.choice.transform().is_some());
    let oversized = tempfile::NamedTempFile::new().unwrap();
    oversized
        .as_file()
        .set_len(MAX_PROFILE_BYTES as u64 + 1)
        .unwrap();
    let Err(error) = read_profile_bytes(oversized.path()) else {
        panic!("oversized profile accepted");
    };
    assert!(error.contains("8 MiB"));
}

#[test]
fn proof_controls_toggle_and_clear_at_tablet_widths() {
    use eframe::egui::{pos2, vec2, Rect};
    for width in [240., 300., 600.] {
        let ctx = egui::Context::default();
        super::super::tablet::style(&ctx);
        let mut proof = Proof::default();
        let Ok(Prepared::Replace(selected)) = prepare_profile(
            "A very long synthetic output RGB.icc".into(),
            &srgb(),
            Intent::RelativeColorimetric,
        ) else {
            panic!("profile")
        };
        proof.activate(selected);
        let screen = Rect::from_min_size(pos2(0., 0.), vec2(width, 340.));
        let frame = |proof: &mut Proof, events| {
            let mut changed = ControlResult::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    changed = proof.controls(ui);
                },
            );
            (changed, output)
        };
        let point = |output: egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                        let p = text.visual_bounding_rect().center();
                        shape.clip_rect.contains(p).then_some(p)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label} at {width}"))
        };
        let output = frame(&mut proof, vec![]).1;
        assert!(screen.contains(point(output, "Choose…")));
        let show = point(frame(&mut proof, vec![]).1, "Show soft proof");
        let switch = pos2(width - 31., show.y);
        let click = |proof: &mut Proof, pos| {
            for pressed in [true, false] {
                frame(
                    proof,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut proof, switch);
        assert!(proof.choice.transform().is_none(), "{width}");
        // The same focused switch accepts keyboard activation.
        for pressed in [true, false] {
            frame(
                &mut proof,
                vec![egui::Event::Key {
                    key: egui::Key::Space,
                    physical_key: Some(egui::Key::Space),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert!(proof.choice.transform().is_some(), "{width}");
        let clear = point(frame(&mut proof, vec![]).1, "Clear proof");
        click(&mut proof, clear);
        assert!(proof.choice.selected.is_none());
    }
}

#[test]
fn stale_proof_frames_do_not_replace_current_display_or_edit_history() {
    use super::super::PreviewApp;
    use crate::render::{Preview, Timing};
    let ctx = egui::Context::default();
    let mut app = PreviewApp::from_path("synthetic.dng".into());
    app.edits.working_mut().exposure = 0.75;
    assert!(app.edits.commit());
    let edited = app.edits.working().clone();
    let Ok(Prepared::Replace(profile)) =
        prepare_profile("proof.icc".into(), &srgb(), Intent::RelativeColorimetric)
    else {
        panic!("valid profile")
    };
    app.proof.activate(profile);
    app.change_proof();
    assert_eq!(app.edits.working(), &edited);
    assert!(app.edits.can_undo());
    app.proof.min_id = 4;
    // A newer interactive edit relaxes exact-fit acceptance, but a result
    // queued before the proof change may never appear on the canvas.
    app.require_latest = false;
    let frame = |id, proof: bool| Preview {
        id,
        exposure: 0.75,
        contrast: 0.,
        as_shot: (5500., 0.),
        fine_detail_supported: true,
        width: 1,
        height: 1,
        full_width: 1,
        full_height: 1,
        oriented_size: (1, 1),
        crop: None,
        orientation: None,
        interactive: true,
        supports_native_detail: false,
        supports_reduced_detail: false,
        rgba: vec![255, 0, 0, 255],
        screen_rgba: proof.then(|| vec![100, 100, 0, 255]),
        mask_coverage: None,
        timing: Timing {
            cold_ms: None,
            slider_ms: None,
            peak_mib: None,
            issued_at: std::time::Instant::now(),
        },
    };
    app.accept(&ctx, frame(3, false));
    assert!(app.shown.is_none());
    app.accept(&ctx, frame(4, true));
    assert!(app.shown.unwrap().screen_proof);
    app.accept(&ctx, frame(3, false));
    assert_eq!(app.shown.unwrap().id, 4);
    assert!(app.edits.undo());
}

#[test]
fn pending_profile_preparation_follows_the_session_between_photos() {
    let ctx = egui::Context::default();
    let mut proof = Proof::default();
    proof.min_id = 12;
    proof.prepare(&ctx, |_| {
        prepare_profile("Output.icc".into(), &srgb(), Intent::RelativeColorimetric)
    });
    let mut next = proof.take_session();
    assert!(proof.pending.is_none());
    assert!(!proof.work_pending());
    assert!(next.work_pending());
    assert_eq!(next.min_id, 0);
    let started = std::time::Instant::now();
    while !next.poll(&ctx) {
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(next.choice.selected.as_ref().unwrap().name, "Output.icc");
    assert!(!next.work_pending());
}

#[test]
fn cancel_waiting_profile_allows_retry_and_rejects_late_lease() {
    use spiteroom_ios_bridge::{
        resolver::ReadableLease, AccessError, Lifecycle, Provider, Request,
    };
    use std::{
        path::PathBuf,
        sync::atomic::AtomicUsize,
        time::{Duration, Instant},
    };
    struct Lease {
        path: PathBuf,
        drops: Arc<AtomicUsize>,
    }
    impl ReadableLease for Lease {
        fn path(&self) -> &Path {
            &self.path
        }
    }
    impl Drop for Lease {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }
    struct Waiting {
        path: PathBuf,
        entered: mpsc::Sender<()>,
        drops: Arc<AtomicUsize>,
        late: bool,
    }
    impl Provider for Waiting {
        type Lease = Lease;
        fn acquire(&self, _: &[u8], _: &Path, request: &Request) -> Result<Lease, AccessError> {
            self.entered.send(()).unwrap();
            let start = Instant::now();
            while !request.cancelled() {
                assert!(start.elapsed() < Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.late {
                Ok(Lease {
                    path: self.path.clone(),
                    drops: self.drops.clone(),
                })
            } else {
                Err(AccessError::Cancelled)
            }
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("proof.icc");
    std::fs::write(&path, srgb()).unwrap();
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let other = lifecycle.request().unwrap();
    let ctx = egui::Context::default();
    let mut proof = Proof::default();
    let Ok(Prepared::Replace(selected)) =
        prepare_profile("Current.icc".into(), &srgb(), Intent::RelativeColorimetric)
    else {
        panic!("profile")
    };
    proof.activate(selected);
    for late in [false, true] {
        let (entered, acquisition) = mpsc::channel();
        let drops = Arc::new(AtomicUsize::new(0));
        let provider = Waiting {
            path: path.clone(),
            entered,
            drops: drops.clone(),
            late,
        };
        let request = lifecycle.request().unwrap();
        proof.prepare(&ctx, move |flag| {
            prepare_granted_profile(
                &provider,
                &[1],
                "Late.icc".into(),
                Intent::RelativeColorimetric,
                request,
                flag,
            )
        });
        acquisition.recv_timeout(Duration::from_secs(2)).unwrap();
        proof.cancel_preparation();
        let start = Instant::now();
        while proof.pending.is_some() {
            assert!(!proof.poll(&ctx));
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(proof.choice.selected.as_ref().unwrap().name, "Current.icc");
        assert!(proof.error.is_none());
        assert!(!other.cancelled());
        assert_eq!(drops.load(Ordering::Relaxed), usize::from(late));
    }
    proof.prepare(&ctx, |_| {
        prepare_profile("Retry.icc".into(), &srgb(), Intent::RelativeColorimetric)
    });
    let start = Instant::now();
    while !proof.poll(&ctx) {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(proof.choice.selected.as_ref().unwrap().name, "Retry.icc");
}
