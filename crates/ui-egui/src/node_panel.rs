//! The node panel below the canvas.
//!
//! Adding a node in the future usually requires four coordinated edits:
//! 1. Add a `Kind` variant and its default UI node in `node()` / `Graph::add`.
//! 2. Add its saved representation in `Graph::command()` and restore it in `Graph::load()`.
//! 3. Add its controls in the `Kind` match inside the Node Properties panel.
//! 4. Add its `NodeOp` variant and pixel operation in `graph.rs` / `node_graph.rs`,
//!    then parse the command in `adjust_cmds.rs::set_nodes()`.
//! Keep the socket drawing and compatibility rules in the node canvas in sync as well.
use crate::PhotocraftApp;
use crate::theme::Tokens;
use craft::imaging::ui::adjust::AdjustmentKind;
use craft::ui::choice::Switch;
use craft::ui::contract::{Bind, Props as _, Show as _};
use egui::{Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use photocraft_doc::LayerContent;
use photocraft_doc::graph::{ColorRampSettings, ColorRampStop, MASK_OUTPUT_CHANNEL, NodeGraph, NodeOp, OUTPUT_CHANNEL_STRIDE};
use serde_json::{Value, json};

const BAR: f32 = 32.0;
/// A link ending at `MASK + n` goes into node n's mask socket.
const MASK: usize = OUTPUT_CHANNEL_STRIDE;
/// Explicit mask-output encoding. Plain image links remain compatible with older graphs.
const MASK_OUTPUT: usize = OUTPUT_CHANNEL_STRIDE * MASK_OUTPUT_CHANNEL;
const MASK_COLOUR: Color32 = Color32::from_gray(190);
const SIDE: f32 = 320.0;
const NODE: Vec2 = Vec2::new(170.0, 76.0);
/// Which folder of the add menu a node belongs in
fn category_of(key: &str) -> &'static str {
    let key = key.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| key.contains(w));
    if has(&["bright", "level", "curve", "exposure", "shadow", "clarity"]) {
        "Tone"
    } else if has(&["hue", "vibrance", "balance", "black", "photo", "mixer", "lookup", "selective", "gradient"]) {
        "Colour"
    } else {
        "Other"
    }
}

/// One labelled slider that reads and writes a node setting.
fn setting(ui: &mut Ui, params: &mut Value, key: &str, label: &str, default: f64, range: std::ops::RangeInclusive<f64>) {
    let mut value = params[key].as_f64().unwrap_or(default);

    ui.label(label);

    if ui.add(egui::Slider::new(&mut value, range)).changed() {
        params[key] = json!(value);
    }
}

fn clamp_ramp_position(position: f32) -> f32 {
    if position.is_finite() { position.clamp(0.0, 1.0) } else { 0.0 }
}

fn ramp_position_at_x(x: f32, left: f32, width: f32) -> f32 {
    if width <= 0.0 { 0.0 } else { clamp_ramp_position((x - left) / width) }
}

fn ramp_handle_x(position: f32, left: f32, width: f32) -> f32 {
    left + clamp_ramp_position(position) * width.max(0.0)
}

fn ramp_color(color: [f32; 4]) -> Color32 {
    let channel = |v: f32| {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        (v * 255.0).round() as u8
    };
    Color32::from_rgba_unmultiplied(channel(color[0]), channel(color[1]), channel(color[2]), channel(color[3]))
}

fn normalize_ramp_stops(ramp: &mut ColorRampSettings, selected: Option<usize>) -> Option<usize> {
    for stop in &mut ramp.stops {
        stop.position = clamp_ramp_position(stop.position);
        for channel in &mut stop.color {
            *channel = if channel.is_finite() { channel.clamp(0.0, 1.0) } else { 0.0 };
        }
    }
    sort_ramp_stops(ramp, selected)
}

/// Stable-sort stops by position and return the selected stop's new index.
/// The original index tags each stop, so equal positions preserve their order and selection.
fn sort_ramp_stops(ramp: &mut ColorRampSettings, selected: Option<usize>) -> Option<usize> {
    let selected = selected.filter(|&i| i < ramp.stops.len());
    let mut tagged: Vec<(usize, ColorRampStop)> = ramp.stops.drain(..).enumerate().collect();
    tagged.sort_by(|a, b| a.1.position.total_cmp(&b.1.position));
    let new_selected = selected.and_then(|old| tagged.iter().position(|(index, _)| *index == old));
    ramp.stops.extend(tagged.into_iter().map(|(_, stop)| stop));
    new_selected
}

fn add_ramp_stop(ramp: &mut ColorRampSettings, position: f32) -> Option<usize> {
    let position = clamp_ramp_position(position);
    let color = ramp.sample(position);
    let new_index = ramp.stops.len();
    ramp.stops.push(ColorRampStop { position, color });
    sort_ramp_stops(ramp, Some(new_index))
}

fn move_ramp_stop(ramp: &mut ColorRampSettings, selected: Option<usize>, position: f32) -> Option<usize> {
    let index = selected.filter(|&i| i < ramp.stops.len())?;
    ramp.stops[index].position = clamp_ramp_position(position);
    sort_ramp_stops(ramp, Some(index))
}

fn remove_selected_ramp_stop(ramp: &mut ColorRampSettings, selected: Option<usize>) -> Option<usize> {
    let index = selected.filter(|&i| i < ramp.stops.len())?;
    ramp.stops.remove(index);
    if ramp.stops.is_empty() { None } else { Some(index.min(ramp.stops.len() - 1)) }
}

fn nearest_ramp_stop(ramp: &ColorRampSettings, pointer_x: f32, left: f32, width: f32, selected: Option<usize>, radius: f32) -> Option<usize> {
    let selected_hit = selected.filter(|&i| i < ramp.stops.len()).filter(|&i| (ramp_handle_x(ramp.stops[i].position, left, width) - pointer_x).abs() <= radius);
    selected_hit.or_else(|| {
        ramp.stops
            .iter()
            .enumerate()
            .filter_map(|(i, stop)| {
                let distance = (ramp_handle_x(stop.position, left, width) - pointer_x).abs();
                (distance <= radius).then_some((i, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    })
}

fn texture_label(kind: &str) -> &'static str {
    match kind {
        "perlin" => "Perlin Noise",
        "noise3d" => "3D Noise",
        "voronoi" => "Voronoi Texture",
        "stripe" => "Stripe Pattern",
        "tv_static" => "TV Static",
        "checker" => "Checker Pattern",
        "grid" => "Grid Pattern",
        "rings" => "Concentric Rings",
        "bricks" => "Brick Pattern",
        _ => "Texture",
    }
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
            Err(e) => {
                ui.label(e);
                return;
            }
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
    let (mut channel, mut clipping): (usize, Option<LevelsClip>) = ui.data_mut(|d| d.get_temp(id.with("view"))).unwrap_or((0, None));
    let mut picker: Option<TonePicker> = None;
    let out = {
        let run = editors::editor(kind, setup);
        let mut cx = AdjustDialogCx::new(AdjustContext::properties(dynamic).gray(false), &mut picker, &mut channel, &mut clipping);
        ui.push_id(id, |ui| run(ui, &mut value, &mut cx)).inner
    };
    for event in out.edit {
        match event {
            EditEvent::Update { value: v, .. } => {
                *params = values::to_params(&v, &vcx, true);
                value = v;
            }
            EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } => {
                *params = values::to_params(&after, &vcx, true);
                value = after;
            }
            _ => {}
        }
    }
    ui.data_mut(|d| {
        d.insert_temp(id.with("view"), (channel, clipping));
        d.insert_temp(id, (params.clone(), value));
    });
}

// Groups, shortcuts and the radial menu are in node_groups.rs
#[path = "node_groups.rs"]
mod groups;
use groups::Group;

fn node_size(n: &Node) -> Vec2 {
    if n.kind == Kind::RgbSplit {
        return vec2(NODE.x, 112.0);
    }
    if n.kind != Kind::Note {
        return NODE;
    }
    let closed = n.params["closed"].as_bool().unwrap_or(false);
    vec2(number(&n.params, "w", 180.0), if closed { 30.0 } else { number(&n.params, "h", 90.0) })
}

fn number(style: &Value, key: &str, default: f32) -> f32 {
    style[key].as_f64().map_or(default, |v| v as f32)
}

fn rgb(style: &Value, key: &str, default: [u8; 3]) -> [u8; 3] {
    let channel = |i: usize| style[key][i].as_u64().map_or(default[i], |v| v as u8);
    [channel(0), channel(1), channel(2)]
}

/// Sticky note settings in the Node Properties panel.
fn note_settings(ui: &mut Ui, style: &mut Value) {
    if !style.is_object() {
        *style = json!({});
    }
    let mut size = number(style, "size", 14.0);
    if ui.add(egui::Slider::new(&mut size, 8.0..=48.0).text("Text size")).changed() {
        style["size"] = json!(size);
    }
    ui.horizontal(|ui| {
        for (value, label) in [("left", "Left"), ("centre", "Centre"), ("right", "Right")] {
            let current = style["align"].as_str().unwrap_or("left") == value;
            if ui.selectable_label(current, label).clicked() {
                style["align"] = json!(value);
            }
        }
    });
    for (key, label, default) in [("back", "Background", [24, 34, 68]), ("ink", "Text colour", [255, 255, 255])] {
        ui.horizontal(|ui| {
            let mut c = rgb(style, key, default);
            if ui.color_edit_button_srgb(&mut c).changed() {
                style[key] = json!(c);
            }
            ui.label(label);
        });
    }
    let mut closed = style["closed"].as_bool().unwrap_or(false);
    if ui.checkbox(&mut closed, "Collapsed").changed() {
        style["closed"] = json!(closed);
    }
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
        if i == 0 {
            out.extend(c.to_uppercase());
            continue;
        }
        if c.is_uppercase() {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

// Add a new visible node type here, then handle it in Graph::load, Graph::command,
// the Node Properties match, the socket rules, and the add-node menu below.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Layer,
    Output,
    Note,
    Adjust,
    Above,
    Effect,
    ToMask,
    BlackWhite,
    Gradient,
    Blur,
    Texture,
    TextureCoordinate,
    Mapping,
    ColorRamp,
    Invert,
    Transform,
    Channel,
    RgbSplit,
}

#[derive(Clone, PartialEq)]
struct Node {
    kind: Kind,
    name: String,
    pos: Pos2,
    key: String,
    params: Value,
    off: bool,
    group: Option<u64>,
}
type Snapshot = (Vec<Node>, Vec<(usize, usize)>, Vec<Group>);

fn node(kind: Kind, name: &str, pos: Pos2) -> Node {
    Node { kind, name: name.into(), pos, key: String::new(), params: Value::Null, off: false, group: None }
}

/// One graph per layer. Node 0 is the layer, node 1 is Output.
#[derive(Clone)]
struct Graph {
    nodes: Vec<Node>,
    groups: Vec<Group>,
    links: Vec<(usize, usize)>, // (from, to)
    pan: Vec2,
    zoom: f32,
    wire: Option<usize>,
    view: Option<usize>, // node shown on the canvas instead of Output
    wire_mask: bool,     // the wire being dragged came from a Mask output
    selected: Option<usize>,
    marked: Vec<usize>,
    box_start: Option<Pos2>,
    search: Option<(Pos2, Pos2)>, // (menu position on screen, new node position)
    query: String,
    add_at: Pos2,
    editing: Option<usize>,        // sticky note being typed in
    radial: Option<(usize, Pos2)>, // node and position of the right-click menu
    shake: (f32, u32, f64),        // last direction, turns, start time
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
        Self {
            nodes: vec![node(Kind::Layer, "", pos2(40.0, 50.0)), node(Kind::Output, "Output", pos2(360.0, 50.0))],
            groups: Vec::new(),
            links: vec![(0, 1)],
            pan: Vec2::ZERO,
            zoom: 1.0,
            wire: None,
            wire_mask: false,
            view: None,
            selected: None,
            marked: Vec::new(),
            box_start: None,
            search: None,
            query: String::new(),
            add_at: pos2(200.0, 120.0),
            editing: None,
            radial: None,
            shake: (0.0, 0, 0.0),
            shaken: false,
            undo: Vec::new(),
            redo: Vec::new(),
            saved: None,
            sent: None,
            sent_now: false,
            last_doc: None,
            known: Vec::new(),
        }
    }
}

impl Graph {
    fn snapshot(&self) -> Snapshot {
        (self.nodes.clone(), self.links.clone(), self.groups.clone())
    }

    fn restore(&mut self, (nodes, links, groups): Snapshot) {
        (self.nodes, self.links, self.groups) = (nodes, links, groups);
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
                    for extra in ["masterValues", "colorizeValues", "source"] {
                        map.remove(extra);
                    }
                }
                self.nodes[i] = node(Kind::Effect, &pretty(&key), pos2(40.0 + i as f32 * 190.0 - 190.0, 50.0));
                self.nodes[i].key = key;
                self.nodes[i].params = params;
            }

            if matches!(n.op, NodeOp::ToMask) {
                self.nodes[i] = node(Kind::ToMask, "To Mask", pos2(40.0 + i as f32 * 190.0 - 190.0, 140.0));
            }

            if matches!(n.op, NodeOp::BlackWhite) {
                self.nodes[i] = node(Kind::BlackWhite, "Black & White", pos2(40.0 + i as f32 * 190.0 - 190.0, 140.0));
            }

            if !n.note.is_empty() {
                self.nodes[i] = node(Kind::Note, &n.note, pos2(40.0 + i as f32 * 190.0 - 190.0, 140.0));
                self.nodes[i].params = serde_json::from_str(&n.style).unwrap_or(Value::Null);
            }

            if let NodeOp::Transform { x, y, angle, scale, width, height } = n.op {
                self.nodes[i] = node(Kind::Transform, "Transform", pos2(40.0 + i as f32 * 190.0 - 190.0, 50.0));
                self.nodes[i].params = json!({ "x": x, "y": y, "angle": angle, "scale": scale, "width": width, "height": height });
            }

            if matches!(n.op, NodeOp::RgbSplit) {
                self.nodes[i] = node(Kind::RgbSplit, "RGB Split", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
            }

            if let NodeOp::Channel { channel } = n.op {
                let name = ["Red", "Green", "Blue"][channel.min(2)];
                self.nodes[i] = node(Kind::Channel, name, pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                self.nodes[i].params = json!({ "channel": channel });
            }

            if let NodeOp::Gradient { x0, y0, x1, y1, radial } = n.op {
                self.nodes[i] = node(Kind::Gradient, "Gradient", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                self.nodes[i].params = json!({ "x0": x0, "y0": y0, "x1": x1, "y1": y1, "radial": radial });
            }

            if let NodeOp::Blur { radius, ref mode, quality } = n.op {
                self.nodes[i] = node(Kind::Blur, "Blur", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                self.nodes[i].params = json!({ "radius": radius, "mode": mode, "quality": quality });
            }

            if let NodeOp::Texture { ref kind, scale, seed, z, ref settings } = n.op {
                self.nodes[i] = node(Kind::Texture, texture_label(kind), pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                let mut params = serde_json::to_value(settings).unwrap_or_else(|_| json!({}));
                params["kind"] = json!(kind);
                params["scale"] = json!(scale);
                params["seed"] = json!(seed);
                params["z"] = json!(z);
                if kind == "rings" && params.get("ring_thickness").and_then(Value::as_f64).is_none() {
                    // Older saved graphs only stored `gap`; give the ring its old visible
                    // width explicitly so later Gap edits no longer change its thickness.
                    let gap = params["gap"].as_f64().unwrap_or(0.08);
                    params["ring_thickness"] = json!((1.0 - gap.max(0.0)).clamp(0.0, 1.0));
                }
                self.nodes[i].params = params;
            }

            if let NodeOp::TextureCoordinate { ref coordinate, x, y, rotation, scale_x, scale_y } = n.op {
                self.nodes[i] = node(Kind::TextureCoordinate, "Texture Coordinate", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                self.nodes[i].params = json!({
                    "coordinate": coordinate,
                    "x": x, "y": y, "rotation": rotation,
                    "scale_x": scale_x, "scale_y": scale_y
                });
            }

            if let NodeOp::Mapping { x, y, rotation, scale_x, scale_y, aspect_ratio } = n.op {
                self.nodes[i] = node(Kind::Mapping, "Mapping", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                self.nodes[i].params = json!({
                    "x": x, "y": y, "rotation": rotation,
                    "scale_x": scale_x, "scale_y": scale_y, "aspect_ratio": aspect_ratio
                });
            }

            if let NodeOp::ColorRamp { ref settings } = n.op {
                self.nodes[i] = node(Kind::ColorRamp, "Color Ramp", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
                self.nodes[i].params = serde_json::to_value(settings).unwrap_or_else(|_| json!({}));
            }

            if matches!(n.op, NodeOp::Invert) {
                self.nodes[i] = node(Kind::Invert, "Invert", pos2(40.0 + i as f32 * 190.0 - 190.0, 150.0));
            }

            // Apply shared node metadata after choosing the visible node type. Doing this
            // earlier would lose `off` and group state when `node()` replaces the node.
            self.nodes[i].off = n.off;
            self.nodes[i].group = self.read_group(&n.group);

            if let Some(from) = n.input {
                self.links.push((from, i));
            }
            if let Some(from) = n.mask {
                self.links.push((from, MASK + i));
            }
        }
        if let Some(from) = doc.output {
            self.links.push((from, 1));
        }
        if let Some(from) = doc.output_mask {
            self.links.push((from, MASK + 1));
        }
        self.nodes[1].pos.x = 40.0 + self.nodes.len() as f32 * 190.0;
        self.sent = Some(self.command().to_string());
    }

    /// What the layer is told: every node, plus what Output is wired to.
    fn command(&self) -> Value {
        let from = |to: usize| self.links.iter().find(|&&(_, b)| b == to).map(|&(a, _)| a);
        if !self.nodes.iter().any(|n| {
            matches!(
                n.kind,
                Kind::Effect
                    | Kind::ToMask
                    | Kind::BlackWhite
                    | Kind::Note
                    | Kind::Gradient
                    | Kind::Blur
                    | Kind::Texture
                    | Kind::TextureCoordinate
                    | Kind::Mapping
                    | Kind::ColorRamp
                    | Kind::Invert
                    | Kind::Transform
                    | Kind::Channel
                    | Kind::RgbSplit
            ) || n.group.is_some()
        }) && self.view.is_none()
            && from(1) == Some(0)
            && from(MASK + 1).is_none()
        {
            return json!({ "nodes": [] }); // a plain layer needs no graph
        }
        let nodes: Vec<Value> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| match n.kind {
                Kind::Effect => json!({ "op": "adjust", "kind": n.key, "params": n.params, "input": from(i), "mask": from(MASK + i), "off": n.off }),
                Kind::ToMask => json!({ "op": "toMask", "input": from(i), "off": n.off }),
                Kind::BlackWhite => json!({ "op": "blackWhite", "input": from(i), "off": n.off }),
                Kind::Transform => {
                    let mut entry = n.params.clone();
                    entry["op"] = json!("transform");
                    entry["input"] = json!(from(i));
                    entry["off"] = json!(n.off);
                    entry
                }
                Kind::Channel => json!({ "op": "channel", "channel": n.params["channel"], "input": from(i), "off": n.off }),
                Kind::RgbSplit => json!({ "op": "rgbSplit", "input": from(i), "off": n.off }),
                Kind::Gradient => {
                    let mut entry = n.params.clone();
                    entry["op"] = json!("gradient");
                    entry["off"] = json!(n.off);
                    entry
                }
                Kind::Blur => json!({
                    "op": "blur",
                    "radius": n.params["radius"],
                    "mode": n.params["mode"],
                    "quality": n.params["quality"],
                    "input": from(i),
                    "mask": from(MASK + i),
                    "off": n.off,
                }),
                Kind::Texture => {
                    // Send every setting the node has, plus its coordinate wire (if connected).
                    let mut entry = n.params.clone();
                    entry["op"] = json!("texture");
                    entry["input"] = json!(from(i));
                    entry["off"] = json!(n.off);
                    entry
                }
                Kind::TextureCoordinate => json!({
                    "op": "textureCoordinate",
                    "coordinate": n.params["coordinate"].as_str().unwrap_or("uv"),
                    "x": n.params["x"].as_f64().unwrap_or(0.0),
                    "y": n.params["y"].as_f64().unwrap_or(0.0),
                    "rotation": n.params["rotation"].as_f64().unwrap_or(0.0),
                    "scale_x": n.params["scale_x"].as_f64().unwrap_or(1.0),
                    "scale_y": n.params["scale_y"].as_f64().unwrap_or(1.0),
                    "off": n.off,
                }),
                Kind::Mapping => json!({
                    "op": "mapping",
                    "x": n.params["x"],
                    "y": n.params["y"],
                    "rotation": n.params["rotation"],
                    "scale_x": n.params["scale_x"],
                    "scale_y": n.params["scale_y"],
                    "aspect_ratio": n.params["aspect_ratio"],
                    "input": from(i),
                    "off": n.off,
                }),
                Kind::ColorRamp => json!({
                    "op": "colorRamp",
                    "settings": n.params,
                    "input": from(i),
                    "mask": from(MASK + i),
                    "off": n.off,
                }),
                Kind::Invert => json!({
                    "op": "invert",
                    "input": from(i),
                    "mask": from(MASK + i),
                    "off": n.off,
                }),
                Kind::Note => json!({ "op": "source", "note": n.name, "style": n.params.to_string() }),
                _ => json!({ "op": "source" }),
            })
            .collect();
        let mut nodes = nodes;
        for (entry, n) in nodes.iter_mut().zip(&self.nodes) {
            if n.group.is_some() {
                entry["group"] = json!(self.group_text(n.group));
            }
        }
        json!({
            "nodes": nodes,
            "output": self.view.or(from(1)),
            "output_mask": from(MASK + 1),
        })
    }

    fn loops(&self, from: usize, to: usize) -> bool {
        let from_node = from % MASK;
        let to_node = to % MASK;
        from_node == to_node || self.links.iter().any(|&(upstream, target)| target % MASK == from_node && self.loops(upstream, to_node))
    }

    fn connect(&mut self, from: usize, to: usize) {
        // `from` may contain an RGB or explicit Mask output selector. A mask
        // socket accepts image outputs through luminance conversion, while an
        // image socket must never receive a mask-only output.
        let source_channel = from / MASK;
        let target_mask = to >= MASK;
        let source_is_coordinate = self.nodes.get(from % MASK).is_some_and(|n| {
            matches!(n.kind, Kind::TextureCoordinate | Kind::Mapping)
        });
        let target_accepts = match self.nodes.get(to % MASK).map(|n| n.kind) {
            Some(Kind::TextureCoordinate) => false,
            Some(Kind::Texture | Kind::Mapping) => source_channel == 0 && source_is_coordinate,
            _ => true,
        };
        let valid = target_accepts && (target_mask || source_channel != 4);
        if valid && !self.loops(from, to) {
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

    /// Inserts a node with a regular Image input and output into an existing Image wire.
    /// The upstream output selector (for example an RGB Split channel) is preserved.
    fn insert_image_node(&mut self, i: usize, a: usize, b: usize) -> bool {
        let Some((from, to)) = self.links.iter().copied().find(|&(from, to)| from == a && to == b) else { return false };
        if to >= MASK || from / MASK == MASK_OUTPUT_CHANNEL || i >= self.nodes.len() {
            return false;
        }
        let mut candidate = self.clone();
        candidate.insert(i, from, to);
        if !candidate.links.iter().any(|&link| link == (from, i)) || !candidate.links.iter().any(|&link| link == (i, to)) {
            return false;
        }
        self.links = candidate.links;
        true
    }

    /// Takes node `i` out of the chain and joins its neighbours.
    fn pull_out(&mut self, i: usize) {
        let from = self.links.iter().find(|l| l.1 == i).map(|l| l.0);
        if self.nodes[i].kind == Kind::ToMask {
            self.links.retain(|&(from, to)| from % MASK != i && to % MASK != i);
            return;
        }
        // Source indices may carry an RGB output selector in their high digits.
        let outputs: Vec<usize> = self.links.iter().filter(|link| link.0 % MASK == i).map(|link| link.1).collect();
        self.links.retain(|&(from, to)| from % MASK != i && to % MASK != i);
        if let Some(from) = from {
            for to in outputs {
                self.connect(from, to);
            }
        }
    }

    fn add(&mut self, kind: Kind, name: &str, pos: Pos2) {
        self.nodes.push(node(kind, name, pos));
        self.selected = Some(self.nodes.len() - 1);
    }

    fn delete(&mut self, i: usize) {
        if matches!(self.nodes[i].kind, Kind::Adjust | Kind::Above) {
            return;
        } // part of the layer stack
        self.view = None;
        self.pull_out(i); // join the neighbours first
        self.nodes.remove(i);
        self.links.retain(|&(from, to)| from % MASK != i && to % MASK != i);
        for (from, to) in &mut self.links {
            let source_channel = *from / MASK;
            let source_index = *from % MASK;
            if source_index > i {
                *from = source_channel * MASK + source_index - 1;
            }
            if *to % MASK > i {
                *to -= 1;
            }
        }
        (self.selected, self.editing) = (None, None);
        self.marked.clear();
    }
}

/// Called with the raw input, so keys used by the node editor never reach PhotoCraft.
pub(crate) fn filter_input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    groups::filter_input(ctx, raw);
}

/// Renders the node property controls. The same renderer is used by the docked panel and
/// by the node editor's legacy layout, so edits always have one implementation.
fn properties_body(
    app: &mut PhotocraftApp,
    ui: &mut Ui,
    graph_id: egui::Id,
    g: &mut Graph,
    locked: bool,
    adjust: &Option<(photocraft_doc::LayerId, String, Vec<(String, Value)>)>,
    below: &[String],
    above_names: &[String],
    clipped: bool,
) -> (bool, Option<bool>) {
    let mut delete = false;
    let mut set_clip = None;
    ui.strong("Node Properties");
    ui.add_space(6.0);
    let Some(i) = g.selected.filter(|&i| i < g.nodes.len()) else {
        ui.centered_and_justified(|ui| {
            ui.label("No node selected");
        });
        return (false, None);
    };

    // Group settings
    if !locked {
        g.group_settings(ui, i);
    }

    let n = &mut g.nodes[i];
    // Add the editable controls for a new node type in this match.
    // Keep parameter keys identical to the JSON written by Graph::command().
    if !matches!(n.kind, Kind::Effect | Kind::Layer | Kind::Above | Kind::Output | Kind::Note | Kind::Adjust) {
        let mut enabled = !n.off;
        Switch::new(Bind::bound(&mut enabled)).label("Enabled").id_salt(graph_id.with(("enabled", i))).show(ui);
        n.off = !enabled;
    }
    ui.add_enabled_ui(!locked, |ui| match n.kind {
        Kind::Layer => {
            ui.label(format!("Source: {}", n.name));
            if adjust.is_some() {
                if clipped {
                    if let Some(name) = below.last() {
                        ui.small(name);
                    }
                } else {
                    for name in below {
                        ui.small(name);
                    }
                }
            }
        }
        Kind::Above => {
            ui.label("For reference only");
            for name in above_names {
                ui.small(name);
            }
        }
        Kind::Effect => {
            ui.heading(&n.name);
            let mut on = !n.off;
            Switch::new(Bind::bound(&mut on)).label("Enabled").id_salt(graph_id.with(("enabled", i))).show(ui);
            n.off = !on;
            ui.separator();
            ui.spacing_mut().slider_width = SIDE - 110.0;
            node_editor(app, ui, graph_id.with(("editor", i)), &n.key, &mut n.params);
            ui.separator();
            delete = ui.button("Delete node").clicked();
        }
        Kind::Transform => {
            ui.heading("Transform");
            ui.label("Move, rotate and scale the incoming image.");

            // Keep a slider for broad adjustments and a DragValue for precise entry.
            // When adding another transform property, add its key and range here.
            for (key, label, range, speed) in [
                ("x", "Move X", -5000.0..=5000.0, 1.0),
                ("y", "Move Y", -5000.0..=5000.0, 1.0),
                ("angle", "Rotate", -360.0..=360.0, 0.5),
                ("scale", "Scale", 0.01..=10.0, 0.01),
            ] {
                let mut value = n.params[key].as_f64().unwrap_or(if key == "scale" { 1.0 } else { 0.0 }) as f32;
                ui.label(label);
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut value, range).show_value(false));
                    ui.add(egui::DragValue::new(&mut value).speed(speed));
                });
                n.params[key] = json!(value);
            }
            delete = ui.button("Delete node").clicked();
        }
        Kind::Channel => {
            ui.label("One colour channel as black and white");
            delete = ui.button("Delete node").clicked();
        }
        Kind::RgbSplit => {
            ui.heading("RGB Split");
            ui.label("Separate Red, Green and Blue channel outputs.");
            ui.small("Connect any channel output to an Image or Mask input.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::Gradient => {
            ui.heading("Gradient");

            let mut radial = n.params["radial"].as_bool().unwrap_or(false);
            egui::ComboBox::from_id_salt(graph_id.with(("gradient_mode", i))).width(150.0).selected_text(if radial { "Radial" } else { "Linear" }).show_ui(
                ui,
                |ui| {
                    ui.selectable_value(&mut radial, false, "Linear");
                    ui.selectable_value(&mut radial, true, "Radial");
                },
            );
            n.params["radial"] = json!(radial);

            // Points are in document pixels
            for (key, label) in [("x0", "Start X"), ("y0", "Start Y"), ("x1", "End X"), ("y1", "End Y")] {
                let mut value = n.params[key].as_f64().unwrap_or(0.0);
                ui.horizontal(|ui| {
                    ui.label(label);
                    if ui.add(egui::DragValue::new(&mut value).speed(2.0)).changed() {
                        n.params[key] = json!(value);
                    }
                });
            }

            if ui.button("Swap black and white").clicked() && !radial {
                for (a, b) in [("x0", "x1"), ("y0", "y1")] {
                    let first = n.params[a].clone();
                    n.params[a] = n.params[b].clone();
                    n.params[b] = first;
                }
            }

            delete = ui.button("Delete node").clicked();
        }
        Kind::Blur => {
            ui.heading("Blur");
            let mut mode = n.params["mode"].as_str().unwrap_or("gaussian").to_string();
            egui::ComboBox::from_id_salt(graph_id.with(("blur_mode", i)))
                .selected_text(match mode.as_str() {
                    "fast" => "Fast Blur",
                    "box" => "Box Blur",
                    _ => "Gaussian Blur",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut mode, "fast".into(), "Fast Blur");
                    ui.selectable_value(&mut mode, "gaussian".into(), "Gaussian Blur");
                    ui.selectable_value(&mut mode, "box".into(), "Box Blur");
                });
            n.params["mode"] = json!(mode);
            let mut radius = n.params["radius"].as_f64().unwrap_or(8.0);
            if ui.add(egui::Slider::new(&mut radius, 0.0..=100.0).text("Radius")).changed() {
                n.params["radius"] = json!(radius);
            }
            if mode == "fast" {
                let mut quality = n.params["quality"].as_u64().unwrap_or(2) as u32;
                if ui.add(egui::Slider::new(&mut quality, 1..=3).text("Quality")).changed() {
                    n.params["quality"] = json!(quality);
                }
            }
            ui.small("Gaussian is weighted; Box averages; Fast uses repeated box passes.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::Texture => {
            let kind = n.params["kind"].as_str().unwrap_or("perlin").to_string();
            ui.heading(texture_label(&kind));

            let params = &mut n.params;

            ui.strong("Transform");
            setting(ui, params, "x", "Position X", 0.0, -2000.0..=2000.0);
            setting(ui, params, "y", "Position Y", 0.0, -2000.0..=2000.0);
            setting(ui, params, "rotation", "Rotation", 0.0, -180.0..=180.0);
            setting(ui, params, "scale", "Scale", 32.0, 2.0..=512.0);
            setting(ui, params, "stretch", "Stretch X", 1.0, 0.1..=10.0);

            ui.separator();
            ui.strong("Pattern");
            let mut seed = params["seed"].as_u64().unwrap_or(1) as u32;
            if ui.add(egui::DragValue::new(&mut seed).prefix("Seed ")).changed() {
                params["seed"] = json!(seed);
            }
            setting(ui, params, "distortion", "Distortion", 0.0, 0.0..=4.0);
            setting(ui, params, "contrast", "Contrast", 1.0, 0.0..=4.0);

            // Controls that only some textures use
            match kind.as_str() {
                "perlin" => {
                    setting(ui, params, "detail", "Detail", 4.0, 1.0..=8.0);
                    setting(ui, params, "roughness", "Roughness", 0.5, 0.0..=1.0);
                    setting(ui, params, "z", "Z slice", 0.0, -100.0..=100.0);
                }
                "noise3d" => setting(ui, params, "z", "Z slice", 0.0, -100.0..=100.0),
                "stripe" => {
                    setting(ui, params, "stripe_width", "Stripe thickness", 0.08, 0.01..=2.0);
                    setting(ui, params, "gap", "Gap", 0.08, 0.0..=2.0);
                },
                "grid" => setting(ui, params, "gap", "Line thickness", 0.08, 0.0..=0.5),
                "rings" => {
                    setting(ui, params, "ring_thickness", "Ring thickness", 0.92, 0.01..=2.0);
                    setting(ui, params, "gap", "Gap", 0.08, 0.0..=0.95);
                }
                "bricks" => {
                    setting(ui, params, "brick_width", "Brick width", 1.0, 0.25..=6.0);
                    setting(ui, params, "gap", "Mortar thickness", 0.08, 0.0..=0.4);
                    setting(ui, params, "row_offset", "Row offset", 0.5, 0.0..=1.0);
                    setting(ui, params, "variation", "Shade variation", 0.0, 0.0..=1.0);
                }
                "voronoi" => {
                    setting(ui, params, "randomness", "Randomness", 1.0, 0.0..=1.0);
                    let mut edges = params["edges"].as_bool().unwrap_or(false);
                    if ui.checkbox(&mut edges, "Show cell edges").changed() {
                        params["edges"] = json!(edges);
                    }
                }
                _ => {}
            }

            ui.separator();
            ui.small("Connect Texture Coordinate or Mapping to drive the pattern coordinates.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::TextureCoordinate => {
            ui.heading("Texture Coordinate");
            n.params["coordinate"] = json!("uv");
            ui.label("UV");
            let params = &mut n.params;
            ui.label("Transform");
            setting(ui, params, "x", "Offset X", 0.0, -2.0..=2.0);
            setting(ui, params, "y", "Offset Y", 0.0, -2.0..=2.0);
            setting(ui, params, "rotation", "Rotation", 0.0, -180.0..=180.0);
            setting(ui, params, "scale_x", "Scale X", 1.0, 0.01..=10.0);
            setting(ui, params, "scale_y", "Scale Y", 1.0, 0.01..=10.0);
            ui.small("Normalized 0–1 coordinates across the document canvas, transformed around its centre. The default transform is identity.");
            ui.small("Tiled renders use absolute document pixels, so values stay consistent across tile boundaries.");
            ui.small("Output packs U in Red and V in Green.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::Mapping => {
            ui.heading("Mapping");
            let params = &mut n.params;
            ui.small("Transforms the incoming UV coordinates around the canvas center.");
            setting(ui, params, "x", "Offset X", 0.0, -2.0..=2.0);
            setting(ui, params, "y", "Offset Y", 0.0, -2.0..=2.0);
            setting(ui, params, "rotation", "Rotation", 0.0, -180.0..=180.0);
            setting(ui, params, "scale_x", "Scale X", 1.0, 0.01..=10.0);
            setting(ui, params, "scale_y", "Scale Y", 1.0, 0.01..=10.0);
            setting(ui, params, "aspect_ratio", "Aspect ratio (X)", 1.0, 0.01..=10.0);
            delete = ui.button("Delete node").clicked();
        }
        Kind::ColorRamp => {
            ui.heading("Color Ramp");
            let mut ramp: ColorRampSettings = serde_json::from_value(n.params.clone()).unwrap_or_default();
            let selected_id = graph_id.with(("ramp_selected", i));
            let mut selected = ui.data_mut(|data| data.get_temp::<usize>(selected_id));
            selected = normalize_ramp_stops(&mut ramp, selected);
            let mut changed = false;

            let mut mode = ramp.interpolation.clone();
            egui::ComboBox::from_id_salt(graph_id.with(("ramp_mode", i)))
                .selected_text(match mode.as_str() { "constant" => "Constant", "smooth" => "Smooth", _ => "Linear" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut mode, "linear".into(), "Linear");
                    ui.selectable_value(&mut mode, "constant".into(), "Constant");
                    ui.selectable_value(&mut mode, "smooth".into(), "Smooth");
                });
            if ramp.interpolation != mode {
                ramp.interpolation = mode;
                changed = true;
            }
            changed |= ui.checkbox(&mut ramp.reverse, "Reverse ramp").changed();

            let bar_height = 28.0;
            let handle_height = 18.0;
            let (area, response) = ui.allocate_exact_size(vec2(ui.available_width().max(120.0), bar_height + handle_height), Sense::click_and_drag());
            let bar = Rect::from_min_max(area.min, pos2(area.right(), area.top() + bar_height));
            let handle_radius = 8.0;
            let handle_top = bar.bottom() - 2.0;

            // One widget owns press/drag on the bar and handles, so clicks there never reach the
            // node canvas behind this properties panel. Handle hit-testing runs before bar clicks.
            let press = ui.input(|input| (input.pointer.primary_pressed(), input.pointer.interact_pos()));
            if response.hovered() {
                if let (true, Some(pos)) = press {
                    let handle_hit = if pos.y >= handle_top && pos.y <= area.bottom() {
                        nearest_ramp_stop(&ramp, pos.x, bar.left(), bar.width(), selected, handle_radius)
                    } else {
                        None
                    };
                    if let Some(hit) = handle_hit {
                        selected = Some(hit);
                    } else if bar.contains(pos) {
                        selected = add_ramp_stop(&mut ramp, ramp_position_at_x(pos.x, bar.left(), bar.width()));
                        changed = true;
                    }
                }
            }
            if response.dragged_by(egui::PointerButton::Primary) {
                if let Some(pos) = response.interact_pointer_pos() {
                    let moved = move_ramp_stop(&mut ramp, selected, ramp_position_at_x(pos.x, bar.left(), bar.width()));
                    changed |= moved.is_some();
                    selected = moved;
                }
            }

            let painter = ui.painter_at(area);
            let bands = (bar.width().ceil() as usize).clamp(48, 256);
            for band in 0..bands {
                let t = (band as f32 + 0.5) / bands as f32;
                let colour = ramp_color(ramp.sample(t));
                let x0 = bar.left() + bar.width() * band as f32 / bands as f32;
                let x1 = bar.left() + bar.width() * (band + 1) as f32 / bands as f32;
                painter.rect_filled(Rect::from_min_max(pos2(x0, bar.top()), pos2(x1, bar.bottom())), 0.0, colour);
            }
            let border = ui.visuals().widgets.noninteractive.bg_stroke.color;
            painter.rect_stroke(bar, 2.0, Stroke::new(1.0, border), StrokeKind::Inside);
            let accent = ui.visuals().selection.stroke.color;
            let handle_outline = ui.visuals().widgets.inactive.fg_stroke.color;
            for (index, stop) in ramp.stops.iter().enumerate() {
                let x = ramp_handle_x(stop.position, bar.left(), bar.width());
                let is_selected = selected == Some(index);
                let half = if is_selected { 7.0 } else { 5.5 };
                let top = bar.bottom() + 1.0;
                let points = vec![pos2(x, top), pos2(x - half, top + 10.0), pos2(x + half, top + 10.0)];
                let fill = ramp_color([stop.color[0], stop.color[1], stop.color[2], 1.0]);
                let stroke = Stroke::new(if is_selected { 2.0 } else { 1.0 }, if is_selected { accent } else { handle_outline });
                painter.add(egui::Shape::convex_polygon(points, fill, stroke));
            }

            let mut delete_stop = false;
            let mut numeric_position = None;
            if let Some(index) = selected.filter(|&j| j < ramp.stops.len()) {
                ui.horizontal(|ui| {
                    let stop = &mut ramp.stops[index];
                    ui.label("Color");
                    let mut rgba = [
                        (stop.color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (stop.color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (stop.color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (stop.color[3].clamp(0.0, 1.0) * 255.0).round() as u8,
                    ];
                    if ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed() {
                        stop.color = rgba.map(|v| v as f32 / 255.0);
                        changed = true;
                    }
                    ui.label("Position");
                    if ui.add(egui::DragValue::new(&mut stop.position).speed(0.005).fixed_decimals(3).range(0.0..=1.0)).changed() {
                        numeric_position = Some(stop.position);
                    }
                    delete_stop = ui.button("Delete stop").clicked();
                });
            } else {
                ui.label("Click the gradient bar to add a colour stop.");
            }
            if let Some(position) = numeric_position {
                selected = move_ramp_stop(&mut ramp, selected, position);
                changed = true;
            }
            if delete_stop {
                selected = remove_selected_ramp_stop(&mut ramp, selected);
                changed = true;
            }

            ui.horizontal(|ui| {
                if ui.button("Add stop").clicked() {
                    let mut positions: Vec<f32> = ramp.stops.iter().map(|stop| clamp_ramp_position(stop.position)).collect();
                    positions.sort_by(f32::total_cmp);
                    let mut edges = vec![0.0];
                    edges.extend(positions.into_iter().filter(|position| *position > 0.0 && *position < 1.0));
                    edges.push(1.0);
                    let (mut best_start, mut best_end, mut best_gap) = (0.0_f32, 1.0_f32, 0.0_f32);
                    for pair in edges.windows(2) {
                        if pair[1] - pair[0] > best_gap {
                            best_start = pair[0];
                            best_end = pair[1];
                            best_gap = pair[1] - pair[0];
                        }
                    }
                    selected = add_ramp_stop(&mut ramp, (best_start + best_end) * 0.5);
                    changed = true;
                }
                if ui.button("Reset").clicked() {
                    ramp = ColorRampSettings::default();
                    selected = Some(0);
                    changed = true;
                }
            });
            ui.small("Click an empty part of the bar to add a stop; drag a triangle below it to move that stop.");
            ui.small("Input luminance runs from 0 at the left to 1 at the right.");

            if let Some(index) = selected.filter(|&j| j < ramp.stops.len()) {
                ui.data_mut(|data| data.insert_temp(selected_id, index));
            } else {
                ui.data_mut(|data| data.remove_temp::<usize>(selected_id));
            }
            if changed {
                ui.ctx().request_repaint();
            }
            n.params = serde_json::to_value(&ramp).unwrap_or_else(|_| n.params.clone());
            delete = ui.button("Delete node").clicked();
        }
        Kind::Invert => {
            ui.heading("Invert");
            ui.label("Inverts color of input image");
            ui.small("Connect any channel output to an Image or Mask input.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::ToMask => {
            ui.heading("To Mask");
            ui.label("Converts the input image to a grayscale mask signal.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::BlackWhite => {
            ui.heading("Black & White");
            ui.label("Converts the input to grayscale and keeps it as an image.");
            delete = ui.button("Delete node").clicked();
        }
        Kind::Output => {
            ui.heading("Output");
            ui.label("Final image result with an optional Layer Mask input.");
        }
        Kind::Adjust => {
            if adjust.is_none() {
                return;
            }
            ui.label("Affects");
            for (value, text) in [(true, "Only the layer below"), (false, "All layers below")] {
                if ui.radio(clipped == value, text).clicked() && clipped != value {
                    set_clip = Some(value);
                }
            }
            ui.separator();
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
        }
        Kind::Note => {
            ui.text_edit_multiline(&mut n.name);
            note_settings(ui, &mut n.params);
            delete = ui.button("Delete note").clicked();
        }
    });
    (delete, set_clip)
}

/// Draws Node Properties in the application's dock, using the graph state shared
/// with the canvas node editor.
pub(crate) fn docked_properties(app: &mut PhotocraftApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else {
        ui.centered_and_justified(|ui| ui.label("No node selected"));
        return;
    };
    let graph_id = egui::Id::new(("vexel_graph", format!("{:?}", st.active_layer)));
    let layer = st.active_layer.and_then(|id| st.doc.layer(id));
    let Some(layer) = layer else {
        ui.centered_and_justified(|ui| ui.label("No node selected"));
        return;
    };
    let layer_id = layer.id;
    let locked = st.active_layer.is_some_and(|id| {
        let locks = st.doc.effective_locks(id);
        locks.all || locks.pixels
    });
    let adjust = st.active_layer.and_then(|id| st.doc.layer(id)).and_then(|l| {
        let LayerContent::Adjustment(adj) = &l.content else { return None };
        let debug = format!("{adj:?}");
        let title = pretty(debug.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("Adjustment"));
        let params = photocraft_engine::adjust_params::to_params(adj);
        let rows: Vec<(String, Value)> = params.as_object().map(|m| m.clone().into_iter().collect()).unwrap_or_default();
        Some((l.id, title, rows))
    });
    let below: Vec<String> = st.doc.walk().into_iter().take_while(|(_, _, l)| Some(l.id) != st.active_layer).map(|(_, _, l)| l.name.clone()).collect();
    let above_names: Vec<String> =
        st.doc.walk().into_iter().skip_while(|(_, _, l)| Some(l.id) != st.active_layer).skip(1).map(|(_, _, l)| l.name.clone()).collect();
    let clipped = st.active_layer.and_then(|id| st.doc.layer(id)).is_some_and(|l| l.clipped);
    let doc_graph = layer.nodes.clone();
    let mut g: Graph = ui.data_mut(|d| d.get_temp(graph_id)).unwrap_or_default();
    if g.last_doc.is_none() {
        g.load(&doc_graph);
        g.last_doc = Some(doc_graph);
    }
    let selected_id = graph_id.with("selected");
    if let Some(selected) = ui.data_mut(|d| d.get_temp::<Option<usize>>(selected_id)) {
        g.selected = selected.filter(|&i| i < g.nodes.len());
    }
    let (delete, set_clip) = egui::ScrollArea::vertical()
        .id_salt(graph_id.with("properties_scroll"))
        .auto_shrink([false, false])
        .show(ui, |ui| properties_body(app, ui, graph_id, &mut g, locked, &adjust, &below, &above_names, clipped))
        .inner;
    if delete {
        if let Some(i) = g.selected {
            g.delete(i);
        }
        ui.data_mut(|d| d.insert_temp(selected_id, g.selected));
    }
    if let Some(i) = g.selected {
        if i >= g.nodes.len() {
            g.selected = None;
            ui.data_mut(|d| d.insert_temp(selected_id, None::<usize>));
        }
    }
    if !locked && g.selected.is_some_and(|i| i < g.nodes.len()) {
        // The delete button is rendered by properties_body; the graph's own delete
        // method clears selection and repairs all links.
        // (The action is consumed below through the returned flag.)
    }
    if let Some(limit) = set_clip {
        let command = if limit { "layer.createClippingMask" } else { "layer.releaseClippingMask" };
        if let Err(e) = app.run(command, json!({ "layer": layer_id.0 })) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }
    ui.data_mut(|d| d.insert_temp(graph_id, g));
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
    let _below: Vec<String> = st.doc.walk().into_iter().take_while(|(_, _, l)| Some(l.id) != st.active_layer).map(|(_, _, l)| l.name.clone()).collect();
    let above_names: Vec<String> =
        st.doc.walk().into_iter().skip_while(|(_, _, l)| Some(l.id) != st.active_layer).skip(1).map(|(_, _, l)| l.name.clone()).collect();
    // A clipped adjustment only changes the layer directly below it
    let clipped = st.active_layer.and_then(|id| st.doc.layer(id)).is_some_and(|l| l.clipped);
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
            if g.known.len() > 100 {
                g.known.remove(0);
            }
        } else if let Some(old) = g.known.iter().rev().find(|k| k.0 == doc_graph).map(|k| k.1.clone()) {
            g.restore(old);
            g.sent = Some(g.command().to_string());
            ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), None::<usize>));
        }
        g.last_doc = Some(doc_graph);
    }
    // Ctrl+Z / Ctrl+Y pressed over the node panel
    let key_id = egui::Id::new("vexel_undo");
    if let Some(undo) = ui.data_mut(|d| d.remove_temp::<bool>(key_id)) {
        let step = if undo { g.undo.pop() } else { g.redo.pop() };
        if let Some(step) = step {
            let now = g.snapshot();
            if undo {
                g.redo.push(now)
            } else {
                g.undo.push(now)
            }
            g.restore(step);
            ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), None::<usize>));
        }
    }
    if ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::new("vexel_delete"))).is_some() && !locked {
        let mut doomed = g.marked.clone();
        doomed.extend(g.selected);
        doomed.sort_unstable_by(|a, b| b.cmp(a));
        doomed.dedup();
        for i in doomed {
            if i > 1 && i < g.nodes.len() {
                g.delete(i);
            }
        }
        ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), g.selected));
    }
    // Ctrl+G, Ctrl+A, Ctrl+D / Esc pressed over the node editor
    match ui.data_mut(|d| d.remove_temp::<String>(egui::Id::new("vexel_action"))).as_deref() {
        Some("group") if !locked => g.make_group(),
        Some("all") => g.marked = (0..g.nodes.len()).collect(),
        Some("none") => {
            // Ctrl+D or Escape: clear the selection and close menus
            (g.selected, g.marked) = (None, Vec::new());
            (g.radial, g.search) = (None, None);
        }
        _ => {}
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
    let over = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| panel.contains(p));
    ui.data_mut(|d| d.insert_temp(egui::Id::new("vexel_over"), over));
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(panel, 0.0, t.canvas);

    // Top bar
    let bar = Rect::from_min_size(panel.min, vec2(panel.width(), BAR));
    ui.painter().rect_filled(bar, 0.0, t.chrome_dark);

    groups::stable(ui, panel_id.with("bar"), bar.shrink(5.0), |ui| {
        ui.horizontal(|ui| {
            // Hide/Show Panel
            if ui.button(if open { "Hide" } else { "Show" }).clicked() {
                open = !open;
            }

            // Text
            ui.strong("Node Graph");
            ui.separator();
            ui.label(&layer);

            // If layer is locked
            if locked {
                ui.colored_label(Color32::YELLOW, "Locked");
            }

            // Right side buttons (right to left)
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Add note
                if ui.add_enabled(open && !locked, egui::Button::new("+ Add note")).clicked() {
                    println!("Add note Clicked");
                    let at = pos2(120.0, 140.0) - g.pan / g.zoom;
                    g.add(Kind::Note, "Note", at);
                }

                // Reset the graph's pan and zoom without changing node positions.
                if ui.button("Reset view").clicked() {
                    (g.pan, g.zoom) = (Vec2::ZERO, 1.0);
                }

                // Viewing a node temporarily replaces the canvas result. These controls
                // make it explicit how to return to the final Output result.
                if g.view.is_some() {
                    if ui.button("View Output").clicked() {
                        g.view = None;
                    }
                    if ui.button("Stop viewing").clicked() {
                        g.view = None;
                    }
                }
                let count = g.marked.iter().filter(|&&i| i > 1).count();

                // Group
                if !g.marked.is_empty() && !locked && ui.button("Group").clicked() {
                    g.make_group();
                }

                // delete selected (only shown if nodes are selected)
                if count > 0 && !locked && ui.button(format!("Delete selected ({count})")).clicked() {
                    let mut doomed = g.marked.clone();
                    doomed.sort_unstable_by(|a, b| b.cmp(a)); // highest first keeps indexes right
                    for i in doomed {
                        if i > 1 && i < g.nodes.len() {
                            g.delete(i);
                        }
                    }
                    ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), g.selected));
                }
            });
        });
    });

    if open {
        let area = Rect::from_min_max(bar.left_bottom(), panel.max);

        // Background: drag to pan, scroll to zoom, right-click or double-click to search
        let back = ui.interact(area, panel_id.with("bg"), Sense::click_and_drag());

        // Middle drag pans; left drag draws a selection box
        if back.dragged_by(egui::PointerButton::Middle) {
            g.pan += back.drag_delta();
        }
        if back.drag_started_by(egui::PointerButton::Primary) {
            g.box_start = ui.input(|i| i.pointer.press_origin());
            g.selected = None;
            ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), None::<usize>));
        }
        if back.clicked() {
            (g.selected, g.search) = (None, None);
            g.marked.clear();
            ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), None::<usize>));
        }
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

        // Use the actual node size here so taller RGB Split nodes and resizable notes
        // have correctly positioned wires and selection bounds.
        let rect_of = |position: Pos2, size: Vec2| Rect::from_min_size(pan + position.to_vec2() * z, size * z);
        let painter = ui.painter_at(area);
        // Group backdrops go under the wires and nodes
        g.draw_groups(ui, area, pan, z, graph_id, locked);

        for &(encoded_from, b) in &g.links {
            let source_index = encoded_from % MASK;
            let source_channel = encoded_from / MASK;
            let out = rect_of(g.nodes[source_index].pos, node_size(&g.nodes[source_index]));
            let start = if source_channel > 0 && source_channel < 4 && g.nodes[source_index].kind == Kind::RgbSplit {
                pos2(out.right(), out.top() + (source_channel as f32 - 0.5) * out.height() / 3.0)
            } else if source_channel == 4 {
                out.right_bottom() - vec2(0.0, 10.0 * z)
            } else {
                out.right_center()
            };
            let into = rect_of(g.nodes[b % MASK].pos, node_size(&g.nodes[b % MASK]));
            let (end, colour) = if b >= MASK { (into.left_bottom() - vec2(0.0, 9.0 * z), MASK_COLOUR) } else { (into.left_center(), t.accent) };
            if b >= MASK && source_channel == 0 {
                let middle = start.lerp(end, 0.5);
                painter.line_segment([start, middle], Stroke::new(2.0 * z, t.accent));
                painter.line_segment([middle, end], Stroke::new(2.0 * z, MASK_COLOUR));
            } else {
                painter.line_segment([start, end], Stroke::new(2.0 * z, colour));
            }
        }

        let mut target = None;
        for i in 0..g.nodes.len() {
            let kind = g.nodes[i].kind;
            let rect = rect_of(g.nodes[i].pos, node_size(&g.nodes[i]));
            let body = ui.interact(rect.intersect(area), graph_id.with(i), Sense::click_and_drag());
            if body.clicked() || body.drag_started() {
                let shift = ui.input(|input| input.modifiers.shift);
                ui.ctx().request_repaint();

                if shift && body.clicked() && g.marked.contains(&i) {
                    // Shift+click a selected node: deselect only that one
                    g.marked.retain(|&m| m != i);
                    g.selected = g.marked.last().copied();
                    ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), g.selected));
                } else {
                    g.selected = Some(i);
                    ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), Some(i)));
                    if shift && !g.marked.contains(&i) {
                        g.marked.push(i);
                    } else if !g.marked.contains(&i) {
                        g.marked = vec![i];
                    }
                }
            }

            // Right-click a node: radial menu
            if body.secondary_clicked() {
                g.radial = pointer.map(|p| (i, p));
                g.search = None;
            }

            // Dropping a node on a group adds it to that group
            if !locked && body.drag_stopped() {
                if let Some(p) = pointer {
                    g.drop_into_group(i, pan, z, p);
                }
            }

            // Shake a node (several quick left-right turns) to pull it out of the chain
            if body.drag_started() {
                (g.shake, g.shaken) = ((0.0, 0, 0.0), false);
            }
            if !locked && body.dragged() {
                let dx = body.drag_delta().x;
                if dx.abs() > 2.0 {
                    let now = ui.input(|i| i.time);
                    let (last, mut turns, mut start) = g.shake;
                    if now - start > 0.8 {
                        (turns, start) = (0, now);
                    }
                    if last != 0.0 && last != dx.signum() {
                        turns += 1;
                    }
                    g.shake = (dx.signum(), turns, start);
                    if turns >= 4 && !g.shaken {
                        g.pull_out(i);
                        g.shaken = true; // don't drop it straight back onto the wire
                    }
                }
            }
            let loose = !g.links.iter().any(|&(a, b)| a % MASK == i || b % MASK == i);
            let accepts_image = matches!(kind, Kind::Effect | Kind::BlackWhite | Kind::Blur | Kind::Texture | Kind::ColorRamp | Kind::Invert | Kind::Transform | Kind::Channel | Kind::RgbSplit);
            if !locked && body.drag_stopped() && !g.shaken && loose && accepts_image {
                let centre = rect.center();
                let wire = g.links.iter().copied().filter(|&(a, b)| b < MASK && a / MASK != MASK_OUTPUT_CHANNEL).find(|&(a, b)| {
                    distance_to(
                        centre,
                        rect_of(g.nodes[a % MASK].pos, node_size(&g.nodes[a % MASK])).right_center(),
                        rect_of(g.nodes[b % MASK].pos, node_size(&g.nodes[b % MASK])).left_center(),
                    ) < 30.0 * z
                });
                if let Some((a, b)) = wire {
                    g.insert_image_node(i, a, b);
                }
            }
            if !locked && body.dragged() {
                // Dragging one selected node moves them all
                for &m in &g.marked {
                    g.nodes[m].pos += body.drag_delta() / z;
                }
            }
            let [r, gr, b] = rgb(&g.nodes[i].params, "back", [24, 34, 68]);
            let fill = if kind == Kind::Note { Color32::from_rgb(r, gr, b) } else { t.field };
            let viewed = g.view.unwrap_or(1) == i;
            let border = if g.marked.contains(&i) { t.accent } else { t.field_border };
            painter.rect_filled(rect, 6.0, fill);
            painter.rect_stroke(rect, 6.0, Stroke::new(1.5, border), StrokeKind::Inside);
            if viewed {
                painter.rect_stroke(rect.shrink(3.0), 5.0, Stroke::new(2.5, Color32::LIGHT_GREEN), StrokeKind::Inside);
            }
            if kind == Kind::Note {
                let style = &g.nodes[i].params;
                let [r, gr, b] = rgb(style, "ink", [255, 255, 255]);
                let ink = Color32::from_rgb(r, gr, b);
                let inner = rect.shrink(7.0 * z);
                let font = FontId::proportional(number(style, "size", 14.0) * z);
                let mut job = egui::text::LayoutJob::simple(g.nodes[i].name.clone(), font, ink, inner.width());
                let (align, x) = match style["align"].as_str() {
                    Some("centre") => (Align::Center, inner.center().x),
                    Some("right") => (Align::Max, inner.right()),
                    _ => (Align::Min, inner.left()),
                };
                job.halign = align;
                let galley = painter.layout_job(job);
                painter.with_clip_rect(inner.intersect(area)).galley(pos2(x, inner.top()), galley, ink);
            } else {
                painter.with_clip_rect(rect.shrink(6.0 * z).intersect(area)).text(
                    pos2(rect.center().x, rect.top() + 13.0 * z),
                    Align2::CENTER_CENTER,
                    &g.nodes[i].name,
                    FontId::proportional(14.0 * z),
                    Color32::WHITE,
                );
            }
            if kind == Kind::Gradient && !locked && area.contains_rect(rect) {
                let mut radial = g.nodes[i].params["radial"].as_bool().unwrap_or(false);

                egui::Area::new(graph_id.with(("gradient_type", i))).order(egui::Order::Middle).fixed_pos(rect.left_center() + vec2(8.0, -8.0)).show(
                    ui.ctx(),
                    |ui| {
                        egui::ComboBox::from_id_salt(i).width(70.0).selected_text(if radial { "Radial" } else { "Linear" }).show_ui(ui, |ui| {
                            ui.selectable_value(&mut radial, false, "Linear");
                            ui.selectable_value(&mut radial, true, "Radial");
                        });
                    },
                );

                if radial != g.nodes[i].params["radial"].as_bool().unwrap_or(false) {
                    g.nodes[i].params["radial"] = json!(radial);
                }
            }
            if g.nodes[i].off {
                painter.rect_filled(rect, 6.0, Color32::from_black_alpha(130));
                painter.line_segment([rect.left_top(), rect.right_bottom()], Stroke::new(1.5, Color32::GRAY));
            }
            if kind == Kind::Note && !locked {
                if body.double_clicked() {
                    g.editing = Some(i);
                }
                if g.editing == Some(i) {
                    let field = ui.put(rect.intersect(area), egui::TextEdit::multiline(&mut g.nodes[i].name).id(graph_id.with(("note", i))));
                    if body.double_clicked() {
                        field.request_focus();
                    } else if field.lost_focus() {
                        g.editing = None;
                    }
                }
            }
            if kind == Kind::Note && !locked && !g.nodes[i].params["closed"].as_bool().unwrap_or(false) {
                let corner = Rect::from_center_size(rect.right_bottom() - Vec2::splat(6.0), Vec2::splat(12.0));
                let grip = ui.interact(corner.intersect(area), graph_id.with(("size", i)), Sense::drag()).on_hover_and_drag_cursor(CursorIcon::ResizeNwSe);
                if grip.dragged() {
                    let style = &mut g.nodes[i].params;
                    if !style.is_object() {
                        *style = json!({});
                    }
                    let d = grip.drag_delta() / z;
                    let w = (number(style, "w", 180.0) + d.x).clamp(80.0, 600.0);
                    let h = (number(style, "h", 90.0) + d.y).clamp(40.0, 500.0);
                    style["w"] = json!(w);
                    style["h"] = json!(h);
                }
                painter.line_segment([corner.left_bottom(), corner.right_top()], Stroke::new(1.0, Color32::GRAY));
            }
            if matches!(kind, Kind::Note | Kind::Above) {
                continue;
            }

            if !matches!(kind, Kind::Layer | Kind::Gradient | Kind::TextureCoordinate) {
                // input socket
                let hit = Rect::from_center_size(rect.left_center(), Vec2::splat(18.0)).intersect(area);
                let socket = ui.interact(hit, graph_id.with(("in", i)), Sense::click_and_drag());
                if !locked && socket.drag_started() {
                    if let Some(&(from, _)) = g.links.iter().find(|l| l.1 == i) {
                        g.links.retain(|&(_, b)| b != i);
                        g.wire_mask = false;
                        g.wire = Some(from); // drop it elsewhere to rewire, or on nothing to unplug
                    }
                }
                if !locked && (socket.clicked() || socket.secondary_clicked()) {
                    g.links.retain(|&(_, b)| b != i);
                    menu_at = None;
                }
                if !locked && !g.wire_mask && released && pointer.is_some_and(|p| hit.contains(p)) {
                    target = Some(i);
                }
                let label_at = rect.left_center() + vec2(9.0 * z, 0.0);
                painter.text(label_at, Align2::LEFT_CENTER, "Image", FontId::proportional(10.0 * z), Color32::LIGHT_GRAY);
                painter.circle_filled(rect.left_center(), 6.0 * z, t.accent);
            }
            if matches!(kind, Kind::Effect | Kind::Output) {
                let at = rect.left_bottom() - vec2(0.0, 10.0 * z);
                let hit = Rect::from_center_size(at, Vec2::splat(16.0)).intersect(area);
                let socket = ui.interact(hit, graph_id.with(("mask", i)), Sense::click_and_drag());
                if !locked && socket.drag_started() {
                    if let Some(&(from, _)) = g.links.iter().find(|l| l.1 == MASK + i) {
                        g.links.retain(|&(_, b)| b != MASK + i);
                        g.wire_mask = true;
                        g.wire = Some(from);
                    }
                }
                if !locked && (socket.clicked() || socket.secondary_clicked()) {
                    g.links.retain(|&(_, b)| b != MASK + i);
                    menu_at = None;
                }
                if !locked && released && pointer.is_some_and(|p| hit.contains(p)) {
                    // Image outputs are valid mask sources too. The evaluator converts
                    // their luminance to mask coverage at the receiving socket.
                    target = Some(MASK + i);
                }
                let socket_label = if kind == Kind::Output { "Layer Mask" } else { "Mask" };
                painter.text(at + vec2(9.0 * z, 0.0), Align2::LEFT_CENTER, socket_label, FontId::proportional(10.0 * z), MASK_COLOUR);
                painter.rect_filled(Rect::from_center_size(at, Vec2::splat(10.0 * z)), 1.0, MASK_COLOUR);
            }
            // RGB Split exposes three independently selectable channel outputs.
            // The output channel is encoded in the source index so the evaluator can
            // distinguish the three branches while keeping one visible graph node.
            if kind == Kind::RgbSplit {
                for (channel, label) in ["R", "G", "B"].into_iter().enumerate() {
                    let at = pos2(rect.right(), rect.top() + (channel as f32 + 0.5) * rect.height() / 3.0);
                    let hit = Rect::from_center_size(at, Vec2::splat(16.0)).intersect(area);
                    if ui.interact(hit, graph_id.with(("rgb_out", i, channel)), Sense::drag()).drag_started() && !locked {
                        g.wire = Some(i + MASK * (channel + 1));
                        g.wire_mask = false;
                    }
                    painter.circle_filled(at, 5.5 * z, t.accent);
                    painter.text(at - vec2(9.0 * z, 0.0), Align2::RIGHT_CENTER, label, FontId::proportional(10.0 * z), Color32::LIGHT_GRAY);
                }
            }

            // Standard outputs: Image in the middle, Mask at the bottom.
            let image_out = (false, rect.right_center(), "Image");
            let mask_out = (true, rect.right_bottom() - vec2(0.0, 10.0 * z), "Mask");

            for (is_mask, at, label) in [image_out, mask_out] {
                if kind == Kind::RgbSplit {
                    continue;
                }
                let has_it = match kind {
                    Kind::Output => false,
                    Kind::ToMask => is_mask,
                    Kind::BlackWhite | Kind::Gradient => !is_mask,
                    Kind::RgbSplit => false,
                    _ => true,
                };
                if !has_it {
                    continue;
                }

                let hit = Rect::from_center_size(at, Vec2::splat(16.0)).intersect(area);

                if ui.interact(hit, graph_id.with(("out", i, is_mask)), Sense::drag()).drag_started() && !locked {
                    g.wire = Some(if is_mask { MASK_OUTPUT + i } else { i });
                    g.wire_mask = is_mask;
                }

                let colour = if is_mask { MASK_COLOUR } else { t.accent };

                if is_mask {
                    painter.rect_filled(Rect::from_center_size(at, Vec2::splat(10.0 * z)), 1.0, colour);
                } else {
                    painter.circle_filled(at, 6.0 * z, colour);
                }

                painter.text(at - vec2(9.0 * z, 0.0), Align2::RIGHT_CENTER, label, FontId::proportional(10.0 * z), Color32::LIGHT_GRAY);
            }
        }
        if let (Some(from), Some(p)) = (g.wire, pointer) {
            let source_index = from % MASK;
            let source_channel = from / MASK;
            let out = rect_of(g.nodes[source_index].pos, node_size(&g.nodes[source_index]));
            let start = if source_channel > 0 && source_channel < 4 && g.nodes[source_index].kind == Kind::RgbSplit {
                pos2(out.right(), out.top() + (source_channel as f32 - 0.5) * out.height() / 3.0)
            } else if g.wire_mask {
                out.right_bottom() - vec2(0.0, 10.0 * z)
            } else {
                out.right_center()
            };
            painter.line_segment([start, p], Stroke::new(2.0, Color32::WHITE));
        }
        if released {
            if let (Some(from), Some(to)) = (g.wire.take(), target) {
                g.connect(from, to);
            }
        }

        if locked {
            painter.rect_filled(area, 0.0, Color32::from_black_alpha(140));
            painter.text(area.center_top() + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Layer locked", FontId::proportional(15.0), Color32::LIGHT_GRAY);
        }

        // Selection box
        if let (Some(start), Some(end)) = (g.box_start, pointer) {
            let selection = Rect::from_two_pos(start, end);
            painter.rect_filled(selection, 0.0, t.accent.gamma_multiply(0.15));
            painter.rect_stroke(selection, 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
            g.marked = (0..g.nodes.len()).filter(|&i| selection.intersects(rect_of(g.nodes[i].pos, node_size(&g.nodes[i])))).collect();
        }
        if released {
            g.box_start = None;
        }

        g.radial_menu(ui.ctx(), panel_id, locked);

        // Right-click or double-click empty graph space opens node search.
        let double_click_at = back.double_clicked().then(|| back.interact_pointer_pos()).flatten();
        if let Some(p) = menu_at.or(double_click_at).filter(|_| !locked) {
            g.search = Some((p, ((p - pan) / z).to_pos2()));
            g.query.clear();
            ui.ctx().request_repaint();
        }
        if let Some((screen, at)) = g.search {
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("vexel_node_search_open"), true));
            g.add_at = at;
            let mut chosen = false;
            let mut keep = true;
            let mut window = egui::Window::new("Add Node")
                .id(panel_id.with(("search", screen.x as i32, screen.y as i32)))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .constrain(true)
                .open(&mut keep);
            // A right-click opens it above the pointer; after that you can drag it anywhere
            let up = screen.y > ui.ctx().content_rect().center().y;
            window = window.pivot(if up { Align2::LEFT_BOTTOM } else { Align2::LEFT_TOP });
            window = window.default_pos(screen);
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
                    if ui.button("Transform").clicked() {
                        new_kind = Some("transform".into());
                        chosen = true;
                    }
                    if ui.button("RGB Separator").clicked() {
                        new_kind = Some("rgb".into());
                        chosen = true;
                    }
                    if ui.button("Gradient").clicked() {
                        new_kind = Some("gradient".into());
                        chosen = true;
                    }
                    if ui.button("Gaussian Blur").clicked() {
                        new_kind = Some("blur:gaussian".into());
                        chosen = true;
                    }
                    if ui.button("Texture Coordinate").clicked() {
                        new_kind = Some("textureCoordinate".into());
                        chosen = true;
                    }
                    if ui.button("Mapping").clicked() {
                        new_kind = Some("mapping".into());
                        chosen = true;
                    }
                    if ui.button("Color Ramp").clicked() {
                        new_kind = Some("colorRamp".into());
                        chosen = true;
                    }
                    if ui.button("Invert").clicked() {
                        new_kind = Some("invert".into());
                        chosen = true;
                    }
                    if ui.button("Black & White").clicked() {
                        new_kind = Some("blackWhite".into());
                        chosen = true;
                    }
                    egui::ScrollArea::vertical().max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
                        ui.collapsing("Blur", |ui| {
                            for (label, key) in [("Fast Blur", "blur:fast"), ("Gaussian Blur", "blur:gaussian"), ("Box Blur", "blur:box")] {
                                if ui.button(label).clicked() {
                                    new_kind = Some(key.into());
                                    chosen = true;
                                }
                            }
                        });
                        ui.collapsing("Texture", |ui| {
                            for (label, key) in [
                                ("Perlin Noise", "perlin"),
                                ("3D Noise", "noise3d"),
                                ("Voronoi Texture", "voronoi"),
                                ("Stripe Pattern", "stripe"),
                                ("TV Static", "tv_static"),
                                ("Checker Pattern", "checker"),
                                ("Grid Pattern", "grid"),
                                ("Concentric Rings", "rings"),
                                ("Brick Pattern", "bricks"),
                            ] {
                                if ui.button(label).clicked() {
                                    new_kind = Some(format!("texture:{key}"));
                                    chosen = true;
                                }
                            }
                        });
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
                    egui::ScrollArea::vertical().max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
                        for (name, key) in [
                            ("Fast Blur", "blur:fast"),
                            ("Gaussian Blur", "blur:gaussian"),
                            ("Box Blur", "blur:box"),
                            ("Perlin Noise", "texture:perlin"),
                            ("3D Noise", "texture:noise3d"),
                            ("Voronoi Texture", "texture:voronoi"),
                            ("Stripe Pattern", "texture:stripe"),
                            ("TV Static", "texture:tv_static"),
                            ("Checker Pattern", "texture:checker"),
                            ("Grid Pattern", "texture:grid"),
                            ("Concentric Rings", "texture:rings"),
                            ("Brick Pattern", "texture:bricks"),
                            ("Texture Coordinate", "textureCoordinate"),
                            ("Mapping", "mapping"),
                            ("Color Ramp", "colorRamp"),
                            ("Invert", "invert"),
                            ("Note", "note"),
                        ] {
                            if name.to_lowercase().contains(&query) && ui.button(name).clicked() {
                                new_kind = Some(key.into());
                                chosen = true;
                            }
                        }
                        for kind in AdjustmentKind::ALL {
                            let key = kind.key().to_string();
                            let name = pretty(&key);
                            if name.to_lowercase().contains(&query) && ui.button(name).clicked() {
                                new_kind = Some(key);
                                chosen = true;
                            }
                        }
                    });
                }
            });
            if chosen || !keep || ui.input(|i| i.key_pressed(Key::Escape)) {
                g.search = None;
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("vexel_node_search_open"), false));
            }
        } else {
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("vexel_node_search_open"), false));
        }

        // Resize: drag the top edge
        let edge = Rect::from_min_size(panel.min - vec2(0.0, 3.0), vec2(panel.width(), 7.0));
        let grip = ui.interact(edge, panel_id.with("grip"), Sense::drag()).on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
        if grip.dragged() {
            height -= grip.drag_delta().y;
        }
    }

    // The same command the Properties panel uses, so both always show the layer's values
    // Add menu selections and their default parameter values in this dispatch.
    // Every new selection must also have a matching Kind and Graph::command mapping.
    if let Some(kind) = new_kind {
        if kind == "transform" || kind == "rgb" {
            let bounds = app.session.active().map(|st| st.doc.bounds());
            let (w, h) = bounds.map_or((1000.0, 1000.0), |r| (r.width() as f32, r.height() as f32));
            let source = g.selected.filter(|&s| s < g.nodes.len() && !matches!(g.nodes[s].kind, Kind::Note | Kind::Above | Kind::Output));
            let at = g.add_at;

            if kind == "transform" {
                // Prefer the selected node's outgoing Image wire. With no useful selection,
                // insert on the default Layer -> Output wire instead of creating a dead node.
                let wire = match g.selected {
                    Some(1) => g.links.iter().copied().find(|&(_, b)| b == 1),
                    Some(selected) => g.links.iter().copied().find(|&(a, b)| a % MASK == selected && b < MASK),
                    None => g.links.iter().copied().find(|&(a, b)| a % MASK == 0 && b == 1),
                };
                g.add(Kind::Transform, "Transform", at);
                let new = g.nodes.len() - 1;
                g.nodes[new].params = json!({ "x": 0.0, "y": 0.0, "angle": 0.0, "scale": 1.0, "width": w, "height": h });

                match (wire, source) {
                    (Some((a, b)), _) => g.insert(new, a, b),
                    (None, Some(s)) => g.connect(s, new),
                    (None, None) => {
                        g.connect(0, new);
                        g.connect(new, 1);
                    }
                }
            } else {
                // One visible node with three channel-specific output sockets.
                g.add(Kind::RgbSplit, "RGB Split", at);
                let new = g.nodes.len() - 1;
                g.connect(source.unwrap_or(0), new);
            }
        } else if kind == "gradient" {
            // Start with a left to right gradient across the document
            let size = app.session.active().map(|st| st.doc.bounds());
            let (w, h) = size.map_or((1000.0, 1000.0), |r| (r.width() as f32, r.height() as f32));

            let at = g.add_at;
            let output_wire = g.links.iter().copied().find(|&(_, to)| to == 1);
            g.add(Kind::Gradient, "Gradient", at);
            let new = g.nodes.len() - 1;

            if let Some(n) = g.nodes.last_mut() {
                n.params = json!({ "x0": 0.0, "y0": h / 2.0, "x1": w, "y1": h / 2.0, "radial": false });
            }
            if let Some((from, to)) = output_wire {
                g.links.retain(|&link| link != (from, to));
                g.connect(new, to);
            } else {
                g.connect(new, 1);
            }
        } else if kind == "colorRamp" {
            let selected = g.selected.filter(|&i| i < g.nodes.len() && !matches!(g.nodes[i].kind, Kind::Note | Kind::Above)).unwrap_or(0);
            let wire = if selected == 1 {
                g.links.iter().copied().find(|&(_, to)| to == 1)
            } else {
                g.links.iter().copied().find(|&(from, to)| from % MASK == selected && to < MASK)
            };
            g.add(Kind::ColorRamp, "Color Ramp", g.add_at);
            let new = g.nodes.len() - 1;
            g.nodes[new].params = serde_json::to_value(photocraft_doc::graph::ColorRampSettings::default()).unwrap_or_else(|_| json!({}));
            if let Some((from, to)) = wire {
                g.insert(new, from, to);
            } else {
                g.connect(selected, new);
                g.connect(new, 1);
            }
        } else if kind.starts_with("blur:") || kind == "invert" {
            let selected = g.selected.filter(|&i| i < g.nodes.len() && !matches!(g.nodes[i].kind, Kind::Note | Kind::Above)).unwrap_or(0);
            let wire = if selected == 1 {
                g.links.iter().copied().find(|&(_, to)| to == 1)
            } else {
                g.links.iter().copied().find(|&(from, to)| from % MASK == selected && to < MASK)
            };
            let at = g.add_at;
            let is_blur = kind.starts_with("blur:");
            g.add(if is_blur { Kind::Blur } else { Kind::Invert }, if is_blur { "Blur" } else { "Invert" }, at);
            let new = g.nodes.len() - 1;
            if is_blur {
                let mode = kind.split_once(':').map(|(_, m)| m).unwrap_or("gaussian");
                g.nodes[new].params = json!({ "radius": 8.0, "mode": mode, "quality": 2 });
            }
            if let Some((from, to)) = wire {
                g.insert(new, from, to);
            } else {
                g.connect(selected, new);
                g.connect(new, 1);
            }
        } else if kind == "textureCoordinate" || kind == "mapping" {
            let selected = g.selected.filter(|&i| i < g.nodes.len() && !matches!(g.nodes[i].kind, Kind::Note | Kind::Above | Kind::Output));
            g.add(
                if kind == "mapping" { Kind::Mapping } else { Kind::TextureCoordinate },
                if kind == "mapping" { "Mapping" } else { "Texture Coordinate" },
                g.add_at,
            );
            let new = g.nodes.len() - 1;
            if kind == "mapping" {
                g.nodes[new].params = json!({
                    "x": 0.0, "y": 0.0, "rotation": 0.0,
                    "scale_x": 1.0, "scale_y": 1.0, "aspect_ratio": 1.0
                });
                if let Some(source) = selected.filter(|&i| matches!(g.nodes[i].kind, Kind::TextureCoordinate | Kind::Mapping)) {
                    g.connect(source, new);
                }
            } else {
                g.nodes[new].params = json!({
                    "coordinate": "uv", "x": 0.0, "y": 0.0, "rotation": 0.0,
                    "scale_x": 1.0, "scale_y": 1.0
                });
                if let Some(target) = selected.filter(|&i| matches!(g.nodes[i].kind, Kind::Mapping | Kind::Texture)) {
                    g.connect(new, target);
                }
            }
        } else if kind.starts_with("texture:") {
            let texture = kind.split_once(':').map(|(_, k)| k).unwrap_or("perlin");
            let selected = g.selected.filter(|&i| i < g.nodes.len() && !matches!(g.nodes[i].kind, Kind::Note | Kind::Above)).unwrap_or(0);
            let wire = if selected == 1 {
                g.links.iter().copied().find(|&(_, to)| to == 1)
            } else {
                g.links.iter().copied().find(|&(from, to)| from % MASK == selected && to < MASK)
            };
            g.add(Kind::Texture, texture_label(texture), g.add_at);
            let new = g.nodes.len() - 1;
            g.nodes[new].params = json!({ "kind": texture, "scale": 32.0, "seed": 1, "z": 0.0 });
            if texture == "rings" {
                // New nodes store both independent properties explicitly from the start.
                g.nodes[new].params["ring_thickness"] = json!(0.92);
            }
            if let Some((from, to)) = wire {
                g.insert(new, from, to);
            } else {
                if selected != 1 {
                    g.connect(selected, new);
                }
                g.connect(new, 1);
            }
        } else if kind == "note" {
            g.add(Kind::Note, "Note", g.add_at);
            g.editing = g.selected;
            if let Some(i) = g.editing {
                ui.memory_mut(|m| m.request_focus(graph_id.with(("note", i))));
            }
        } else if kind == "blackWhite" {
            let at = g.add_at;
            let selected = g.selected.filter(|&i| i < g.nodes.len() && !matches!(g.nodes[i].kind, Kind::Note | Kind::Above | Kind::Output)).unwrap_or(0);
            let wire = g.links.iter().copied().find(|&(from, to)| from % MASK == selected && to < MASK);
            g.add(Kind::BlackWhite, "Black & White", at);
            let new = g.nodes.len() - 1;
            if let Some((from, to)) = wire {
                g.insert(new, from, to);
            } else {
                g.connect(selected, new);
            }
        } else {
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
                        let wire = g.links.iter().copied().find(|&(a, b)| b < MASK && if s == 1 { b == 1 } else { a % MASK == s });
                        match wire {
                            Some((a, b)) => {
                                let middle = (g.nodes[a % MASK].pos.to_vec2() + g.nodes[b % MASK].pos.to_vec2()) / 2.0;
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
                            for key in ["masterValues", "colorizeValues", "source"] {
                                map.remove(key);
                            }
                        }
                        if kind == "curves" && n.params.get("points").is_none() {
                            if let Some(map) = n.params.as_object_mut() {
                                map.insert("points".into(), json!([[0, 0], [255, 255]]));
                            }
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
    }
    if g.selected.is_some() {
        ui.data_mut(|d| d.insert_temp(graph_id.with("selected"), g.selected));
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
        if adjust.is_none() && !locked && g.editing.is_none() {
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

#[cfg(test)]
#[path = "node_panel_graph_tests.rs"]
mod graph_tests;
