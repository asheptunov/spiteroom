//! A single resident source, one dispatch at a time. The readback lets the
//! caller compare the actual output to CPU pixels, including rounding.
use eframe::wgpu::{self, util::DeviceExt, BufferUsages as Usage};
use rpe_core::render::exposure_preview::{ExposurePreview, SHADER};
use std::{sync::mpsc, time::Duration};

use super::Result;

pub fn open(power_preference: wgpu::PowerPreference) -> Result<(wgpu::Device, wgpu::Queue)> {
    let mut options = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        options.backends = wgpu::Backends::DX12;
    }
    let instance = wgpu::Instance::new(options);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference,
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    println!(
        "adapter={} backend={:?} type={:?}",
        info.name, info.backend, info.device_type
    );
    if matches!(info.device_type, wgpu::DeviceType::Cpu) {
        return Err("A software adapter cannot measure hardware acceleration".into());
    }
    let required_features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    Ok(pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        },
    ))?)
}

pub fn pipeline(device: &wgpu::Device) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Camera exposure"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("expose"),
        compilation_options: Default::default(),
        cache: None,
    })
}

pub struct Sweep {
    bindings: wgpu::BindGroup,
    gain: wgpu::Buffer,
    pixels: wgpu::Buffer,
    readback: wgpu::Buffer,
    timer: Option<(wgpu::QuerySet, wgpu::Buffer)>,
}

impl Sweep {
    pub fn new(
        device: &wgpu::Device,
        stage: &wgpu::ComputePipeline,
        data: &ExposurePreview,
    ) -> Self {
        let upload = |contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage: Usage::STORAGE,
            })
        };
        let buffer = |size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let source = upload(&data.source);
        let look = upload(&data.look);
        let gain = buffer(4, Usage::UNIFORM | Usage::COPY_DST);
        let bytes = (data.source.len() / 12 * 4) as u64;
        let pixels = buffer(bytes, Usage::STORAGE | Usage::COPY_SRC);
        let entries = [&source, &look, &gain, &pixels]
            .into_iter()
            .enumerate()
            .map(|(index, b)| wgpu::BindGroupEntry {
                binding: index as u32,
                resource: b.as_entire_binding(),
            })
            .collect::<Vec<_>>();
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &stage.get_bind_group_layout(0),
            entries: &entries,
        });
        let timer = device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY)
            .then(|| {
                let pair = device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: None,
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                });
                (pair, buffer(16, Usage::QUERY_RESOLVE | Usage::COPY_SRC))
            });
        // Prefix the packed image with two timestamps to keep one map per edit.
        let readback = buffer(bytes + 16, Usage::MAP_READ | Usage::COPY_DST);
        Self {
            bindings,
            gain,
            pixels,
            readback,
            timer,
        }
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        stage: &wgpu::ComputePipeline,
        gain: f32,
    ) -> Result<(Vec<u8>, Option<f64>)> {
        queue.write_buffer(&self.gain, 0, &gain.to_le_bytes());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let timestamp_writes =
                self.timer
                    .as_ref()
                    .map(|(query_set, _)| wgpu::ComputePassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes,
            });
            pass.set_pipeline(stage);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.dispatch_workgroups((self.pixels.size() as u32 / 4).div_ceil(64), 1, 1);
        }
        if let Some((pair, resolved)) = &self.timer {
            encoder.resolve_query_set(pair, 0..2, resolved, 0);
            encoder.copy_buffer_to_buffer(resolved, 0, &self.readback, 0, 16);
        }
        encoder.copy_buffer_to_buffer(&self.pixels, 0, &self.readback, 16, self.pixels.size());
        let submitted = queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        self.readback
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let _ = tx.send(result);
            });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(Duration::from_secs(5)),
        })?;
        rx.try_recv()??;
        let slice = self.readback.get_mapped_range(..);
        let duration = self.timer.as_ref().map(|_| {
            let start = u64::from_le_bytes(slice[..8].try_into().unwrap());
            let end = u64::from_le_bytes(slice[8..16].try_into().unwrap());
            end.wrapping_sub(start) as f64 * f64::from(queue.get_timestamp_period()) * 1e-6
        });
        let result = slice[16..].to_vec();
        drop(slice);
        self.readback.unmap();
        Ok((result, duration))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exposure_shader_validates_without_a_physical_adapter() {
        let (device, _) = wgpu::Device::noop(&Default::default());
        let _ = pipeline(&device);
    }
}
