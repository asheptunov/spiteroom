//! Share eframe's display device for brief Develop previews. The selection
//! belongs to this computer, separately from photos and roaming preferences.
use eframe::{
    egui_wgpu::{WgpuConfiguration, WgpuSetup},
    wgpu::{Adapter, AdapterInfo, Backend, DeviceType, DownlevelFlags, PowerPreference, Surface},
};
use egui::{Context, Id};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[cfg(test)]
#[path = "graphics_previews_tests.rs"]
mod tests;
#[path = "graphics_performance_ui.rs"]
mod ui;

/// Match by hardware across launches, even if enumeration order or drivers change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Gpu {
    name: String,
    vendor: u32,
    device: u32,
    bus: String,
}

impl Gpu {
    fn from_info(info: &AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            vendor: info.vendor,
            device: info.device,
            bus: info.device_pci_bus_id.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Choice {
    #[default]
    Auto,
    Cpu,
    Gpu(Gpu),
}

fn path() -> PathBuf {
    crate::app_paths::data_dir().join("preview_processor.json")
}

fn load() -> Choice {
    std::fs::read(path())
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

#[derive(Default)]
struct Hardware {
    devices: Vec<Gpu>,
    active: Option<Gpu>,
    display: String,
    auto_selected: bool,
    glow: bool,
    recovery: bool,
}

pub(crate) struct Startup {
    choice: Choice,
    hardware: Arc<Mutex<Hardware>>,
}

impl Startup {
    pub(crate) fn new() -> Self {
        Self {
            choice: load(),
            hardware: Arc::new(Mutex::new(Hardware {
                recovery: super::loss::reopened_at().is_some(),
                ..Default::default()
            })),
        }
    }

    pub(crate) fn options(&self) -> WgpuConfiguration {
        // Metal adds one drawable to the requested latency. Two drawables
        // saved a refresh interval on the M5 Pro while keeping vsync.
        let mut options = WgpuConfiguration {
            desired_maximum_frame_latency: cfg!(target_os = "macos").then_some(1),
            ..Default::default()
        };
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
                let power = setup.power_preference;
                let descriptor = Arc::clone(&setup.device_descriptor);
                let state = Arc::clone(&self.hardware);
                let choice = self.choice.clone();
                setup.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
                    let mut hardware = state.lock().unwrap_or_else(|e| e.into_inner());
                    select(adapters, surface, power, &choice, &mut hardware, |a| {
                        let request = descriptor(a);
                        request.required_limits.check_limits(&a.limits())
                            && a.features().contains(request.required_features)
                    })
                }));
            }
        }
        options
    }

    pub(crate) fn install(self, cc: &eframe::CreationContext<'_>) {
        let mut hardware =
            std::mem::take(&mut *self.hardware.lock().unwrap_or_else(|e| e.into_inner()));
        hardware.glow = cc.gl.is_some();
        hardware.display = if let Some(state) = &cc.wgpu_render_state {
            let info = state.adapter.get_info();
            let active = Gpu::from_info(&info);
            hardware.active = (matches!(info.backend, Backend::Dx12 | Backend::Metal)
                && hardware.devices.contains(&active))
            .then_some(active);
            info.name
        } else {
            super::name(None, cc.gl.as_deref())
        };
        install(&cc.egui_ctx, hardware, self.choice);
    }
}

fn eligible(kind: DeviceType, backend: Backend, compute: bool) -> bool {
    matches!(kind, DeviceType::DiscreteGpu | DeviceType::IntegratedGpu)
        && matches!(backend, Backend::Dx12 | Backend::Metal)
        && compute
}

struct Candidate {
    index: usize,
    gpu: Option<Gpu>,
    rank: (u8, u8),
}

fn select(
    adapters: &[Adapter],
    surface: Option<&Surface<'_>>,
    power: PowerPreference,
    choice: &Choice,
    hardware: &mut Hardware,
    supported: impl Fn(&Adapter) -> bool,
) -> Result<Adapter, String> {
    let candidates: Vec<_> = adapters
        .iter()
        .enumerate()
        .filter(|(_, a)| surface.is_none_or(|s| a.is_surface_supported(s)) && supported(a))
        .map(|(index, a)| {
            let info = a.get_info();
            let compute = a
                .get_downlevel_capabilities()
                .flags
                .contains(DownlevelFlags::COMPUTE_SHADERS);
            Candidate {
                index,
                gpu: eligible(info.device_type, info.backend, compute)
                    .then(|| Gpu::from_info(&info)),
                rank: super::rank(info.device_type, info.backend, power),
            }
        })
        .collect();
    let index =
        pick(&candidates, choice, hardware).ok_or("no graphics adapter can draw to this window")?;
    Ok(adapters[index].clone())
}

fn pick(candidates: &[Candidate], choice: &Choice, hardware: &mut Hardware) -> Option<usize> {
    hardware.devices.clear();
    for gpu in candidates.iter().filter_map(|c| c.gpu.as_ref()) {
        if !hardware.devices.contains(gpu) {
            hardware.devices.push(gpu.clone());
        }
    }
    // Keep the platform's display priority when the user selects CPU, when
    // the requested GPU disappears, or on the recovery launch after a loss.
    let automatic = candidates
        .iter()
        .min_by_key(|c| (c.gpu.is_none(), c.rank))?;
    let selected = match choice {
        Choice::Gpu(gpu) if !hardware.recovery => {
            candidates.iter().find(|c| c.gpu.as_ref() == Some(gpu))
        }
        Choice::Cpu => candidates.iter().min_by_key(|c| c.rank),
        _ => None,
    }
    .unwrap_or(automatic);
    hardware.auto_selected = automatic.index == selected.index;
    Some(selected.index)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum PreviewStatus {
    #[default]
    Ready,
    Gpu,
    Cpu,
    Failed,
}

#[derive(Clone, Default)]
struct Session {
    hardware: Arc<Hardware>,
    choice: Choice,
    status: PreviewStatus,
}

fn id() -> Id {
    Id::new("preview processor")
}

fn install(ctx: &Context, hardware: Hardware, choice: Choice) {
    let state = Session {
        hardware: Arc::new(hardware),
        choice,
        status: PreviewStatus::Ready,
    };
    ctx.data_mut(|data| data.insert_temp(id(), state));
}

impl Session {
    fn enabled(&self) -> bool {
        let Some(active) = &self.hardware.active else {
            return false;
        };
        !self.hardware.recovery
            && self.status != PreviewStatus::Failed
            && match &self.choice {
                Choice::Auto => true,
                Choice::Cpu => false,
                Choice::Gpu(gpu) => gpu == active,
            }
    }
}

pub(crate) fn preview_enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Session>(id()).is_some_and(|s| s.enabled()))
}

pub(crate) fn report_preview(ctx: &Context, status: PreviewStatus) {
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<Session>(id());
        // A late completion must never clear a failed check or a CPU override.
        if status == PreviewStatus::Failed || s.enabled() {
            s.status = status;
        }
    });
}

#[derive(Clone)]
pub(crate) struct Edit {
    saved: Choice,
    draft: Choice,
}

impl Edit {
    pub(crate) fn dirty(&self) -> bool {
        self.draft != self.saved
    }

    pub(crate) fn apply(&mut self, ctx: &Context) -> Result<(), String> {
        if self.dirty() {
            let json = serde_json::to_string_pretty(&self.draft).map_err(|e| e.to_string())?;
            crate::settings::write_replaceable(&path(), &json)?;
            self.saved = self.draft.clone();
            ctx.data_mut(|d| {
                let s = d.get_temp_mut_or_default::<Session>(id());
                s.choice = self.saved.clone();
                if s.status != PreviewStatus::Failed {
                    s.status = PreviewStatus::Ready;
                }
            });
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn enable_for_test(ctx: &Context) {
    let gpu = Gpu {
        name: "Test GPU".into(),
        vendor: 1,
        device: 1,
        bus: String::new(),
    };
    install(
        ctx,
        Hardware {
            display: gpu.name.clone(),
            devices: vec![gpu.clone()],
            active: Some(gpu),
            auto_selected: true,
            ..Default::default()
        },
        Choice::Auto,
    );
}
