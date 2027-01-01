use super::*;
use rpe_catalog::relink::{RelinkOptions, RelinkPreview, RelinkTarget};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

/// Owned by the open catalog's UI state. Dropping or replacing that state
/// drops the only receiver; workers never receive a catalog connection.
pub(crate) struct Job {
    results: Receiver<Option<RelinkPreview>>,
    cancel: Arc<AtomicBool>,
    catalog_path: Option<PathBuf>,
    target: Option<(AssetId, PathBuf, String)>,
}

impl Job {
    fn start(app: &RpeApp, options: RelinkOptions) -> Result<Self, String> {
        let catalog = &app.session.catalog;
        let target = match options.target {
            RelinkTarget::Asset(id) => {
                let asset = catalog
                    .get(id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "The photo is no longer in this catalog.".to_owned())?;
                Some((id, asset.path, asset.content_hash))
            }
            _ => None,
        };
        let catalog_path = catalog.path().map(Path::to_path_buf);
        let (send, results) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("relink-discovery".into())
            .spawn(move || {
                let _ = send.send(RelinkPreview::discover(options, &worker_cancel));
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            results,
            cancel,
            catalog_path,
            target,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn still_current(&self, app: &RpeApp) -> rpe_catalog::Result<bool> {
        let catalog = &app.session.catalog;
        if catalog.path() != self.catalog_path.as_deref() {
            return Ok(false);
        }
        let Some((id, path, hash)) = &self.target else {
            return Ok(true);
        };
        Ok(catalog
            .get(*id)?
            .is_some_and(|asset| asset.path == *path && asset.content_hash == *hash))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) fn start(app: &mut RpeApp, options: RelinkOptions) {
    if app.catalog_flow.relink.is_some() {
        app.status = "Finish or cancel the current search first.".into();
        return;
    }
    match Job::start(app, options) {
        Ok(job) => {
            app.catalog_flow.relink = Some(job);
            app.status = "Searching for missing originals…".into();
        }
        Err(e) => app.status = format!("Could not search for originals: {e}"),
    }
}

pub(crate) fn pump(app: &mut RpeApp, ctx: &egui::Context) {
    let Some(job) = &app.catalog_flow.relink else {
        return;
    };
    let result = match job.results.try_recv() {
        Err(TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        result => result,
    };
    let job = app.catalog_flow.relink.take().unwrap();
    app.status = if job.canceled() {
        "Search canceled.".into()
    } else if let Ok(Some(preview)) = result {
        let changing = app.import_flow.importer.is_busy()
            || app.overlays.moving_originals()
            || app.overlays.rename.is_busy()
            || app.catalog_flow.request.is_some();
        match job.still_current(app) {
            Ok(true) if !changing => match preview.apply(&app.session.catalog) {
                Ok(report) => {
                    app.apply_relink_report(report);
                    ctx.request_repaint();
                    return;
                }
                Err(e) => format!("Relink failed: {e}"),
            },
            Ok(_) => "The catalog changed during the search. Try again.".into(),
            Err(e) => format!("Could not verify the catalog: {e}"),
        }
    } else {
        "Search ended before it could finish.".into()
    };
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_catalog::relink::RelinkSearch;
    use sha2::{Digest, Sha256};

    fn fixture(dir: &Path) -> (RpeApp, AssetId, PathBuf, RelinkPreview) {
        let catalog = Catalog::open(dir.join("test.rpedb")).unwrap();
        let destination = dir.join("verified.arw");
        std::fs::write(&destination, b"original").unwrap();
        let mut original = crate::smoke_helpers::fake_asset();
        original.path = dir.join("missing.arw");
        original.content_hash = format!("{:x}", Sha256::digest(b"original"));
        let id = catalog.insert_asset(&original).unwrap();
        let preview = RelinkPreview::discover(
            RelinkOptions {
                target: RelinkTarget::Asset(id),
                search: RelinkSearch::File(destination.clone()),
                fan_out: false,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        (RpeApp::new(catalog), id, destination, preview)
    }

    fn ready(app: &mut RpeApp, id: AssetId, preview: RelinkPreview) {
        let catalog = &app.session.catalog;
        let asset = catalog.get(id).unwrap().unwrap();
        let (send, results) = mpsc::sync_channel(1);
        send.send(Some(preview)).unwrap();
        app.catalog_flow.relink = Some(Job {
            results,
            cancel: Arc::default(),
            catalog_path: catalog.path().map(Path::to_path_buf),
            target: Some((asset.id, asset.path, asset.content_hash)),
        });
    }

    #[test]
    fn relink_ready_result_cannot_apply_after_cancel_or_catalog_replacement() {
        for cancel in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, id, destination, preview) = fixture(dir.path());
            ready(&mut app, id, preview);
            if cancel {
                app.catalog_flow.relink.as_ref().unwrap().cancel();
            } else {
                let other = Catalog::open(dir.path().join("other.rpedb")).unwrap();
                let stale = app.session.catalog.get(id).unwrap().unwrap();
                let mut candidate = crate::smoke_helpers::fake_asset();
                candidate.path = stale.path;
                candidate.content_hash = stale.content_hash;
                assert_eq!(other.insert_asset(&candidate).unwrap(), id);
                // Simulate replacement while retaining the queued result.
                // The normal lifecycle drops the entire job along with the app.
                app.session.catalog = other;
            }
            pump(&mut app, &egui::Context::default());
            assert!(app.catalog_flow.relink.is_none());
            assert_ne!(
                app.session.catalog.get(id).unwrap().unwrap().path,
                destination
            );
        }
    }

    #[test]
    fn relink_ready_result_cannot_apply_after_target_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, id, _, preview) = fixture(dir.path());
        ready(&mut app, id, preview);
        let changed = dir.path().join("other-missing.arw");
        app.session.catalog.relink_path(id, &changed).unwrap();
        pump(&mut app, &egui::Context::default());
        assert_eq!(app.session.catalog.get(id).unwrap().unwrap().path, changed);
    }

    #[test]
    fn relink_ready_result_applies_to_owning_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, id, destination, preview) = fixture(dir.path());
        ready(&mut app, id, preview);
        pump(&mut app, &egui::Context::default());
        assert_eq!(
            app.session.catalog.get(id).unwrap().unwrap().path,
            destination
        );
    }
}
