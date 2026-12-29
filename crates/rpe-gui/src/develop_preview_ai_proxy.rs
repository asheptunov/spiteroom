//! Temporary camera-space AI preview. Only the full plate is eligible for
//! persistence, export and the settled render.
use super::*;
use std::sync::Weak;

pub(in crate::develop_preview) struct Reduced {
    source: Weak<Vec<[u16; 3]>>,
    shape: (usize, usize, usize),
    plate: AiPlate,
}

impl Reduced {
    fn get(
        slot: &mut Option<Self>,
        full: &AiPlate,
        ds: usize,
        cancel: &AtomicBool,
    ) -> Option<AiPlate> {
        let shape = (full.width, full.height, ds);
        let source = Arc::downgrade(&full.rgb);
        if let Some(old) = slot {
            if old.shape == shape && old.source.ptr_eq(&source) {
                return Some(old.plate.clone());
            }
        }
        // Match the origin and floor dimensions of the reduced RAW head.
        // Retain no strong reference to a previous photo's full-resolution data.
        let (w, h) = (full.width / ds, full.height / ds);
        if w == 0 || h == 0 {
            return None;
        }
        let mut rgb = Vec::with_capacity(w * h);
        let count = (ds * ds) as u64;
        for rows in full.rgb.chunks_exact(full.width * ds) {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            for x in 0..w {
                let mut sum = [0u64; 3];
                for row in rows.chunks_exact(full.width) {
                    for p in &row[x * ds..(x + 1) * ds] {
                        for c in 0..3 {
                            sum[c] += u64::from(p[c]);
                        }
                    }
                }
                rgb.push(sum.map(|s| ((s + count / 2) / count) as u16));
            }
        }
        let plate = AiPlate::new(w, h, rgb)?;
        *slot = Some(Self {
            source,
            shape,
            plate: plate.clone(),
        });
        Some(plate)
    }
}

pub(super) fn render(
    renderer: &CpuRenderer,
    caches: &mut Caches,
    req: &Request,
    ds: usize,
) -> Option<RenderPassResult> {
    let Some(full) = caches
        .ai
        .plate
        .as_ref()
        .filter(|_| denoise_requested(&req.settings))
    else {
        return native::base_pass(renderer, caches, req, ds);
    };
    // Manual NR after AI needs the full head's guide planes. Leave the
    // previous texture up until that pass completes.
    if req.settings.ai_denoise.separate_chroma()
        && (req.settings.luma_nr > 0. || req.settings.color_nr > 0.)
    {
        return None;
    }
    let reduced = Reduced::get(&mut caches.reduced, full, ds, &req.cancel)?;
    render_pass_with_ai(renderer, caches, req, ds, |_, _, _, _| Some(reduced))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::develop_preview::denoise_tests::{caches, request};

    #[test]
    fn reduction_uses_only_complete_blocks_and_tracks_the_source() {
        let cancel = AtomicBool::new(false);
        let mut slot = None;
        let a = AiPlate::new(5, 3, (0..15).map(|i| [i, 0, 65535]).collect()).unwrap();
        let b = Reduced::get(&mut slot, &a, 2, &cancel).unwrap();
        assert_eq!(&*b.rgb, &[[3, 0, 65535], [5, 0, 65535]]);
        let hit = Reduced::get(&mut slot, &a.clone(), 2, &cancel).unwrap();
        assert!(Arc::ptr_eq(&hit.rgb, &b.rgb));
        let replacement = AiPlate::new(5, 3, vec![[88; 3]; 15]).unwrap();
        cancel.store(true, Ordering::Relaxed);
        assert!(Reduced::get(&mut slot, &replacement, 2, &cancel).is_none());
        cancel.store(false, Ordering::Relaxed);
        assert_eq!(
            Reduced::get(&mut slot, &replacement, 2, &cancel)
                .unwrap()
                .rgb[0],
            [88; 3]
        );
        drop(replacement);
        assert!(slot.unwrap().source.upgrade().is_none());
    }

    #[test]
    fn dragging_amount_uses_the_clean_plate_without_replacing_it() {
        let cpu = CpuRenderer::default();
        let mut c = caches(64, true);
        let mut req = request(DevelopSettings::default());
        rpe_core::develop::set_ai_denoise(&mut req.settings, true);
        let plate = AiPlate::new(64, 32, vec![[12000; 3]; 64 * 32]).unwrap();
        c.ai.plate = Some(plate.clone());
        c.ai.status = DenoiseStatus::Applied;
        req.settings.ai_denoise.set_amount(30.);
        let low = render(&cpu, &mut c, &req, 2).unwrap().unwrap().0;
        req.settings.ai_denoise.set_amount(90.);
        let high = render(&cpu, &mut c, &req, 2).unwrap().unwrap().0;
        assert_ne!(low, high);
        assert!(Arc::ptr_eq(&plate.rgb, &c.ai.plate.as_ref().unwrap().rgb));
        let full = |cache: &mut Caches| {
            render_pass_with_ai(&cpu, cache, &req, 1, |_, _, _, _| Some(plate.clone()))
                .unwrap()
                .unwrap()
                .0
        };
        let mut fresh = caches(64, true);
        fresh.ai.status = DenoiseStatus::Applied;
        assert_eq!(full(&mut c), full(&mut fresh));
        assert!(
            render_pass_with_ai(&cpu, &mut c, &req, 2, |_, _, _, _| Some(plate.clone()))
                .unwrap()
                .is_err()
        );
        req.cancel.store(true, Ordering::Relaxed);
        assert!(render(&cpu, &mut c, &req, 2).is_none());
        req.cancel.store(false, Ordering::Relaxed);
        req.settings.luma_nr = 15.;
        assert!(render(&cpu, &mut c, &req, 2).is_none());
    }
}
