//! The Gallery owns one exclusive catalog worker and drains every competing task
//! before moving its only catalog connection into a replacement operation.
use super::{
    super::{missing_registry_entries, EmptyApp, Registry},
    *,
};
use std::{rc::Rc, sync::Arc};

enum Task {
    Create,
    Rename {
        catalog: rpe_catalog::Catalog,
        id: AssetId,
        old: String,
        stem: String,
    },
    Restore {
        catalog: rpe_catalog::Catalog,
        name: String,
    },
    Remove {
        catalog: rpe_catalog::Catalog,
        ids: Vec<AssetId>,
    },
}

impl EmptyApp {
    pub(in super::super) fn backup_ready(&self) -> bool {
        self.gallery_ready()
            && !self.proof_session.work_pending()
            && !self.info.is_open()
            && !self.organization.modal_open()
            && !self.paste_pending
            && self.catalog.is_some()
    }

    pub(in super::super) fn poll_backups(&mut self, ctx: &egui::Context) {
        if let Some(worker) = &self.backups.flight {
            let result = match worker.receive.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Completion {
                    message: "Catalog task interrupted. Reopen the library to retry.".into(),
                    status: ChangeStatus::Unresolved,
                },
            };
            let replacing = worker.replacing;
            let renaming = worker.renaming;
            self.backups.flight = None;
            self.backups.message = Some(result.message);
            if replacing && result.status == ChangeStatus::Unresolved {
                // An unverified replacement must not be reopened or retried
                // through the ordinary Gallery path. Keep the recovery files.
                self.registry_path = None;
                self.assets.clear();
                self.unresolved_legacy.clear();
                self.selection.done();
                self.paste_history.clear();
                self.thumbs.reset();
                self.inspection_thumbs.reset();
            } else if replacing {
                self.reload_after_replacement(result.status == ChangeStatus::Changed && !renaming);
            } else if let Some(path) = &self.registry_path {
                self.backups.refresh(path);
            }
        }
        if self.backups.pending.is_none() {
            return;
        }
        self.thumbs.update(ctx, None, &[], |_| None);
        self.inspection_thumbs.update(ctx, None, &[], |_| None);
        if !self.recovery_ready()
            || self.proof_session.work_pending()
            || !self.thumbs.idle()
            || !self.inspection_thumbs.idle()
            || self.retiring.is_some()
            || !self.imports.ready()
            || crate::files::busy()
            || self.batch_export.active()
            || self.copy_originals.active()
            || self.preview.is_some()
            || self.inspection.is_some()
        {
            return;
        }
        let action = self.backups.pending.take().unwrap();
        let Some(path) = self.registry_path.clone() else {
            return;
        };
        let task = match action {
            Action::Create => Task::Create,
            action => {
                self.info = Default::default();
                let Some(catalog) = self.catalog.take() else {
                    return;
                };
                match Rc::try_unwrap(catalog) {
                    Ok(catalog) => match action {
                        Action::Restore(name) => Task::Restore { catalog, name },
                        Action::Remove(ids) => Task::Remove { catalog, ids },
                        Action::Rename(id, old, stem) => Task::Rename {
                            catalog,
                            id,
                            old,
                            stem,
                        },
                        Action::Create => unreachable!(),
                    },
                    Err(catalog) => {
                        self.catalog = Some(catalog);
                        self.backups.message =
                            Some("Finish the current library task and try again.".into());
                        return;
                    }
                }
            }
        };
        let replacing = !matches!(&task, Task::Create);
        let removing = matches!(&task, Task::Remove { .. });
        let renaming = matches!(&task, Task::Rename { .. });
        let label = match &task {
            Task::Create => "Creating catalog backup…",
            Task::Rename { .. } => "Renaming original…",
            Task::Restore { .. } => "Restoring catalog…",
            Task::Remove { .. } => "Removing photos from catalog…",
        };
        let (sender, receive) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            if let Task::Rename {
                catalog,
                id,
                old,
                stem,
            } = task
            {
                let outcome = crate::local_rename::rename(&catalog, &path, id, &old, &stem);
                drop(catalog);
                let completion = match outcome {
                    Ok(()) => Completion {
                        message: "Original renamed.".into(),
                        status: ChangeStatus::Changed,
                    },
                    Err(error) => match crate::local_rename::resume(&path) {
                        Ok(true) => Completion {
                            message: "Original renamed after an interruption.".into(),
                            status: ChangeStatus::Changed,
                        },
                        Ok(false) => Completion {
                            message: format!("Could not rename original. {error}"),
                            status: ChangeStatus::Unchanged,
                        },
                        Err(recovery) => Completion {
                            message: format!("Could not finish renaming. {recovery}"),
                            status: ChangeStatus::Unresolved,
                        },
                    },
                };
                let _ = sender.send(completion);
                repaint.request_repaint();
                return;
            }
            let result = match task {
                Task::Rename { .. } => unreachable!(),
                Task::Create => local_backup::create_online(&path).map(|backup| {
                    if backup.missing_sources == 0 {
                        "Catalog backup created.".into()
                    } else {
                        format!(
                            "Catalog backup created. {}.",
                            missing_sources_notice(backup.missing_sources)
                        )
                    }
                }),
                Task::Restore { catalog, name } => local_backup::restore(catalog, &path, &name)
                    .map(|_| {
                        "Catalog restored. The previous catalog is available in backups.".into()
                    }),
                Task::Remove { catalog, ids } => {
                    local_backup::remove(catalog, &path, &ids).map(|_| {
                        let removed = if ids.len() == 1 {
                            "Removed 1 photo.".into()
                        } else {
                            format!("Removed {} photos.", ids.len())
                        };
                        format!("{removed} The previous catalog is available in backups.")
                    })
                }
            };
            let result = match result {
                Ok(message) => Completion {
                    message,
                    status: if replacing {
                        ChangeStatus::Changed
                    } else {
                        ChangeStatus::Unchanged
                    },
                },
                Err(error) if replacing => {
                    Completion::replacement_failed(&path, error.as_ref(), removing)
                }
                Err(error) => Completion {
                    message: error.to_string(),
                    status: ChangeStatus::Unchanged,
                },
            };
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.backups.flight = Some(Flight {
            receive,
            label,
            replacing,
            renaming,
        });
    }

    fn reload_after_replacement(&mut self, changed: bool) {
        let Some(path) = self.registry_path.clone() else {
            return;
        };
        self.backups.refresh(&path);
        let loaded = (|| -> Result<_, String> {
            crate::local_rename::resume(&path)?;
            let resumed = local_backup::resume_restore(&path).map_err(|error| error.to_string())?;
            self.assets.clear();
            self.unresolved_legacy.clear();
            self.thumbs.reset();
            self.inspection_thumbs.reset();
            if changed || resumed {
                self.selection = Default::default();
                self.paste_history.clear();
                self.organization = Default::default();
                self.browse = Default::default();
                self.scope_assets = 0;
            } else {
                self.browse.invalidate();
            }
            let registry = Registry::load(&path)?;
            let catalog = crate::catalog_session::open_local(&path)?;
            let unresolved = missing_registry_entries(&registry, &catalog)?;
            self.organization
                .reload(&catalog)
                .map_err(|error| error.to_string())?;
            Ok((registry, catalog, unresolved))
        })();
        match loaded {
            Ok((registry, catalog, unresolved)) => {
                self.registry = Arc::new(registry);
                self.catalog = Some(Rc::new(catalog));
                self.unresolved_legacy = unresolved;
                self.refresh_assets();
                self.recover_edit();
            }
            Err(error) => {
                self.registry_path = None;
                self.backups.message = None;
                self.error = Some(format!(
                    "Could not reopen the photo library after the catalog task. {error}"
                ));
            }
        }
    }
}
