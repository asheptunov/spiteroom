//! What survives a lost or overtaken render request.

use super::*;

/// Coalesce: skip ahead to the most recent queued request. A denoise Retry or
/// Cancel is carried across, since only the request after the click holds it.
pub(super) fn newest(mut req: Request, rx: &Receiver<Request>) -> Request {
    while let Ok(mut newer) = rx.try_recv() {
        if !newer.retry_ai && !newer.cancel_ai {
            newer.retry_ai = req.retry_ai;
            newer.cancel_ai = req.cancel_ai;
            newer.download_ai = req.download_ai;
        }
        req = newer;
    }
    req
}

/// A panic took the worker. Release the render so the app can idle; the next
/// edit or photo starts a new worker.
pub(super) fn worker_stopped(preview: &mut LivePreview) {
    preview.worker = None;
    preview.in_flight = false;
    preview.cancel = None;
    preview.native = Default::default();
    preview.status.error = Some("Couldn\u{2019}t render this photo.".into());
}
