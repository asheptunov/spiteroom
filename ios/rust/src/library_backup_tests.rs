use super::*;
use egui::{epaint::Shape, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

struct Harness {
    context: egui::Context,
    size: egui::Vec2,
    path: std::path::PathBuf,
    ready: bool,
    backups: CatalogBackups,
    selected: Vec<AssetId>,
    local_available: bool,
}

impl Harness {
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.frame_with_bindings(events, None).0
    }

    fn frame_with_bindings(
        &mut self,
        events: Vec<Event>,
        map: Option<&crate::keyboard::Bindings>,
    ) -> (egui::FullOutput, Vec<crate::cull::Cull>) {
        let context = self.context.clone();
        let mut changes = Vec::new();
        let output = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    if let Some(map) = map {
                        changes.extend(crate::cull::gallery_shortcuts(ui, map));
                    }
                    self.backups.show(ui, Some(&self.path), self.ready);
                    self.backups.remove_button(ui, &self.selected, self.ready);
                    let local = if let [id] = self.selected.as_slice() {
                        self.local_available.then_some((*id, "card.dng"))
                    } else {
                        None
                    };
                    self.backups.rename_button(ui, local, self.ready);
                });
                self.backups.show_confirmation(
                    &context,
                    self.ready,
                    egui::Modal::new(egui::Id::new("catalog-confirm-test")).frame(
                        egui::Frame::window(&context.global_style())
                            .inner_margin(20)
                            .corner_radius(22),
                    ),
                );
            },
        );
        (output, changes)
    }

    fn click(&mut self, label: &str) {
        self.frame(vec![]);
        let point = self
            .frame(vec![])
            .shapes
            .iter()
            .rev()
            .find_map(|shape| text_point(&shape.shape, shape.clip_rect, label))
            .unwrap_or_else(|| panic!("{label} not visible at {:?}", self.size));
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(point), event(true)]);
        self.frame(vec![event(false)]);
        self.frame(vec![]);
    }
}

fn text_point(shape: &Shape, clip: Rect, label: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(text) if text.galley.text() == label => {
            let point = text.visual_bounding_rect().center();
            clip.contains(point).then_some(point)
        }
        Shape::Vec(shapes) => shapes
            .iter()
            .find_map(|shape| text_point(shape, clip, label)),
        _ => None,
    }
}

#[test]
fn catalog_backup_and_restore_controls_confirm_and_cancel_at_compact_and_wide_sizes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("FilesLibrary.json");
    let catalog = crate::catalog_session::open_local(&path).unwrap();
    let mut entry = local_backup::create(&catalog, &path, false).unwrap();
    entry.photos = 2;
    entry.missing_sources = 1;
    entry.before_removal = true;
    for width in [300.0, 820.0] {
        let mut app = Harness {
            context: Default::default(),
            size: egui::vec2(width, 600.0),
            path: path.clone(),
            ready: true,
            backups: Default::default(),
            selected: Vec::new(),
            local_available: true,
        };
        app.backups.entries = Some(vec![entry.clone()]);
        app.frame(vec![]);
        assert!(app.frame(vec![]).shapes.iter().any(|shape| text_point(
            &shape.shape,
            shape.clip_rect,
            "1 photo source needs reconnecting"
        )
        .is_some()));
        assert!(app.frame(vec![]).shapes.iter().any(|shape| text_point(
            &shape.shape,
            shape.clip_rect,
            "Before removal"
        )
        .is_some()));
        app.click("Restore…");
        assert!(app.backups.confirming());
        assert!(app.frame(vec![]).shapes.iter().any(|shape| text_point(
            &shape.shape,
            shape.clip_rect,
            "1 photo source needs reconnecting"
        )
        .is_some()));
        assert!(!app.backups.active());
        app.click("Cancel");
        assert!(!app.backups.confirming());
        assert!(!app.backups.active());
        app.ready = false;
        app.click("Create backup");
        assert!(!app.backups.active());
        app.ready = true;
        app.click("Restore…");
        app.click("Restore catalog");
        assert!(
            matches!(app.backups.pending.take(), Some(Action::Restore(name)) if name == entry.name)
        );
        app.click("Create backup");
        assert!(matches!(app.backups.pending.take(), Some(Action::Create)));
    }
}

#[test]
fn remove_confirmation_cancels_and_captures_selected_ids_at_compact_and_wide_sizes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("FilesLibrary.json");
    for (width, style) in [
        (300.0, egui::Visuals::dark()),
        (820.0, egui::Visuals::light()),
    ] {
        let mut app = Harness {
            context: Default::default(),
            size: egui::vec2(width, 600.0),
            path: path.clone(),
            ready: true,
            backups: Default::default(),
            selected: Vec::new(),
            local_available: true,
        };
        app.context.set_visuals(style);
        app.click("Remove from catalog…");
        assert!(!app.backups.confirming());
        app.selected = vec![2, 5];
        app.click("Remove from catalog…");
        assert!(app.backups.confirming());
        assert!(!app.backups.active());
        for label in [
            "Remove 2 photos from catalog?",
            "Remove the selected photos, their edits, versions, history, ratings, tags and album memberships from the catalog.",
            "All original files will be kept, including private copies on this iPad.",
            "A full catalog backup will be created first. Restore it in Settings, under Catalog backups, to recover these photos and roll back later catalog changes.",
            "Close",
            "Cancel",
            "Remove from catalog",
        ] {
            assert!(app.frame(vec![]).shapes.iter().any(|shape| text_point(&shape.shape, shape.clip_rect, label).is_some()), "{label} at {width}");
        }
        app.click("Cancel");
        assert!(!app.backups.confirming());
        assert!(!app.backups.active());
        app.click("Remove from catalog…");
        app.frame(vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(!app.backups.confirming());
        app.click("Remove from catalog…");
        // The operation must act on the IDs captured at confirmation time.
        app.selected = vec![99];
        app.click("Remove from catalog");
        assert!(matches!(app.backups.pending.take(), Some(Action::Remove(ids)) if ids == [2, 5]));
    }
}

#[test]
fn single_photo_confirmation_has_reachable_footer_and_keyboard_cancel_in_short_landscape() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("FilesLibrary.json");
    for width in [240.0, 300.0, 720.0] {
        let mut app = Harness {
            context: Default::default(),
            size: egui::vec2(width, 300.0),
            path: path.clone(),
            ready: true,
            backups: Default::default(),
            selected: vec![1],
            local_available: true,
        };
        // Open the same modal state directly because the Gallery's background
        // content intentionally scrolls independently of the confirmation.
        app.backups.confirm = Some(Confirmation::Remove(vec![1]));
        app.backups.focus_confirmation = true;
        app.frame(vec![]);
        for label in [
            "Remove photo from catalog?",
            "Close",
            "Cancel",
            "Remove from catalog",
        ] {
            assert!(
                app.frame(vec![]).shapes.iter().any(|shape| text_point(
                    &shape.shape,
                    shape.clip_rect,
                    label
                )
                .is_some()),
                "{label} at {width}"
            );
        }
        app.frame(vec![Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(!app.backups.confirming());
        assert!(!app.backups.active());
    }
}

#[test]
fn removal_error_before_publication_keeps_gallery_context_for_retry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("FilesLibrary.json");
    let error = std::io::Error::from_raw_os_error(libc::ENOSPC);
    let result = Completion::replacement_failed(&path, &error, true);
    assert_eq!(result.status, ChangeStatus::Unchanged);
    assert!(result.message.contains("Could not remove photos"));
}

#[test]
fn failed_replacement_recovery_leaves_gallery_closed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("FilesLibrary.json");
    let record = root.path().join("CatalogRestoreFinalizing");
    std::fs::create_dir(&record).unwrap();
    std::fs::write(record.join("transaction.json"), b"damaged recovery record").unwrap();
    let error = std::io::Error::from_raw_os_error(libc::ENOSPC);
    let result = Completion::replacement_failed(&path, &error, true);
    assert_eq!(result.status, ChangeStatus::Unresolved);
    assert!(result
        .message
        .contains("Could not complete the catalog change"));
    assert!(record.join("transaction.json").exists());
}

#[test]
fn rename_requires_one_local_original_and_explicit_confirmation() {
    let root = tempfile::tempdir().unwrap();
    for (width, visuals) in [
        (300.0, egui::Visuals::dark()),
        (820.0, egui::Visuals::light()),
    ] {
        let mut app = Harness {
            context: Default::default(),
            size: egui::vec2(width, 600.),
            path: root.path().join("FilesLibrary.json"),
            ready: true,
            backups: Default::default(),
            selected: vec![1, 2],
            local_available: true,
        };
        app.context.set_visuals(visuals);
        app.click("Rename original…");
        assert!(!app.backups.confirming());
        app.selected = vec![2];
        app.local_available = false;
        let explanation = "Select one photo copied to this iPad to rename it.";
        assert!(app.frame(vec![]).shapes.iter().any(|shape| text_point(
            &shape.shape,
            shape.clip_rect,
            explanation
        )
        .is_some()));
        app.click("Rename original…");
        assert!(!app.backups.confirming());
        app.local_available = true;
        app.click("Rename original…");
        assert!(app.backups.confirming());
        app.click("Rename original");
        assert!(!app.backups.active()); // The unchanged filename cannot be confirmed.
        app.click("Cancel");
        assert!(!app.backups.confirming());
        app.click("Rename original…");
        app.frame(vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(!app.backups.confirming());
        assert!(!app.backups.active());
        app.click("Rename original…");
        // Simulate a name entered in the confirmation. The modal keeps the
        // original selection and filename even if gallery selection changes.
        app.backups.confirm = Some(Confirmation::Rename(2, "card.dng".into(), "Beach".into()));
        app.selected = vec![99];
        app.click("Rename original");
        assert!(
            matches!(app.backups.pending.take(), Some(Action::Rename(2, old, stem)) if old == "card.dng" && stem == "Beach")
        );
    }
}

#[test]
fn rename_failure_without_publication_is_refused_and_lost_receipt_blocks_library() {
    use crate::local_rename::RenameFailure;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("FilesLibrary.json");
    let refused =
        Completion::rename_failed(&path, RenameFailure::Refused("invalid filename".into()));
    assert_eq!(refused.status, ChangeStatus::Unchanged);
    let lost = Completion::rename_failed(
        &path,
        RenameFailure::Published("lost completion receipt".into()),
    );
    assert_eq!(lost.status, ChangeStatus::Unresolved);
}

#[test]
fn rename_confirmation_owns_filename_text_and_blocks_custom_cull_shortcuts() {
    let root = tempfile::tempdir().unwrap();
    let mut app = Harness {
        context: Default::default(),
        size: egui::vec2(820., 600.),
        path: root.path().join("FilesLibrary.json"),
        ready: true,
        backups: Default::default(),
        selected: vec![1],
        local_available: true,
    };
    let map =
        crate::keyboard::Bindings::from_rows(&[("develop.rate-1".into(), "Q".into())]).unwrap();
    let key = || {
        vec![
            Event::Key {
                key: egui::Key::Q,
                physical_key: Some(egui::Key::Q),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text("q".into()),
            Event::Key {
                key: egui::Key::Q,
                physical_key: Some(egui::Key::Q),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    assert!(matches!(
        app.frame_with_bindings(key(), Some(&map)).1.as_slice(),
        [crate::cull::Cull::Rating(1)]
    ));
    app.click("Rename original…");
    // A configured shortcut cannot act while Cancel or the rename modal owns focus.
    assert!(app.frame_with_bindings(key(), Some(&map)).1.is_empty());
    app.click("card");
    assert!(app.frame_with_bindings(key(), Some(&map)).1.is_empty());
    assert!(
        matches!(&app.backups.confirm, Some(Confirmation::Rename(1, _, stem)) if stem.contains('q'))
    );
    assert!(!app.backups.active());
    app.click("Cancel");
    assert!(!app.backups.confirming());
    assert!(!app.backups.active());
}
