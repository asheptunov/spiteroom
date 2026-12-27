//! Which graphics API and adapter the wgpu renderer uses.
//!
//! Windows prefers Direct3D 12. With Vulkan, one NVIDIA driver kept about 9 MB
//! more GPU memory every few photo switches, outside anything wgpu had
//! allocated, and reached 1.8 GB overnight (#529). Direct3D 12 stayed flat.
//! `WGPU_BACKEND=vulkan` still selects Vulkan.

#[path = "graphics_loss.rs"]
pub(crate) mod loss;

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
use eframe::wgpu::{Adapter, Backend, DeviceType, PowerPreference, Surface};

pub(crate) fn options() -> WgpuConfiguration {
    let mut options = WgpuConfiguration::default();
    if cfg!(target_os = "windows") {
        if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
            let power = setup.power_preference;
            setup.native_adapter_selector = Some(std::sync::Arc::new(move |adapters, surface| {
                select(adapters, surface, power)
            }));
        }
    }
    options
}

fn select(
    adapters: &[Adapter],
    surface: Option<&Surface<'_>>,
    power: PowerPreference,
) -> Result<Adapter, String> {
    adapters
        .iter()
        .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
        .min_by_key(|a| {
            let info = a.get_info();
            rank(info.device_type, info.backend, power)
        })
        .cloned()
        .ok_or_else(|| "no graphics adapter can draw to this window".into())
}

/// Lowest wins. The kind of GPU matters more than the API, so a software
/// Direct3D 12 adapter never beats a real GPU that only has Vulkan.
fn rank(device: DeviceType, backend: Backend, power: PowerPreference) -> (u8, u8) {
    let device = match (device, power) {
        (DeviceType::Cpu, _) => 3,
        (DeviceType::DiscreteGpu, PowerPreference::LowPower) => 1,
        (DeviceType::IntegratedGpu, PowerPreference::HighPerformance) => 1,
        (DeviceType::DiscreteGpu | DeviceType::IntegratedGpu, _) => 0,
        (DeviceType::VirtualGpu | DeviceType::Other, _) => 2,
    };
    let backend = match backend {
        Backend::Dx12 => 0,
        Backend::Vulkan => 1,
        _ => 2,
    };
    (device, backend)
}

/// The graphics API and adapter that draw the window.
pub(crate) fn name(
    wgpu: Option<&eframe::egui_wgpu::RenderState>,
    gl: Option<&eframe::glow::Context>,
) -> String {
    if let Some(state) = wgpu {
        let info = state.adapter.get_info();
        format!("{:?} {} {}", info.backend, info.name, info.driver_info)
            .trim_end()
            .to_owned()
    } else if let Some(gl) = gl {
        use eframe::glow::HasContext;
        // SAFETY: a parameter query on the context eframe is painting with.
        let renderer = unsafe { gl.get_parameter_string(eframe::glow::RENDERER) };
        format!("OpenGL {renderer}")
    } else {
        "unknown".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, VirtualGpu};
    use PowerPreference::{HighPerformance, LowPower};

    fn pick(
        adapters: &[(DeviceType, Backend)],
        power: PowerPreference,
    ) -> Option<(DeviceType, Backend)> {
        adapters
            .iter()
            .copied()
            .min_by_key(|(device, backend)| rank(*device, *backend, power))
    }

    /// What wgpu lists on a laptop with two GPUs: every API, Vulkan first.
    const LAPTOP: [(DeviceType, Backend); 6] = [
        (DiscreteGpu, Backend::Vulkan),
        (IntegratedGpu, Backend::Vulkan),
        (IntegratedGpu, Backend::Dx12),
        (DiscreteGpu, Backend::Dx12),
        (Cpu, Backend::Dx12),
        (IntegratedGpu, Backend::Gl),
    ];

    #[test]
    fn direct3d_12_is_preferred_on_the_gpu_the_power_setting_asks_for() {
        assert_eq!(
            pick(&LAPTOP, HighPerformance),
            Some((DiscreteGpu, Backend::Dx12))
        );
        assert_eq!(
            pick(&LAPTOP, LowPower),
            Some((IntegratedGpu, Backend::Dx12))
        );
    }

    #[test]
    fn a_real_gpu_beats_software_direct3d_12() {
        for gpu in [DiscreteGpu, IntegratedGpu, VirtualGpu] {
            for backend in [Backend::Vulkan, Backend::Gl] {
                for power in [HighPerformance, LowPower, PowerPreference::None] {
                    assert_eq!(
                        pick(&[(Cpu, Backend::Dx12), (gpu, backend)], power),
                        Some((gpu, backend))
                    );
                }
            }
        }
    }

    #[test]
    fn software_direct3d_12_is_used_when_nothing_else_exists() {
        assert_eq!(
            pick(&[(Cpu, Backend::Dx12)], HighPerformance),
            Some((Cpu, Backend::Dx12))
        );
    }
}
