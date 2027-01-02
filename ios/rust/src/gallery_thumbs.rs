//! One in-flight thumbnail and a bounded UI texture cache. The newest viewport
//! is the only queue, so a scroll never leaves a backlog of obsolete decodes.
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};

use crate::render_denoise as denoise;
use eframe::egui;
use rpe_core::PreviewImage;
use spiteroom_ios_bridge::Request;

#[cfg(target_os = "ios")]
use crate::catalog_session::CatalogPhoto;
use rpe_catalog::AssetId;

pub const THUMB_SIDE: u32 = 384;
pub const COMPARE_SIDE: u32 = 1600;
const CACHE_ENTRIES: usize = 64;

pub type Decode<Source> =
    Arc<dyn Fn(&Source, &Request, &AtomicBool) -> Option<PreviewImage> + Send + Sync>;

struct Flight {
    id: AssetId,
    request: Request,
    result: mpsc::Receiver<Option<PreviewImage>>,
    epoch: u64,
    cancel: Arc<AtomicBool>,
}

pub struct Thumbnails<Source> {
    decode: Decode<Source>,
    flight: Option<Flight>,
    cache: HashMap<AssetId, Option<egui::TextureHandle>>,
    recent: VecDeque<AssetId>,
    epoch: u64,
    capacity: usize,
}

impl<Source: Send + 'static> Thumbnails<Source> {
    pub fn new(decode: Decode<Source>) -> Self {
        Self::with_capacity(decode, CACHE_ENTRIES)
    }

    pub fn with_capacity(decode: Decode<Source>, capacity: usize) -> Self {
        assert!(capacity > 0);
        Self {
            decode,
            flight: None,
            cache: HashMap::new(),
            recent: VecDeque::new(),
            epoch: 0,
            capacity,
        }
    }

    pub fn idle(&self) -> bool {
        self.flight.is_none()
    }

    pub fn reset(&mut self) {
        if let Some(flight) = &self.flight {
            flight.cancel.store(true, Ordering::Relaxed);
        }
        self.epoch += 1;
        self.cache.clear();
        self.recent.clear();
    }

    pub fn invalidate(&mut self, id: AssetId) {
        if let Some(flight) = &self.flight {
            if flight.id == id {
                flight.cancel.store(true, Ordering::Relaxed);
            }
        }
        self.cache.remove(&id);
        self.recent.retain(|old| *old != id);
    }

    pub fn texture(&mut self, id: AssetId) -> Option<&egui::TextureHandle> {
        if self.cache.contains_key(&id) {
            self.recent.retain(|old| *old != id);
            self.recent.push_back(id);
        }
        self.cache.get(&id).and_then(Option::as_ref)
    }

    pub fn unavailable(&self, id: AssetId) -> bool {
        self.cache.get(&id).is_some_and(Option::is_none)
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        request: Option<Request>,
        wanted: &[AssetId],
        source_for: impl FnOnce(AssetId) -> Option<Source>,
    ) {
        if let Some(flight) = &self.flight {
            let relevant = wanted.contains(&flight.id);
            if request.is_none() || !relevant {
                flight.cancel.store(true, Ordering::Relaxed);
            }
            let result = match flight.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => None,
            };
            let flight = self.flight.take().unwrap();
            if flight.epoch == self.epoch && !flight.cancel.load(Ordering::Relaxed) {
                flight.request.complete(result, |result| {
                    let id = flight.id;
                    let texture = result.map(|image| {
                        ctx.load_texture(
                            format!("gallery-{id}"),
                            egui::ColorImage::from_rgba_unmultiplied(
                                [image.width as usize, image.height as usize],
                                &image.rgba,
                            ),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    self.cache.insert(id, texture);
                    self.recent.push_back(id);
                    while self.cache.len() > self.capacity {
                        if let Some(oldest) = self.recent.pop_front() {
                            self.cache.remove(&oldest);
                        }
                    }
                });
            }
        }
        let Some(request) = request else { return };
        let Some(&id) = wanted.iter().find(|id| !self.cache.contains_key(id)) else {
            return;
        };
        let source = source_for(id);
        let (sender, result) = mpsc::channel();
        let decode = self.decode.clone();
        let repaint = ctx.clone();
        let worker_request = request.clone();
        let worker_source = source;
        let cancel = Arc::new(AtomicBool::new(false));
        request.bind_cancellation(&cancel);
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker_source
                    .as_ref()
                    .and_then(|source| decode(source, &worker_request, &worker_cancel))
            }))
            .ok()
            .flatten();
            let _ = sender.send(image);
            repaint.request_repaint();
        });
        self.flight = Some(Flight {
            id,
            request,
            result,
            epoch: self.epoch,
            cancel,
        });
    }
}

#[cfg(target_os = "ios")]
pub fn decode(
    source: &CatalogPhoto,
    request: &Request,
    cancel: &AtomicBool,
) -> Option<PreviewImage> {
    decode_at(source, request, cancel, THUMB_SIDE)
}

#[cfg(target_os = "ios")]
pub fn decode_comparison(
    source: &CatalogPhoto,
    request: &Request,
    cancel: &AtomicBool,
) -> Option<PreviewImage> {
    decode_at(source, request, cancel, COMPARE_SIDE)
}

#[cfg(target_os = "ios")]
fn decode_at(
    source: &CatalogPhoto,
    request: &Request,
    cancel: &AtomicBool,
    side: u32,
) -> Option<PreviewImage> {
    use spiteroom_ios_bridge::native::NativeProvider;
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let catalog = rpe_catalog::v2_choice::connect(source.catalog_path()).ok()?;
    let edit = catalog.get(source.asset.id).ok()??;
    let settings = edit.develop;
    drop(catalog);
    let lease = source
        .resolve_until(NativeProvider, request.clone(), || {
            cancel.load(Ordering::Relaxed)
        })
        .ok()?;
    decode_path_at(
        &denoise::Source {
            original: lease.path(),
            catalog: Some(source.catalog_path()),
            frame: source.asset.frame_index,
        },
        &settings,
        cancel,
        side,
    )
}

#[cfg(test)]
fn decode_path(
    path: &std::path::Path,
    frame: u32,
    settings: &rpe_core::DevelopSettings,
    cancel: &AtomicBool,
) -> Option<PreviewImage> {
    decode_path_at(
        &denoise::Source {
            original: path,
            catalog: None,
            frame,
        },
        settings,
        cancel,
        THUMB_SIDE,
    )
}

fn decode_path_at(
    source: &denoise::Source<'_>,
    settings: &rpe_core::DevelopSettings,
    cancel: &AtomicBool,
    side: u32,
) -> Option<PreviewImage> {
    use rpe_core::{raw::decode_editable, render::bounded_preview::BoundedPreview, CpuRenderer};
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if side == THUMB_SIDE
        && source.frame == 0
        && settings.is_identity()
        && !settings.ai_denoise.requested()
    {
        if let Ok(Some(image)) = rpe_core::embedded_thumbnail(source.original, side) {
            return Some(image);
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let raw = decode_editable(source.original, source.frame as usize).ok()?;
    let mut preview = BoundedPreview::new(side as usize, (side * side) as usize).ok()?;
    let renderer = CpuRenderer::default();
    let head = denoise::prepare(source, &mut preview, &renderer, &raw, settings, cancel).ok()?;
    let image = preview
        .render(&renderer, &head, &raw, settings, Some(cancel))
        .ok()??;
    Some(PreviewImage {
        width: image.width as u32,
        height: image.height as u32,
        rgba: image.rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_thumbnail_uses_requested_frame_and_saved_recipe() {
        let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"]) else {
            return;
        };
        let cancel = AtomicBool::new(false);
        let settings = rpe_core::DevelopSettings::default();
        let frame = rpe_core::raw::frame_count(&paths[0]).unwrap();
        assert!(frame > 1);
        let original = decode_path(&paths[0], 1, &settings, &cancel).expect("second-frame preview");
        let edited = rpe_core::DevelopSettings {
            exposure: 1.0,
            ..settings.clone()
        };
        let result =
            decode_path(&paths[0], 1, &edited, &cancel).expect("edited second-frame preview");
        assert_eq!(
            (result.width, result.height),
            (original.width, original.height)
        );
        assert!(result.width.max(result.height) <= THUMB_SIDE);
        assert_ne!(result.rgba, original.rgba);
        assert!(decode_path(&paths[0], frame as u32, &settings, &cancel).is_none());
        let source = denoise::Source {
            original: &paths[0],
            catalog: None,
            frame: 1,
        };
        let large =
            decode_path_at(&source, &edited, &cancel, COMPARE_SIDE).expect("comparison preview");
        assert!(large.width.max(large.height) <= COMPARE_SIDE);
        assert!(large.width.max(large.height) > THUMB_SIDE);
        cancel.store(true, Ordering::Relaxed);
        assert!(decode_path_at(&source, &edited, &cancel, COMPARE_SIDE).is_none());
    }

    #[test]
    fn both_gallery_sizes_require_and_use_the_transferred_denoise_plate() {
        use rpe_catalog::{denoise_attachment as attachment, import::hash_file_until};
        use rpe_core::{
            raw::decode_editable, render::camera_dimensions, test_support::mosaic_dng, AiPlate,
        };

        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("test.dng");
        let catalog = directory.path().join("Library.rpedb");
        let (width, height) = (672, 448);
        let samples = (0..width * height)
            .map(|i| (1200 + i % 16000) as u16)
            .collect::<Vec<_>>();
        std::fs::write(&original, mosaic_dng(width, height, &samples)).unwrap();
        let source = denoise::Source {
            original: &original,
            catalog: Some(&catalog),
            frame: 0,
        };
        let cancel = AtomicBool::default();
        let mut settings = rpe_core::DevelopSettings::default();
        settings.upgrade_process();
        let sides = [THUMB_SIDE, COMPARE_SIDE];
        let ordinary = sides.map(|side| decode_path_at(&source, &settings, &cancel, side).unwrap());
        settings.ai_denoise.enabled = true;
        settings.ai_denoise.amount = 100.;
        for side in sides {
            assert!(decode_path_at(&source, &settings, &cancel, side).is_none());
        }

        let hash = hash_file_until(&original, || false).unwrap();
        let identity = attachment::Identity::for_settings(&hash, 0, &settings);
        let path = attachment::path(&catalog, identity).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let (w, h) = camera_dimensions(&decode_editable(&original, 0).unwrap());
        let plate = AiPlate::new(w, h, vec![[4000, 5000, 6000]; w * h]).unwrap();
        let mut bytes = Vec::new();
        attachment::write(&mut bytes, identity, &plate).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        for (side, original) in sides.into_iter().zip(ordinary) {
            let denoised = decode_path_at(&source, &settings, &cancel, side).unwrap();
            assert_eq!(
                (denoised.width, denoised.height),
                (original.width, original.height)
            );
            assert!(denoised.width.max(denoised.height) <= side);
            assert_ne!(denoised.rgba, original.rgba);
        }
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        for side in sides {
            assert!(decode_path_at(&source, &settings, &cancel, side).is_none());
        }
    }
}
