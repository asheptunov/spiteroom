use super::*;

fn gpu(model: u32) -> Gpu {
    Gpu {
        name: format!("Adapter {model}"),
        vendor: 1,
        device: model,
        bus: String::new(),
    }
}

#[test]
fn only_capable_display_devices_can_run_slider_previews() {
    use DeviceType::*;
    assert!(eligible(IntegratedGpu, Backend::Metal, true));
    assert!(eligible(DiscreteGpu, Backend::Dx12, true));
    assert!(!eligible(DiscreteGpu, Backend::Dx12, false));
    assert!(!eligible(DiscreteGpu, Backend::Gl, true));
    assert!(!eligible(Cpu, Backend::Dx12, true));
}

#[test]
fn manual_selection_tracks_the_device_and_recovers_when_missing_or_lost() {
    let devices = [
        Candidate {
            index: 0,
            gpu: None,
            rank: (0, 1),
        },
        Candidate {
            index: 1,
            gpu: Some(gpu(1)),
            rank: (1, 0),
        },
        Candidate {
            index: 2,
            gpu: Some(gpu(2)),
            rank: (0, 0),
        },
    ];
    let mut h = Hardware::default();
    assert_eq!(pick(&devices, &Choice::Auto, &mut h), Some(2));
    assert_eq!(h.devices, vec![gpu(1), gpu(2)]);
    let manual = Choice::Gpu(gpu(1));
    assert_eq!(pick(&devices, &manual, &mut h), Some(1));
    assert!(!h.auto_selected);
    assert_eq!(pick(&devices[2..], &manual, &mut h), Some(2));
    h.recovery = true;
    assert_eq!(pick(&devices, &manual, &mut h), Some(2));
    assert_eq!(pick(&[], &manual, &mut h), None);
    let ctx = Context::default();
    h.active = Some(gpu(2));
    install(&ctx, h, Choice::Auto);
    assert!(!preview_enabled(&ctx));
}

#[test]
fn cpu_is_immediate_and_a_late_success_cannot_clear_a_failed_check() {
    let ctx = Context::default();
    assert!(!preview_enabled(&ctx));
    enable_for_test(&ctx);
    let mut edit = Edit {
        saved: Choice::Auto,
        draft: Choice::Cpu,
    };
    assert!(preview_enabled(&ctx));
    edit.apply(&ctx).unwrap();
    assert_eq!(load(), Choice::Cpu);
    assert!(!preview_enabled(&ctx));
    edit.draft = Choice::Auto;
    edit.apply(&ctx).unwrap();
    assert!(preview_enabled(&ctx));
    report_preview(&ctx, PreviewStatus::Cpu);
    assert!(preview_enabled(&ctx));
    report_preview(&ctx, PreviewStatus::Failed);
    report_preview(&ctx, PreviewStatus::Gpu);
    assert!(!preview_enabled(&ctx));
    edit.draft = Choice::Gpu(gpu(1));
    edit.apply(&ctx).unwrap();
    assert_eq!(load(), Choice::Gpu(gpu(1)));
    assert!(!preview_enabled(&ctx));
}
