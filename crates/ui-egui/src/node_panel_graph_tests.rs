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

