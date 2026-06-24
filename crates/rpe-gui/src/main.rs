//! `rpe-gui` — native GUI for RawPhotoEditor.
//!
//! It's a thin view over the headless engine: a [`Session`] owns the catalog and
//! the current module; this file only renders state and forwards user actions
//! (cull, edit, import) to the catalog. No image or domain logic lives here.
//!
//! Two modules mirror the engine's: **Library** (thumbnail grid + culling) and
//! **Develop** (preview + adjustment sliders). The develop preview live-renders
//! the active RAW through the real pipeline on a background thread, falling back
//! to the camera's embedded JPEG until the first render lands.

mod develop_preview;
mod textures;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use egui::load::SizedTexture;

use rpe_catalog::{Asset, AssetId, Catalog, ColorLabel, Flag, Module, Session};
use rpe_core::{DevelopSettings, RgbHistogram, WhiteBalance};

use develop_preview::LivePreview;
use textures::ImageStore;

fn main() -> eframe::Result<()> {
    prefer_x11_under_wsl();

    let catalog_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("catalog.rpedb"));

    let catalog = match Catalog::open(&catalog_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("failed to open catalog {}: {e}", catalog_path.display());
            std::process::exit(1);
        }
    };
    eprintln!("opened catalog: {}", catalog_path.display());

    let options = eframe::NativeOptions {
        // glow (OpenGL) instead of the default wgpu backend: wgpu overflows the
        // X11 connection on WSLg when maximizing (winit panics in
        // `inner_size` with MaximumRequestLengthExceeded). See Cargo.toml.
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_title("RawPhotoEditor"),
        ..Default::default()
    };

    eframe::run_native(
        "RawPhotoEditor",
        options,
        Box::new(|_cc| Ok(Box::new(RpeApp::new(catalog)))),
    )
}

struct RpeApp {
    session: Session,
    images: ImageStore,
    /// Live-rendered develop preview (renders on a background thread).
    preview: LivePreview,
    /// In-memory snapshot of the catalog, kept in sync with edits.
    assets: Vec<Asset>,
    /// Develop adjustments for the active asset (the edit buffer).
    working: DevelopSettings,
    working_id: Option<AssetId>,
    /// Undo/redo of `working` for the active asset.
    history: EditHistory,
    import_path: String,
    status: String,
    /// Which channels the develop histogram draws.
    hist_view: HistogramView,
}

/// Develop histogram display mode.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum HistogramView {
    /// Perceptual luminance only.
    Luma,
    /// Overlaid R/G/B channels.
    #[default]
    Rgb,
}

/// In-memory undo/redo of develop adjustments for the active asset. A continuous
/// slider drag coalesces into a single step: a snapshot is only taken when the
/// edit *settles* (no pointer button held), so one drag isn't 100 undo steps.
/// Reset whenever the active asset changes.
#[derive(Default)]
struct EditHistory {
    /// The asset this history tracks (guards against applying it cross-asset).
    asset: Option<AssetId>,
    /// The last settled state — what the next edit is diffed against.
    settled: DevelopSettings,
    undo: Vec<DevelopSettings>,
    redo: Vec<DevelopSettings>,
}

impl RpeApp {
    fn new(catalog: Catalog) -> Self {
        let mut app = RpeApp {
            session: Session::new(catalog),
            images: ImageStore::default(),
            preview: LivePreview::default(),
            assets: Vec::new(),
            working: DevelopSettings::default(),
            working_id: None,
            history: EditHistory::default(),
            import_path: String::new(),
            status: String::new(),
            hist_view: HistogramView::default(),
        };
        app.reload_assets();
        app.status = format!("{} asset(s)", app.assets.len());
        app
    }

    fn reload_assets(&mut self) {
        self.assets = self.session.catalog.all_assets().unwrap_or_default();
        self.images.clear();
    }

    fn asset(&self, id: AssetId) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    fn asset_mut(&mut self, id: AssetId) -> Option<&mut Asset> {
        self.assets.iter_mut().find(|a| a.id == id)
    }

    /// Ensure the edit buffer matches the active asset.
    fn sync_working(&mut self) {
        let active = self.session.active_id();
        if active != self.working_id {
            self.working = active
                .and_then(|id| self.asset(id))
                .map(|a| a.develop.clone())
                .unwrap_or_default();
            self.working_id = active;
            // Undo history doesn't cross assets — rebase it on the new buffer.
            self.history = EditHistory {
                asset: active,
                settled: self.working.clone(),
                undo: Vec::new(),
                redo: Vec::new(),
            };
        }
    }

    /// Record a settled edit (drag released): push the previous settled state
    /// onto the undo stack if `working` actually changed, and drop the redo
    /// stack. Mid-drag changes (between settles) coalesce into this one step.
    fn commit_edit(&mut self) {
        if self.history.asset != self.working_id {
            return;
        }
        if self.working != self.history.settled {
            self.history.undo.push(self.history.settled.clone());
            self.history.redo.clear();
            self.history.settled = self.working.clone();
        }
    }

    /// Commit a settled edit once the user stops dragging (no pointer held).
    fn record_history(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.pointer.any_down()) {
            self.commit_edit();
        }
    }

    fn undo(&mut self) {
        if let Some(prev) = self.history.undo.pop() {
            self.history.redo.push(self.working.clone());
            self.working = prev.clone();
            self.history.settled = prev;
            self.save_working();
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.history.redo.pop() {
            self.history.undo.push(self.working.clone());
            self.working = next.clone();
            self.history.settled = next;
            self.save_working();
        }
    }

    fn save_working(&mut self) {
        if let Some(id) = self.working_id {
            let _ = self.session.catalog.update_develop(id, &self.working);
            let w = self.working.clone();
            if let Some(a) = self.asset_mut(id) {
                a.develop = w;
            }
        }
    }

    fn set_rating(&mut self, id: AssetId, stars: u8) {
        if self.session.catalog.set_rating(id, stars).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.rating = stars.min(5);
            }
        }
    }

    fn set_flag(&mut self, id: AssetId, flag: Flag) {
        if self.session.catalog.set_flag(id, flag).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.flag = flag;
            }
        }
    }

    fn set_label(&mut self, id: AssetId, label: ColorLabel) {
        if self.session.catalog.set_label(id, label).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.label = label;
            }
        }
    }

    fn do_import(&mut self) {
        let dir = PathBuf::from(self.import_path.trim());
        if dir.as_os_str().is_empty() {
            return;
        }
        match rpe_catalog::import_dir(&self.session.catalog, &dir, true) {
            Ok(report) => {
                self.status = format!(
                    "imported {}, skipped {} dup(s), {} failed",
                    report.imported_count(),
                    report.skipped_duplicates,
                    report.failed.len()
                );
                self.reload_assets();
            }
            Err(e) => self.status = format!("import failed: {e}"),
        }
    }
}

impl eframe::App for RpeApp {
    // eframe 0.34 hands us the root `Ui` (not a `Context`); panels are shown
    // with `show_inside(ui)`.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.sync_working();
        self.handle_keys(&ctx);

        self.top_bar(ui);

        match self.session.module() {
            Module::Library => self.library_view(ui, &ctx),
            Module::Develop => self.develop_view(ui, &ctx),
        }

        if SOFTWARE_CURSOR.load(Ordering::Relaxed) {
            draw_software_cursor(&ctx);
        }
    }
}

impl RpeApp {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar").show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("RawPhotoEditor");
                ui.separator();
                let module = self.session.module();
                if ui
                    .selectable_label(module == Module::Library, "Library")
                    .clicked()
                {
                    self.session.enter_module(Module::Library);
                }
                let has_active = self.session.active_id().is_some();
                ui.add_enabled_ui(has_active, |ui| {
                    if ui
                        .selectable_label(module == Module::Develop, "Develop")
                        .clicked()
                    {
                        self.session.enter_module(Module::Develop);
                    }
                });

                ui.separator();
                if ui.button("📂 Import folder…").clicked() {
                    if let Some(dir) = pick_folder() {
                        self.import_path = dir.display().to_string();
                        self.do_import();
                    }
                }
                // Manual path entry stays as a universal fallback (headless/SSH,
                // or platforms where no native picker is available).
                ui.add(
                    egui::TextEdit::singleline(&mut self.import_path)
                        .hint_text("…or type a folder path")
                        .desired_width(220.0),
                );
                if ui.button("Import").clicked() {
                    self.do_import();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(&self.status);
                });
            });
        });
    }

    fn library_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::CentralPanel::default().show_inside(ui, |ui| {
            if self.assets.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label("Catalog is empty — enter a folder path above and click Import.");
                });
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let active = self.session.active_id();
                    // Snapshot the (id, path) list to avoid borrowing self in the loop.
                    let items: Vec<(AssetId, PathBuf)> =
                        self.assets.iter().map(|a| (a.id, a.path.clone())).collect();
                    for (id, path) in items {
                        self.thumb_cell(ui, ctx, id, &path, active == Some(id));
                    }
                });
            });
        });
    }

    fn thumb_cell(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        id: AssetId,
        path: &std::path::Path,
        is_active: bool,
    ) {
        let cell_w = 210.0;
        ui.allocate_ui(egui::vec2(cell_w, 200.0), |ui| {
            ui.vertical(|ui| {
                let clicked = if let Some(tex) = self.images.thumb(ctx, id, path) {
                    let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, 150.0));
                    let img = egui::Image::new(SizedTexture::new(tex.id(), size))
                        .maintain_aspect_ratio(true);
                    ui.add(egui::Button::image(img).selected(is_active))
                        .clicked()
                } else {
                    ui.add_sized(egui::vec2(cell_w, 150.0), egui::Button::new("(no preview)"))
                        .clicked()
                };

                if let Some(a) = self.asset(id) {
                    ui.label(truncate(&a.filename, 26));
                    ui.horizontal(|ui| {
                        ui.label(stars(a.cull.rating));
                        ui.label(flag_glyph(a.cull.flag));
                        if a.cull.label != ColorLabel::None {
                            ui.colored_label(label_color(a.cull.label), "●");
                        }
                        if a.is_edited() {
                            ui.label("✎");
                        }
                    });
                }

                if clicked {
                    self.session.set_active(id);
                    self.session.enter_module(Module::Develop);
                }
            });
        });
    }

    fn develop_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(active_id) = self.session.active_id() else {
            self.session.enter_module(Module::Library);
            return;
        };

        egui::Panel::right("develop_panel")
            .resizable(false)
            .exact_size(320.0)
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.develop_controls(ui, active_id);
                });
            });

        egui::CentralPanel::default().show_inside(ui, |ui| {
            let Some(path) = self.asset(active_id).map(|a| a.path.clone()) else {
                return;
            };
            self.preview.update(ctx, active_id, &path, &self.working);
            let rendering = self.preview.is_rendering();
            let err = self.preview.error().map(str::to_string);
            // Show the live render; until it lands, fall back to the embedded JPEG.
            let tex = self
                .preview
                .texture_for(active_id)
                .cloned()
                .or_else(|| self.images.preview(ctx, active_id, &path));

            if let Some(tex) = tex {
                let avail = ui.available_size();
                let size = fit_size(tex.size_vec2(), avail);
                ui.centered_and_justified(|ui| {
                    ui.add(
                        egui::Image::new(SizedTexture::new(tex.id(), size))
                            .maintain_aspect_ratio(true),
                    );
                });
            } else if let Some(e) = &err {
                ui.centered_and_justified(|ui| {
                    ui.colored_label(egui::Color32::LIGHT_RED, format!("render failed: {e}"))
                });
            } else {
                ui.centered_and_justified(|ui| ui.label("(rendering…)"));
            }

            if rendering {
                egui::Area::new(egui::Id::new("render_status"))
                    .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 12.0))
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("rendering…");
                            });
                        });
                    });
            }
        });

        // Snapshot the edit for undo once a slider drag settles.
        self.record_history(ctx);
    }

    fn develop_controls(&mut self, ui: &mut egui::Ui, id: AssetId) {
        // --- header / cull ---
        if let Some(a) = self.asset(id) {
            ui.heading(truncate(&a.filename, 28));
            ui.label(format!("{} {}", a.metadata.make, a.metadata.model));
            if let Some(iso) = a.metadata.iso {
                ui.label(format!(
                    "{} · f/{} · ISO {} · {}mm",
                    a.metadata.shutter_display().unwrap_or_default(),
                    a.metadata
                        .aperture
                        .map(|x| format!("{x:.1}"))
                        .unwrap_or_default(),
                    iso,
                    a.metadata
                        .focal_length
                        .map(|x| format!("{x:.0}"))
                        .unwrap_or_default(),
                ));
            }
        }
        ui.separator();

        // Rating
        let cur_rating = self.asset(id).map(|a| a.cull.rating).unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label("Rating");
            for s in 1..=5u8 {
                let filled = s <= cur_rating;
                if ui.selectable_label(filled, "★").clicked() {
                    let new = if cur_rating == s { 0 } else { s };
                    self.set_rating(id, new);
                }
            }
        });

        // Flag
        let cur_flag = self
            .asset(id)
            .map(|a| a.cull.flag)
            .unwrap_or(Flag::Unflagged);
        ui.horizontal(|ui| {
            ui.label("Flag");
            if ui
                .selectable_label(cur_flag == Flag::Pick, "Pick")
                .clicked()
            {
                self.set_flag(id, Flag::Pick);
            }
            if ui
                .selectable_label(cur_flag == Flag::Reject, "Reject")
                .clicked()
            {
                self.set_flag(id, Flag::Reject);
            }
            if ui
                .selectable_label(cur_flag == Flag::Unflagged, "None")
                .clicked()
            {
                self.set_flag(id, Flag::Unflagged);
            }
        });

        // Color label
        let cur_label = self
            .asset(id)
            .map(|a| a.cull.label)
            .unwrap_or(ColorLabel::None);
        ui.horizontal(|ui| {
            ui.label("Label");
            egui::ComboBox::from_id_salt("label_combo")
                .selected_text(cur_label.as_str())
                .show_ui(ui, |ui| {
                    for l in [
                        ColorLabel::None,
                        ColorLabel::Red,
                        ColorLabel::Yellow,
                        ColorLabel::Green,
                        ColorLabel::Blue,
                        ColorLabel::Purple,
                    ] {
                        if ui.selectable_label(cur_label == l, l.as_str()).clicked() {
                            self.set_label(id, l);
                        }
                    }
                });
        });

        ui.separator();
        ui.label(egui::RichText::new("Develop").strong());
        ui.small("Edits live-render the preview and persist to the catalog.");

        // --- Histogram (of the live render, so it reflects every edit) ---
        ui.horizontal(|ui| {
            ui.label("Histogram");
            ui.selectable_value(&mut self.hist_view, HistogramView::Luma, "Luma");
            ui.selectable_value(&mut self.hist_view, HistogramView::Rgb, "RGB");
        });
        if let Some(hist) = self.preview.histogram(id) {
            draw_histogram(ui, hist, self.hist_view);
        } else {
            // No render yet — keep the layout stable with an empty frame.
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 4.0, egui::Color32::from_gray(20));
        }

        // --- White balance ---
        let mut changed = false;
        let (mut is_custom, mut temp, mut tint) = match self.working.white_balance {
            WhiteBalance::AsShot => (false, 5500.0_f32, 0.0_f32),
            WhiteBalance::Custom { temperature, tint } => (true, temperature, tint),
        };
        ui.horizontal(|ui| {
            ui.label("White balance");
            if ui.selectable_label(!is_custom, "As shot").clicked() && is_custom {
                is_custom = false;
                changed = true;
            }
            if ui.selectable_label(is_custom, "Custom").clicked() && !is_custom {
                is_custom = true;
                changed = true;
            }
        });
        if is_custom {
            changed |= ui
                .add(egui::Slider::new(&mut temp, 2000.0..=12000.0).text("Temp (K)"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut tint, -150.0..=150.0).text("Tint"))
                .changed();
        }
        if changed {
            self.working.white_balance = if is_custom {
                WhiteBalance::Custom {
                    temperature: temp,
                    tint,
                }
            } else {
                WhiteBalance::AsShot
            };
            self.save_working();
        }

        // --- Tone / color sliders ---
        let mut edited = false;
        edited |= slider(ui, "Exposure", &mut self.working.exposure, -5.0..=5.0);
        edited |= slider(ui, "Contrast", &mut self.working.contrast, -100.0..=100.0);
        edited |= slider(
            ui,
            "Highlights",
            &mut self.working.highlights,
            -100.0..=100.0,
        );
        edited |= slider(ui, "Shadows", &mut self.working.shadows, -100.0..=100.0);
        edited |= slider(ui, "Whites", &mut self.working.whites, -100.0..=100.0);
        edited |= slider(ui, "Blacks", &mut self.working.blacks, -100.0..=100.0);
        ui.separator();
        edited |= slider(ui, "Vibrance", &mut self.working.vibrance, -100.0..=100.0);
        edited |= slider(
            ui,
            "Saturation",
            &mut self.working.saturation,
            -100.0..=100.0,
        );
        if edited {
            self.save_working();
        }

        ui.separator();
        if ui.button("Reset develop").clicked() {
            self.working = DevelopSettings::default();
            self.save_working();
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.session.module() != Module::Develop {
            return;
        }
        let Some(id) = self.session.active_id() else {
            return;
        };

        // Undo/redo: Cmd/Ctrl+Z, and Cmd/Ctrl+Shift+Z (or Cmd/Ctrl+Y) to redo.
        let (do_undo, do_redo) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            let z = i.key_pressed(egui::Key::Z);
            let undo = cmd && z && !i.modifiers.shift;
            let redo = (cmd && z && i.modifiers.shift) || (cmd && i.key_pressed(egui::Key::Y));
            (undo, redo)
        });
        if do_undo {
            self.undo();
        } else if do_redo {
            self.redo();
        }

        ctx.input(|i| {
            use egui::Key;
            for (key, stars) in [
                (Key::Num0, 0u8),
                (Key::Num1, 1),
                (Key::Num2, 2),
                (Key::Num3, 3),
                (Key::Num4, 4),
                (Key::Num5, 5),
            ] {
                if i.key_pressed(key) {
                    self.set_rating(id, stars);
                }
            }
            if i.key_pressed(Key::P) {
                self.set_flag(id, Flag::Pick);
            }
            if i.key_pressed(Key::X) {
                self.set_flag(id, Flag::Reject);
            }
            if i.key_pressed(Key::U) {
                self.set_flag(id, Flag::Unflagged);
            }
        });
    }
}

// ---- WSL backend workaround --------------------------------------------

/// Set when we're on the WSLg X11/XWayland path, where the OS cursor is invisible
/// (WSLg's XWayland doesn't render the app pointer) — we draw our own instead.
static SOFTWARE_CURSOR: AtomicBool = AtomicBool::new(false);

/// Smooth over WSLg display-stack quirks before launching. No-op off Linux and
/// on non-WSL Linux, where the defaults are fine.
#[cfg(target_os = "linux")]
fn prefer_x11_under_wsl() {
    if std::env::var_os("WSL_DISTRO_NAME").is_none() {
        return;
    }

    // WSLg's Wayland backend crashes winit on window resize (egui#4938,
    // winit#4306/#1231); its XWayland (X11) path is stable. winit 0.30 prefers
    // Wayland whenever `WAYLAND_DISPLAY` is set, so drop it and let winit fall
    // back to the X11 `DISPLAY`. Set `RPE_KEEP_WAYLAND=1` to opt out.
    let opted_out = std::env::var_os("RPE_KEEP_WAYLAND").is_some();
    let has_x11 = std::env::var_os("DISPLAY").is_some();
    if !opted_out && has_x11 && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        std::env::remove_var("WAYLAND_DISPLAY");
        eprintln!(
            "WSL detected: using the X11/XWayland backend (resize-stable). \
             Set RPE_KEEP_WAYLAND=1 to keep Wayland."
        );
        // On that path WSLg never renders the app's pointer, so draw our own.
        // (No XCURSOR_* env trick helps — the theme is found and sized, the
        // compositor just doesn't composite the X11 cursor.)
        SOFTWARE_CURSOR.store(true, Ordering::Relaxed);
    }
}

#[cfg(not(target_os = "linux"))]
fn prefer_x11_under_wsl() {}

/// Paint an arrow at the pointer position on a top-most layer. Used only on the
/// WSLg X11 path (see [`SOFTWARE_CURSOR`]), where the real cursor is invisible.
fn draw_software_cursor(ctx: &egui::Context) {
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    // Arrow silhouette, tip at the pointer, pointing up-left (scale ~1.4 -> 22px).
    const S: f32 = 1.4;
    let v = |x: f32, y: f32| p + egui::vec2(x, y) * S;
    let tip = v(0.0, 0.0);
    let lbot = v(0.0, 15.0); // bottom of the left (vertical) edge
    let n_in = v(3.6, 11.4); // inner notch
    let t_l = v(6.4, 17.6); // tail, lower-left
    let t_r = v(8.8, 16.6); // tail, lower-right
    let n_out = v(5.6, 10.4); // outer notch
    let shoulder = v(10.4, 10.4); // right shoulder

    let white = egui::Color32::WHITE;
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("software_cursor"),
    ));
    // Fill the silhouette as two convex pieces (egui only fills convex paths
    // cleanly): the arrowhead triangle and the tail quad.
    painter.add(egui::Shape::convex_polygon(
        vec![tip, lbot, shoulder],
        white,
        egui::Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![n_in, t_l, t_r, n_out],
        white,
        egui::Stroke::NONE,
    ));
    // Trace the outline once on top for a crisp black edge (no internal seams).
    painter.add(egui::Shape::closed_line(
        vec![tip, lbot, n_in, t_l, t_r, n_out, shoulder],
        egui::Stroke::new(1.3, egui::Color32::BLACK),
    ));
}

// ---- native folder picker (per platform) -------------------------------

/// Open a native folder-selection dialog, returning the chosen directory.
///
/// On Windows/macOS this uses `rfd` (native Win32/Cocoa dialogs, no system
/// deps). On Linux it shells out to `zenity`, which works under WSLg without
/// `libgtk-3-dev` or an xdg portal; if `zenity` is absent it returns `None`
/// and the user falls back to the manual path field.
#[cfg(not(target_os = "linux"))]
fn pick_folder() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Import folder")
        .pick_folder()
}

#[cfg(target_os = "linux")]
fn pick_folder() -> Option<PathBuf> {
    let output = std::process::Command::new("zenity")
        .args(["--file-selection", "--directory", "--title=Import folder"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None; // user cancelled, or zenity missing
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

// ---- small view helpers ------------------------------------------------

fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    ui.add(egui::Slider::new(value, range).text(label))
        .changed()
}

/// Paint a develop histogram (luma or overlaid R/G/B) into the next ~96px-tall
/// strip of `ui`. Bars are normalized to the peak of the drawn channel(s).
fn draw_histogram(ui: &mut egui::Ui, hist: &RgbHistogram, view: HistogramView) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(20));

    // Draw one channel's bars, normalizing counts against `peak`. Translucent
    // fills mean overlapping channels brighten toward white (additive-ish).
    let bars = |bins: &[u32], peak: u32, color: egui::Color32| {
        if peak == 0 || bins.is_empty() {
            return;
        }
        let bw = rect.width() / bins.len() as f32;
        for (i, &c) in bins.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let frac = (c as f32 / peak as f32).clamp(0.0, 1.0);
            let h = frac * rect.height();
            let x = rect.left() + i as f32 * bw;
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, rect.bottom() - h),
                    egui::pos2(x + bw + 0.75, rect.bottom()),
                ),
                0.0,
                color,
            );
        }
    };

    match view {
        HistogramView::Luma => bars(&hist.luma, hist.luma_peak(), egui::Color32::from_gray(205)),
        HistogramView::Rgb => {
            let peak = hist.rgb_peak();
            bars(
                &hist.r,
                peak,
                egui::Color32::from_rgba_unmultiplied(255, 70, 70, 150),
            );
            bars(
                &hist.g,
                peak,
                egui::Color32::from_rgba_unmultiplied(70, 230, 70, 150),
            );
            bars(
                &hist.b,
                peak,
                egui::Color32::from_rgba_unmultiplied(80, 130, 255, 150),
            );
        }
    }
}

/// Fit `tex` inside `bounds` preserving aspect ratio.
fn fit_size(tex: egui::Vec2, bounds: egui::Vec2) -> egui::Vec2 {
    if tex.x <= 0.0 || tex.y <= 0.0 {
        return bounds;
    }
    let scale = (bounds.x / tex.x).min(bounds.y / tex.y).min(1.0);
    egui::vec2(tex.x * scale, tex.y * scale)
}

fn stars(n: u8) -> String {
    let n = n.min(5) as usize;
    format!("{}{}", "★".repeat(n), "·".repeat(5 - n))
}

fn flag_glyph(f: Flag) -> &'static str {
    match f {
        Flag::Pick => "✓",
        Flag::Reject => "✗",
        Flag::Unflagged => " ",
    }
}

fn label_color(l: ColorLabel) -> egui::Color32 {
    match l {
        ColorLabel::Red => egui::Color32::from_rgb(220, 60, 60),
        ColorLabel::Yellow => egui::Color32::from_rgb(220, 200, 60),
        ColorLabel::Green => egui::Color32::from_rgb(70, 200, 90),
        ColorLabel::Blue => egui::Color32::from_rgb(70, 130, 220),
        ColorLabel::Purple => egui::Color32::from_rgb(160, 90, 210),
        ColorLabel::None => egui::Color32::GRAY,
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

#[cfg(test)]
mod smoke {
    //! Headless smoke test of the app's state layer: no window, no GPU. Exercises
    //! the same Session-driven transitions the UI triggers and asserts they
    //! persist through the catalog. Rich egui interaction/visual tests will come
    //! via `egui_kittest` (tracked issue).
    use super::*;
    use rpe_catalog::{Catalog, Module, NewAsset};
    use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

    fn fake_asset() -> NewAsset {
        let md = ImageMetadata {
            make: "Sony".into(),
            model: "ILCE-1M2".into(),
            lens: None,
            iso: Some(125),
            shutter_speed: Some(1.0 / 250.0),
            aperture: Some(4.0),
            focal_length: Some(600.0),
            captured_at: Some("2026-06-13T08:05:25".into()),
            orientation: Orientation::Normal,
            width: 8672,
            height: 5784,
            cfa_pattern: "RGGB".into(),
            bits_per_sample: 16,
            white_level: 15360,
            black_levels: vec![512.0; 4],
            wb_coeffs: [2.0, 1.0, 1.7, 1.0],
            color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            active_area: None,
            gps: None,
            copyright: None,
            artist: None,
        };
        NewAsset {
            path: "/photos/a.arw".into(),
            filename: "a.arw".into(),
            content_hash: "hash-a".into(),
            file_size: 54_000_000,
            captured_at: md.captured_at.clone(),
            metadata: md,
            develop: DevelopSettings::default(),
        }
    }

    #[test]
    fn select_develop_edit_and_cull_persist() {
        let cat = Catalog::open_in_memory().unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();

        let mut app = RpeApp::new(cat);
        assert_eq!(app.assets.len(), 1, "app loads the catalog");

        // Library -> select -> Develop (what a thumbnail click does).
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        assert_eq!(app.session.module(), Module::Develop);

        // Edit a slider value and save (what a slider drag does).
        app.working.exposure = 0.75;
        app.save_working();
        assert_eq!(
            app.session
                .catalog
                .get(id)
                .unwrap()
                .unwrap()
                .develop
                .exposure,
            0.75
        );

        // Cull actions persist.
        app.set_rating(id, 4);
        app.set_flag(id, rpe_catalog::Flag::Pick);
        let a = app.session.catalog.get(id).unwrap().unwrap();
        assert_eq!(a.cull.rating, 4);
        assert_eq!(a.cull.flag, rpe_catalog::Flag::Pick);

        // In-memory snapshot stays in sync with the catalog.
        assert!(app.asset(id).unwrap().is_edited());
    }

    fn app_in_develop() -> (RpeApp, rpe_catalog::AssetId) {
        let cat = Catalog::open_in_memory().unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();
        let mut app = RpeApp::new(cat);
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        (app, id)
    }

    #[test]
    fn undo_redo_roundtrips_adjustments() {
        let (mut app, id) = app_in_develop();

        // Two settled edits (each a finished "drag").
        app.working.exposure = 1.0;
        app.commit_edit();
        app.working.contrast = 50.0;
        app.commit_edit();

        // Undo peels them back in order.
        app.undo();
        assert_eq!(app.working.contrast, 0.0);
        assert_eq!(app.working.exposure, 1.0);
        app.undo();
        assert_eq!(app.working.exposure, 0.0);

        // Redo re-applies, and the result persists to the catalog.
        app.redo();
        app.redo();
        assert_eq!(app.working.contrast, 50.0);
        assert_eq!(
            app.session
                .catalog
                .get(id)
                .unwrap()
                .unwrap()
                .develop
                .contrast,
            50.0
        );

        // A fresh edit after an undo discards the redo stack.
        app.undo();
        app.working.whites = 20.0;
        app.commit_edit();
        assert!(app.history.redo.is_empty());
    }

    #[test]
    fn drag_coalesces_into_one_undo_step() {
        let (mut app, _id) = app_in_develop();

        // Several mid-drag changes with no settle between them...
        app.working.exposure = 0.2;
        app.working.exposure = 0.5;
        app.working.exposure = 0.9;
        // ...then the drag is released.
        app.commit_edit();

        assert_eq!(app.history.undo.len(), 1, "one drag = one undo step");
        app.undo();
        assert_eq!(app.working.exposure, 0.0);
    }
}
