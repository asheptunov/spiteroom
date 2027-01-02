//! Session-local search over Settings controls and keyboard actions.
use super::*;

struct Item {
    label: &'static str,
    tab: SettingsTab,
    anchor: &'static str,
    gallery_only: bool,
    catalog_file: bool,
}

impl Item {
    const fn new(label: &'static str, tab: SettingsTab, anchor: &'static str) -> Self {
        Self {
            label,
            tab,
            anchor,
            gallery_only: false,
            catalog_file: false,
        }
    }

    const fn gallery(mut self) -> Self {
        self.gallery_only = true;
        self
    }

    const fn file(mut self) -> Self {
        self.catalog_file = true;
        self
    }
}

use SettingsTab::*;
const ITEMS: &[Item] = &[
    Item::new("Appearance", Interface, "Appearance").gallery(),
    Item::new("Interface size", Interface, "Appearance").gallery(),
    Item::new("Reduce motion", Interface, "Accessibility").gallery(),
    Item::new(
        "Collapse unpinned panels immediately on exit",
        Interface,
        "Lenses",
    )
    .gallery(),
    Item::new("Colorblind mode", Interface, "Accessibility").gallery(),
    Item::new("Show recent actions", Interface, "Accessibility").gallery(),
    Item::new("Mask coverage color", Interface, "Accessibility").gallery(),
    Item::new("Open panels on hover", Interface, "Lenses").gallery(),
    Item::new("Pin panels on click", Interface, "Lenses").gallery(),
    Item::new("Button size", Interface, "Lenses").gallery(),
    Item::new("Arc depth", Interface, "Lenses").gallery(),
    Item::new("Magnetic pull", Interface, "Lenses").gallery(),
    Item::new("Shadow motion", Interface, "Lenses").gallery(),
    Item::new("Magnetic growth", Interface, "Lenses").gallery(),
    Item::new("Change photos with", Interface, "Scrolling"),
    Item::new(
        "Reverse direction for changing photos",
        Interface,
        "Scrolling",
    ),
    Item::new(
        "Reverse direction for moving around a photo",
        Interface,
        "Scrolling",
    ),
    Item::new("Preview processor", Performance, "Develop previews"),
    Item::new("Check integrity", Catalog, "General")
        .gallery()
        .file(),
    Item::new("Deep integrity check", Catalog, "General")
        .gallery()
        .file(),
    Item::new("Backup frequency", Catalog, "Scheduled backups")
        .gallery()
        .file(),
    Item::new("Back Up Now", Catalog, "Scheduled backups")
        .gallery()
        .file(),
    Item::new("Connect an agent", Agents, "Connect an agent"),
    Item::new(crate::ui_agents::PREVIEWS, Agents, "Photo previews").file(),
    Item::new("Automatically check for updates", Updates, ""),
    Item::new("Flash Develop clipping overlay", Updates, ""),
    Item::new("Diagnostic bundle", Support, "Diagnostics"),
    Item::new("Show debug overlay", Support, "Diagnostics"),
    Item::new("Send Feedback", Support, "Feedback"),
];

fn tab_name(tab: SettingsTab) -> &'static str {
    match tab {
        Interface => "Interface",
        Performance => "Performance",
        Catalog => "Catalog",
        Agents => "AI agents",
        Keybindings => "Keyboard",
        Updates => "Updates",
        Support => "Support",
    }
}

fn score(label: &str, query: &str) -> Option<u8> {
    let label = label.to_lowercase();
    if label.contains(query) {
        return Some(0);
    }
    let mut letters = label.chars();
    query
        .chars()
        .filter(|c| !c.is_whitespace())
        .all(|c| letters.any(|letter| letter == c))
        .then_some(1)
}

pub(super) fn show(ui: &mut egui::Ui, overlay: &mut SettingsOverlay, gallery: bool, file: bool) {
    let name = ui.label("Search settings");
    let input = ui
        .add(v2::field(ui, &mut overlay.search).hint_text("Search settings…"))
        .labelled_by(name.id);
    let query = overlay.search.trim().to_lowercase();
    if !query.is_empty()
        && input.has_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        overlay.search.clear();
        return;
    }
    if query.is_empty() {
        return;
    }
    let flash = if gallery {
        (Interface, "Accessibility")
    } else {
        (Updates, "")
    };
    let can_connect = crate::ui_agents::connect::available(ui.ctx());
    let mut results: Vec<_> = ITEMS
        .iter()
        .filter(|item| {
            (!item.gallery_only || gallery)
                && (!item.catalog_file || file)
                && (item.label != "Connect an agent" || can_connect)
        })
        .filter_map(|item| {
            let (tab, anchor) = if item.label == "Flash Develop clipping overlay" {
                flash
            } else {
                (item.tab, item.anchor)
            };
            let rank = score(item.label, &query)
                .or_else(|| score(tab_name(tab), &query).map(|n| n + 2))?;
            Some((rank, item.label, tab, anchor, None))
        })
        .collect();
    results.extend(
        overlay
            .rows
            .iter()
            .filter(|row| !row.is_alternate)
            .filter_map(|row| {
                Some((
                    score(&row.action, &query)?,
                    row.action.as_str(),
                    Keybindings,
                    row.context,
                    Some(row.id.as_str()),
                ))
            }),
    );
    results.sort_by_key(|&(rank, label, ..)| (rank, label));
    if results.is_empty() {
        ui.label("No matching settings.");
        return;
    }
    let enter =
        (input.has_focus() || input.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut navigate = None;
    egui::ScrollArea::vertical()
        .id_salt("settings search results")
        .max_height(130.)
        .show(ui, |ui| {
            for (index, &(_, label, tab, anchor, binding)) in results.iter().enumerate() {
                let caption = if binding.is_some() {
                    format!("{label} · {} · {anchor}", tab_name(tab))
                } else {
                    format!("{label} · {}", tab_name(tab))
                };
                if crate::mouse_click::button(ui, caption) || (index == 0 && enter) {
                    navigate = Some((tab, anchor.to_owned(), binding.unwrap_or(label).to_owned()));
                }
            }
        });
    if let Some((tab, anchor, binding)) = navigate {
        overlay.tab = tab;
        overlay.search.clear();
        ui.ctx().data_mut(|d| d.insert_temp(target_id(), binding));
        if !anchor.is_empty() {
            full::jump_to(ui.ctx(), &anchor);
        }
    }
}

pub(super) fn toggle(ui: &mut egui::Ui, checked: &mut bool, label: &str) {
    jump_target(label, v2::toggle(ui, checked, label));
}

pub(super) fn label(ui: &mut egui::Ui, label: &str) {
    jump_target(label, ui.label(label));
}

fn target_id() -> egui::Id {
    egui::Id::new("settings search target")
}

pub(super) fn clear_target(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<String>(target_id()));
}

pub(crate) fn jump_target(id: &str, response: egui::Response) -> egui::Response {
    let key = target_id();
    let selected = response.ctx.data_mut(|d| {
        if d.get_temp::<String>(key).as_deref() == Some(id) {
            d.remove::<String>(key);
            true
        } else {
            false
        }
    });
    if selected {
        response.scroll_to_me(Some(egui::Align::Center));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y_harness::{click, click_at, launch, settle};
    use egui_kittest::kittest::Queryable;

    #[test]
    fn settings_search_updates_live_and_jumps_to_an_available_control() {
        let (app, _) = crate::smoke_helpers::app_with_photos(1);
        let mut h = launch(app, true);
        h.state_mut().open_settings_overlay();
        settle(&mut h);
        assert!(h
            .query_by_label("Preview processor · Performance")
            .is_none());
        let search = h
            .get_by_role_and_label(egui::accesskit::Role::TextInput, "Search settings")
            .rect();
        click_at(&mut h, search.center());
        h.event(egui::Event::Text("PRVW PRCSR".into()));
        settle(&mut h);
        click(&mut h, "Preview processor · Performance");
        assert!(h
            .query_by_role_and_label(egui::accesskit::Role::ComboBox, "Preview processor")
            .is_some());
        assert_eq!(h.state().overlays.settings.as_ref().unwrap().search, "");
    }

    #[test]
    fn settings_search_scrolls_to_a_control_near_the_bottom_of_its_group() {
        let (app, _) = crate::smoke_helpers::app_with_photos(1);
        let mut h = launch(app, true);
        h.set_size(egui::vec2(900., 520.));
        h.state_mut().open_settings_overlay();
        settle(&mut h);
        let search = h
            .get_by_role_and_label(egui::accesskit::Role::TextInput, "Search settings")
            .rect();
        click_at(&mut h, search.center());
        h.event(egui::Event::Text("magntc grwth".into()));
        settle(&mut h);
        click(&mut h, "Magnetic growth · Interface");
        let setting = h.get_by_label("Magnetic growth").rect();
        let footer = h.get_by_label("Done").rect();
        assert!(
            setting.top() > search.bottom() && setting.bottom() < footer.top(),
            "{setting:?}"
        );
    }

    #[test]
    fn search_reveals_the_reverse_direction_control_in_both_short_settings_shells() {
        use egui::accesskit::Role;
        for gallery in [false, true] {
            let (app, _) = crate::smoke_helpers::app_with_photos(1);
            let mut h = launch(app, gallery);
            h.set_size(egui::vec2(900., 490.));
            if let Some(node) = h.query_by_role_and_label(Role::Button, "Not now") {
                let button = node.rect();
                click_at(&mut h, button.center());
            }
            h.state_mut().open_settings_overlay();
            settle(&mut h);
            let search = h
                .get_by_role_and_label(Role::TextInput, "Search settings")
                .rect();
            click_at(&mut h, search.center());
            h.event(egui::Event::Text("rev dir mov".into()));
            settle(&mut h);
            click(
                &mut h,
                "Reverse direction for moving around a photo · Interface",
            );
            let input = h
                .get_by_role_and_label(Role::TextInput, "Search settings")
                .rect();
            let toggle = h
                .get_by_role_and_label(
                    Role::CheckBox,
                    "Reverse direction for moving around a photo",
                )
                .rect();
            let footer = h.get_by_role_and_label(Role::Button, "Done").rect();
            assert!(
                input.bottom() < toggle.top() && toggle.bottom() < footer.top(),
                "Gallery={gallery} search={input:?} toggle={toggle:?} footer={footer:?}"
            );
        }
    }

    #[test]
    fn match_prefers_substrings_and_supports_subsequences() {
        assert_eq!(score("Preview processor", "preview"), Some(0));
        assert_eq!(score("Preview processor", "prvw prcsr"), Some(1));
        assert_eq!(score("Preview processor", "rotation"), None);
    }
}
