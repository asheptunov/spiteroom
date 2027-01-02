use super::*;
use egui::Ui;
use v2::preview::{self, Feature};

use rpe_catalog::organization::Organization;
const PRESETS: [u16; 4] = [30, 60, 120, 240];
#[derive(Default)]
pub(crate) struct Prefs {
    saved: Organization,
    gap: u16,
    custom: Option<String>,
}
impl Prefs {
    pub(crate) fn init(&mut self, s: &Organization, gap: u16) {
        self.saved = s.clone();
        self.gap = gap;
        self.custom = (!PRESETS.contains(&gap)).then(|| gap.to_string());
    }
    pub(super) fn valid(&self) -> bool {
        self.custom
            .as_ref()
            .is_none_or(|s| s.parse::<u16>().is_ok_and(|m| (1..=1440).contains(&m)))
    }
}
pub(super) fn can_save(ov: &ImportOverlay) -> bool {
    let p = &ov.gallery.prefs;
    let s = &ov.organization;
    (!s.managed || !s.root.as_os_str().is_empty())
        && (!s.group || p.valid())
        && (p.saved.group != s.group
            || p.saved.managed != s.managed
            || (s.managed && p.saved.root != s.root)
            || (s.group && p.gap != ov.gap))
}
pub(super) fn save_button(ui: &mut Ui, enabled: bool) -> bool {
    let r = ui
        .add_enabled_ui(enabled, |ui| v2::icon(ui, "Save import defaults", "save"))
        .inner;
    v2::help(r,"Save grouping, interval and library settings for this catalog. Choose Move separately each time.").clicked()
}
pub(super) fn save(ov: &mut ImportOverlay, c: &Catalog) {
    if !can_save(ov) {
        return;
    }
    ov.settings_message = match ov.organization.save_defaults(c, ov.gap) {
        Ok(()) => {
            ov.gallery.prefs.init(&ov.organization, ov.gap);
            None
        }
        Err(e) => Some(format!("Could not save settings. {e}")),
    };
}
fn duration(m: u16) -> String {
    match (m / 60, m % 60) {
        (0, 1) => "1 minute".into(),
        (0, m) => format!("{m} minutes"),
        (1, 0) => "1 hour".into(),
        (h, 0) => format!("{h} hours"),
        (h, m) => format!("{h} h {m} min"),
    }
}
fn interval(ui: &mut Ui, gap: &mut u16, p: &mut Prefs) {
    let hint =
        "Start a new shoot after this much time between photos. Manual groups take priority.";
    v2::setting_row(ui, "New shoot after", hint, |ui| {
        let label = if p.custom.is_some() {
            "Custom".into()
        } else {
            duration(*gap)
        };
        let r = v2::dropdown("shoot gap presets")
            .width(110.)
            .selected_text(label)
            .show_ui(ui, |ui| {
                for m in PRESETS {
                    if ui
                        .selectable_label(p.custom.is_none() && *gap == m, duration(m))
                        .clicked()
                    {
                        *gap = m;
                        p.custom = None;
                    }
                }
                if ui.selectable_label(p.custom.is_some(), "Custom").clicked() {
                    p.custom = Some(gap.to_string());
                }
            });
        v2::help(r.response, hint);
    });
    if let Some(text) = &mut p.custom {
        let hint = "Enter a whole number of minutes from 1 minute to 24 hours.";
        v2::setting_row(ui, "Minutes", hint, |ui| {
            let field = v2::field(ui, text).desired_width(64.).char_limit(4);
            v2::help(ui.add(field), hint);
            if let Ok(m @ 1..=1440) = text.parse::<u16>() {
                *gap = m;
                if m >= 60 {
                    crate::v2::note(ui, duration(m));
                }
            } else {
                ui.colored_label(ui.visuals().error_fg_color, "1 min to 24 h");
            }
        });
    }
}
pub(super) fn show(ui: &mut Ui, ov: &mut ImportOverlay, catalog: &Catalog) -> bool {
    if !rpe_catalog::organization::available(catalog).unwrap_or(false) {
        return false;
    }
    let settings = &mut ov.organization;
    if preview::toggle(ui, &mut settings.group, "Group into shoots", Feature::Shoots,
        "Start a shoot after a gap in capture times. Group photos without a time zone separately by camera time.")
        .changed()
    {
        ov.settings_message = None;
        ov.gallery.mode = None;
        ov.gallery.cancel_edit();
    }
    if settings.group {
        interval(ui, &mut ov.gap, &mut ov.gallery.prefs);
    }
    if preview::toggle(
        ui,
        &mut settings.managed,
        "Manage folders",
        Feature::ManagedFolders,
        "Organize new photos in dated folders under one library folder.",
    )
    .changed()
    {
        ov.settings_message = None;
        ov.move_files = false;
        if settings.managed {
            ov.extract_frames = false;
        }
    }
    if settings.managed {
        let hint="Choose Copy to leave the source files in place. Choose Move to relocate originals and XMP files on this drive. Other catalogs may lose their links.";
        v2::setting_row(ui, "This import", hint, |ui| {
            let w = ui.available_width().min(204.);
            let r = ui.allocate_ui_with_layout(
                egui::vec2(w, 36.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if let Some(m) = v2::segment_preview(
                        ui,
                        ui.id().with("transfer"),
                        ov.move_files,
                        &[(false, "Copy"), (true, "Move")],
                        true,
                        Feature::MoveOriginals,
                        hint,
                    ) {
                        ov.move_files = m;
                    }
                },
            );
            v2::help(r.response, hint);
        });
        ui.horizontal(|ui| {
            ui.label("Library folder");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Choose…").clicked() {
                    if let Some(dir) = platform::pick_folder() {
                        settings.root = dir;
                        ov.settings_message = None;
                    }
                }
            });
        });
        if !settings.root.as_os_str().is_empty() {
            let dest = settings.destination().display().to_string();
            ui.add(egui::Label::new(&dest).truncate())
                .on_hover_text(format!("Organize photos in dated folders under {dest}"));
        }
    }
    if (settings.group || settings.managed)
        && rpe_catalog::organization::needs_upgrade(catalog).unwrap_or(true)
    {
        ui.label(concat!(
            "Saving or importing will back up and upgrade this catalog. Earlier versions of ",
            env!("RPE_BRAND_DISPLAY_NAME"),
            " can only open the backup."
        ));
    }
    if !v2::enabled(ui.ctx())
        && ui
            .add_enabled(can_save(ov), egui::Button::new("Save import defaults"))
            .clicked()
    {
        save(ov, catalog);
    }
    if let Some(msg) = &ov.settings_message {
        ui.label(msg);
    }
    let settings = &ov.organization;
    let managed = settings.managed;
    if !v2::enabled(ui.ctx()) && settings.group && ov.rows.iter().any(|(_, checked)| *checked) {
        let summary = super::gallery::plan::selected(ui, ov);
        ui.label(format!("Suggested shoots ({})", summary.shoots.len()))
            .on_hover_text("Preview checked files. Import skips identical copies.");
        for super::gallery::plan::Shoot {
            times: _,
            members: _,
            date,
            existing,
            start,
            end,
            count,
        } in summary.shoots
        {
            let name = match existing {
                Some(name) => format!("Add to {name}"),
                None => format!("New shoot · {date}"),
            };
            ui.label(name);
            let unit = if count == 1 { "file" } else { "files" };
            let time = if start == end {
                start
            } else {
                format!("{start}–{end}")
            };
            crate::v2::note(ui, format!("{time} · {count} {unit}"));
        }
        if summary.missing > 0 {
            crate::v2::note(ui, format!("Could not read {} files.", summary.missing));
        }
        if summary.pending > 0 {
            crate::v2::note(ui, format!("Reading dates for {} photos…", summary.pending));
        }
        if summary.undated > 0 {
            crate::v2::note(
                ui,
                format!(
                    "{} without a capture time will import ungrouped.",
                    summary.undated
                ),
            );
        }
    }
    managed
}

#[test]
fn import_switches_are_independent_in_both_interfaces() {
    use egui_kittest::{kittest::Queryable, Harness};
    for gallery in [false, true] {
        let mut flow = crate::import_flow::ImportFlow::new();
        flow.open();
        let catalog = Catalog::open_in_memory().unwrap();
        let mut h = Harness::new_ui_state(
            move |ui, ov: &mut ImportOverlay| {
                if v2::enabled(ui.ctx()) != gallery {
                    v2::enable(ui.ctx(), gallery);
                }
                ui.set_width(280.);
                show(ui, ov, &catalog);
            },
            flow.overlay.take().unwrap(),
        );
        h.run_steps(6);
        h.get_by_label("Group into shoots").focus();
        h.run_steps(6);
        h.key_press(egui::Key::Space);
        h.run_steps(6);
        assert!(h.state().organization.group);
        assert!(!h.state().needs_destination());
        h.get_by_label("Manage folders").click();
        h.run_steps(6);
        assert!(h.state().needs_destination());
        assert!(h.state().organization.group);
        assert!(!h.state().extract_frames);
        h.get_by_label("Move").click();
        h.run_steps(6);
        assert!(h.state().move_files);
        h.get_by_label("Manage folders").click();
        h.run_steps(6);
        assert!(!h.state().move_files);
        h.run_steps(6);
        assert!(!h.state().needs_destination());
        assert!(h.state().organization.group);
    }
}

#[test]
fn import_defaults_track_valid_changes_and_exclude_move() {
    let mut flow = crate::import_flow::ImportFlow::new();
    flow.open();
    let mut ov = flow.overlay.unwrap();
    let c = Catalog::open_in_memory().unwrap();
    ov.gallery.prefs.init(&ov.organization, ov.gap);
    assert!(!can_save(&ov));
    ov.organization.group = true;
    assert!(can_save(&ov));
    save(&mut ov, &c);
    assert!(!can_save(&ov));
    ov.gap = 135;
    ov.gallery.prefs.custom = Some("1441".into());
    assert!(!can_save(&ov));
    ov.gallery.prefs.custom = Some("135".into());
    assert!(can_save(&ov));
    save(&mut ov, &c);
    assert_eq!(Organization::load_gap(&c).unwrap(), 135);
    ov.move_files = true;
    assert!(!can_save(&ov));
    assert_eq!(duration(1440), "24 hours");
    assert_eq!(duration(135), "2 h 15 min");
}
