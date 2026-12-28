//! VEXEL: the node graph stored on each layer.
use crate::Adjustment;

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub enum NodeOp {
    /// The layer's original pixels.
    Source,
    Adjust(Adjustment),
    /// Puts `top` over `input`.
    Merge { opacity: f32 },
}

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub struct GraphNode {
    pub op: NodeOp,
    /// Index of the node feeding this one.
    pub input: Option<usize>,
    /// Second input, used by Merge.
    pub top: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub struct NodeGraph {
    pub nodes: Vec<GraphNode>,
    /// The node connected to Output.
    pub output: Option<usize>,
}

impl NodeGraph {
    /// No graph: the layer draws as normal.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}
