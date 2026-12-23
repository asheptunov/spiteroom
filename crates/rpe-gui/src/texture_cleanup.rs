//! Releases what wgpu keeps for textures that egui has freed.
//!
//! wgpu queues a freed texture's views and bind groups, and empties that queue
//! only in `Device::poll`. Neither eframe nor egui-wgpu calls it, so without
//! this the queue grows for as long as the app runs (#529). The glow renderer
//! has no such queue.

use eframe::wgpu;

/// Called once a frame.
pub(crate) fn run(frame: &eframe::Frame) {
    if let Some(state) = frame.wgpu_render_state() {
        release(&state.device);
    }
}

/// Never waits for the GPU.
pub fn release(device: &wgpu::Device) {
    // Only waiting can fail, and this does not wait.
    let _ = device.poll(wgpu::PollType::Poll);
}
