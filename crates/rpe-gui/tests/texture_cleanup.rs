//! Freed textures must not leave memory behind (#529). The gallery replaces its
//! backdrop texture on every scroll step, so a few hundred bytes each add up to
//! hundreds of megabytes over a day.
//!
//! This file holds one test because it counts the whole process's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use eframe::egui_wgpu::{Renderer, RendererOptions};
use egui::epaint::ImageDelta;
use egui::{Color32, ColorImage, TextureId, TextureOptions};

static LIVE: AtomicIsize = AtomicIsize::new(0);

struct Counting;

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn freed_textures_leave_no_allocations_behind() {
    // A device with no GPU behind it, so this runs anywhere.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format, RendererOptions::default());
    let mut next = 0;
    let mut frames = |count: usize| {
        for _ in 0..count {
            let id = TextureId::Managed(next);
            next += 1;
            let image = ColorImage::filled([96, 64], Color32::GRAY);
            let delta = ImageDelta::full(image, TextureOptions::LINEAR);
            renderer.update_texture(&device, &queue, id, &delta);
            queue.submit([]);
            renderer.free_texture(&id);
            rpe_gui::texture_cleanup::release(&device);
        }
        LIVE.load(Ordering::Relaxed)
    };
    let warm = frames(200);
    let after = frames(2_000);
    assert!(
        after - warm < 200,
        "2,000 freed textures left {} allocations",
        after - warm
    );
}
