//! Decode and ordinary render keep their phase weights. A cache miss spends
//! 60 of the 70 rendering points on inference and 10 on the final render.
use super::{Exporter, Ordering};
use crate::denoise_preview::DenoiseStatus;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ExportPhase {
    Decoding,
    Rendering,
    Waiting,
    Loading,
    Denoising(usize, usize),
    FinishingRender,
    Encoding,
    Writing,
}

impl ExportPhase {
    pub(super) fn denoise(status: DenoiseStatus) -> Option<Self> {
        match status {
            DenoiseStatus::Pending => Some(Self::Waiting),
            DenoiseStatus::Loading => Some(Self::Loading),
            DenoiseStatus::Processing {
                completed, total, ..
            } => Some(Self::Denoising(completed, total)),
            _ => None,
        }
    }

    fn cancelable(self) -> bool {
        matches!(self, Self::Waiting | Self::Loading | Self::Denoising(..))
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Decoding => "Decoding",
            Self::Rendering | Self::FinishingRender => "Rendering",
            Self::Waiting => "Waiting to denoise",
            Self::Loading => "Loading AI Denoise for",
            Self::Denoising(..) => "Denoising",
            Self::Encoding => "Encoding",
            Self::Writing => "Writing",
        }
    }

    pub(super) fn percent_at_start(self) -> usize {
        match self {
            Self::Decoding => 0,
            Self::Rendering | Self::Waiting | Self::Loading => 15,
            Self::Denoising(done, total) => 15 + 60 * done.min(total) / total.max(1),
            Self::FinishingRender => 75,
            Self::Encoding => 85,
            Self::Writing => 97,
        }
    }
}

impl Exporter {
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.progress.as_ref().map(|p| {
            let per = 100.0 / p.total as f32;
            let pct = per * (p.done as f32 + p.phase.percent_at_start() as f32 / 100.0);
            (pct.round() as usize, 100)
        })
    }

    pub fn phase_label(&self) -> Option<String> {
        let p = self.progress.as_ref()?;
        if self.cancel.load(Ordering::Relaxed) {
            return Some("Canceling export".into());
        }
        let mut label = if p.total > 1 {
            format!("{}/{} — ", p.done + 1, p.total)
        } else {
            String::new()
        };
        label.push_str(p.phase.label());
        if p.phase.cancelable() {
            label.push(' ');
            label.push_str(&p.name);
        }
        if let ExportPhase::Denoising(done, total) = p.phase {
            // Still visible when one photo is under 1% of a large batch.
            label.push_str(&format!(" ({done}/{total} tiles)"));
        }
        Some(label)
    }

    pub(crate) fn can_cancel(&self) -> bool {
        self.is_busy()
            && !self.cancel.load(Ordering::Relaxed)
            && self.progress.as_ref().is_some_and(|p| p.phase.cancelable())
    }

    pub(crate) fn cancel(&self) {
        if self.can_cancel() {
            self.cancel.store(true, Ordering::Release);
        }
    }
}
