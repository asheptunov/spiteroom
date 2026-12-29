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

#[test]
fn both_interfaces_apply_only_an_explicit_processor_choice() {
    use crate::smoke_helpers::{app_with_photos, settings_overlay_harness};
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;

    for (new_ui, theme) in [(false, egui::Theme::Dark), (true, egui::Theme::Light)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = app_with_photos(1);
        app.settings_flow.keymap_path = Some(dir.path().join("keybindings.txt"));
        app.settings_flow.settings_path = Some(dir.path().join("settings.json"));
        let mut h = settings_overlay_harness(app);
        h.ctx.set_theme(theme);
        crate::v2::enable(&h.ctx, new_ui);
        enable_for_test(&h.ctx);
        h.run_steps(12);
        h.get_by_label("Performance").click();
        h.run_steps(12);
        h.get_by_label("GPU available");
        h.get_by_label("After release");

        h.get_by_role(Role::ComboBox).focus();
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(5);
        h.get_by_label("CPU only");
        h.key_press(egui::Key::Escape);
        h.run_steps(5);
        assert!(!egui::Popup::is_any_open(&h.ctx));
        h.get_by_role(Role::ComboBox).click();
        h.run_steps(5);
        h.get_by_label("CPU only").click();
        h.run_steps(5);
        assert!(preview_enabled(&h.ctx));
        h.get_by_label("Apply").click();
        h.run_steps(5);
        assert!(!preview_enabled(&h.ctx));
        assert_eq!(load(), Choice::Cpu);

        h.get_by_role(Role::ComboBox).click();
        h.run_steps(5);
        h.get_by_label("Auto").click();
        h.run_steps(5);
        h.get_by_label("Cancel").click();
        h.run_steps(5);
        h.get_by_label("Discard").click();
        h.run_steps(5);
        assert!(h.state().overlays.settings.is_none());
        assert_eq!(load(), Choice::Cpu);
        assert!(!preview_enabled(&h.ctx));
    }
}

#[test]
fn a_saved_device_waits_for_restart_and_falls_back_if_unplugged() {
    let ctx = Context::default();
    let devices = |n| Hardware {
        active: Some(gpu(n)),
        devices: vec![gpu(1), gpu(2)],
        ..Default::default()
    };
    install(&ctx, devices(1), Choice::Auto);
    let mut edit = Edit {
        saved: Choice::Auto,
        draft: Choice::Gpu(gpu(2)),
    };
    edit.apply(&ctx).unwrap();
    assert!(!preview_enabled(&ctx));
    let after_restart = Context::default();
    install(&after_restart, devices(2), load());
    assert!(preview_enabled(&after_restart));
    let mut unplugged = devices(1);
    unplugged.devices.pop();
    install(&after_restart, unplugged, load());
    assert!(!preview_enabled(&after_restart));
    edit.draft = Choice::Auto;
    edit.apply(&after_restart).unwrap();
    assert!(preview_enabled(&after_restart));
}

#[test]
fn invalid_or_unwritable_preferences_never_displace_an_active_setting() {
    let ctx = Context::default();
    enable_for_test(&ctx);
    let file = path();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"invalid").unwrap();
    assert_eq!(load(), Choice::Auto);
    std::fs::create_dir(file.with_extension("tmp")).unwrap();
    let mut edit = Edit {
        saved: Choice::Auto,
        draft: Choice::Cpu,
    };
    assert!(edit.apply(&ctx).is_err());
    assert!(edit.dirty());
    assert!(preview_enabled(&ctx));
}

#[test]
fn only_macos_shortens_the_display_queue_and_keeps_vsync() {
    let options = Startup::new().options();
    let defaults = WgpuConfiguration::default();
    let expected = if cfg!(target_os = "macos") {
        Some(1)
    } else {
        defaults.desired_maximum_frame_latency
    };
    assert_eq!(options.desired_maximum_frame_latency, expected);
    assert_eq!(options.present_mode, defaults.present_mode);
}
