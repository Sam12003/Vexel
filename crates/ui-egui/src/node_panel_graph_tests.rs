use super::{Graph, Kind, MASK, MASK_OUTPUT_CHANNEL};
use egui::pos2;

fn graph_with_wire(from: usize, to: usize) -> Graph {
    let mut graph = Graph::default();
    graph.add(Kind::Invert, "Invert", pos2(200.0, 100.0));
    graph.links = vec![(from, to)];
    graph
}

#[test]
fn dropped_node_inserts_into_image_wire() {
    let mut graph = graph_with_wire(0, 1);
    let inserted = graph.nodes.len() - 1;

    assert!(graph.insert_image_node(inserted, 0, 1));
    assert_eq!(graph.links, vec![(0, inserted), (inserted, 1)]);
}

#[test]
fn dropped_node_preserves_rgb_channel_selection() {
    let mut graph = Graph::default();
    graph.nodes.push(super::node(Kind::RgbSplit, "RGB Split", pos2(200.0, 100.0)));
    graph.nodes.push(super::node(Kind::Invert, "Invert", pos2(400.0, 100.0)));
    let source = 0 + MASK * 3;
    graph.links = vec![(source, 2)];
    let inserted = 3;
    graph.nodes.push(super::node(Kind::Invert, "Dropped", pos2(300.0, 100.0)));

    assert!(graph.insert_image_node(inserted, source, 2));
    assert!(graph.links.contains(&(source, inserted)));
    assert!(graph.links.contains(&(inserted, 2)));
}

#[test]
fn dropped_node_refuses_mask_socket_wire_without_mutation() {
    let mut graph = graph_with_wire(MASK_OUTPUT_CHANNEL * MASK, MASK + 1);
    let inserted = graph.nodes.len() - 1;
    let before = graph.links.clone();

    assert!(!graph.insert_image_node(inserted, MASK_OUTPUT_CHANNEL * MASK, MASK + 1));
    assert_eq!(graph.links, before);
}

#[test]
fn inserted_node_must_exist() {
    let mut graph = Graph::default();
    graph.links = vec![(0, 1)];

    assert!(!graph.insert_image_node(graph.nodes.len(), 0, 1));
    assert_eq!(graph.links, vec![(0, 1)]);
}

#[test]
fn coordinate_only_inputs_reject_image_links() {
    let mut graph = Graph::default();
    graph.links.clear();
    graph.add(Kind::TextureCoordinate, "Texture Coordinate", pos2(100.0, 100.0));
    graph.add(Kind::Mapping, "Mapping", pos2(250.0, 100.0));
    graph.add(Kind::Texture, "Voronoi", pos2(400.0, 100.0));
    let (coordinate, mapping, texture) = (2, 3, 4);

    graph.connect(0, coordinate);
    assert!(!graph.links.contains(&(0, coordinate)), "coordinate node has no image input");

    graph.connect(0, mapping);
    assert!(!graph.links.contains(&(0, mapping)), "mapping rejects plain images");
    graph.connect(coordinate, mapping);
    assert!(graph.links.contains(&(coordinate, mapping)));

    graph.connect(0, texture);
    assert!(!graph.links.contains(&(0, texture)), "texture rejects plain images");
    graph.connect(mapping, texture);
    assert!(graph.links.contains(&(mapping, texture)));
    graph.connect(coordinate, texture);
    assert!(graph.links.contains(&(coordinate, texture)));
    assert!(!graph.links.contains(&(mapping, texture)), "one wire per input");
}

#[test]
fn ui_texture_command_keeps_its_coordinate_wire() {
    let mut graph = Graph::default();
    graph.links.clear();
    graph.add(Kind::TextureCoordinate, "Texture Coordinate", pos2(100.0, 100.0));
    graph.add(Kind::Mapping, "Mapping", pos2(250.0, 100.0));
    graph.add(Kind::Texture, "Voronoi", pos2(400.0, 100.0));
    graph.connect(2, 3);
    graph.connect(3, 4);
    let command = graph.command();
    assert_eq!(command["nodes"][4]["op"], "texture");
    assert_eq!(command["nodes"][4]["input"], 3, "texture command dropped its Mapping input");
}

#[test]
fn texture_coordinate_ui_round_trips_transform_parameters() {
    use photocraft_doc::graph::NodeGraph;
    let doc: NodeGraph = serde_json::from_str(
        r#"{"nodes":[{"op":{"TextureCoordinate":{"coordinate":"uv","x":0.25,"y":-0.5,"rotation":30.0,"scale_x":2.0,"scale_y":0.5}}}],"output":0}"#,
    )
    .unwrap();
    let mut graph = Graph::default();
    graph.load(&doc);
    let params = &graph.nodes[0].params;
    assert_eq!(params["x"].as_f64(), Some(0.25));
    assert_eq!(params["y"].as_f64(), Some(-0.5));
    assert_eq!(params["rotation"].as_f64(), Some(30.0));
    assert_eq!(params["scale_x"].as_f64(), Some(2.0));
    assert_eq!(params["scale_y"].as_f64(), Some(0.5));

    let command = graph.command();
    let coordinate = &command["nodes"][0];
    assert_eq!(coordinate["op"], "textureCoordinate");
    assert_eq!(coordinate["x"].as_f64(), Some(0.25));
    assert_eq!(coordinate["y"].as_f64(), Some(-0.5));
    assert_eq!(coordinate["rotation"].as_f64(), Some(30.0));
    assert_eq!(coordinate["scale_x"].as_f64(), Some(2.0));
    assert_eq!(coordinate["scale_y"].as_f64(), Some(0.5));
}

#[test]
fn legacy_rings_graph_gets_explicit_thickness_when_loaded_in_ui() {
    use photocraft_doc::graph::{NodeGraph, NodeOp};
    let doc: NodeGraph =
        serde_json::from_str(r#"{"nodes":[{"op":{"Texture":{"kind":"rings","scale":32.0,"seed":1,"z":0.0,"settings":{"gap":0.25}}}}],"output":0}"#).unwrap();
    assert!(matches!(&doc.nodes[0].op, NodeOp::Texture { settings, .. } if settings.ring_thickness.is_none()));
    let mut graph = Graph::default();
    graph.load(&doc);
    assert_eq!(graph.nodes[0].params["gap"], 0.25);
    assert_eq!(graph.nodes[0].params["ring_thickness"], 0.75);
}

#[test]
fn ramp_add_select_drag_remove_and_order_are_consistent() {
    use super::{add_ramp_stop, move_ramp_stop, nearest_ramp_stop, normalize_ramp_stops, ramp_handle_x, ramp_position_at_x, remove_selected_ramp_stop};
    use photocraft_doc::graph::{ColorRampSettings, ColorRampStop};

    let mut ramp = ColorRampSettings {
        stops: vec![
            ColorRampStop { position: 0.0, color: [1.0, 0.0, 0.0, 1.0] },
            ColorRampStop { position: 0.25, color: [0.0, 1.0, 0.0, 1.0] },
            ColorRampStop { position: 0.75, color: [0.0, 0.0, 1.0, 1.0] },
            ColorRampStop { position: 1.0, color: [1.0, 1.0, 1.0, 1.0] },
        ],
        interpolation: "linear".into(),
        reverse: false,
    };
    let mut selected = Some(1);
    let moved = move_ramp_stop(&mut ramp, selected, 0.6);
    assert_eq!(moved, Some(1), "dragged stop keeps selection after sorting");
    assert_eq!(ramp.stops.iter().map(|s| s.position).collect::<Vec<_>>(), vec![0.0, 0.6, 0.75, 1.0]);
    assert_eq!(ramp.stops[1].color, [0.0, 1.0, 0.0, 1.0], "only the dragged stop changed");
    assert_eq!(ramp.stops[2].color, [0.0, 0.0, 1.0, 1.0], "neighbour colour untouched");
    selected = moved;

    let clamped = move_ramp_stop(&mut ramp, selected, 1.5);
    assert_eq!(clamped, Some(2));
    assert_eq!(ramp.stops[2].position, 1.0, "positions clamp to 1");
    assert!(ramp.stops.windows(2).all(|pair| pair[0].position <= pair[1].position));
    assert_eq!(ramp.stops[2].color, [0.0, 1.0, 0.0, 1.0], "selection follows the clamped stop");
    selected = clamped;

    let clamped_low = move_ramp_stop(&mut ramp, selected, -0.5);
    assert_eq!(clamped_low, Some(1), "equal positions keep stable order and selection");
    assert_eq!(ramp.stops[1].position, 0.0, "positions clamp to 0");
    assert_eq!(ramp.stops[1].color, [0.0, 1.0, 0.0, 1.0]);

    let added = add_ramp_stop(&mut ramp, 0.4);
    assert_eq!(added, Some(2));
    assert_eq!(ramp.stops.len(), 5);
    assert_eq!(ramp.stops[2].position, 0.4);
    assert!(ramp.stops.windows(2).all(|pair| pair[0].position <= pair[1].position));

    let after_remove = remove_selected_ramp_stop(&mut ramp, added);
    assert_eq!(after_remove, Some(2));
    assert_eq!(ramp.stops.len(), 4);
    assert!(ramp.stops.iter().all(|s| s.position != 0.4));

    // Invalid and unsorted state normalizes safely instead of panicking or keeping stale selection.
    let selected = normalize_ramp_stops(&mut ramp, Some(99));
    assert_eq!(selected, None);
    assert!(ramp.stops.windows(2).all(|pair| pair[0].position <= pair[1].position));

    // Positions map to and from UI x coordinates consistently.
    let (left, width) = (20.0_f32, 200.0_f32);
    for position in [0.0, 0.25, 0.6, 1.0] {
        let x = ramp_handle_x(position, left, width);
        assert!((x - (left + width * position)).abs() < 1e-4);
        assert!((ramp_position_at_x(x, left, width) - position).abs() < 1e-5);
    }
    assert_eq!(nearest_ramp_stop(&ramp, ramp_handle_x(0.75, left, width) + 3.0, left, width, None, 8.0), Some(2));
    assert_eq!(nearest_ramp_stop(&ramp, left + width * 0.5, left, width, None, 8.0), None, "empty bar area adds a stop");
    assert_eq!(
        nearest_ramp_stop(&ramp, ramp_handle_x(0.0, left, width) + 2.0, left, width, Some(1), 8.0),
        Some(1),
        "overlapping handles keep the selected one"
    );
}


#[test]
fn mouse_wheel_scrolls_tall_texture_node_properties() {
    use egui::accesskit::Role;
    use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, TouchPhase, vec2};
    use egui_kittest::kittest::Queryable;
    use serde_json::json;

    let mut app = crate::PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    app.background_jobs = false;
    app.run("file.new", json!({ "width": 16, "height": 16 })).unwrap();
    app.run(
        "layer.setNodes",
        json!({
            "nodes": [
                { "op": "source" },
                { "op": "source" },
                { "op": "texture", "kind": "perlin" }
            ],
            "output": 2
        }),
    )
    .unwrap();
    let layer = app.session.active().and_then(|st| st.active_layer).expect("new document has an active layer");
    let graph_id = egui::Id::new(("vexel_graph", format!("{layer:?}")));
    app.ctx().data_mut(|d| d.insert_temp(graph_id.with("selected"), Some(2usize)));

    let mut h = egui_kittest::Harness::builder()
        .with_context(app.ctx().clone())
        .with_size(vec2(360.0, 180.0))
        .build_ui_state(
            |ui, app: &mut Box<crate::PhotocraftApp>| {
                super::docked_properties(app, ui);
            },
            app,
        );
    h.run_steps(2);

    let before = h.get_by_role_and_label(Role::Slider, "Rotation").rect();
    h.hover_at(before.center());
    h.run_steps(1);
    h.event(Event::MouseWheel {
        source: MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(4);

    let after = h.get_by_role_and_label(Role::Slider, "Rotation").rect();
    assert!(after.top() < before.top() - 1.0, "wheel down must scroll properties content upward: {before:?} -> {after:?}");
}
