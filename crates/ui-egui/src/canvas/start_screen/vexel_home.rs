//! The VEXEL home screen: left bar, three tabs and a floating New Document window.
use crate::PhotocraftApp;
use craft::ui::contract::Bind;
use craft::ui::shell::{RecentRows, StartAction, StartScreen};
use egui::{Align2, Button, Color32, Rect, RichText, Stroke, StrokeKind, Ui, UiBuilder, vec2};

// Neutral palette: change these four to recolour the page
const NAVY: Color32 = Color32::from_rgb(25, 25, 25);
const PANEL: Color32 = Color32::from_rgb(38, 38, 38);
const FIELD: Color32 = Color32::from_rgb(50, 50, 50);
const BLUE: Color32 = Color32::from_rgb(55, 142, 240);

fn theme(ui: &mut Ui) {
    let mut v = egui::Visuals::dark();
    v.selection.bg_fill = BLUE;
    v.selection.stroke.color = Color32::WHITE;
    v.extreme_bg_color = NAVY;
    (v.panel_fill, v.window_fill, v.faint_bg_color) = (NAVY, PANEL, PANEL);
    let w = &mut v.widgets;
    for (state, fill) in
        [(&mut w.noninteractive, PANEL), (&mut w.inactive, FIELD), (&mut w.open, FIELD), (&mut w.hovered, BLUE.gamma_multiply(0.6)), (&mut w.active, BLUE)]
    {
        (state.bg_fill, state.weak_bg_fill, state.bg_stroke.color) = (fill, fill, FIELD);
    }
    *ui.visuals_mut() = v;
}

const FILE: &str = "vexel_presets.txt";
const UNITS: [&str; 4] = ["px", "in", "cm", "mm"];

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Home,
    Recent,
    Import,
}

#[derive(Clone)]
struct Preset {
    name: String,
    w: u32,
    h: u32,
    ppi: u32,
}

#[derive(Clone, Default)]
struct State {
    tab: Tab,
    open: bool,
    name: String,
    vector: bool,
    w: u32,
    h: u32,
    ppi: u32,
    unit: usize,
    color: [u8; 3],
    mode: usize,
    depth: u8,
    fill: usize,
    artboard: bool,
    saved: Vec<Preset>,
    loaded: bool,
    message: String,
    hide_presets: bool,
}

impl State {
    fn start(&mut self, p: &Preset) {
        (self.name, self.w, self.h, self.ppi) = (p.name.clone(), p.w, p.h, p.ppi);
        (self.color, self.mode, self.depth, self.fill) = ([255; 3], 0, 8, 0);
        (self.artboard, self.open) = (false, true);
        self.message.clear();
    }
}

fn preset(name: &str, w: u32, h: u32, ppi: u32) -> Preset {
    Preset { name: name.into(), w, h, ppi }
}

fn built_in() -> Vec<Preset> {
    vec![preset("Photo", 1920, 1080, 300), preset("Print A4", 2480, 3508, 300), preset("Web", 1280, 720, 72), preset("Social", 1080, 1080, 72)]
}

fn load() -> Vec<Preset> {
    std::fs::read_to_string(FILE)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let p: Vec<&str> = line.split('|').collect();
            if p.len() != 4 {
                return None;
            }
            Some(preset(p[0], p[1].parse().ok()?, p[2].parse().ok()?, p[3].parse().ok()?))
        })
        .collect()
}

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut Ui) {
    let id = egui::Id::new("vexel_home");
    let mut s: State = ui.data_mut(|d| d.get_temp(id)).unwrap_or_default();
    if !s.loaded {
        (s.saved, s.loaded) = (load(), true);
    }
    let area = ui.max_rect();
    theme(ui);
    ui.painter().rect_filled(area, 0.0, NAVY);
    let (mut new, mut import) = (false, false);

    let side = Rect::from_min_size(area.min, vec2(190.0, area.height()));
    ui.painter().rect_filled(side, 0.0, PANEL);
    ui.scope_builder(UiBuilder::new().max_rect(side.shrink(16.0)), |ui| {
        ui.label(RichText::new("VEXEL").size(22.0).strong());
        ui.add_space(20.0);
        new = ui.add(Button::new("+  New Document").fill(BLUE).min_size(vec2(158.0, 40.0))).clicked();
        ui.add_space(16.0);
        for (tab, label) in [(Tab::Home, "Home"), (Tab::Recent, "Recent"), (Tab::Import, "Import")] {
            if ui.add(Button::new(label).selected(s.tab == tab).frame(s.tab == tab).min_size(vec2(158.0, 34.0))).clicked() {
                s.tab = tab;
            }
        }
    });

    let main = Rect::from_min_max(side.right_top(), area.max).shrink(24.0);
    ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if s.tab != Tab::Recent {
                // Files dropped anywhere on the window are already opened by the app.
                let height = if s.tab == Tab::Import { main.height() - 10.0 } else { (main.height() * 0.45).clamp(240.0, 460.0) };
                let (zone, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
                let edge = if response.hovered() { BLUE } else { FIELD };
                ui.painter().rect_filled(zone, 16.0, PANEL);
                ui.painter().rect_stroke(zone, 16.0, Stroke::new(1.5, edge), StrokeKind::Inside);
                let font = egui::FontId::proportional;
                ui.painter().text(zone.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "Drag and drop a file here", font(24.0), Color32::WHITE);
                ui.painter().text(zone.center() + vec2(0.0, 20.0), Align2::CENTER_CENTER, "or click to import", font(14.0), Color32::from_rgb(140, 155, 200));
                import = response.clicked();
                ui.add_space(24.0);
            }
            if s.tab == Tab::Home {
                ui.heading("Presets");
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
                    for p in built_in().into_iter().chain(s.saved.clone()) {
                        let r = card(ui, &p, false, vec2(190.0, 150.0));
                        if r.clicked() {
                            s.start(&p);
                        }
                        delete_menu(&r, &mut s, &p.name);
                    }
                });
                ui.add_space(24.0);
            }
            if s.tab != Tab::Import {
                ui.heading("Recent documents");
                let size = vec2(ui.available_width(), if s.tab == Tab::Recent { main.height() - 40.0 } else { 420.0 });
                ui.allocate_ui(size, |ui| {
                    if recent(app, ui) {
                        new = true;
                    }
                });
            }
        });
    });

    if new {
        s.start(&preset("Untitled", 1920, 1080, 300));
    }
    if s.open {
        window(app, ui.ctx(), &mut s);
    }
    ui.data_mut(|d| d.insert_temp(id, s));
    if import {
        crate::home_recent_ui::act(app, &StartAction::Open);
    }
}

/// PhotoCraft's own recent list, so only real files are shown.
fn recent(app: &mut PhotocraftApp, ui: &mut Ui) -> bool {
    let mut new = false;
    let ctx = ui.ctx().clone();
    let show = !cfg!(target_arch = "wasm32") && app.session.prefs().interface.show_home_recent_files;
    let cap = app.recent_cap();
    let files = if show { crate::home_recent_ui::recent_files(app, cap) } else { Vec::new() };
    let thumbs = crate::home_recent_ui::thumbnails(&ctx);
    let (mut view, mut sort) = (app.ui.chrome.home_recent_view, app.ui.chrome.home_recent_sort);
    let actions = {
        let source = crate::home_recent_ui::source(app, &ctx);
        StartScreen::new(Bind::bound(&mut view), Bind::bound(&mut sort), &files)
            .thumbnails(&thumbs, &source)
            .max_recent(cap.max(1))
            .recent_rows(RecentRows::Columns)
            .recent_type_badges()
            .now(chrono::Utc::now().timestamp())
            .show(ui)
            .actions
    };
    app.ui.chrome.home_recent_view = view;
    app.ui.chrome.home_recent_sort = sort;
    for action in actions {
        if let StartAction::RevealRecent(path) = &action {
            super::reveal(app, path);
        } else if !crate::home_recent_ui::act(app, &action) && action == StartAction::New {
            new = true; // use our window, not PhotoCraft's dialog
        }
    }
    new
}

const MODES: [(&str, &str); 3] = [("RGB Color", "rgb"), ("CMYK Color", "cmyk"), ("Grayscale", "grayscale")];
const FILLS: [&str; 4] = ["White", "Black", "Transparent", "Custom"];

fn dropdown(ui: &mut Ui, id: &str, width: f32, current: &mut usize, items: &[&str]) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).width(width).selected_text(items[*current]).show_ui(ui, |ui| {
        for (i, item) in items.iter().enumerate() {
            changed |= ui.selectable_value(current, i, *item).changed();
        }
    });
    changed
}

/// A number box for a pixel size, shown in the chosen unit.
fn size_box(ui: &mut Ui, px: &mut u32, per: f32) {
    let mut shown = *px as f32 / per;
    if ui.add_sized(vec2(120.0, 28.0), egui::DragValue::new(&mut shown).max_decimals(2)).changed() {
        *px = (shown * per).round().clamp(1.0, 30000.0) as u32;
    }
}

fn delete_menu(card: &egui::Response, s: &mut State, name: &str) {
    if !s.saved.iter().any(|p| p.name == name) {
        return;
    } // built-in presets stay
    card.context_menu(|ui| {
        if ui.button("Delete preset").clicked() {
            s.saved.retain(|p| p.name != name);
            let text: String = s.saved.iter().map(|p| format!("{}|{}|{}|{}\n", p.name, p.w, p.h, p.ppi)).collect();
            if let Err(e) = std::fs::write(FILE, text) {
                s.message = e.to_string();
            }
            ui.close();
        }
    });
}

/// A preset card: page icon, name and size.
fn card(ui: &mut Ui, p: &Preset, selected: bool, size: egui::Vec2) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, if selected || response.hovered() { FIELD } else { PANEL });
    if selected {
        painter.rect_stroke(rect, 8.0, Stroke::new(2.0, BLUE), StrokeKind::Inside);
    }
    let line = Stroke::new(1.5, Color32::from_rgb(170, 184, 225));
    let page = vec2(p.w as f32, p.h as f32);
    let icon = Rect::from_center_size(rect.center() - vec2(0.0, 24.0), page * (48.0 / page.max_elem()));
    let (a, b) = (icon.left_top(), icon.right_top());
    let fold = [b - vec2(12.0, 0.0), b + vec2(0.0, 12.0)];
    painter.add(egui::Shape::line(vec![a + vec2(6.0, 0.0), fold[0], fold[1], icon.right_bottom(), icon.left_bottom(), a + vec2(0.0, 6.0)], line));
    painter.add(egui::Shape::line(vec![fold[0], fold[0] + vec2(0.0, 12.0), fold[1]], line));
    painter.line_segment([a - vec2(14.0, 0.0), a - vec2(2.0, 0.0)], line);
    painter.line_segment([a - vec2(0.0, 14.0), a - vec2(0.0, 2.0)], line);
    let text = |y: f32, text: String, size: f32, color: Color32| {
        painter.text(egui::pos2(rect.center().x, rect.bottom() - y), Align2::CENTER_CENTER, text, egui::FontId::proportional(size), color);
    };
    text(36.0, p.name.clone(), 14.0, Color32::WHITE);
    text(17.0, format!("{} x {} px @ {} ppi", p.w, p.h, p.ppi), 11.0, Color32::from_rgb(140, 155, 200));
    response
}

fn window(app: &mut PhotocraftApp, ctx: &egui::Context, s: &mut State) {
    let (mut create, mut close) = (false, false);
    let frame = egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, FIELD)).corner_radius(16.0).inner_margin(24.0);
    // Layer 1: a dark sheet that dims the page and catches clicks
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("vexel_dim")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        ui.painter().rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(2, 3, 9, 235));
        ui.allocate_rect(screen, egui::Sense::click_and_drag());
    });
    // Layer 2: the window, above the sheet. Drag it by its title bar.
    let mut open = true;
    egui::Window::new("New Document")
        .open(&mut open)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .frame(frame)
        .pivot(Align2::CENTER_CENTER)
        .default_pos(screen.center())
        .show(ctx, |ui| {
            theme(ui);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    let toggle = if s.hide_presets { "»" } else { "« Hide presets" };
                    if ui.button(toggle).clicked() {
                        s.hide_presets = !s.hide_presets;
                    }
                    if s.hide_presets {
                        return;
                    }
                    egui::ScrollArea::vertical().max_height(440.0).show(ui, |ui| {
                        for p in built_in().into_iter().chain(s.saved.clone()) {
                            let r = card(ui, &p, s.name == p.name, vec2(170.0, 130.0));
                            if r.clicked() {
                                s.start(&p);
                            }
                            delete_menu(&r, s, &p.name);
                        }
                    });
                });
                ui.add_space(24.0);
                let per = [1.0, s.ppi as f32, s.ppi as f32 / 2.54, s.ppi as f32 / 25.4][s.unit];
                // A two-column grid keeps every label and field lined up.
                egui::Grid::new("form").num_columns(2).spacing(vec2(16.0, 14.0)).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(240.0));
                    ui.end_row();
                    ui.label("Type");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut s.vector, false, "Raster");
                        ui.selectable_value(&mut s.vector, true, "Vector");
                    });
                    ui.end_row();
                    ui.label("Width");
                    ui.horizontal(|ui| {
                        size_box(ui, &mut s.w, per);
                        dropdown(ui, "unit", 100.0, &mut s.unit, &UNITS);
                    });
                    ui.end_row();
                    ui.label("Height");
                    size_box(ui, &mut s.h, per);
                    ui.end_row();
                    ui.label("Orientation");
                    if ui.button("Rotate").clicked() {
                        std::mem::swap(&mut s.w, &mut s.h);
                    }
                    ui.end_row();
                    ui.label("Artboard");
                    ui.checkbox(&mut s.artboard, "");
                    ui.end_row();
                    ui.label("Resolution (PPI)");
                    ui.add_sized(vec2(120.0, 28.0), egui::DragValue::new(&mut s.ppi).range(1..=2400));
                    ui.end_row();
                    ui.label("Colour mode");
                    ui.horizontal(|ui| {
                        dropdown(ui, "mode", 120.0, &mut s.mode, &MODES.map(|m| m.0));
                        ui.selectable_value(&mut s.depth, 8, "8 bit");
                        ui.selectable_value(&mut s.depth, 16, "16 bit");
                    });
                    ui.end_row();
                    ui.label("Background");
                    ui.horizontal(|ui| {
                        if dropdown(ui, "fill", 150.0, &mut s.fill, &FILLS) {
                            if s.fill == 0 {
                                s.color = [255; 3];
                            }
                            if s.fill == 1 {
                                s.color = [0; 3];
                            }
                        }
                        if ui.color_edit_button_srgb(&mut s.color).changed() {
                            s.fill = 3;
                        }
                    });
                    ui.end_row();
                    ui.label("Colour profile");
                    ui.label("sRGB (fixed)");
                    ui.end_row();
                });
                ui.add_space(24.0);
                ui.vertical(|ui| {
                    ui.label("Preview");
                    let (space, _) = ui.allocate_exact_size(vec2(260.0, 260.0), egui::Sense::hover());
                    ui.painter().rect_filled(space, 8.0, NAVY);
                    let size = vec2(s.w as f32, s.h as f32);
                    let page = Rect::from_center_size(space.center(), size * (220.0 / size.max_elem()));
                    let [r, g, b] = s.color;
                    let fill = if s.fill == 2 { Color32::from_gray(90) } else { Color32::from_rgb(r, g, b) };
                    ui.painter().rect_filled(page, 0.0, fill);
                    ui.label(format!("{} x {} px", s.w, s.h));
                    ui.add_space(20.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!s.vector, |ui| {
                            create = ui.add(Button::new("Create").fill(BLUE).min_size(vec2(126.0, 40.0))).clicked();
                        });
                        close = ui.add(Button::new("Close").min_size(vec2(126.0, 40.0))).clicked();
                    });
                    if s.vector {
                        ui.label("Vector is coming later.");
                    }
                    if ui.button("Save as new preset").clicked() {
                        let name = s.name.replace(['|', '\n'], " ");
                        s.saved.retain(|p| p.name != name);
                        s.saved.push(preset(&name, s.w, s.h, s.ppi));
                        let text: String = s.saved.iter().map(|p| format!("{}|{}|{}|{}\n", p.name, p.w, p.h, p.ppi)).collect();
                        s.message = match std::fs::write(FILE, text) {
                            Ok(()) => "Preset saved".into(),
                            Err(e) => e.to_string(),
                        };
                    }
                    ui.label(&s.message);
                });
            });
        });
    if close || !open {
        s.open = false;
    }
    if create {
        let [r, g, b] = s.color;
        let background = match s.fill {
            0 => "white".to_string(),
            1 => "black".to_string(),
            2 => "transparent".to_string(),
            _ => format!("#{r:02x}{g:02x}{b:02x}"),
        };
        let params = serde_json::json!({ "name": s.name, "width": s.w, "height": s.h, "resolution": s.ppi,
            "mode": MODES[s.mode].1, "depth": s.depth, "background": background, "artboard": s.artboard });
        match app.run("file.new", params) {
            Ok(_) => s.open = false,
            Err(e) => s.message = format!("{e:?}"),
        }
    }
}
