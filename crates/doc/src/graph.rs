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
    /// Normalized UV coordinates for the current 2D document canvas.
    /// The transform defaults to identity so older saved nodes keep their output.
    TextureCoordinate {
        #[serde(default = "default_coordinate")]
        coordinate: String,
        #[serde(default)]
        x: f32,
        #[serde(default)]
        y: f32,
        #[serde(default)]
        rotation: f32,
        #[serde(default = "default_transform_scale")]
        scale_x: f32,
        #[serde(default = "default_transform_scale")]
        scale_y: f32,
    },
    /// Affine transform of a normalized coordinate input (RG channels).
    Mapping {
        x: f32,
        y: f32,
        rotation: f32,
        scale_x: f32,
        scale_y: f32,
        aspect_ratio: f32,
    },
    /// Maps the input luminance through an editable colour ramp.
    ColorRamp {
        #[serde(default)]
        settings: ColorRampSettings,
    },
    /// Invert node, invert the input image.
    Invert,
}

fn default_coordinate() -> String {
    "uv".into()
}

fn default_transform_scale() -> f32 {
    1.0
}

/// Colour stops and interpolation for a Color Ramp node.
#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ColorRampSettings {
    /// Sorted by position when evaluated; input accepts any order.
    pub stops: Vec<ColorRampStop>,
    /// linear, constant or smooth.
    pub interpolation: String,
    pub reverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, craft_ui_macros::PlainData, serde::Serialize, serde::Deserialize)]
pub struct ColorRampStop {
    pub position: f32,
    /// Linear RGBA components in 0..=1.
    pub color: [f32; 4],
}

impl Default for ColorRampSettings {
    fn default() -> Self {
        Self {
            stops: vec![
                ColorRampStop { position: 0.0, color: [0.0, 0.0, 0.0, 1.0] },
                ColorRampStop { position: 1.0, color: [1.0, 1.0, 1.0, 1.0] },
            ],
            interpolation: "linear".into(),
            reverse: false,
        }
    }
}

impl ColorRampSettings {
    /// Normalize, clamp and sort stops once for per-pixel sampling.
    pub fn prepare_stops(&self) -> Vec<(f32, [f32; 4])> {
        let fallback = Self::default();
        let source = if self.stops.is_empty() { &fallback.stops } else { &self.stops };
        let mut stops: Vec<(f32, [f32; 4])> = source
            .iter()
            .map(|stop| {
                let p = if stop.position.is_finite() { stop.position.clamp(0.0, 1.0) } else { 0.0 };
                let c = std::array::from_fn(|i| if stop.color[i].is_finite() { stop.color[i].clamp(0.0, 1.0) } else { 0.0 });
                (p, c)
            })
            .collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        stops
    }

    /// Sample an already prepared stop list. Used by the evaluator so a ramp is sorted once
    /// per node evaluation instead of once per pixel.
    pub fn sample_prepared(&self, mut t: f32, stops: &[(f32, [f32; 4])]) -> [f32; 4] {
        if stops.is_empty() {
            return self.sample_prepared(t, &Self::default().prepare_stops());
        }
        if !t.is_finite() {
            t = 0.0;
        }
        t = t.clamp(0.0, 1.0);
        if self.reverse {
            t = 1.0 - t;
        }
        if stops.len() == 1 {
            return stops[0].1;
        }
        let mode = self.interpolation.as_str();
        if mode == "constant" {
            return stops.iter().take_while(|(p, _)| *p <= t).last().unwrap_or(&stops[0]).1;
        }
        let right = stops.iter().position(|(p, _)| *p > t);
        let Some(right) = right else { return stops[stops.len() - 1].1 };
        if right == 0 {
            return stops[0].1;
        }
        let (p0, c0) = stops[right - 1];
        let (p1, c1) = stops[right];
        let mut u = if (p1 - p0).abs() < f32::EPSILON { 1.0 } else { (t - p0) / (p1 - p0) };
        if mode == "smooth" {
            u = u * u * (3.0 - 2.0 * u);
        }
        std::array::from_fn(|i| c0[i] + (c1[i] - c0[i]) * u)
    }

    /// Sample the ramp at normalized input luminance. Invalid values and an empty stop list
    /// fall back to a deterministic black-to-white ramp.
    pub fn sample(&self, t: f32) -> [f32; 4] {
        self.sample_prepared(t, &self.prepare_stops())
    }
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
    /// Concentric Rings only: visible ring width in pattern-space units.
    /// Older saved nodes omit this; `effective_ring_thickness` derives their legacy width from `gap`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring_thickness: Option<f32>,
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
            ring_thickness: Some(0.92),
            stripe_width: 0.08,
            brick_width: 1.0,
            row_offset: 0.5,
            variation: 0.0,
            randomness: 1.0,
            edges: false,
        }
    }
}

impl TextureSettings {
    /// Ring width used by the evaluator. Explicit values are clamped to the supported range;
    /// nodes saved before `ring_thickness` existed keep their old visible width (`1 - gap`).
    pub fn effective_ring_thickness(&self) -> f32 {
        match self.ring_thickness {
            Some(thickness) if thickness.is_finite() => thickness.clamp(0.0, 2.0),
            Some(_) => 0.0,
            None => {
                let gap = if self.gap.is_finite() { self.gap.max(0.0) } else { 0.0 };
                (1.0 - gap).clamp(0.0, 2.0)
            }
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

#[cfg(test)]
mod color_ramp_tests {
    use super::{ColorRampSettings, ColorRampStop};

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} != {b}");
    }

    #[test]
    fn default_ramp_maps_endpoints_and_midpoint() {
        let ramp = ColorRampSettings::default();
        assert_eq!(ramp.sample(0.0), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(ramp.sample(1.0), [1.0, 1.0, 1.0, 1.0]);
        let mid = ramp.sample(0.5);
        close(mid[0], 0.5);
        close(mid[3], 1.0);
    }

    #[test]
    fn custom_stops_interpolate_linear_constant_and_smooth() {
        let mut ramp = ColorRampSettings::default();
        ramp.stops = vec![
            ColorRampStop { position: 0.0, color: [1.0, 0.0, 0.0, 1.0] },
            ColorRampStop { position: 0.5, color: [0.0, 1.0, 0.0, 1.0] },
            ColorRampStop { position: 1.0, color: [0.0, 0.0, 1.0, 1.0] },
        ];
        let linear = ramp.sample(0.25);
        close(linear[0], 0.5);
        close(linear[1], 0.5);
        ramp.interpolation = "constant".into();
        assert_eq!(ramp.sample(0.49), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(ramp.sample(0.5), [0.0, 1.0, 0.0, 1.0]);
        ramp.interpolation = "smooth".into();
        let smooth = ramp.sample(0.125);
        close(smooth[0], 0.84375);
        close(smooth[1], 0.15625);
    }

    #[test]
    fn reverse_and_out_of_range_inputs_are_stable() {
        let mut ramp = ColorRampSettings::default();
        ramp.reverse = true;
        assert_eq!(ramp.sample(-4.0), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(ramp.sample(9.0), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(ramp.sample(f32::NAN), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn empty_or_invalid_stops_fall_back_safely() {
        let mut ramp = ColorRampSettings { stops: Vec::new(), ..ColorRampSettings::default() };
        assert_eq!(ramp.sample(0.5), [0.5, 0.5, 0.5, 1.0]);
        ramp.stops = vec![ColorRampStop { position: f32::NAN, color: [f32::NAN, 2.0, -1.0, 0.5] }];
        let value = ramp.sample(0.7);
        assert_eq!(value, [0.0, 1.0, 0.0, 0.5]);
    }

    #[test]
    fn duplicate_and_nearly_identical_positions_sample_without_panicking() {
        let ramp = ColorRampSettings {
            stops: vec![
                ColorRampStop { position: 0.0, color: [0.0, 0.0, 0.0, 1.0] },
                ColorRampStop { position: 0.5, color: [1.0, 0.0, 0.0, 1.0] },
                ColorRampStop { position: 0.5, color: [0.0, 1.0, 0.0, 1.0] },
                ColorRampStop { position: 0.5 + f32::EPSILON, color: [0.0, 0.0, 1.0, 1.0] },
                ColorRampStop { position: 1.0, color: [1.0, 1.0, 1.0, 1.0] },
            ],
            interpolation: "smooth".into(),
            reverse: false,
        };
        for t in [0.0, 0.499, 0.5, 0.500_001, 0.500_01, 1.0] {
            let sample = ramp.sample(t);
            assert!(sample.iter().all(|value| value.is_finite()), "non-finite sample at {t}");
        }
        assert_eq!(ramp.sample(0.5), [0.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn older_saved_ramps_still_load_with_existing_defaults() {
        let old = r#"{"stops":[{"position":0.0,"color":[1.0,0.0,0.0,1.0]},{"position":1.0,"color":[0.0,0.0,1.0,1.0]}]}"#;
        let ramp: ColorRampSettings = serde_json::from_str(old).unwrap();
        assert_eq!(ramp.stops.len(), 2);
        assert_eq!(ramp.interpolation, "linear");
        assert!(!ramp.reverse);
        assert_eq!(ramp.sample(0.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(ramp.sample(1.0), [0.0, 0.0, 1.0, 1.0]);

        let legacy_empty: ColorRampSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy_empty, ColorRampSettings::default());
    }
}

#[cfg(test)]
mod coordinate_node_serialization_tests {
    use super::NodeOp;

    #[test]
    fn texture_coordinate_and_mapping_round_trip_all_settings() {
        let coordinate = NodeOp::TextureCoordinate {
            coordinate: "uv".into(),
            x: 0.25,
            y: -0.5,
            rotation: 30.0,
            scale_x: 2.0,
            scale_y: 0.5,
        };
        let decoded: NodeOp = serde_json::from_str(&serde_json::to_string(&coordinate).unwrap()).unwrap();
        assert_eq!(decoded, coordinate);

        let mapping = NodeOp::Mapping {
            x: 0.25,
            y: -0.5,
            rotation: 30.0,
            scale_x: 2.0,
            scale_y: 0.5,
            aspect_ratio: 1.5,
        };
        let decoded: NodeOp = serde_json::from_str(&serde_json::to_string(&mapping).unwrap()).unwrap();
        assert_eq!(decoded, mapping);
    }

    #[test]
    fn older_texture_coordinates_load_with_identity_transform() {
        let legacy: NodeOp = serde_json::from_str(r#"{"TextureCoordinate":{"coordinate":"uv"}}"#).unwrap();
        assert_eq!(
            legacy,
            NodeOp::TextureCoordinate {
                coordinate: "uv".into(),
                x: 0.0,
                y: 0.0,
                rotation: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
            }
        );
    }
}

#[cfg(test)]
mod ring_settings_tests {
    use super::TextureSettings;

    #[test]
    fn ring_thickness_and_gap_serialize_independently() {
        let settings = TextureSettings { gap: 0.2, ring_thickness: Some(0.4), ..TextureSettings::default() };
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains("\"ring_thickness\":0.4"));
        assert!(json.contains("\"gap\":0.2"));
        let decoded: TextureSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, settings);
        assert_eq!(decoded.effective_ring_thickness(), 0.4);
    }

    #[test]
    fn legacy_rings_without_thickness_keep_old_gap_derived_width() {
        let legacy: TextureSettings = serde_json::from_str(r#"{"gap":0.25}"#).unwrap();
        assert_eq!(legacy.ring_thickness, None);
        assert!((legacy.effective_ring_thickness() - 0.75).abs() < 1e-6);

        let resaved = serde_json::to_string(&legacy).unwrap();
        assert!(!resaved.contains("ring_thickness"), "legacy sentinel stays omitted until edited");
        let decoded: TextureSettings = serde_json::from_str(&resaved).unwrap();
        assert_eq!(decoded, legacy);
    }

    #[test]
    fn new_rings_default_to_thickness_092_and_gap_008() {
        let settings = TextureSettings::default();
        assert_eq!(settings.gap, 0.08);
        assert_eq!(settings.ring_thickness, Some(0.92));
    }
}
