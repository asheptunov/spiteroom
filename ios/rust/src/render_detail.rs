use std::collections::{HashSet, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;

use rpe_core::{
    render::viewport::{self, NativeHeadCache, Window},
    CpuRenderer, DecodedRaw, DevelopSettings, RenderedImage,
};

pub const DETAIL_TILE_SIDE: usize = 512;
const MAX_SCALE: usize = 16;
const MAX_REQUESTED_TILES: usize = 160;
// Bound CPU-to-UI transfers to 8 MiB even when presentation is paused.
const MAX_READY_TILES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DetailKey {
    /// Grid-aligned window in the full-resolution oriented photo.
    pub window: Window,
    /// Sensor pixels per output pixel along either axis.
    pub scale: usize,
}

pub struct Detail {
    pub id: u64,
    pub edit_id: u64,
    pub key: DetailKey,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub elapsed_ms: f64,
    pub issued_at: Instant,
}

impl Detail {
    /// A failed render completes its request without texture data.
    pub fn has_pixels(&self) -> bool {
        !self.rgba.is_empty()
    }
}

#[derive(Clone)]
pub(super) struct Request {
    edit_id: u64,
    key: DetailKey,
    issued_at: Instant,
    cancel: Arc<AtomicBool>,
    setup_cancel: Arc<AtomicBool>,
}

impl Request {
    pub(super) fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
    }

    pub(super) fn setup_cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.setup_cancel
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

struct Batch {
    edit_id: u64,
    issued_at: Instant,
    remaining: VecDeque<DetailKey>,
}

#[derive(Default)]
pub(super) struct Queue {
    newest_id: u64,
    batch: Option<Batch>,
    active: Option<Request>,
    ready: VecDeque<Detail>,
    setup_cancel: Arc<AtomicBool>,
}

impl Queue {
    pub(super) fn request(&mut self, edit_id: u64, keys: &[DetailKey]) -> u64 {
        self.newest_id += 1;
        let id = self.newest_id;
        let keys = &keys[..keys.len().min(MAX_REQUESTED_TILES)];
        if self
            .active
            .as_ref()
            .is_some_and(|job| job.edit_id != edit_id || !keys.contains(&job.key))
        {
            self.cancel_active();
        }

        // Panning can replace the priorities while a useful tile is rendering
        // or waiting for upload. Keep that work and publish under the new ticket.
        self.ready.retain_mut(|tile| {
            tile.id = id;
            tile.edit_id == edit_id && keys.contains(&tile.key)
        });
        let mut seen: HashSet<_> = self.ready.iter().map(|tile| tile.key).collect();
        if let Some(job) = &self.active {
            seen.insert(job.key);
        }
        self.batch = Some(Batch {
            edit_id,
            issued_at: Instant::now(),
            remaining: keys
                .iter()
                .copied()
                .filter(|&key| seen.insert(key))
                .collect(),
        });
        id
    }

    fn cancel_active(&mut self) {
        if let Some(active) = self.active.take() {
            active.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn clear(&mut self) {
        self.setup_cancel.store(true, Ordering::Relaxed);
        self.setup_cancel = Arc::default();
        self.cancel_active();
        self.batch = None;
        self.ready.clear();
    }

    pub(super) fn take_ready(&mut self, settled: Option<u64>) -> Option<Request> {
        let batch = self.batch.as_mut()?;
        if Some(batch.edit_id) != settled || self.ready.len() >= MAX_READY_TILES {
            return None;
        }
        let request = Request {
            edit_id: batch.edit_id,
            key: batch.remaining.pop_front()?,
            issued_at: batch.issued_at,
            cancel: Arc::default(),
            setup_cancel: Arc::clone(&self.setup_cancel),
        };
        self.active = Some(request.clone());
        Some(request)
    }

    pub(super) fn finish(&mut self, request: &Request, image: Option<RenderedImage>) -> bool {
        if request.cancelled() {
            return false;
        }
        self.active = None;
        let RenderedImage {
            width,
            height,
            rgba,
        } = image.unwrap_or_else(|| RenderedImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        });
        self.ready.push_back(Detail {
            id: self.newest_id,
            edit_id: request.edit_id,
            key: request.key,
            width,
            height,
            rgba,
            elapsed_ms: request.issued_at.elapsed().as_secs_f64() * 1000.0,
            issued_at: request.issued_at,
        });
        true
    }

    pub(super) fn pop(&mut self) -> Option<Detail> {
        self.ready.pop_front()
    }
}

pub(super) fn render(
    renderer: &CpuRenderer,
    cache: &mut NativeHeadCache,
    raw: &Arc<DecodedRaw>,
    settings: &DevelopSettings,
    full_size: (usize, usize),
    request: &Request,
    proof: Option<&rpe_icc::Transform>,
    ai_native: &mut Option<crate::render_denoise::Native>,
    source: &crate::render_denoise::Source<'_>,
) -> Result<Option<RenderedImage>, String> {
    if request.cancelled() {
        return Ok(None);
    }
    let window = request
        .key
        .scaled_window(full_size)
        .ok_or("Detail tile is outside the photo or exceeds the preview budget")?;
    let cancel = Some(request.cancel.as_ref());
    let convert = proof.map(super::proof_converter);
    let output = convert
        .as_ref()
        .map(|convert| convert as &rpe_core::render::OutputTransform<'_>);
    let scale = request.key.scale;
    if settings.ai_denoise.requested() {
        if scale != 1 {
            return Err("Reduced AI detail is unavailable".into());
        }
        if ai_native.is_none() {
            *ai_native = Some(crate::render_denoise::Native::open(
                source,
                renderer,
                raw,
                settings,
                &request.setup_cancel,
            )?);
        }
        if request.cancelled() {
            return Ok(None);
        }
        return ai_native
            .as_mut()
            .unwrap()
            .render(renderer, window, output, &request.cancel);
    }
    if scale > 1 {
        return cache
            .render_reduced_with_output(renderer, raw, settings, (window, scale), output, cancel)
            .map_err(|error| error.to_string());
    }
    let params = viewport::params(raw, settings, window).ok_or("Could not plan native detail")?;
    let Some(head) = cache.prepare(renderer, raw, &params, settings, cancel) else {
        return if request.cancelled() {
            Ok(None)
        } else {
            Err("Could not prepare native detail".into())
        };
    };
    viewport::render_checked_with_output(renderer, head, raw, settings, window, output, cancel)
        .map_err(|error| error.to_string())
}

impl DetailKey {
    fn scaled_window(self, (full_width, full_height): (usize, usize)) -> Option<Window> {
        let (x, y, width, height) = self.window;
        let scale = self.scale;
        if !(1..=MAX_SCALE).contains(&scale)
            || width == 0
            || height == 0
            || width.max(height) > DETAIL_TILE_SIDE * scale
            || !x.is_multiple_of(scale)
            || !y.is_multiple_of(scale)
            || x.checked_add(width)? > full_width
            || y.checked_add(height)? > full_height
        {
            return None;
        }
        let (x, width) = reduced_axis(x, width, full_width, scale)?;
        let (y, height) = reduced_axis(y, height, full_height, scale)?;
        Some((x, y, width, height))
    }
}

fn reduced_axis(start: usize, length: usize, full: usize, scale: usize) -> Option<(usize, usize)> {
    let cells = full / scale;
    let last = cells.checked_sub(1)?;
    if !length.is_multiple_of(scale) && start + length != full {
        return None;
    }
    // The engine renders only complete blocks. If a final sliver contains
    // none, repeat the last complete output pixel for that edge.
    let start = (start / scale).min(last);
    let length = (length / scale).max(1).min(cells - start);
    Some((start, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(column: usize) -> DetailKey {
        DetailKey {
            window: (
                column * DETAIL_TILE_SIDE,
                0,
                DETAIL_TILE_SIDE,
                DETAIL_TILE_SIDE,
            ),
            scale: 1,
        }
    }

    fn image() -> RenderedImage {
        RenderedImage {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        }
    }

    #[test]
    fn new_view_retains_overlap_and_reprioritizes_missing_tiles() {
        let mut queue = Queue::default();
        queue.request(4, &[key(0), key(1), key(2)]);
        assert!(queue.take_ready(Some(3)).is_none());
        let first = queue.take_ready(Some(4)).unwrap();
        assert_eq!(first.key, key(0));
        assert!(queue.finish(&first, Some(image())));
        let second = queue.take_ready(Some(4)).unwrap();
        let latest = queue.request(4, &[key(3), key(1), key(0), key(3)]);
        assert!(!second.cancelled());
        assert!(queue.finish(&second, Some(image())));
        for expected in [key(0), key(1)] {
            let ready = queue.pop().unwrap();
            assert_eq!((ready.id, ready.key), (latest, expected));
        }
        let third = queue.take_ready(Some(4)).unwrap();
        assert_eq!(third.key, key(3));
        queue.clear();
        assert!(third.cancelled());
        assert!(!queue.finish(&third, Some(image())));
        assert!(queue.pop().is_none());
    }

    #[test]
    fn pan_cancels_stale_tile_but_preserves_shared_guide_setup() {
        let mut queue = Queue::default();
        queue.request(4, &[key(0)]);
        let first = queue.take_ready(Some(4)).unwrap();
        queue.request(4, &[key(1)]);
        assert!(first.cancelled());
        assert!(!first.setup_cancel.load(Ordering::Relaxed));
        let replacement = queue.take_ready(Some(4)).unwrap();
        assert!(Arc::ptr_eq(&first.setup_cancel, &replacement.setup_cancel));
        queue.clear();
        assert!(first.setup_cancel.load(Ordering::Relaxed));
        assert!(replacement.cancelled());
    }

    #[test]
    fn paused_ui_limits_ready_tiles_without_dropping_work() {
        let mut queue = Queue::default();
        let keys: Vec<_> = (0..MAX_READY_TILES + 1).map(key).collect();
        queue.request(0, &keys);
        for _ in 0..MAX_READY_TILES {
            let job = queue.take_ready(Some(0)).unwrap();
            assert!(queue.finish(&job, Some(image())));
        }
        assert!(queue.take_ready(Some(0)).is_none());
        assert!(queue.pop().is_some());
        assert_eq!(
            queue.take_ready(Some(0)).unwrap().key,
            keys[MAX_READY_TILES]
        );
    }

    #[test]
    fn partial_blocks_only_at_frame_edges() {
        let key = DetailKey {
            window: (1024, 0, 1, 3),
            scale: 2,
        };
        assert_eq!(key.scaled_window((1025, 3)), Some((511, 0, 1, 1)));
        assert!(key.scaled_window((1026, 3)).is_none());
    }

    #[test]
    fn failed_tile_completes_without_texture() {
        let mut queue = Queue::default();
        let id = queue.request(5, &[key(0)]);
        let job = queue.take_ready(Some(5)).unwrap();
        assert!(queue.finish(&job, None));
        let failed = queue.pop().unwrap();
        assert_eq!((failed.id, failed.edit_id, failed.key), (id, 5, key(0)));
        assert!(!failed.has_pixels());
    }
}
