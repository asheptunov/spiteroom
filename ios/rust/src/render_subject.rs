#[cfg(target_os = "ios")]
use rpe_core::{CpuRenderer, DecodedRaw};
use rpe_core::{DevelopSettings, MaskComponent};
#[cfg(target_os = "ios")]
use spiteroom_ios_bridge::subject::{self, Foreground};
use spiteroom_ios_bridge::subject::{SelectionError, Target};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(super) struct SelectionRequest {
    pub id: u64,
    pub settings: DevelopSettings,
    pub target: Target,
    pub cancel: Arc<AtomicBool>,
}

pub struct SelectionResult {
    pub id: u64,
    pub component: Result<MaskComponent, SelectionError>,
}

#[derive(Default)]
pub(super) struct SelectionQueue {
    latest_id: u64,
    cancel: Option<Arc<AtomicBool>>,
    pending: Option<SelectionRequest>,
    result: Option<SelectionResult>,
}

impl SelectionQueue {
    pub fn submit(
        &mut self,
        settings: DevelopSettings,
        target: Target,
        cancel: Arc<AtomicBool>,
    ) -> u64 {
        self.clear();
        self.latest_id += 1;
        self.cancel = Some(cancel.clone());
        self.pending = Some(SelectionRequest {
            id: self.latest_id,
            settings,
            target,
            cancel,
        });
        self.latest_id
    }

    pub fn take(&mut self) -> Option<SelectionRequest> {
        self.pending.take()
    }

    pub fn publish(&mut self, result: SelectionResult) -> bool {
        if result.id != self.latest_id
            || self
                .cancel
                .as_ref()
                .is_none_or(|flag| flag.load(Ordering::Relaxed))
        {
            return false;
        }
        self.result = Some(result);
        true
    }

    pub fn poll(&mut self) -> Option<SelectionResult> {
        self.result.take()
    }

    pub fn clear(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.result = None;
    }
}

#[cfg(target_os = "ios")]
pub(super) fn run(
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    model: &impl Foreground,
    request: &SelectionRequest,
    frame: u32,
) -> SelectionResult {
    let started = std::time::Instant::now();
    let component = subject::render_input(renderer, raw, &request.settings, &request.cancel)
        .and_then(|image| {
            let rendering = started.elapsed();
            let segmentation = std::time::Instant::now();
            let component = subject::select(
                model,
                &image,
                &request.settings,
                frame,
                request.target,
                &request.cancel,
            );
            if enabled_benchmark() {
                crate::log(&format!(
                    "[subject-bench] {:?} render_ms={:.1} selection_ms={:.1}",
                    request.target,
                    rendering.as_secs_f64() * 1000.0,
                    segmentation.elapsed().as_secs_f64() * 1000.0
                ));
                crate::render::log_footprint("subject");
                if request.target == Target::Subject && component.is_ok() {
                    benchmark_input_and_cancel(model, &image);
                }
            }
            component
        });
    SelectionResult {
        id: request.id,
        component,
    }
}

#[cfg(target_os = "ios")]
fn benchmark_input_and_cancel(model: &impl Foreground, image: &rpe_core::RenderedImage) {
    use std::{io::Write, time::Duration};

    let path = std::env::temp_dir().join("spiteroom-Subject-input.ppm");
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&path)?;
        write!(file, "P6\n{} {}\n255\n", image.width, image.height)?;
        let rgb: Vec<_> = image
            .rgba
            .chunks_exact(4)
            .flat_map(|pixel| pixel[..3].iter().copied())
            .collect();
        file.write_all(&rgb)
    })();
    crate::log(&format!(
        "[subject-bench] input={path:?} written={written:?}"
    ));

    // Exercise a second Vision inference that is interrupted in flight. The
    // regular selection above is already complete and its timing was logged.
    let cancel = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(1));
            cancel.store(true, Ordering::Relaxed);
        });
        model.coverage(image, &cancel)
    });
    crate::log(&format!(
        "[subject-bench] interrupted={}",
        result == Err(SelectionError::Cancelled)
    ));
}

#[cfg(target_os = "ios")]
pub fn enabled_benchmark() -> bool {
    extern "C" {
        fn spiteroom_subject_benchmark_enabled() -> bool;
    }
    // In a Release app the native function always returns false.
    unsafe { spiteroom_subject_benchmark_enabled() }
}

#[cfg(not(target_os = "ios"))]
pub fn enabled_benchmark() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_invalidation_discards_in_flight_selection() {
        let lifecycle = spiteroom_ios_bridge::Lifecycle::default();
        lifecycle.set_attached(true);
        lifecycle.set_active(true);
        let request = lifecycle.request().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        request.bind_cancellation(&cancel);
        let mut queue = SelectionQueue::default();
        let id = queue.submit(DevelopSettings::default(), Target::Subject, cancel);
        let job = queue.take().unwrap();
        lifecycle.set_active(false);
        assert!(job.cancel.load(Ordering::Relaxed));
        assert!(!queue.publish(SelectionResult {
            id,
            component: Err(SelectionError::Cancelled)
        }));
        lifecycle.set_active(true);
        let fresh = lifecycle.request().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        fresh.bind_cancellation(&cancel);
        let id = queue.submit(DevelopSettings::default(), Target::Subject, cancel);
        assert!(queue.publish(SelectionResult {
            id,
            component: Err(SelectionError::NoSubject)
        }));
    }

    #[test]
    fn superseded_or_cancelled_requests_cannot_publish() {
        let mut queue = SelectionQueue::default();
        let old = queue.submit(DevelopSettings::default(), Target::Subject, Arc::default());
        let job = queue.take().unwrap();
        let new = queue.submit(
            DevelopSettings::default(),
            Target::Background,
            Arc::default(),
        );
        assert!(job.cancel.load(Ordering::Relaxed));
        assert!(!queue.publish(SelectionResult {
            id: old,
            component: Err(SelectionError::Vision)
        }));
        assert!(queue.publish(SelectionResult {
            id: new,
            component: Err(SelectionError::NoSubject)
        }));
        assert_eq!(queue.poll().unwrap().id, new);
        queue.clear();
        assert!(!queue.publish(SelectionResult {
            id: new,
            component: Err(SelectionError::Cancelled)
        }));
    }
}
