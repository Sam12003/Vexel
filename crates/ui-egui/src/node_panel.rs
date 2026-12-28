//! The node panel below the canvas. Node values are not yet connected to the image.
use crate::PhotocraftApp;
use crate::theme::Tokens;
use photocraft_doc::{Adjustment, LayerContent};
use serde_json::{Value, json};
use photocraft_doc::graph::{NodeGraph, NodeOp};
use craft::imaging::ui::adjust::AdjustmentKind;
use egui::{Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

const BAR: f32 = 32.0;
const SIDE: f32 = 320.0;
const NODE: Vec2 = Vec2::new(160.0, 54.0);
/// Which folder of the add menu a node belongs in
fn category_of(key: &str) -> &'static str {
    let key = key.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| key.contains(w));
    if has(&["bright", "level", "curve", "exposure", "shadow", "clarity"]) { "Tone" }
    else if has(&["hue", "vibrance", "balance", "black", "photo", "mixer", "lookup", "selective", "gradient"]) { "Colour" }
    else { "Other" }
}

/// PhotoCraft's own adjustment controls, writing into a node's settings.
fn node_editor(app: &mut PhotocraftApp, ui: &mut Ui, id: egui::Id, kind: &str, params: &mut Value) {
    use crate::dialogs::adjust_editors::{self as editors, AdjustValue, EditorSetup, values};
    use craft::behavior::EditEvent;
    use craft::imaging::ui::adjust::{AdjustContext, AdjustDialogCx, LevelsClip, TonePicker};

    if !editors::has_editor(kind) {
        ui.label("No settings for this node");
        return;
    }
    let mode = photocraft_doc::ColorMode::Rgb;
    let vcx = values::ValueCx::new(mode, params.clone());
    // Keep the editor's own value between frames, or a drag would be cut short
    let held = ui.data_mut(|d| d.get_temp::<(Value, AdjustValue)>(id));
    let mut value = match held {
        Some((sent, v)) if sent == *params => v,
        _ => match values::from_params(kind, params, &vcx) {
            Ok(v) => v,
            Err(e) => { ui.label(e); return; }
        },
    };
    let space = photocraft_engine::adjust_params::default_space(mode);
    let setup = EditorSetup {
        channels: values::tone_channels(space, false, None),
        gradients: if kind == "gradientMap" { editors::gradient_presets(app) } else { Vec::new() },
        swatches: editors::swatches(app),
        ..Default::default()
    };
    let dynamic = app.session.prefs().interface.dynamic_color_sliders;
    let (mut channel, mut clipping): (usize, Option<LevelsClip>) =
        ui.data_mut(|d| d.get_temp(id.with("view"))).unwrap_or((0, None));
    let mut picker: Option<TonePicker> = None;
    let out = {
        let run = editors::editor(kind, setup);
        let mut cx = AdjustDialogCx::new(AdjustContext::properties(dynamic).gray(false), &mut picker, &mut channel, &mut clipping);
        ui.push_id(id, |ui| run(ui, &mut value, &mut cx)).inner
    };
    for event in out.edit {
        match event {
            EditEvent::Update { value: v, .. } => { *params = values::to_params(&v, &vcx, true); value = v; }
            EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } => { *params = values::to_params(&after, &vcx, true); value = after; }
            _ => {}
        }
    }
    ui.data_mut(|d| {
        d.insert_temp(id.with("view"), (channel, clipping));
        d.insert_temp(id, (params.clone(), value));
    });
}

/// Distance from a point to a wire.
fn distance_to(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1.0)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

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
enum Kind { Layer, Output, Note, Adjust, Above, Effect }

#[derive(Clone, PartialEq)]
struct Node { kind: Kind, name: String, pos: Pos2, key: String, params: Value }
type Snapshot = (Vec<Node>, Vec<(usize, usize)>);

fn node(kind: Kind, name: &str, pos: Pos2) -> Node { Node { kind, name: name.into(), pos, key: String::new(), params: Value::Null } }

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
    add_at: Pos2,
    shake: (f32, u32, f64), // last direction, turns, start time
    shaken: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    saved: Option<Snapshot>,
    sent: Option<String>,
    sent_now: bool,
    last_doc: Option<NodeGraph>,
    known: Vec<(NodeGraph, Snapshot)>, // to follow the app's own undo
}

impl Default for Graph {
    fn default() -> Self {
        Self { nodes: vec![node(Kind::Layer, "", pos2(40.0, 50.0)), node(Kind::Output, "Output", pos2(360.0, 50.0))],
               links: vec![(0, 1)], pan: Vec2::ZERO, zoom: 1.0, wire: None, selected: None, marked: Vec::new(), box_start: None, search: None, query: String::new(),
               add_at: pos2(200.0, 120.0), shake: (0.0, 0, 0.0), shaken: false, undo: Vec::new(), redo: Vec::new(), saved: None, sent: None, sent_now: false,
               last_doc: None, known: Vec::new() }
    }
}

impl Graph {
    fn snapshot(&self) -> Snapshot { (self.nodes.clone(), self.links.clone()) }

    fn restore(&mut self, (nodes, links): Snapshot) {
        (self.nodes, self.links) = (nodes, links);
        self.saved = Some(self.snapshot());
        self.selected = None;
        self.marked.clear();
    }

    /// Rebuild from the layer's saved graph. Positions aren't stored, so lay nodes out in a row.
    fn load(&mut self, doc: &NodeGraph) {
        self.links.clear();
        for (i, n) in doc.nodes.iter().enumerate() {
            while self.nodes.len() <= i {
                self.nodes.push(node(Kind::Note, "Note", pos2(200.0, 150.0)));
            }
            if let NodeOp::Adjust(adj) = &n.op {
                let debug = format!("{adj:?}");
                let name = debug.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
                let mut chars = name.chars();
                let key: String = chars.next().map(|f| f.to_lowercase().chain(chars).collect()).unwrap_or_default();
                let mut params = photocraft_engine::adjust_params::to_params(adj);
                if let Some(map) = params.as_object_mut() {
                    for extra in ["masterValues", "colorizeValues", "source"] { map.remove(extra); }
                }
                self.nodes[i] = node(Kind::Effect, &pretty(&key), pos2(40.0 + i as f32 * 190.0 - 190.0, 50.0));
                self.nodes[i].key = key;
                self.nodes[i].params = params;
            }
            if let Some(from) = n.input { self.links.push((from, i)); }
        }
        if let Some(from) = doc.output { self.links.push((from, 1)); }
        self.nodes[1].pos.x = 40.0 + self.nodes.len() as f32 * 190.0;
        self.sent = Some(self.command().to_string());
    }

    /// What the layer is told: every node, plus what Output is wired to.
    fn command(&self) -> Value {
        let from = |to: usize| self.links.iter().find(|&&(_, b)| b == to).map(|&(a, _)| a);
        if !self.nodes.iter().any(|n| n.kind == Kind::Effect) && from(1) == Some(0) {
            return json!({ "nodes": [] }); // a plain layer needs no graph
        }
        let nodes: Vec<Value> = self.nodes.iter().enumerate().map(|(i, n)| match n.kind {
            Kind::Effect => json!({ "op": "adjust", "kind": n.key, "params": n.params, "input": from(i) }),
            _ => json!({ "op": "source" }),
        }).collect();
        json!({ "nodes": nodes, "output": from(1) })
    }

    fn loops(&self, from: usize, to: usize) -> bool {
        from == to || self.links.iter().any(|&(a, b)| b == from && self.loops(a, to))
    }

    fn connect(&mut self, from: usize, to: usize) {
        if !self.loops(from, to) {
            self.links.retain(|&(_, b)| b != to); // one wire per input
            self.links.push((from, to));
        }
    }

    /// Puts node `i` into the wire from `a` to `b`.
    fn insert(&mut self, i: usize, a: usize, b: usize) {
        self.links.retain(|&(x, y)| !(x == a && y == b));
        self.connect(a, i);
        self.connect(i, b);
    }

    /// Takes node `i` out of the chain and joins its neighbours.
    fn pull_out(&mut self, i: usize) {
        let from = self.links.iter().find(|l| l.1 == i).map(|l| l.0);
        let outputs: Vec<usize> = self.links.iter().filter(|l| l.0 == i).map(|l| l.1).collect();
        self.links.retain(|&(a, b)| a != i && b != i);
        if let Some(from) = from {
            for to in outputs { self.connect(from, to); }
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

/// Call before the app's shortcuts: with the pointer over the node panel, undo and redo belong to it.
pub(crate) fn take_keys(ctx: &egui::Context) {
    if !ctx.data_mut(|d| d.get_temp::<bool>(egui::Id::new("vexel_over"))).unwrap_or(false) { return; }
    let undo = ctx.input_mut(|i| {
        let redo = i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z) || i.consume_key(egui::Modifiers::COMMAND, Key::Y);
        if redo { Some(false) } else if i.consume_key(egui::Modifiers::COMMAND, Key::Z) { Some(true) } else { None }
    });
    if let Some(undo) = undo { ctx.data_mut(|d| d.insert_temp(egui::Id::new("vexel_undo"), undo)); }
    // Delete / Backspace remove nodes, never the layer (unless you are typing)
    if ctx.memory(|m| m.focused().is_none()) {
        let delete = ctx.input_mut(|i| {
            let a = i.consume_key(egui::Modifiers::NONE, Key::Delete);
            let b = i.consume_key(egui::Modifiers::NONE, Key::Backspace);
            a || b
        });
        if delete { ctx.data_mut(|d| d.insert_temp(egui::Id::new("vexel_delete"), true)); }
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
    let doc_graph: NodeGraph = st.active_layer.and_then(|id| st.doc.layer(id)).map(|l| l.nodes.clone()).unwrap_or_default();
    let mut new_kind: Option<String> = None;

    let (mut open, mut height): (bool, f32) = ui.data_mut(|d| d.get_temp(panel_id)).unwrap_or((false, 280.0));
    let mut g: Graph = ui.data_mut(|d| d.get_temp(graph_id)).unwrap_or_default();
    // The layer's graph changed. If we didn't do it (app undo / redo), bring the nodes back to match
    let ours = std::mem::take(&mut g.sent_now);
    if g.last_doc.is_none() && !doc_graph.nodes.is_empty() {
        g.load(&doc_graph); // a saved project: rebuild the nodes from the layer
    }
    if g.last_doc.as_ref() != Some(&doc_graph) {
        if g.last_doc.is_none() || ours {
            let now = g.snapshot();
            g.known.push((doc_graph.clone(), now));
            if g.known.len() > 100 { g.known.remove(0); }
        } else if let Some(old) = g.known.iter().rev().find(|k| k.0 == doc_graph).map(|k| k.1.clone()) {
            g.restore(old);
            g.sent = Some(g.command().to_string());
        }
        g.last_doc = Some(doc_graph);
    }
    // Ctrl+Z / Ctrl+Y pressed over the node panel
    let key_id = egui::Id::new("vexel_undo");
    if let Some(undo) = ui.data_mut(|d| d.remove_temp::<bool>(key_id)) {
        let step = if undo { g.undo.pop() } else { g.redo.pop() };
        if let Some(step) = step {
            let now = g.snapshot();
            if undo { g.redo.push(now) } else { g.undo.push(now) }
            g.restore(step);
        }
    }
    if ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::new("vexel_delete"))).is_some() && !locked {
        let mut doomed = g.marked.clone();
        doomed.extend(g.selected);
        doomed.sort_unstable_by(|a, b| b.cmp(a));
        doomed.dedup();
        for i in doomed {
            if i > 1 && i < g.nodes.len() { g.delete(i); }
        }
    }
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
    let over = ui.rect_contains_pointer(panel);
    ui.data_mut(|d| d.insert_temp(egui::Id::new("vexel_over"), over));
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
                    Kind::Effect => {
                        ui.heading(&n.name);
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            ui.spacing_mut().slider_width = SIDE - 110.0;
                            node_editor(app, ui, graph_id.with(("editor", i)), &n.key, &mut n.params);
                            ui.separator();
                            delete = ui.button("Delete node").clicked();
                        });
                    }
                    Kind::Output => { ui.label("Final result"); }
                    Kind::Adjust => {
                        if adjust.is_none() { return; }
                        ui.label("Affects");
                        for (value, text) in [(true, "Only the layer below"), (false, "All layers below")] {
                            if ui.radio(clipped == value, text).clicked() && clipped != value { set_clip = Some(value); }
                        }
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            let found = app.session.active().and_then(|s| {
                                let layer = s.doc.layer(s.active_layer?)?;
                                match &layer.content {
                                    LayerContent::Adjustment(adj) => Some((layer.id, adj.clone())),
                                    _ => None,
                                }
                            });
                            if let Some((id, adj)) = found {
                                ui.push_id("vexel_layer_editor", |ui| crate::dialogs::adjust_editors::layer_editor(app, ui, id, &adj));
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
            // Shake a node (several quick left-right turns) to pull it out of the chain
            if body.drag_started() { (g.shake, g.shaken) = ((0.0, 0, 0.0), false); }
            if !locked && body.dragged() {
                let dx = body.drag_delta().x;
                if dx.abs() > 2.0 {
                    let now = ui.input(|i| i.time);
                    let (last, mut turns, mut start) = g.shake;
                    if now - start > 0.8 { (turns, start) = (0, now); }
                    if last != 0.0 && last != dx.signum() { turns += 1; }
                    g.shake = (dx.signum(), turns, start);
                    if turns >= 4 && !g.shaken {
                        g.pull_out(i);
                        g.shaken = true; // don't drop it straight back onto the wire
                    }
                }
            }
            let loose = !g.links.iter().any(|&(a, b)| a == i || b == i);
            if !locked && body.drag_stopped() && !g.shaken && loose && kind == Kind::Effect {
                let centre = rect.center();
                let wire = g.links.iter().copied().find(|&(a, b)| {
                    distance_to(centre, rect_of(g.nodes[a].pos).right_center(), rect_of(g.nodes[b].pos).left_center()) < 30.0 * z
                });
                if let Some((a, b)) = wire { g.insert(i, a, b); }
            }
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
                let socket = ui.interact(hit, graph_id.with(("in", i)), Sense::click_and_drag());
                if !locked && socket.drag_started() {
                    if let Some(&(from, _)) = g.links.iter().find(|l| l.1 == i) {
                        g.links.retain(|&(_, b)| b != i);
                        g.wire = Some(from); // drop it elsewhere to rewire, or on nothing to unplug
                    }
                }
                if !locked && (socket.clicked() || socket.secondary_clicked()) { g.links.retain(|&(_, b)| b != i); menu_at = None; }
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
        if let Some((screen, at)) = g.search {
            g.add_at = at;
            let mut chosen = false;
            let mut keep = true;
            let mut window = egui::Window::new("Add Node").id(panel_id.with("search"))
                .order(egui::Order::Foreground).collapsible(false).resizable(false).constrain(true).open(&mut keep);
            // A right-click opens it above the pointer; after that you can drag it anywhere
            let up = screen.y > ui.ctx().content_rect().center().y;
            window = window.pivot(if up { Align2::LEFT_BOTTOM } else { Align2::LEFT_TOP });
            if menu_at.is_some() { window = window.current_pos(screen); }
            window.show(ui.ctx(), |ui| {
                    ui.set_width(200.0);
                    // Always focused, so typing never triggers tool shortcuts. Its box only shows once you type.
                    let empty = g.query.is_empty();
                    ui.scope(|ui| {
                        if empty {
                            let v = ui.visuals_mut();
                            v.extreme_bg_color = Color32::TRANSPARENT;
                            v.selection.stroke = Stroke::NONE;
                            v.widgets.inactive.bg_stroke = Stroke::NONE;
                            v.widgets.hovered.bg_stroke = Stroke::NONE;
                        }
                        ui.add(egui::TextEdit::singleline(&mut g.query).hint_text("Type to search")).request_focus();
                    });
                    if g.query.is_empty() {
                        egui::ScrollArea::vertical().max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
                            for category in ["Tone", "Colour", "Other"] {
                                ui.collapsing(category, |ui| {
                                    for kind in AdjustmentKind::ALL {
                                        let key = kind.key().to_string();
                                        if category_of(&key) == category && ui.button(pretty(&key)).clicked() {
                                            new_kind = Some(key);
                                            chosen = true;
                                        }
                                    }
                                });
                            }
                        });
                    } else {
                        let query = g.query.to_lowercase();
                        let enter = ui.input(|i| i.key_pressed(Key::Enter));
                        egui::ScrollArea::vertical().max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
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
                    }
            });
            if chosen || !keep || ui.input(|i| i.key_pressed(Key::Escape)) { g.search = None; }
        }

        // Resize: drag the top edge
        let edge = Rect::from_min_size(panel.min - vec2(0.0, 3.0), vec2(panel.width(), 7.0));
        let grip = ui.interact(edge, panel_id.with("grip"), Sense::drag()).on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
        if grip.dragged() { height -= grip.drag_delta().y; }
    }

    // The same command the Properties panel uses, so both always show the layer's values
    if let Some(kind) = new_kind {
        let default = photocraft_engine::adjust_params::from_params(&kind, &json!({}), None, photocraft_color::ColorMode::Rgb)
            .map(photocraft_engine::adjust_params::image_adjustment);
        match default {
            Ok(adj) if adjust.is_none() => {
                let at = g.add_at;
                let selected = g.selected.filter(|&s| s < g.nodes.len() && !matches!(g.nodes[s].kind, Kind::Note | Kind::Above));
                g.add(Kind::Effect, &pretty(&kind), at);
                let new = g.nodes.len() - 1;
                if let Some(s) = selected {
                    // Output selected: go in before it. Otherwise after the selected node
                    let wire = g.links.iter().copied().find(|&(a, b)| if s == 1 { b == 1 } else { a == s });
                    match wire {
                        Some((a, b)) => {
                            let middle = (g.nodes[a].pos.to_vec2() + g.nodes[b].pos.to_vec2()) / 2.0;
                            g.nodes[new].pos = pos2(middle.x, middle.y + 70.0);
                            g.insert(new, a, b);
                        }
                        None if s != 1 => g.connect(s, new),
                        None => g.connect(new, 1),
                    }
                }
                if let Some(n) = g.nodes.last_mut() {
                    n.params = photocraft_engine::adjust_params::to_params(&adj);
                    // Duplicates that would override the values the sliders edit
                    if let Some(map) = n.params.as_object_mut() {
                        for key in ["masterValues", "colorizeValues", "source"] { map.remove(key); }
                    }
                    if kind == "curves" && n.params.get("points").is_none() {
                        if let Some(map) = n.params.as_object_mut() { map.insert("points".into(), json!([[0, 0], [255, 255]])); }
                    }
                    n.key = kind;
                }
            }
            _ => {
                app.ui.status = "That node can't be added to this layer".into();
                app.ui.status_error = true;
            }
        }
    }
    if let (Some(limit), Some((id, _, _))) = (set_clip, &adjust) {
        let command = if limit { "layer.createClippingMask" } else { "layer.releaseClippingMask" };
        if let Err(e) = app.run(command, json!({ "layer": id.0 })) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }

    // After a gesture ends: remember it for undo, and tell the layer
    if !ui.input(|i| i.pointer.any_down()) {
        let now = g.snapshot();
        if g.saved.as_ref() != Some(&now) {
            if let Some(old) = g.saved.replace(now) {
                g.undo.push(old);
                g.redo.clear();
            }
        }
        if adjust.is_none() && !locked {
            let params = g.command();
            let text = params.to_string();
            let untouched = g.sent.is_none() && params["nodes"].as_array().is_some_and(Vec::is_empty);
            if !untouched && g.sent.as_ref() != Some(&text) {
                if let Err(e) = app.run("layer.setNodes", params) {
                    app.ui.status = e;
                    app.ui.status_error = true;
                }
                (g.sent, g.sent_now) = (Some(text), true);
                ui.ctx().request_repaint();
            }
        }
    }

    ui.data_mut(|d| {
        d.insert_temp(panel_id, (open, height));
        d.insert_temp(graph_id, g);
    });
    above
}
