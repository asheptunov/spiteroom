//! What the camera recorded about a photo, for the editor's Info panel and the
//! gallery's Properties. Anything the file doesn't say is left out.
use crate::*;
use egui::{self, Ui};
use rpe_core::{
    metadata::GpsCoord,
    metadata_display::{coordinates, place, rows},
};

#[path = "../../../shared/ui/photo_location_map.rs"]
mod map;

/// Room for the longest row name.
const NAMES: f32 = 104.;

pub(crate) fn show(app: &mut RpeApp, ui: &mut Ui, id: AssetId) {
    let Some(asset) = app.asset(id) else {
        return;
    };
    let rows = rows(&asset.metadata);
    let place = place(&asset.metadata);
    if rows.is_empty() && place.is_none() {
        crate::v2::note(ui, "This file has no photo details.");
        return;
    }
    for (name, value) in rows {
        row(ui, name, &value);
    }
    let Some(at) = place else {
        return;
    };
    let text = coordinates(at);
    row(ui, "Location", &text);
    ui.add_space(4.);
    map::show(ui, at, &text, crate::v2::light(ui.ctx()));
    let open = ui
        .button("Open in OpenStreetMap")
        .on_hover_text("Opens your browser and sends this location to openstreetmap.org.");
    if open.clicked() {
        if let Err(e) = platform::open_url(&link(at)) {
            app.status = e;
        }
    }
}

fn row(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 22.;
        let name = ui
            .allocate_ui_with_layout(
                egui::vec2(NAMES, 22.),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.set_min_width(NAMES);
                    ui.weak(name)
                },
            )
            .inner;
        ui.add(egui::Label::new(value).wrap()).labelled_by(name.id);
    });
}

fn link(at: GpsCoord) -> String {
    let (lat, lon) = (at.latitude, at.longitude);
    format!("https://www.openstreetmap.org/?mlat={lat:.5}&mlon={lon:.5}#map=13/{lat:.5}/{lon:.5}")
}

#[cfg(test)]
#[path = "v2_details_tests.rs"]
mod tests;
