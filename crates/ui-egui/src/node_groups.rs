//! Groups (including groups inside groups), keyboard handling and the radial menu.
//!
//! Keep node-type-specific rendering and properties in `node_panel.rs`. This module
//! should remain focused on graph organisation and editor interactions so new node
//! implementations do not need to duplicate group, shortcut, or menu behaviour.

use super::{Graph, Kind, node_size};
use egui::{Align2, Color32, FontId, Key, Modifiers, Pos2, Rect, Sense, Ui, Vec2, vec2};
use serde_json::{Value, json};

/// A coloured backdrop. `parent` is the group it sits inside, if any.
#[derive(Clone, PartialEq)]
pub(super) struct Group {
    pub id: u64,
    pub name: String,
    pub colour: [u8; 4], // red, green, blue, transparency
    pub parent: Option<u64>,
}

/// Draws panel controls on their own layer with a fixed id.
///
/// Without this, ids can change between frames, which loses the first click
/// and closes popups.
pub(super) fn stable(ui: &Ui, id: egui::Id, rect: Rect, add: impl FnOnce(&mut Ui)) {
    egui::Area::new(id)
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .show(ui.ctx(), |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            add(ui);
        });
}

/// Runs on the raw input, before egui or PhotoCraft see any key.
pub(super) fn filter_input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let over = ctx.data_mut(|d| d.get_temp::<bool>(egui::Id::new("vexel_over"))).unwrap_or(false);
    // During raw-input filtering, `text_edit_focused` can lag one frame behind
    // a newly opened search box. Any egui focus is a safer indication that the
    // key belongs to a field rather than a node-editor shortcut.
    let typing = ctx.text_edit_focused() || ctx.memory(|m| m.focused().is_some());

    raw.events.retain(|event| {
        // Copy, cut and paste arrive as their own events.
        if matches!(event, egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)) {
            return typing || !over;
        }

        // Tool shortcuts may be read from typed text as well as from keys.
        if matches!(event, egui::Event::Text(_)) {
            return typing || !over;
        }

        let egui::Event::Key { key, pressed, modifiers, .. } = event else {
            return true; // the mouse always passes
        };

        if typing {
            // Text boxes need arrows, Backspace, Ctrl+C and so on.
            // Only plain letters and numbers (tool shortcuts) are removed.
            let tool_key = !modifiers.command && key.name().len() == 1;
            return !tool_key;
        }

        if !over {
            return true;
        }

        // Saving still works from the node editor.
        if modifiers.command && *key == Key::S {
            return true;
        }

        if *pressed {
            node_shortcut(ctx, *key, *modifiers);
        }

        false // PhotoCraft never sees it
    });
}

/// Records what a key means inside the node editor. The panel acts on it when it draws.
fn node_shortcut(ctx: &egui::Context, key: Key, modifiers: Modifiers) {
    let action = match key {
        Key::G if modifiers.command => "group",
        Key::A if modifiers.command => "all",
        Key::D if modifiers.command => "none",
        Key::Escape => "none",
        _ => "",
    };

    ctx.data_mut(|d| {
        if !action.is_empty() {
            d.insert_temp(egui::Id::new("vexel_action"), action.to_string());
        }

        // Undo and redo
        if modifiers.command && key == Key::Z {
            d.insert_temp(egui::Id::new("vexel_undo"), !modifiers.shift);
        }
        if modifiers.command && key == Key::Y {
            d.insert_temp(egui::Id::new("vexel_undo"), false);
        }

        // Delete nodes
        if key == Key::Delete || key == Key::Backspace {
            d.insert_temp(egui::Id::new("vexel_delete"), true);
        }
    });

    ctx.request_repaint();
}

impl Graph {
    fn group(&self, id: u64) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// A group followed by all the groups around it, innermost first.
    pub(super) fn chain(&self, mut id: Option<u64>) -> Vec<Group> {
        let mut list: Vec<Group> = Vec::new();

        while let Some(group) = id.and_then(|i| self.group(i)) {
            if list.iter().any(|g| g.id == group.id) {
                break; // safety: never loop forever
            }
            list.push(group.clone());
            id = group.parent;
        }

        list
    }

    /// Saved with each node, so nesting survives closing the project.
    pub(super) fn group_text(&self, id: Option<u64>) -> String {
        let list: Vec<Value> = self
            .chain(id)
            .iter()
            .map(|g| json!({ "id": g.id, "name": g.name, "colour": g.colour, "parent": g.parent }))
            .collect();

        Value::Array(list).to_string()
    }

    /// Reads the text above back, and returns the node's own group.
    pub(super) fn read_group(&mut self, text: &str) -> Option<u64> {
        let value: Value = serde_json::from_str(text).ok()?;

        // Older saves stored a single group instead of a list.
        let list = value.as_array().cloned().unwrap_or_else(|| vec![value.clone()]);

        for item in &list {
            let id = item["id"].as_u64()?;
            if self.group(id).is_none() {
                let channel = |i: usize, default: u64| item["colour"][i].as_u64().unwrap_or(default) as u8;
                self.groups.push(Group {
                    id,
                    name: item["name"].as_str().unwrap_or("Group").into(),
                    colour: [channel(0, 38), channel(1, 46), channel(2, 66), channel(3, 190)],
                    parent: item["parent"].as_u64(),
                });
            }
        }

        list.first()?["id"].as_u64()
    }

    /// Ctrl+G or the Group button.
    pub(super) fn make_group(&mut self) {
        if self.marked.is_empty() {
            return;
        }

        let id = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;

        // For each selected node: the outermost group it is already in.
        let outer: Vec<Option<u64>> = self
            .marked
            .iter()
            .map(|&i| self.chain(self.nodes[i].group).last().map(|g| g.id))
            .collect();

        // If everything is already inside one group, the new group goes inside it.
        let first_direct = self.nodes[self.marked[0]].group;
        let same_group = first_direct.is_some() && self.marked.iter().all(|&i| self.nodes[i].group == first_direct);
        let parent = if same_group { first_direct } else { None };

        self.groups.push(Group { id, name: "Group".into(), colour: [38, 46, 66, 190], parent });

        for (slot, &i) in self.marked.clone().iter().enumerate() {
            match outer[slot] {
                // Wrap the existing group inside the new one.
                Some(existing) if !same_group => {
                    if let Some(group) = self.groups.iter_mut().find(|g| g.id == existing) {
                        group.parent = Some(id);
                    }
                }
                _ => self.nodes[i].group = Some(id),
            }
        }
    }

    /// Moves a node out one level.
    pub(super) fn leave_group(&mut self, i: usize) {
        let parent = self.nodes[i].group.and_then(|id| self.group(id)).and_then(|g| g.parent);
        self.nodes[i].group = parent;
    }

    /// All nodes in a group, including those in groups inside it.
    pub(super) fn members(&self, id: u64) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| self.chain(self.nodes[i].group).iter().any(|g| g.id == id))
            .collect()
    }

    /// The rectangle of a group on screen. `skip` leaves out a node being dragged.
    fn frame(&self, id: u64, origin: Pos2, zoom: f32, skip: Option<usize>) -> Option<Rect> {
        let nodes = (0..self.nodes.len())
            .filter(|&i| self.nodes[i].group == Some(id) && Some(i) != skip)
            .map(|i| {
                let n = &self.nodes[i];
                Rect::from_min_size(origin + n.pos.to_vec2() * zoom, node_size(n) * zoom)
            });

        let children = self
            .groups
            .iter()
            .filter(|g| g.parent == Some(id))
            .filter_map(|g| self.frame(g.id, origin, zoom, skip));

        let mut rect = nodes.chain(children).reduce(|a, b| a.union(b))?.expand(14.0 * zoom);
        rect.min.y -= 24.0 * zoom; // room for the heading
        Some(rect)
    }

    /// Draws every group, outer ones first, and handles dragging by the heading.
    pub(super) fn draw_groups(&mut self, ui: &mut Ui, area: Rect, origin: Pos2, zoom: f32, base: egui::Id, locked: bool) {
        let mut order: Vec<(usize, u64)> = self.groups.iter().map(|g| (self.chain(Some(g.id)).len(), g.id)).collect();
        order.sort_unstable();

        let painter = ui.painter_at(area);

        for (_, id) in order {
            let (Some(frame), Some(info)) = (self.frame(id, origin, zoom, None), self.group(id).cloned()) else {
                continue;
            };

            let [r, g, b, a] = info.colour;
            painter.rect_filled(frame, 8.0, Color32::from_rgba_unmultiplied(r, g, b, a));

            let heading = Rect::from_min_size(frame.min, vec2(frame.width(), 24.0 * zoom));
            painter.text(
                heading.left_center() + vec2(10.0 * zoom, 0.0),
                Align2::LEFT_CENTER,
                &info.name,
                FontId::proportional(14.0 * zoom),
                Color32::WHITE,
            );

            let handle = ui.interact(heading.intersect(area), base.with(("group", id)), Sense::click_and_drag());

            if handle.clicked() || handle.drag_started() {
                self.marked = self.members(id);
                self.selected = self.marked.first().copied();
            }

            if !locked && handle.dragged() {
                for i in self.members(id) {
                    self.nodes[i].pos += handle.drag_delta() / zoom;
                }
            }
        }
    }

    /// A node dropped on a group joins it (the innermost one under the pointer).
    pub(super) fn drop_into_group(&mut self, i: usize, origin: Pos2, zoom: f32, centre: Pos2) {
        let target = self
            .groups
            .iter()
            .filter_map(|g| Some((g.id, self.frame(g.id, origin, zoom, Some(i))?)))
            .filter(|(_, frame)| frame.contains(centre))
            .min_by(|a, b| a.1.area().total_cmp(&b.1.area()))
            .map(|(id, _)| id);

        let Some(target) = target else { return };

        // A node already in a group can only move deeper, into a group inside it.
        // Leaving is done with "Remove from group".
        let allowed = match self.nodes[i].group {
            None => true,
            Some(current) => self.chain(Some(target)).iter().any(|g| g.id == current),
        };

        if allowed {
            self.nodes[i].group = Some(target);
        }
    }

    /// Name, colour and buttons for the selected node's group.
    pub(super) fn group_settings(&mut self, ui: &mut Ui, i: usize) {
        let Some(id) = self.nodes[i].group else { return };
        let Some(index) = self.groups.iter().position(|g| g.id == id) else { return };

        let group = &mut self.groups[index];
        ui.add(egui::TextEdit::singleline(&mut group.name).desired_width(200.0));

        // A small square that opens a floating colour picker.
        ui.horizontal(|ui| {
            ui.color_edit_button_srgba_unmultiplied(&mut group.colour);
            ui.label("Group colour");
        });

        let (mut remove, mut ungroup) = (false, false);

        ui.horizontal(|ui| {
            remove = ui.button("Remove from group").clicked();
            ungroup = ui.button("Ungroup").clicked();
        });

        if remove {
            self.leave_group(i);
        }

        if ungroup {
            let parent = self.groups[index].parent;
            self.groups.remove(index);

            for n in self.nodes.iter_mut().filter(|n| n.group == Some(id)) {
                n.group = parent;
            }
            for g in self.groups.iter_mut().filter(|g| g.parent == Some(id)) {
                g.parent = parent;
            }
        }

        ui.separator();
    }

    /// A ring shaped menu around the pointer. Call once per frame.
    pub(super) fn radial_menu(&mut self, ctx: &egui::Context, base: egui::Id, locked: bool) {
        let Some((i, centre)) = self.radial else { return };

        if i >= self.nodes.len() || locked {
            self.radial = None;
            return;
        }

        const INNER: f32 = 38.0;
        const OUTER: f32 = 112.0;

        let toggle = if self.nodes[i].off { "Enable" } else { "Disable" };

        let can_delete = i> 1 && !matches! (
            self.nodes[i].kind,
            Kind::Layer
                | Kind::Output
                | Kind::Above
        );

        // (label, can be used). The first is the top half, the second the bottom half.
        let items = [
            (toggle, matches!(
                self.nodes[i].kind,
                Kind::Effect
                    | Kind::Transform
                    | Kind::Channel
                    | Kind::RgbSplit
                    | Kind::ToMask
                    | Kind::BlackWhite
                    | Kind::Gradient
                    | Kind::Blur
                    | Kind::Invert
                    | Kind::Texture
            )),
            ("Remove from\ngroup", self.nodes[i].group.is_some()),
            (if self.view == Some(i) { "Stop\nviewing" } else { "View" }, !matches!(self.nodes[i].kind, Kind::Note | Kind::Above )),
            ("Delete", can_delete),
        ];

        let mut chosen = None;
        let clicked = ctx.input(|input| input.pointer.primary_clicked());

        egui::Area::new(base.with("radial"))
            .order(egui::Order::Foreground)
            .fixed_pos(centre - Vec2::splat(OUTER))
            .constrain(false)
            .show(ctx, |ui| {
                // Reserve the square so clicks don't fall through to the graph.
                ui.allocate_exact_size(Vec2::splat(OUTER * 2.0), Sense::click());

                let painter = ui.painter();
                let pointer = ui.input(|input| input.pointer.hover_pos());

                for (index, (label, available)) in items.iter().enumerate() {
                    // Angles go clockwise; -90 degrees points up.
                    let slice = std::f32::consts::TAU / items.len() as f32;
                    let middle = -std::f32::consts::FRAC_PI_2 + index as f32 * slice;

                    let hovered = *available
                        && pointer.is_some_and(|p| {
                            let v = p - centre;
                            // How far the pointer's angle is from the middle of this slice
                            let turn = (v.y.atan2(v.x) - middle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                                - std::f32::consts::PI;
                            (INNER..=OUTER).contains(&v.length()) && turn.abs() <= slice / 2.0
                        });

                    let fill = if hovered {
                        Color32::from_rgb(52, 82, 200)
                    } else {
                        Color32::from_rgba_unmultiplied(30, 34, 48, 235)
                    };

                    // Build the half ring from small four-cornered pieces.
                    let steps = 32;
                    let gap = 0.03;
                    let start = middle - slice / 2.0 + gap;
                    let size = (slice - gap * 2.0) / steps as f32;

                    for step in 0..steps {
                        let a = start + step as f32 * size;
                        let b = a + size;
                        let at = |angle: f32, radius: f32| centre + vec2(angle.cos(), angle.sin()) * radius;

                        painter.add(egui::Shape::convex_polygon(
                            vec![at(a, INNER), at(a, OUTER), at(b, OUTER), at(b, INNER)],
                            fill,
                            egui::Stroke::NONE,
                        ));
                    }

                    let ink = if *available { Color32::WHITE } else { Color32::from_gray(110) };
                    let text_at = centre + vec2(middle.cos(), middle.sin()) * (INNER + OUTER) / 2.0;

                    painter.text(text_at, Align2::CENTER_CENTER, *label, FontId::proportional(14.0), ink);

                    if hovered && clicked {
                        chosen = Some(index);
                    }
                }
            });

        match chosen {
            Some(0) => self.nodes[i].off = !self.nodes[i].off,
            Some(1) => self.leave_group(i),
            Some(2) => self.view = if self.view == Some(i) { None } else { Some(i) },
            Some(3) => self.delete(i),
            Some(_) => {}
            None => {}
        }

        // Any left click closes the menu.
        if clicked {
            self.radial = None;
        }
    }
}
