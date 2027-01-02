//! VEXEL: the node graph stored on each layer.
use crate::Adjustment;

/// Stride used to encode RGB Split's selected output in a graph connection.
/// A plain node reference is `index`; Red, Green and Blue are `index + stride * 1..=3`.
pub const OUTPUT_CHANNEL_STRIDE: usize = 10_000;
/// Channel selector for a node's explicit Mask output.
pub const MASK_OUTPUT_CHANNEL: usize = 4;


#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub enum NodeOp {
    /// The layer's original pixels.
    Source,
    Adjust(Adjustment),
    /// Puts `top` over `input`.
    Merge { opacity: f32 },
    /// Turns its input into a black and white mask signal.
    /// This is intended for mask sockets and therefore exposes a Mask output.
    ToMask,
    /// Converts the input image to grayscale while keeping it an Image output.
    BlackWhite,
    /// Move, rotate (degrees) and scale about the centre of a `width` x `height` canvas.
    Transform { x: f32, y: f32, angle: f32, scale: f32, width: f32, height: f32 },
    /// One colour channel as grey: 0 red, 1 green, 2 blue.
    Channel { channel: usize },
    /// Exposes the incoming image as three independently selectable channel outputs.
    RgbSplit,
    /// Black to white between two points, in document pixels. Has no input.
    Gradient { x0: f32, y0: f32, x1: f32, y1: f32, radial: bool },
    /// Blur the input with a selectable kernel: fast, gaussian, or box.
    Blur { radius: f32, mode: String, quality: u8 },
    /// Procedural image generator. `kind` selects the texture algorithm.
    Texture {
        kind: String,
        scale: f32,
        seed: u32,
        z: f32,
        /// Fine controls. Older projects get the default settings.
        #[serde(default)]
        settings: TextureSettings,
    },
    /// Invert node, invert the input image.
    Invert,
}

/// The fine controls shared by the procedural textures.
#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureSettings {
    pub x: f32,
    pub y: f32,
    pub rotation: f32,
    pub stretch: f32,
    pub detail: f32,
    pub roughness: f32,
    pub distortion: f32,
    pub contrast: f32,
    pub gap: f32,
    /// Stripe Pattern only: visible stripe width in pattern-space units.
    pub stripe_width: f32,
    pub brick_width: f32,
    pub row_offset: f32,
    pub variation: f32,
    pub randomness: f32,
    /// Voronoi only: show the borders between cells.
    pub edges: bool,
}

impl Default for TextureSettings {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            stretch: 1.0,
            detail: 4.0,
            roughness: 0.5,
            distortion: 0.0,
            contrast: 1.0,
            gap: 0.08,
            stripe_width: 0.08,
            brick_width: 1.0,
            row_offset: 0.5,
            variation: 0.0,
            randomness: 1.0,
            edges: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub struct GraphNode {
    pub op: NodeOp,
    /// Encoded reference to the node feeding this one. Plain references are node indices;
    /// RGB Split channel references include `OUTPUT_CHANNEL_STRIDE` in the high digits.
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
    /// Encoded node reference connected to the Image input on Output.
    pub output: Option<usize>,
    /// Optional encoded node reference connected to the Mask input on Output.
    /// `default` keeps older project files compatible.
    #[serde(default)]
    pub output_mask: Option<usize>,
}

impl NodeGraph {
    /// Nothing to run (no graph, or the layer wired straight to Output): draw the layer as normal.
    pub fn is_empty(&self) -> bool {
        (self.nodes.is_empty() && self.output_mask.is_none())
            || (self.output == Some(0)
                && self.output_mask.is_none()
                && matches!(self.nodes.first(), Some(n) if n.op == NodeOp::Source))
    }
}