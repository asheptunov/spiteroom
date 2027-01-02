//! Separate executable so the allocation meter includes worker allocations
//! and never shares a process with unrelated core tests.
use rpe_core::{
    raw::decode_editable,
    render::{bounded_preview::BoundedPreview, viewport},
    test_support::fixtures_or_skip,
    CpuRenderer, DevelopSettings,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::Instant,
};

struct Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
const MIB: usize = 1024 * 1024;

// Count requested live bytes, including Rayon workers. The default realloc
// allocates the replacement before freeing its former allocation, a
// conservative bound. Operating-system footprint is measured separately.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forward the allocator's unchanged layout to System.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(live, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: the pointer and layout are those passed to our allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Meter = Meter;

fn reset_peak() -> usize {
    let live = LIVE.load(Relaxed);
    PEAK.store(live, Relaxed);
    live
}

#[test]
fn fifty_megapixel_preview_has_a_bounded_allocation_high_water() {
    let Some(fixtures) = fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    reset_peak();
    let raw = decode_editable(&fixtures[0], 0).unwrap();
    assert!(raw.width * raw.height >= 50_000_000);
    let decode_peak = PEAK.load(Relaxed);
    let decoded = reset_peak();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let renderer = CpuRenderer::default();
    let mut preview = BoundedPreview::new(2160, 2160 * 1440).unwrap();
    let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
    assert_eq!(head.dimensions(), (2160, 1440));
    let head_peak = PEAK.load(Relaxed);
    reset_peak();
    let rendered = preview
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    let tail_peak = PEAK.load(Relaxed);
    let peak = head_peak.max(tail_peak);
    assert_eq!((rendered.width, rendered.height), (2160, 1440));
    eprintln!("50MP -> 3.11MP: decode {decode_peak} bytes, decoded {decoded}, head peak {head_peak}, tail peak {tail_peak}");
    // The retained u16 RAW contributes ~96 MiB regardless of the target.
    // Allow 160 MiB for its RGB head, four reconstruction scratch tiles,
    // output and the color/sharpen stages. A 50MP RGB plane (~574 MiB) or
    // the old uncontrolled concurrent fit tiles cannot fit inside this cap.
    assert!(
        decode_peak.max(peak) <= 300 * MIB,
        "decode-to-fit exceeded its total allocation budget"
    );
    assert!(
        peak - decoded <= 160 * MIB,
        "preview peak {} MiB above retained RAW",
        (peak - decoded) / MIB
    );

    drop(rendered);
    drop(head);
    drop(preview);
    let baseline = reset_peak();
    let mut preview = BoundedPreview::new(1080, 1080 * 720).unwrap();
    let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
    let rendered = preview
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_eq!((rendered.width, rendered.height), (1080, 720));
    eprintln!(
        "quarter-size peak above retained RAW: {} bytes",
        PEAK.load(Relaxed) - baseline
    );
    assert!(
        PEAK.load(Relaxed) - baseline <= 140 * MIB,
        "quarter-size preview exceeded its smaller budget"
    );
    drop(rendered);
    drop(head);
    drop(preview);
    let raw = Arc::new(raw);
    // A window near the far edge exercises the full target instead of the
    // progressive first-tile prefix. Compare the regular native path and
    // the bounded scratch path with the same decoded RAW and edit.
    let (width, height) = viewport::full_size(&raw, &settings);
    let window = (width - 512, height - 512, 512, 512);
    let params = viewport::params(&raw, &settings, window).unwrap();
    let measure = |mut cache: viewport::NativeHeadCache| {
        let baseline = reset_peak();
        let started = Instant::now();
        let native = cache
            .prepare(&renderer, &raw, &params, &settings, None)
            .unwrap();
        let head_peak = PEAK.load(Relaxed) - baseline;
        reset_peak();
        let image = viewport::render_checked(&renderer, native, &raw, &settings, window, None)
            .unwrap()
            .unwrap();
        let tail_peak = PEAK.load(Relaxed) - baseline;
        eprintln!(
            "native 512: head {head_peak} bytes, tail {tail_peak} bytes above RAW, elapsed {:?}",
            started.elapsed()
        );
        (image, head_peak.max(tail_peak))
    };
    let (whole, whole_peak) = measure(viewport::NativeHeadCache::default());
    let (bounded, bounded_peak) = measure(viewport::NativeHeadCache::progressive_preview());
    assert_eq!(whole, bounded);
    assert!(
        bounded_peak <= 160 * MIB,
        "native window exceeded its working-allocation budget"
    );
    assert!(
        bounded_peak < whole_peak,
        "native band scratch must reduce peak allocations"
    );
}
