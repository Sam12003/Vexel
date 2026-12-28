//! The node panel below the canvas. Node values are not yet connected to the image.
use crate::PhotocraftApp;
use crate::theme::Tokens;
use photocraft_doc::{Adjustment, LayerContent};
use serde_json::{Value, json};
use craft::imaging::ui::adjust::AdjustmentKind;
use egui::{Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

const BAR: f32 = 32.0;
const SIDE: f32 = 220.0;
const NODE: Vec2 = Vec2::new(160.0, 54.0);
/// "brightnessContrast" -> "Brightness Contrast"
fn pretty(key: &str) -> String {
    let mut out = String::new();
    for (i, c) in key.chars().enumerate() {
        if i == 0 { out.extend(c.to_uppercase()); continue; }
        if c.is_uppercase() { out.push(' '); }
        out.push(c);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Kind { Layer, Output, Note, Adjust, Above }

#[derive(Clone)]
struct Node { kind: Kind, name: String, pos: Pos2, value: f32 }

fn node(kind: Kind, name: &str, pos: Pos2) -> Node { Node { kind, name: name.into(), pos, value: 0.0 } }

/// One graph per layer. Node 0 is the layer, node 1 is Output.
#[derive(Clone)]
struct Graph {
    nodes: Vec<Node>,
    links: Vec<(usize, usize)>, // (from, to)
    pan: Vec2,
    zoom: f32,
    wire: Option<usize>,
    selected: Option<usize>,
    marked: Vec<usize>,
    box_start: Option<Pos2>,
    search: Option<(Pos2, Pos2)>, // (menu position on screen, new node position)
    query: String,
}

impl Default for Graph {
    fn default() -> Self {
        Self { nodes: vec![node(Kind::Layer, "", pos2(40.0, 50.0)), node(Kind::Output, "Output", pos2(360.0, 50.0))],
               links: vec![(0, 1)], pan: Vec2::ZERO, zoom: 1.0, wire: None, selected: None, marked: Vec::new(), box_start: None, search: None, query: String::new() }
    }
}

impl Graph {
    fn loops(&self, from: usize, to: usize) -> bool {
        from == to || self.links.iter().any(|&(a, b)| b == from && self.loops(a, to))
    }

    fn connect(&mut self, from: usize, to: usize) {
        if !self.loops(from, to) {
            self.links.retain(|&(_, b)| b != to); // one wire per input
            self.links.push((from, to));
        }
    }

    fn add(&mut self, kind: Kind, name: &str, pos: Pos2) {
        self.nodes.push(node(kind, name, pos));
        self.selected = Some(self.nodes.len() - 1);
    }

    fn delete(&mut self, i: usize) {
        if matches!(self.nodes[i].kind, Kind::Adjust | Kind::Above) { return; } // part of the layer stack
        self.nodes.remove(i);
        self.links.retain(|&(a, b)| a != i && b != i);
        for (a, b) in &mut self.links {
            if *a > i { *a -= 1; }
            if *b > i { *b -= 1; }
        }
        self.selected = None;
        self.marked.clear();
    }
}

/// Draws the panel along the bottom of `room` and returns the space left above it.
pub(crate) fn show(app: &mut PhotocraftApp, ui: &mut Ui, room: Rect) -> Rect {
    let Some(st) = app.session.active() else { return room };
    let found = st.doc.walk().into_iter().find(|(_, _, l)| Some(l.id) == st.active_layer).map(|(_, _, l)| l.name.clone());
    let layer = found.unwrap_or_else(|| "No layer selected".into());
    let graph_id = egui::Id::new(("vexel_graph", format!("{:?}", st.active_layer)));
    let panel_id = egui::Id::new("vexel_panel");
    let locked = st.active_layer.is_some_and(|id| {
        let locks = st.doc.effective_locks(id);
        locks.all || locks.pixels
    });

    // Any adjustment layer: its title and settings, in the names the engine command takes
    let adjust = st.active_layer.and_then(|id| st.doc.layer(id)).and_then(|l| {
        let LayerContent::Adjustment(adj) = &l.content else { return None };
        let debug = format!("{adj:?}");
        let title = pretty(debug.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("Adjustment"));
        let params = photocraft_engine::adjust_params::to_params(adj);
        let rows: Vec<(String, Value)> = params.as_object().map(|m| m.clone().into_iter().collect()).unwrap_or_default();
        Some((l.id, title, rows))
    });
    // Visible layers listed before this one: what "Image below" is made of
    let below: Vec<String> = st.doc.walk().into_iter()
        .take_while(|(_, _, l)| Some(l.id) != st.active_layer)
        .map(|(_, _, l)| l.name.clone())
        .collect();
    let above_names: Vec<String> = st.doc.walk().into_iter()
        .skip_while(|(_, _, l)| Some(l.id) != st.active_layer)
        .skip(1)
        .map(|(_, _, l)| l.name.clone())
        .collect();
    // A clipped adjustment only changes the layer directly below it
    let clipped = st.active_layer.and_then(|id| st.doc.layer(id)).is_some_and(|l| l.clipped);
    let mut set_clip: Option<bool> = None;
    let mut commit: Option<(_, String, Value)> = None;
    let mut new_kind: Option<String> = None;

    let (mut open, mut height): (bool, f32) = ui.data_mut(|d| d.get_temp(panel_id)).unwrap_or((false, 280.0));
    let mut g: Graph = ui.data_mut(|d| d.get_temp(graph_id)).unwrap_or_default();
    // Selecting a different layer opens its graph
    let last_id = panel_id.with("last");
    if ui.data_mut(|d| d.get_temp::<egui::Id>(last_id)) != Some(graph_id) {
        (open, g.wire, g.search) = (true, None, None);
        ui.data_mut(|d| d.insert_temp(last_id, graph_id));
    }
    g.nodes[0].name = layer.clone();
    if let Some((_, title, _)) = &adjust {
        g.nodes[0].name = if clipped { "Layer below" } else { "All layers below" }.into();
        if !g.nodes.iter().any(|n| n.kind == Kind::Adjust) {
            g.add(Kind::Adjust, title, pos2(220.0, 50.0));
            g.nodes[1].pos.x = 400.0;
            let a = g.nodes.len() - 1;
            g.links = vec![(0, a), (a, 1)];
            g.marked = vec![a];
        }
    }

    // A reference node for what sits on top of this layer
    let above_title = format!("Layers above ({})", above_names.len());
    match g.nodes.iter().position(|n| n.kind == Kind::Above) {
        Some(i) => g.nodes[i].name = above_title,
        None => g.nodes.push(node(Kind::Above, &above_title, pos2(400.0, 140.0))),
    }

    height = height.min(room.height() - 150.0).max(140.0);
    let (above, panel) = room.split_top_bottom_at_y(room.bottom() - if open { height } else { BAR });
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(panel, 0.0, t.canvas);

    // Top bar
    let bar = Rect::from_min_size(panel.min, vec2(panel.width(), BAR));
    ui.painter().rect_filled(bar, 0.0, t.chrome);
    ui.scope_builder(UiBuilder::new().max_rect(bar.shrink(5.0)), |ui| {
        ui.horizontal(|ui| {
            if ui.button(if open { "Hide" } else { "Show" }).clicked() { open = !open; }
            ui.strong("Node Graph");
            ui.separator();
            ui.label(&layer);
            if locked { ui.colored_label(Color32::YELLOW, "Locked"); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(open && !locked, egui::Button::new("+ Add note")).clicked() {
                    let at = pos2(120.0, 140.0) - g.pan / g.zoom;
                    g.add(Kind::Note, "Note", at);
                }
                if ui.button("Reset view").clicked() { (g.pan, g.zoom) = (Vec2::ZERO, 1.0); }
                let count = g.marked.iter().filter(|&&i| i > 1).count();
                if count > 0 && !locked && ui.button(format!("Delete selected ({count})")).clicked() {
                    let mut doomed = g.marked.clone();
                    doomed.sort_unstable_by(|a, b| b.cmp(a)); // highest first keeps indexes right
                    for i in doomed { if i > 1 && i < g.nodes.len() { g.delete(i); } }
                }
            });
        });
    });

    if open {
        let mut area = Rect::from_min_max(bar.left_bottom(), panel.max);

        // Node properties (separate from the layer's Properties panel)
        if let Some(i) = g.selected.filter(|&i| i < g.nodes.len()) {
            let side = Rect::from_min_max(pos2(area.right() - SIDE, area.top()), area.max);
            area.max.x = side.left();
            ui.painter().rect_filled(side, 0.0, t.chrome);
            let mut delete = false;
            ui.scope_builder(UiBuilder::new().max_rect(side.shrink(10.0)), |ui| {
                ui.strong("Node Properties");
                ui.add_space(6.0);
                let n = &mut g.nodes[i];
                ui.add_enabled_ui(!locked, |ui| match n.kind {
                    Kind::Layer => {
                        ui.label(format!("Source: {}", n.name));
                        if adjust.is_some() {
                            if clipped {
                                if let Some(name) = below.last() { ui.small(name); }
                            } else {
                                for name in &below { ui.small(name); }
                            }
                        }
                    }
                    Kind::Above => {
                        ui.label("For reference only");
                        for name in &above_names { ui.small(name); }
                    }
                    Kind::Output => { ui.label("Final result"); }
                    Kind::Adjust => {
                        let Some((id, _, rows)) = &adjust else { return };
                        ui.label("Affects");
                        for (value, text) in [(true, "Only the layer below"), (false, "All layers below")] {
                            if ui.radio(clipped == value, text).clicked() && clipped != value { set_clip = Some(value); }
                        }
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for (key, value) in rows {
                                let hold = egui::Id::new(("vexel_drag", id.0, key.as_str()));
                                if let Some(number) = value.as_f64() {
                                    let mut v = ui.data_mut(|d| d.get_temp::<f64>(hold)).unwrap_or(number);
                                    let speed = if ["gamma", "offset", "exposure"].contains(&key.as_str()) { 0.01 } else { 1.0 };
                                    ui.label(pretty(key));
                                    let r = ui.add(egui::DragValue::new(&mut v).speed(speed));
                                    if r.changed() { ui.data_mut(|d| d.insert_temp(hold, v)); }
                                    // one history step: on release or after typing
                                    if r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus()) {
                                        if v != number { commit = Some((*id, key.clone(), json!(v))); }
                                        ui.data_mut(|d| d.remove::<f64>(hold));
                                    }
                                } else if let Some(mut on) = value.as_bool() {
                                    if ui.checkbox(&mut on, pretty(key)).changed() { commit = Some((*id, key.clone(), json!(on))); }
                                } else {
                                    ui.small(format!("{}: edit in Properties", pretty(key)));
                                }
                            }
                        });
                    }
                    Kind::Note => { ui.text_edit_multiline(&mut n.name); delete = ui.button("Delete note").clicked(); }
                });
            });
            if delete { g.delete(i); }
        }

        // Background: drag to pan, scroll to zoom, right-click to search
        let back = ui.interact(area, panel_id.with("bg"), Sense::click_and_drag());
        // Middle drag pans; left drag draws a selection box
        if back.dragged_by(egui::PointerButton::Middle) { g.pan += back.drag_delta(); }
        if back.drag_started_by(egui::PointerButton::Primary) {
            g.box_start = ui.input(|i| i.pointer.press_origin());
            g.selected = None;
        }
        if back.clicked() { (g.selected, g.search) = (None, None); g.marked.clear(); }
        if let Some(p) = back.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let zoom = (g.zoom * (scroll * 0.002).exp()).clamp(0.3, 2.5);
            let rel = p - area.min;
            g.pan = rel - (rel - g.pan) * (zoom / g.zoom);
            g.zoom = zoom;
        }
        let (pan, z) = (area.min + g.pan, g.zoom);
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let released = ui.input(|i| i.pointer.any_released());
        let mut menu_at = if back.secondary_clicked() { pointer } else { None };

        let rect_of = |p: Pos2| Rect::from_min_size(pan + p.to_vec2() * z, NODE * z);
        let painter = ui.painter_at(area);
        for &(a, b) in &g.links {
            painter.line_segment([rect_of(g.nodes[a].pos).right_center(), rect_of(g.nodes[b].pos).left_center()], Stroke::new(2.0 * z, t.accent));
        }

        let mut target = None;
        for i in 0..g.nodes.len() {
            let kind = g.nodes[i].kind;
            let rect = rect_of(g.nodes[i].pos);
            let body = ui.interact(rect.intersect(area), graph_id.with(i), Sense::click_and_drag());
            if body.clicked() || body.drag_started() {
                g.selected = Some(i);
                if !g.marked.contains(&i) { g.marked = vec![i]; }
            }
            if body.secondary_clicked() { menu_at = pointer; }
            if !locked && body.dragged() {
                // Dragging one selected node moves them all
                for &m in &g.marked { g.nodes[m].pos += body.drag_delta() / z; }
            }
            let fill = if kind == Kind::Note { Color32::from_rgb(92, 80, 38) } else { t.field };
            let border = if g.marked.contains(&i) { t.accent } else { t.field_border };
            painter.rect_filled(rect, 6.0, fill);
            painter.rect_stroke(rect, 6.0, Stroke::new(1.5, border), StrokeKind::Inside);
            painter.with_clip_rect(rect.shrink(6.0 * z).intersect(area))
                .text(rect.center(), Align2::CENTER_CENTER, &g.nodes[i].name, FontId::proportional(14.0 * z), Color32::WHITE);
            if matches!(kind, Kind::Note | Kind::Above) { continue; }

            if kind != Kind::Layer { // input socket
                let hit = Rect::from_center_size(rect.left_center(), Vec2::splat(18.0)).intersect(area);
                let socket = ui.interact(hit, graph_id.with(("in", i)), Sense::click());
                if !locked && socket.secondary_clicked() { g.links.retain(|&(_, b)| b != i); menu_at = None; }
                if !locked && released && pointer.is_some_and(|p| hit.contains(p)) { target = Some(i); }
                painter.circle_filled(rect.left_center(), 6.0 * z, t.accent);
            }
            if kind != Kind::Output {
                let hit = Rect::from_center_size(rect.right_center(), Vec2::splat(18.0)).intersect(area);
                if ui.interact(hit, graph_id.with(("out", i)), Sense::drag()).drag_started() && !locked { g.wire = Some(i); }
                painter.circle_filled(rect.right_center(), 6.0 * z, t.accent);
            }
        }
        if let (Some(from), Some(p)) = (g.wire, pointer) {
            painter.line_segment([rect_of(g.nodes[from].pos).right_center(), p], Stroke::new(2.0, Color32::WHITE));
        }
        if released {
            if let (Some(from), Some(to)) = (g.wire.take(), target) { g.connect(from, to); }
        }

        // Selection box
        if let (Some(start), Some(end)) = (g.box_start, pointer) {
            let selection = Rect::from_two_pos(start, end);
            painter.rect_filled(selection, 0.0, t.accent.gamma_multiply(0.15));
            painter.rect_stroke(selection, 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
            g.marked = (0..g.nodes.len()).filter(|&i| selection.intersects(rect_of(g.nodes[i].pos))).collect();
        }
        if released { g.box_start = None; }

        // Right-click search menu
        if let Some(p) = menu_at.filter(|_| !locked) {
            g.search = Some((p, ((p - pan) / z).to_pos2()));
            g.query.clear();
        }
        if let Some((screen, _)) = g.search {
            let mut chosen = false;
            egui::Area::new(panel_id.with("search")).order(egui::Order::Foreground).fixed_pos(screen).constrain(true).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(200.0);
                    let field = ui.add(egui::TextEdit::singleline(&mut g.query).hint_text("Search adjustments..."));
                    if menu_at.is_some() { field.request_focus(); }
                    let query = g.query.to_lowercase();
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for kind in AdjustmentKind::ALL {
                            let key = kind.key().to_string();
                            let name = pretty(&key);
                            if !name.to_lowercase().contains(&query) { continue; }
                            if ui.button(name).clicked() || (enter && !chosen) {
                                new_kind = Some(key);
                                chosen = true;
                            }
                        }
                    });
                });
            });
            if chosen || ui.input(|i| i.key_pressed(Key::Escape)) { g.search = None; }
        }

        // Resize: drag the top edge
        let edge = Rect::from_min_size(panel.min - vec2(0.0, 3.0), vec2(panel.width(), 7.0));
        let grip = ui.interact(edge, panel_id.with("grip"), Sense::drag()).on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
        if grip.dragged() { height -= grip.drag_delta().y; }
    }

    // The same command the Properties panel uses, so both always show the layer's values
    if let Some((id, key, v)) = commit {
        let mut params = serde_json::Map::new();
        params.insert("layer".into(), json!(id.0));
        params.insert(key, v);
        if let Err(e) = app.run("layer.setAdjustment", params.into()) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
        app.live_adjust = None;
    }
    // A node picked from the search becomes a real adjustment layer above the selected one
    if let Some(kind) = new_kind {
        // Added onto an image (or a limited node): keep it to that image only
        let limit = adjust.is_none() || clipped;
        let mut result = app.run(&format!("layer.newAdjustmentLayer.{kind}"), json!({}));
        if result.is_ok() && limit {
            result = app.run("layer.createClippingMask", json!({}));
        }
        if let Err(e) = result {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }
    if let (Some(limit), Some((id, _, _))) = (set_clip, &adjust) {
        let command = if limit { "layer.createClippingMask" } else { "layer.releaseClippingMask" };
        if let Err(e) = app.run(command, json!({ "layer": id.0 })) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }

    ui.data_mut(|d| {
        d.insert_temp(panel_id, (open, height));
        d.insert_temp(graph_id, g);
    });
    above
}