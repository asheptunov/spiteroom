//! Exposure preview on the display device. The worker holds one Sweep per
//! prepared image. Drop it on any error and render the request on the CPU.
use eframe::wgpu::{self, BufferUsages as Usage, ErrorFilter};
use rpe_core::render::exposure_preview::{ExposurePreview, SHADER};
use std::{
    future::Future,
    pin::pin,
    sync::mpsc,
    task::{Context, Poll, Waker},
    time::Duration,
};

type Result<T> = std::result::Result<T, String>;

// wgpu 29 keeps native error scopes thread-local. Pop each one in reverse
// order before returning to the caller, even when creation or submission
// fails. Native scopes are ready immediately. Never block on another backend.
fn checked<T>(device: &wgpu::Device, f: impl FnOnce() -> T) -> Result<T> {
    let memory = device.push_error_scope(ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(ErrorFilter::Internal);
    let validation = device.push_error_scope(ErrorFilter::Validation);
    let value = f();
    let mut cx = Context::from_waker(Waker::noop());
    for check in [validation.pop(), internal.pop(), memory.pop()] {
        match pin!(check).poll(&mut cx) {
            Poll::Ready(None) => (),
            Poll::Ready(Some(e)) => return Err(e.to_string()),
            Poll::Pending => return Err("Pending GPU validation".into()),
        }
    }
    Ok(value)
}

pub struct Pipeline {
    layout: wgpu::BindGroupLayout,
    stages: [wgpu::ComputePipeline; 5],
}

impl Pipeline {
    /// Create once on the worker. The UI can also run with graphics-only limits.
    pub fn new(device: &wgpu::Device) -> Result<Self> {
        let limits = device.limits();
        if limits.max_compute_workgroup_size_x < 64
            || limits.max_compute_invocations_per_workgroup < 64
            || limits.max_storage_buffers_per_shader_stage < 4
            || limits.max_uniform_buffers_per_shader_stage < 1
        {
            return Err("The display device lacks preview compute support".into());
        }
        let module = checked(device, || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Camera exposure"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            })
        })?;
        let entries = [0, 1, 2, 3, 4].map(|binding| {
            let ty = if binding == 2 {
                wgpu::BufferBindingType::Uniform
            } else {
                wgpu::BufferBindingType::Storage {
                    read_only: binding < 2,
                }
            };
            wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }
        });
        let layout = checked(device, || {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &entries,
            })
        })?;
        let shared = checked(device, || {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            })
        })?;
        let stages = checked(device, || {
            [
                "expose",
                "horizontal",
                "vertical",
                "neighborhood",
                "sharpen",
            ]
            .map(|name| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&shared),
                    module: &module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
        })?;
        Ok(Self { layout, stages })
    }
}

pub struct Sweep {
    bindings: wgpu::BindGroup,
    sharpen: bool,
    gain: wgpu::Buffer,
    pixels: wgpu::Buffer,
    readback: wgpu::Buffer,
    timer: Option<(wgpu::QuerySet, wgpu::Buffer)>,
}

impl Sweep {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &Pipeline,
        data: &ExposurePreview,
    ) -> Result<Self> {
        let count = (data.source.len() / 12) as u64;
        let limits = device.limits();
        // Pixel in the shader is two groups of four floats. Even the large
        // probe is capped at 1600², with under 80 MiB of sharpening scratch.
        let scratch = if data.sharpening() { count * 32 } else { 32 };
        let largest = scratch
            .max(data.source.len() as u64)
            .max(data.look.len() as u64);
        if count == 0
            || count > 1600 * 1600
            || count.div_ceil(64) > u64::from(limits.max_compute_workgroups_per_dimension)
            || largest
                > limits
                    .max_storage_buffer_binding_size
                    .min(limits.max_buffer_size)
        {
            return Err("Preview exceeds device limits".into());
        }
        // Check allocations before staging any writes. A mapped-at-creation
        // upload could access an invalid buffer if the device ran out of memory.
        let (sweep, source, look) = checked(device, || {
            let buffer = |size, usage| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let input = Usage::STORAGE | Usage::COPY_DST;
            let source = buffer(data.source.len() as u64, input);
            let look = buffer(data.look.len() as u64, input);
            let gain = buffer(4, Usage::UNIFORM | Usage::COPY_DST);
            let bytes = count * 4;
            let work = buffer(scratch, Usage::STORAGE);
            let pixels = buffer(bytes, Usage::STORAGE | Usage::COPY_SRC);
            let entries = [&source, &look, &gain, &pixels, &work]
                .into_iter()
                .enumerate()
                .map(|(index, b)| wgpu::BindGroupEntry {
                    binding: index as u32,
                    resource: b.as_entire_binding(),
                })
                .collect::<Vec<_>>();
            let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.layout,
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
            let sweep = Self {
                bindings,
                sharpen: data.sharpening(),
                gain,
                pixels,
                readback,
                timer,
            };
            (sweep, source, look)
        })?;
        checked(device, || {
            queue.write_buffer(&source, 0, &data.source);
            queue.write_buffer(&look, 0, &data.look);
        })?;
        Ok(sweep)
    }

    /// Return un-oriented RGBA8, with total compute time in ms if the
    /// device was opened with timestamps (the headless benchmark).
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &Pipeline,
        gain: f32,
    ) -> Result<(Vec<u8>, Option<f64>)> {
        if !gain.is_finite() {
            return Err("Invalid exposure".into());
        }
        let submitted = checked(device, || {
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
                let steps = if self.sharpen { 5 } else { 1 };
                let groups = (self.pixels.size() as u32 / 4).div_ceil(64);
                pass.set_bind_group(0, &self.bindings, &[]);
                for stage in &pipeline.stages[..steps] {
                    pass.set_pipeline(stage);
                    pass.dispatch_workgroups(groups, 1, 1);
                }
            }
            if let Some((pair, resolved)) = &self.timer {
                encoder.resolve_query_set(pair, 0..2, resolved, 0);
                encoder.copy_buffer_to_buffer(resolved, 0, &self.readback, 0, 16);
            }
            encoder.copy_buffer_to_buffer(&self.pixels, 0, &self.readback, 16, self.pixels.size());
            queue.submit([encoder.finish()])
        })?;
        let (tx, rx) = mpsc::channel();
        checked(device, || {
            self.readback
                .map_async(wgpu::MapMode::Read, .., move |result| {
                    let _ = tx.send(result);
                })
        })?;
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted),
                timeout: Some(Duration::from_millis(100)),
            })
            .map_err(|e| e.to_string())?;
        // Another thread polling the display device may take our callback.
        rx.recv_timeout(Duration::from_millis(10))
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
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
    fn preview_shader_and_dispatch_validate_without_a_physical_adapter() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let pipeline = Pipeline::new(&device).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.dng");
        std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
        let raw = rpe_core::decode(&path).unwrap();
        let cpu = rpe_core::CpuRenderer::default();
        let mut edit = rpe_core::DevelopSettings::default();
        edit.upgrade_process();
        edit.edge_demosaic = false;
        let params = rpe_core::RenderParams {
            downsample: 2,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &params, &edit, None)
            .unwrap();
        for amount in [0., 40.] {
            edit.sharpen.amount = amount;
            let data = ExposurePreview::prepare(&cpu, &head, &raw, &edit, None).unwrap();
            let mut sweep = Sweep::new(&device, &queue, &pipeline, &data).unwrap();
            let gain = data.into_gain();
            assert!(sweep.render(&device, &queue, &pipeline, f32::NAN).is_err());
            for ev in [-1., 1.] {
                let (rgba, _) = sweep
                    .render(&device, &queue, &pipeline, gain.gain(&raw, ev))
                    .unwrap();
                assert_eq!(rgba.len(), head.width * head.height * 4);
            }
        }
    }

    #[test]
    fn upload_failure_pops_all_worker_scopes_before_returning_to_the_caller() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: Usage::COPY_DST,
            mapped_at_creation: false,
        });
        // An enclosing check also verifies the stack on the error path.
        checked(&device, || {
            assert!(checked(&device, || queue.write_buffer(&output, 0, &[0; 8])).is_err());
            checked(&device, || queue.write_buffer(&output, 0, &[0; 4])).unwrap();
        })
        .unwrap();
    }

    #[test]
    fn graphics_only_limits_and_validation_errors_are_recoverable() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
            ..Default::default()
        });
        assert!(Pipeline::new(&device).is_err());
        let invalid = checked(&device, || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl("broken".into()),
            })
        });
        assert!(invalid.is_err());
        assert_eq!(checked(&device, || 42), Ok(42));
    }
}
