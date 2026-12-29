//! VEXEL: the node graph stored on each layer.
use crate::Adjustment;

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub enum NodeOp {
    /// The layer's original pixels.
    Source,
    Adjust(Adjustment),
    /// Puts `top` over `input`.
    Merge { opacity: f32 },
    /// Turns its input into a black and white mask.
    ToMask,
}

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub struct GraphNode {
    pub op: NodeOp,
    /// Index of the node feeding this one.
    pub input: Option<usize>,
    /// Second input, used by Merge.
    pub top: Option<usize>,
    /// Where this node applies: white = fully, black = not at all.
    #[serde(default)]
    pub mask: Option<usize>,
    /// Disabled: the input passes through unchanged.
    #[serde(default)]
    pub off: bool,
    /// Sticky note text; empty for other nodes.
    #[serde(default)]
    pub note: String,
    /// Sticky note size, colours and alignment, as JSON.
    #[serde(default)]
    pub style: String,
    /// The editor group this node is in, as JSON. Does not affect the picture.
    #[serde(default)]
    pub group: String,
}

#[derive(Clone, Debug, Default, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub struct NodeGraph {
    pub nodes: Vec<GraphNode>,
    /// The node connected to Output.
    pub output: Option<usize>,
}

impl NodeGraph {
    /// Nothing to run (no graph, or the layer wired straight to Output): draw the layer as normal.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() || (self.output == Some(0) && matches!(self.nodes.first(), Some(n) if n.op == NodeOp::Source))
    }
}
