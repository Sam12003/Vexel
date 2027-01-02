//! VEXEL: runs a layer's node graph, working backwards from Output.
use crate::ctx::Ctx;
use crate::{Buffer, BufferAlloc};
use craft_cms::math::invert;
use photocraft_color::blend::BlendMode;
use photocraft_doc::Layer;
use photocraft_doc::graph::{MASK_OUTPUT_CHANNEL, NodeOp, OUTPUT_CHANNEL_STRIDE};

/// Concentric Rings in pattern-space units. A ring occupies `thickness` after an empty `gap`;
/// the legacy settings (no explicit thickness) derive `thickness = 1 - gap`, so period is 1
/// and the visible band stays at the same radial phase as before.
fn ring_pattern(ring: f32, thickness: f32, gap: f32) -> f32 {
    let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    let thickness = if thickness.is_finite() { thickness.clamp(0.0, 2.0) } else { 0.0 };
    if thickness <= 0.0 {
        return 0.0;
    }
    let period = thickness + gap;
    if period <= 0.0 {
        return 0.0;
    }
    if ring.rem_euclid(period) >= gap { 1.0 } else { 0.0 }
}

pub(crate) fn evaluate<A: BufferAlloc>(layer: &Layer, source: &Buffer, cx: &Ctx, alloc: &A) -> Result<Buffer, A::Error> {
    let count = layer.nodes.nodes.len();
    // Each node can be evaluated as its normal Image output or as one of the
    // three channel outputs exposed by an RGB Split node.
    // Channels 0..=3 are the normal image and RGB outputs; the shared mask
    // channel is the explicit Mask output used by mask sockets.
    let mut done: Vec<[Option<Buffer>; 5]> =
        (0..count).map(|_| std::array::from_fn(|_| None)).collect();
    let mut visiting = vec![[false; 5]; count];
    let mut output = match layer.nodes.output {
        Some(i) => run(i, layer, source, cx, alloc, &mut done, &mut visiting)?,
        None => alloc.filled(source.rect, [0.0; 4])?, // nothing connected
    };

    // Output's mask is applied once, after the complete image branch has been evaluated.
    // Keeping this separate from per-node masks makes the final layer mask predictable.
    if let Some(mask_node) = layer.nodes.output_mask {
        let mask = run(mask_node, layer, source, cx, alloc, &mut done, &mut visiting)?;
        let explicit_mask = mask_node / OUTPUT_CHANNEL_STRIDE == MASK_OUTPUT_CHANNEL;
        for (pixel, mask_pixel) in output.px.iter_mut().zip(&mask.px) {
            let value = if explicit_mask { mask_pixel[0] } else { 0.299 * mask_pixel[0] + 0.587 * mask_pixel[1] + 0.114 * mask_pixel[2] };
            pixel[3] *= value.clamp(0.0, 1.0) * mask_pixel[3];
        }
    }

    Ok(output)
}

fn run<A: BufferAlloc>(
    i: usize,
    layer: &Layer,
    source: &Buffer,
    cx: &Ctx,
    alloc: &A,
    done: &mut [[Option<Buffer>; 5]],
    visiting: &mut [[bool; 5]],
) -> Result<Buffer, A::Error> {
    // Encoded source references use the node index in the low digits and
    // (1, 2, 3) in the high digits for Red, Green and Blue respectively.
    let output_channel = i / OUTPUT_CHANNEL_STRIDE;
    let node_index = i % OUTPUT_CHANNEL_STRIDE;

    // Older graphs used a plain image index for mask links, so those continue
    // through channel 0 and are converted at the receiving mask application.
    if output_channel > MASK_OUTPUT_CHANNEL || node_index >= layer.nodes.nodes.len() {
        return alloc.filled(source.rect, [0.0; 4]);
    }

    // Cache and cycle detection are per output, not merely per node. This is
    // important because Red, Green and Blue may all be used by separate branches.
    if let Some(Some(result)) = done[node_index].get(output_channel) {
        return alloc.clone(result);
    }
    if visiting[node_index][output_channel] {
        return alloc.filled(source.rect, [0.0; 4]);
    }
    visiting[node_index][output_channel] = true;

    let Some(node) = layer.nodes.nodes.get(node_index) else {
        visiting[node_index][output_channel] = false;
        return alloc.filled(source.rect, [0.0; 4]);
    };
    // Inputs first, then this node's own job
    let mut result = match (&node.op, node.input) {
        (NodeOp::Source, _) => alloc.clone(source)?,
        (&NodeOp::Gradient { x0, y0, x1, y1, radial }, _) => {
            let mut picture = alloc.filled(source.rect, [0.0; 4])?;
            let width = source.rect.width() as usize;

            // The direction of the gradient, from start to end
            let (dx, dy) = (x1 - x0, y1 - y0);
            let length_squared = (dx * dx + dy * dy).max(1.0);

            for (index, pixel) in picture.px.iter_mut().enumerate() {
                // Position in the document, not just inside this tile
                let x = (source.rect.x0 + (index % width.max(1)) as i32) as f32 + 0.5 - x0;
                let y = (source.rect.y0 + (index / width.max(1)) as i32) as f32 + 0.5 - y0;

                let amount = if radial {
                    ((x * x + y * y) / length_squared).sqrt()
                } else {
                    (x * dx + y * dy) / length_squared
                };

                let grey = amount.clamp(0.0, 1.0);
                *pixel = [grey, grey, grey, 1.0];
            }
            picture
        }
        (_, Some(from)) => run(from, layer, source, cx, alloc, done, visiting)?,
        (_, None) => alloc.filled(source.rect, [0.0; 4])?,
    };
    match &node.op {
        _ if node.off => {}
        NodeOp::Source | NodeOp::Gradient { .. } | NodeOp::RgbSplit => {}
        &NodeOp::Channel { channel } => {
            for p in &mut result.px {
                let value = p[channel.min(2)];
                *p = [value, value, value, p[3]];
            }
        }
        &NodeOp::Transform { x, y, angle, scale, width, height } => {
            // A transform that changes nothing costs nothing.
            let unchanged = x == 0.0 && y == 0.0 && angle == 0.0 && scale == 1.0;

            if !unchanged {
                // Keep the original picture to read from, while we write the new one.
                let input = alloc.clone(&result)?;
                let area = input.rect;
                let row = (area.width() as usize).max(1);

                // Worked out once, instead of once for every pixel.
                let (sin, cos) = angle.to_radians().sin_cos();
                let scale = scale.max(0.01);
                let (cx, cy) = (width / 2.0, height / 2.0);

                // Split the picture into blocks and give them to all CPU cores.
                const BLOCK: usize = 16 * 1024;

                crate::par::for_each_chunk(&mut result.px[..], BLOCK, |block, pixels| {
                    for (offset, pixel) in pixels.iter_mut().enumerate() {
                        let index = block * BLOCK + offset;

                        // Where this pixel comes from: undo the move, rotation and scale.
                        let px = (area.x0 + (index % row) as i32) as f32 + 0.5 - cx - x;
                        let py = (area.y0 + (index / row) as i32) as f32 + 0.5 - cy - y;
                        let sx = ((px * cos + py * sin) / scale + cx).floor() as i32;
                        let sy = ((py * cos - px * sin) / scale + cy).floor() as i32;

                        let inside = sx >= area.x0 && sx < area.x1 && sy >= area.y0 && sy < area.y1;
                        *pixel = if inside { input.get(sx, sy) } else { [0.0; 4] };
                    }
                });
            }
        }
        NodeOp::Adjust(adj) => match node.mask {
            None => cx.apply_layer_adjustment(layer.id, adj, &mut result),
            Some(from) => {
                let mask = run(from, layer, source, cx, alloc, done, visiting)?;
                let before = alloc.clone(&result)?;
                cx.apply_layer_adjustment(layer.id, adj, &mut result);
                // Blend between untouched and adjusted by the mask
                for ((out, old), m) in result.px.iter_mut().zip(&before.px).zip(&mask.px) {
                    let brightness = 0.299 * m[0] + 0.587 * m[1] + 0.114 * m[2];
                    let amount = brightness.clamp(0.0, 1.0) * m[3];
                    for (o, b) in out.iter_mut().zip(old) {
                        *o = b + (*o - b) * amount;
                    }
                }
            }
        },

        NodeOp::Blur { radius, mode, quality } => {
            let r = radius.round().clamp(0.0, 100.0) as i32;
            if r > 0 {
                let input = alloc.clone(&result)?;
                let rect = input.rect;
                let passes = if mode == "fast" { (*quality).clamp(1, 3) as usize } else { 1 };

                // How much each neighbour counts. Gaussian favours the close ones.
                let sigma = (r as f32 / 2.0).max(0.5);
                let weights: Vec<f32> = (-r..=r)
                    .map(|d| if mode == "gaussian" { (-0.5 * (d as f32 / sigma).powi(2)).exp() } else { 1.0 })
                    .collect();

                let mut current = input;

                for _ in 0..passes {
                    // Blur left-to-right first, then top-to-bottom.
                    let mut across = alloc.filled(rect, [0.0; 4])?;
                    blur_pass(&current, &mut across, &weights, (1, 0));

                    let mut down = alloc.filled(rect, [0.0; 4])?;
                    blur_pass(&across, &mut down, &weights, (0, 1));

                    current = down;
                }

                result = current;
            }
        }
        NodeOp::Texture { kind, scale, seed, z, settings: s } => {
            let rect = result.rect;
            let width = rect.width() as usize;
            let scale = scale.max(0.001);
            let coordinate_input = node.input.is_some_and(|from| coordinate_source(from, layer));
            let coordinates = coordinate_input.then(|| alloc.clone(&result)).transpose()?;
            fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
                let mut n = (x as u32).wrapping_mul(0x8da6_b343)
                    ^ (y as u32).wrapping_mul(0xd816_3841)
                    ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ seed;
                n ^= n >> 13; n = n.wrapping_mul(0x85eb_ca6b); n ^= n >> 16;
                n as f32 / u32::MAX as f32
            }
            fn smooth_noise(x: f32, y: f32, z: f32, seed: u32) -> f32 {
                let (ix, iy, iz) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
                // `x - x.floor()` stays between 0 and 1 for negative numbers too
                let (fx, fy, fz) = (x - x.floor(), y - y.floor(), z - z.floor());
                let fade = |v: f32| v * v * v * (v * (v * 6.0 - 15.0) + 10.0);
                let (u, v, w) = (fade(fx), fade(fy), fade(fz));
                let grad = |gx: i32, gy: i32, gz: i32, dx: f32, dy: f32, dz: f32| {
                    let h = (hash3(gx, gy, gz, seed) * 12.0) as u32;
                    let (a, b) = match h % 12 {
                        0 => (dx, dy), 1 => (-dx, dy), 2 => (dx, -dy), 3 => (-dx, -dy),
                        4 => (dx, dz), 5 => (-dx, dz), 6 => (dx, -dz), 7 => (-dx, -dz),
                        8 => (dy, dz), 9 => (-dy, dz), 10 => (dy, -dz), _ => (-dy, -dz),
                    };
                    a + b
                };
                let mut corners = [[[0.0_f32; 2]; 2]; 2];
                for dz in 0..=1 { for dy in 0..=1 { for dx in 0..=1 {
                    corners[dz as usize][dy as usize][dx as usize] =
                        grad(ix+dx, iy+dy, iz+dz, fx-dx as f32, fy-dy as f32, fz-dz as f32);
                }}}
                let lerp = |a: f32, b: f32, t: f32| a + (b-a)*t;
                let x00 = lerp(corners[0][0][0], corners[0][0][1], u);
                let x10 = lerp(corners[0][1][0], corners[0][1][1], u);
                let x01 = lerp(corners[1][0][0], corners[1][0][1], u);
                let x11 = lerp(corners[1][1][0], corners[1][1][1], u);
                ((lerp(lerp(x00, x10, v), lerp(x01, x11, v), w) * 0.5) + 0.5).clamp(0.0, 1.0)
            }
            let (sin, cos) = s.rotation.to_radians().sin_cos();
            let stretch = s.stretch.max(0.01);
            let octaves = s.detail.round().clamp(1.0, 8.0) as u32;

            // Several layers of noise: each one finer and (by "roughness") weaker.
            let layered = |x: f32, y: f32| {
                let (mut sum, mut strength, mut size, mut total) = (0.0, 1.0, 1.0, 0.0);

                for octave in 0..octaves {
                    sum += smooth_noise(x * size, y * size, *z, seed.wrapping_add(octave)) * strength;
                    total += strength;
                    strength *= s.roughness.clamp(0.01, 1.0);
                    size *= 2.0;
                }
                sum / total
            };

            for (index, pixel) in result.px.iter_mut().enumerate() {
                // 1. Where is this pixel in the texture? A connected coordinate branch
                // supplies normalized UV; otherwise retain the original document-pixel lookup.
                let (doc_x, doc_y) = match &coordinates {
                    Some(buffer) => {
                        let coordinate = buffer.px[index];
                        let [x, y] = document_from_uv([coordinate[0], coordinate[1]], cx.canvas);
                        (x, y)
                    }
                    None => (
                        (rect.x0 + (index % width.max(1)) as i32) as f32,
                        (rect.y0 + (index / width.max(1)) as i32) as f32,
                    ),
                };
                let dx = doc_x - s.x;
                let dy = doc_y - s.y;
                let mut x = (dx * cos + dy * sin) / (scale * stretch);
                let mut y = (dy * cos - dx * sin) / scale;

                // 2. Distortion pushes the position around with noise.
                if s.distortion > 0.0 {
                    x += (smooth_noise(x, y, 0.0, seed.wrapping_add(101)) - 0.5) * s.distortion;
                    y += (smooth_noise(x, y, 0.0, seed.wrapping_add(202)) - 0.5) * s.distortion;
                }

                // 3. The pattern itself.
                let raw = match kind.as_str() {
                    "stripe" => {
                        // Both dimensions use pattern-space units: width controls the
                        // visible line, gap controls only the empty distance after it.
                        let width = s.stripe_width.max(0.001);
                        let gap = s.gap.max(0.0);
                        let period = width + gap;
                        if x.rem_euclid(period) < width { 1.0 } else { 0.0 }
                    },
                    "checker" => if (x.floor() as i32 + y.floor() as i32).rem_euclid(2) == 0 { 1.0 } else { 0.0 },
                    "grid" => if x - x.floor() < s.gap || y - y.floor() < s.gap { 0.0 } else { 1.0 },
                    "rings" => {
                        let ring = (x * x + y * y).sqrt() * 0.5;
                        ring_pattern(ring, s.effective_ring_thickness(), s.gap)
                    }
                    "bricks" => {
                        let row = y.floor() as i32;
                        let along = x / s.brick_width.max(0.1) + if row.rem_euclid(2) == 0 { 0.0 } else { s.row_offset };
                        // The mortar is the same thickness in both directions
                        let mortar = along - along.floor() < s.gap / s.brick_width.max(0.1) || y - y.floor() < s.gap;

                        if mortar {
                            0.15
                        } else {
                            0.75 + (hash3(along.floor() as i32, row, 0, *seed) - 0.5) * s.variation
                        }
                    }
                    "tv_static" => hash3(x.floor() as i32, y.floor() as i32, 0, *seed),
                    "voronoi" => {
                        let (cx, cy) = (x.floor() as i32, y.floor() as i32);
                        let (mut first, mut second) = (10.0_f32, 10.0_f32);

                        for oy in -1..=1 {
                            for ox in -1..=1 {
                                let (px, py) = (cx + ox, cy + oy);
                                let fx = px as f32 + 0.5 + (hash3(px, py, 0, *seed) - 0.5) * s.randomness;
                                let fy = py as f32 + 0.5 + (hash3(px, py, 1, *seed) - 0.5) * s.randomness;
                                let distance = ((x - fx).powi(2) + (y - fy).powi(2)).sqrt();

                                if distance < first {
                                    second = first;
                                    first = distance;
                                } else if distance < second {
                                    second = distance;
                                }
                            }
                        }

                        if s.edges { (second - first) * 2.0 } else { first * 1.8 }
                    }
                    "noise3d" => smooth_noise(x, y, *z / scale, *seed),
                    _ => layered(x, y),
                };

                // 4. Contrast spreads the greys away from the middle.
                let value = ((raw - 0.5) * s.contrast + 0.5).clamp(0.0, 1.0);
                *pixel = [value, value, value, 1.0];
            }
        }

        NodeOp::TextureCoordinate { x, y, rotation, scale_x, scale_y, .. } => {
            let rect = result.rect;
            let row = rect.width().max(1) as usize;
            for (index, pixel) in result.px.iter_mut().enumerate() {
                let px = rect.x0 + (index % row) as i32;
                let py = rect.y0 + (index / row) as i32;
                let uv = map_coordinate(uv_at_pixel(px, py, cx.canvas), *x, *y, *rotation, *scale_x, *scale_y, 1.0);
                *pixel = [uv[0], uv[1], 0.0, 1.0];
            }
        }
        NodeOp::Mapping { x, y, rotation, scale_x, scale_y, aspect_ratio } => {
            if node.input.is_some() {
                for pixel in &mut result.px {
                    let [u, v] = map_coordinate(
                        [pixel[0], pixel[1]], *x, *y, *rotation, *scale_x, *scale_y, *aspect_ratio,
                    );
                    *pixel = [u, v, 0.0, 1.0];
                }
            }
        }
        NodeOp::ColorRamp { settings } => {
            let stops = settings.prepare_stops();
            for pixel in &mut result.px {
                let luminance = 0.299 * pixel[0] + 0.587 * pixel[1] + 0.114 * pixel[2];
                let output = settings.sample_prepared(luminance, &stops);
                let input_alpha = pixel[3];
                *pixel = [output[0], output[1], output[2], output[3] * input_alpha];
            }
        }
        NodeOp::Invert => {
            for pixel in &mut result.px {
                pixel[0] = 1.0 - pixel[0];
                pixel[1] = 1.0 - pixel[1];
                pixel[2] = 1.0 - pixel[2];
            
                // Preserve alpha.
            }
        }

        NodeOp::ToMask | NodeOp::BlackWhite => {
            for pixel in &mut result.px {
                let grey = 0.299 * pixel[0] + 0.587 * pixel[1] + 0.114 * pixel[2];
                *pixel = [grey, grey, grey, pixel[3]];
            }
        }
        NodeOp::Merge { opacity } => {
            if let Some(from) = node.top {
                let top = run(from, layer, source, cx, alloc, done, visiting)?;
                crate::composite::blend_into(&mut result, &top, BlendMode::Normal, *opacity);
            }
        }
    }
    // RGB outputs convert their selected component; the explicit Mask output
    // converts luminance so the graph's socket type matches its pixel signal.
    if output_channel == MASK_OUTPUT_CHANNEL {
        for pixel in &mut result.px {
            let value = 0.299 * pixel[0] + 0.587 * pixel[1] + 0.114 * pixel[2];
            *pixel = [value, value, value, pixel[3]];
        }
    } else if output_channel > 0 && !(node.off && matches!(&node.op, NodeOp::RgbSplit)) {
        let component = output_channel - 1;
        for pixel in &mut result.px {
            let value = pixel[component];
            *pixel = [value, value, value, pixel[3]];
        }
    }

    visiting[node_index][output_channel] = false;
    done[node_index][output_channel] = Some(alloc.clone(&result)?);
    Ok(result)
}

/// One blur direction. `step` is (1, 0) for sideways or (0, 1) for up and down.
fn blur_pass(input: &Buffer, output: &mut Buffer, weights: &[f32], step: (i32, i32)) {
    const BLOCK: usize = 8 * 1024;

    let area = input.rect;
    let row = (area.width() as usize).max(1);
    let radius = (weights.len() / 2) as i32;

    crate::par::for_each_chunk(&mut output.px[..], BLOCK, |block, pixels| {
        for (offset, pixel) in pixels.iter_mut().enumerate() {
            let index = block * BLOCK + offset;
            let x = area.x0 + (index % row) as i32;
            let y = area.y0 + (index / row) as i32;

            let mut colour = [0.0_f32; 3];
            let mut alpha = 0.0_f32;
            let mut total = 0.0_f32;

            for (k, weight) in weights.iter().enumerate() {
                let d = k as i32 - radius;
                let (sx, sy) = (x + d * step.0, y + d * step.1);

                if sx < area.x0 || sx >= area.x1 || sy < area.y0 || sy >= area.y1 {
                    continue;
                }

                let p = input.get(sx, sy);

                // Transparent pixels must not darken their neighbours,
                // so each colour counts only as much as it is visible.
                for c in 0..3 {
                    colour[c] += p[c] * p[3] * weight;
                }

                alpha += p[3] * weight;
                total += weight;
            }

            if alpha > 1e-6 {
                *pixel = [colour[0] / alpha, colour[1] / alpha, colour[2] / alpha, alpha / total];
            } else {
                *pixel = [0.0; 4];
            }
        }
    });
}

fn uv_at_pixel(x: i32, y: i32, canvas: photocraft_geom::Rect) -> [f32; 2] {
    let width = canvas.width().max(1) as f32;
    let height = canvas.height().max(1) as f32;
    [
        (x as f32 + 0.5 - canvas.x0 as f32) / width,
        (y as f32 + 0.5 - canvas.y0 as f32) / height,
    ]
}

fn document_from_uv(uv: [f32; 2], canvas: photocraft_geom::Rect) -> [f32; 2] {
    let width = canvas.width().max(1) as f32;
    let height = canvas.height().max(1) as f32;
    [
        canvas.x0 as f32 + uv[0] * width - 0.5,
        canvas.y0 as f32 + uv[1] * height - 0.5,
    ]
}

fn map_coordinate(
    uv: [f32; 2],
    x: f32,
    y: f32,
    rotation: f32,
    scale_x: f32,
    scale_y: f32,
    aspect_ratio: f32,
) -> [f32; 2] {
    let (sin, cos) = rotation.to_radians().sin_cos();
    let dx = (uv[0] - 0.5) * scale_x * aspect_ratio;
    let dy = (uv[1] - 0.5) * scale_y;
    let mapped_x = dx * cos - dy * sin;
    let mapped_y = dx * sin + dy * cos;
    [0.5 + mapped_x + x, 0.5 + mapped_y + y]
}

/// Whether a connection carries packed normalized coordinate data (R = u, G = v).
/// Only coordinate nodes and mappings qualify, so ordinary image inputs keep the texture's
/// original document-space mapping.
fn coordinate_source(reference: usize, layer: &Layer) -> bool {
    if reference / OUTPUT_CHANNEL_STRIDE != 0 {
        return false;
    }
    matches!(
        layer.nodes.nodes.get(reference % OUTPUT_CHANNEL_STRIDE).map(|node| &node.op),
        Some(NodeOp::TextureCoordinate { .. } | NodeOp::Mapping { .. })
    )
}

/// Works out which pixels we must prepare to draw one piece (`rect`) of the canvas.
///
/// Before, a Transform made every piece prepare the WHOLE canvas. Now we only add
/// the part of the canvas that the Transform will actually read from.
pub(crate) fn work_area(layer: &Layer, rect: photocraft_geom::Rect) -> photocraft_geom::Rect {
    use photocraft_geom::Rect;

    // Blur reads some pixels around the edge, so it needs a border.
    let mut border = 0_i32;

    for node in &layer.nodes.nodes {
        if let NodeOp::Blur { radius, .. } = &node.op {
            if !node.off {
                border = border.max(radius.ceil() as i32 * 3);
            }
        }
    }

    let grow = |r: Rect| Rect::new(r.x0 - border, r.y0 - border, r.x1 + border, r.y1 + border);
    let mut area = grow(rect);

    for node in &layer.nodes.nodes {
        let NodeOp::Transform { x, y, angle, scale, width, height } = node.op else { continue };

        if node.off {
            continue;
        }

        let (sin, cos) = angle.to_radians().sin_cos();
        let scale = scale.max(0.01);
        let (cx, cy) = (width / 2.0, height / 2.0);

        // Send the four corners of our piece backwards through the transform.
        let corners = [(area.x0, area.y0), (area.x1, area.y0), (area.x0, area.y1), (area.x1, area.y1)];

        let sources = corners.map(|(a, b)| {
            let px = a as f32 - cx - x;
            let py = b as f32 - cy - y;
            ((px * cos + py * sin) / scale + cx, (py * cos - px * sin) / scale + cy)
        });

        // The box around those corners, kept inside the canvas.
        let mut left = f32::MAX;
        let mut top = f32::MAX;
        let mut right = f32::MIN;
        let mut bottom = f32::MIN;

        for (sx, sy) in sources {
            left = left.min(sx);
            top = top.min(sy);
            right = right.max(sx);
            bottom = bottom.max(sy);
        }

        let left = left.floor().clamp(0.0, width) as i32;
        let top = top.floor().clamp(0.0, height) as i32;
        let right = right.ceil().clamp(0.0, width) as i32;
        let bottom = bottom.ceil().clamp(0.0, height) as i32;

        // Nothing to add if the transform reads only from outside the canvas.
        if right > left && bottom > top {
            area = Rect::new(area.x0.min(left), area.y0.min(top), area.x1.max(right), area.y1.max(bottom));
        }
    }

    grow(area)
}

/// Cuts the finished picture back to the piece being drawn.
pub(crate) fn crop<A: BufferAlloc>(picture: Buffer, rect: photocraft_geom::Rect, alloc: &A) -> Result<Buffer, A::Error> {
    if picture.rect == rect {
        return Ok(picture);
    }

    let mut out = alloc.filled(rect, [0.0; 4])?;
    let row = rect.width() as usize;

    for (index, pixel) in out.px.iter_mut().enumerate() {
        *pixel = picture.get(rect.x0 + (index % row.max(1)) as i32, rect.y0 + (index / row.max(1)) as i32);
    }

    Ok(out)
}

#[cfg(test)]
mod coordinate_tests {
    use super::{document_from_uv, map_coordinate, uv_at_pixel};
    use photocraft_geom::Rect;

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-5, "expected {expected}, got {actual}");
    }

    #[test]
    fn uv_uses_absolute_canvas_pixels_across_tiles() {
        let canvas = Rect::new(100, 200, 300, 400);
        let left = uv_at_pixel(149, 249, canvas);
        let right = uv_at_pixel(150, 249, canvas);
        close(left[0], 49.5 / 200.0);
        close(left[1], 49.5 / 200.0);
        close(right[0] - left[0], 1.0 / 200.0);
        close(right[1], left[1]);
        let corner = uv_at_pixel(299, 399, canvas);
        close(corner[0], 199.5 / 200.0);
        close(corner[1], 199.5 / 200.0);
    }

    #[test]
    fn connected_identity_coordinates_round_trip_document_pixels() {
        let canvas = Rect::new(100, 200, 300, 400);
        for (x, y) in [(100, 200), (149, 249), (299, 399)] {
            let uv = uv_at_pixel(x, y, canvas);
            let reconstructed = document_from_uv(uv, canvas);
            close(reconstructed[0], x as f32);
            close(reconstructed[1], y as f32);
        }
    }

    #[test]
    fn mapping_identity_offset_scale_aspect_and_rotation() {
        let identity = map_coordinate([0.2, 0.8], 0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        close(identity[0], 0.2);
        close(identity[1], 0.8);

        let offset = map_coordinate([0.5, 0.5], 0.25, -0.5, 0.0, 1.0, 1.0, 1.0);
        close(offset[0], 0.75);
        close(offset[1], 0.0);

        let scaled = map_coordinate([1.0, 1.0], 0.0, 0.0, 0.0, 2.0, 0.5, 1.0);
        close(scaled[0], 1.5);
        close(scaled[1], 0.75);

        let rotated = map_coordinate([1.0, 0.5], 0.0, 0.0, 90.0, 1.0, 1.0, 1.0);
        close(rotated[0], 0.5);
        close(rotated[1], 1.0);

        let aspect = map_coordinate([1.0, 0.5], 0.0, 0.0, 0.0, 1.0, 1.0, 2.0);
        close(aspect[0], 1.5);
        close(aspect[1], 0.5);
    }

    use super::{evaluate, ring_pattern};
    use crate::ctx::Ctx;
    use crate::{Buffer, InfallibleBufferAlloc, pattern};
    use photocraft_color::{ColorMode, PixelFormat, SampleType};
    use photocraft_doc::graph::{ColorRampSettings, GraphNode, NodeGraph, NodeOp, TextureSettings};
    use photocraft_doc::{Document, Layer};
    use photocraft_geom::Size;

    fn node(op: NodeOp, input: Option<usize>) -> GraphNode {
        GraphNode {
            op,
            input,
            top: None,
            mask: None,
            off: false,
            note: String::new(),
            style: String::new(),
            group: String::new(),
        }
    }

    fn texture_op(kind: &str, settings: TextureSettings) -> NodeOp {
        NodeOp::Texture { kind: kind.into(), scale: 32.0, seed: 1, z: 0.0, settings }
    }

    fn render_graph(graph: NodeGraph, canvas: Size, rect: Rect) -> Buffer {
        let doc = Document::new("coordinate-tests", canvas, ColorMode::Rgb, SampleType::U8);
        let patterns = pattern::PreparedPatterns::new(&[], pattern::PREPARED_PATTERN_BYTES);
        let cx = Ctx::for_doc(&doc, &patterns);
        let source = Buffer { rect, px: vec![[1.0; 4]; rect.width() as usize * rect.height() as usize] };
        let mut layer = Layer::raster("graph", PixelFormat::RGBA8);
        layer.nodes = graph;
        evaluate(&layer, &source, &cx, &InfallibleBufferAlloc).unwrap()
    }

    fn texture_graph(kind: &str, settings: TextureSettings) -> NodeGraph {
        NodeGraph { nodes: vec![node(texture_op(kind, settings), None)], output: Some(0), output_mask: None }
    }

    fn texture_coordinate(x: f32, y: f32, rotation: f32, scale_x: f32, scale_y: f32) -> NodeOp {
        NodeOp::TextureCoordinate { coordinate: "UV".into(), x, y, rotation, scale_x, scale_y }
    }

    fn mapped_texture_graph(kind: &str, settings: TextureSettings, mapping: [f32; 6]) -> NodeGraph {
        let [x, y, rotation, scale_x, scale_y, aspect_ratio] = mapping;
        NodeGraph {
            nodes: vec![
                node(texture_coordinate(0.0, 0.0, 0.0, 1.0, 1.0), None),
                node(NodeOp::Mapping { x, y, rotation, scale_x, scale_y, aspect_ratio }, Some(0)),
                node(texture_op(kind, settings), Some(1)),
            ],
            output: Some(2),
            output_mask: None,
        }
    }

    fn coordinate_texture_graph(kind: &str, settings: TextureSettings, transform: [f32; 5]) -> NodeGraph {
        let [x, y, rotation, scale_x, scale_y] = transform;
        NodeGraph {
            nodes: vec![
                node(texture_coordinate(x, y, rotation, scale_x, scale_y), None),
                node(texture_op(kind, settings), Some(0)),
            ],
            output: Some(1),
            output_mask: None,
        }
    }

    #[test]
    fn rings_gap_and_thickness_change_only_their_own_dimension() {
        // Format: gap, thickness, sample positions in one ring period, expected mask.
        let base_gap = 0.2;
        let base_thickness = 0.4;
        for ring in [0.0, 0.19, 0.2, 0.39, 0.4, 0.59, 0.6, 0.61] {
            assert_eq!(ring_pattern(ring, base_thickness, base_gap), if ring >= 0.2 && ring < 0.6 { 1.0 } else { 0.0 });
        }

        let thicker = 0.65;
        for ring in [0.0, 0.19, 0.2, 0.39, 0.4, 0.59, 0.6, 0.84, 0.85] {
            assert_eq!(ring_pattern(ring, thicker, base_gap), if ring >= 0.2 && ring < 0.2 + thicker { 1.0 } else { 0.0 });
        }

        let wider_gap = 0.35;
        for ring in [0.0, 0.34, 0.35, 0.5, 0.74, 0.75, 0.76] {
            assert_eq!(ring_pattern(ring, base_thickness, wider_gap), if ring >= wider_gap && ring < wider_gap + base_thickness { 1.0 } else { 0.0 });
        }
    }

    #[test]
    fn rings_evaluator_responds_to_thickness_and_gap_independently() {
        let rect = Rect::from_xywh(0, 0, 48, 1);
        let canvas = Size::new(48, 1);
        let base = TextureSettings { gap: 0.2, ring_thickness: Some(0.4), ..TextureSettings::default() };
        let thicker = TextureSettings { ring_thickness: Some(0.65), ..base.clone() };
        let wider_gap = TextureSettings { gap: 0.35, ..base.clone() };
        let render = |settings| render_graph(texture_graph("rings", settings), canvas, rect).px.clone();
        let (base, thicker, wider_gap) = (render(base), render(thicker), render(wider_gap));
        assert_ne!(base, thicker, "changing thickness must change ring width");
        assert_ne!(base, wider_gap, "changing gap must change spacing");
        assert_ne!(thicker, wider_gap, "independent controls produce independent patterns");
    }

    #[test]
    fn mapping_identity_matches_unmapped_coordinates() {
        let canvas = Size::new(32, 24);
        let rect = Rect::from_xywh(0, 0, 32, 24);
        let settings = TextureSettings::default();
        let direct = render_graph(mapped_texture_graph("voronoi", settings.clone(), [0.0, 0.0, 0.0, 1.0, 1.0, 1.0]), canvas, rect);
        let unmapped = render_graph(
            NodeGraph {
                nodes: vec![
                    node(texture_coordinate(0.0, 0.0, 0.0, 1.0, 1.0), None),
                    node(texture_op("voronoi", settings), Some(0)),
                ],
                output: Some(1),
                output_mask: None,
            },
            canvas,
            rect,
        );
        assert_eq!(direct.px, unmapped.px, "default Mapping must be an identity transform");
    }

    #[test]
    fn every_procedural_texture_consumes_mapped_coordinates() {
        let canvas = Size::new(40, 32);
        let rect = Rect::from_xywh(0, 0, 40, 32);
        let identity = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let moved = [0.31, -0.17, 0.0, 1.0, 1.0, 1.0];
        for kind in ["perlin", "noise3d", "voronoi", "stripe", "tv_static", "checker", "grid", "rings", "bricks"] {
            let settings = TextureSettings::default();
            let a = render_graph(mapped_texture_graph(kind, settings.clone(), identity), canvas, rect);
            let b = render_graph(mapped_texture_graph(kind, settings, moved), canvas, rect);
            assert_ne!(a.px, b.px, "{kind} ignored Mapping offset");
        }
    }

    #[test]
    fn mapping_rotation_scale_and_aspect_change_visible_output() {
        let canvas = Size::new(40, 40);
        let rect = Rect::from_xywh(0, 0, 40, 40);
        let settings = TextureSettings::default();
        let base = render_graph(mapped_texture_graph("voronoi", settings.clone(), [0.0, 0.0, 0.0, 1.0, 1.0, 1.0]), canvas, rect);
        for mapping in [
            [0.0, 0.0, 17.0, 1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 1.7, 1.0, 1.0],
            [0.0, 0.0, 0.0, 1.0, 1.7, 1.0],
            [0.0, 0.0, 0.0, 1.0, 1.0, 1.7],
        ] {
            let changed = render_graph(mapped_texture_graph("voronoi", settings.clone(), mapping), canvas, rect);
            assert_ne!(base.px, changed.px, "mapping {mapping:?} had no visible effect");
        }
    }

    #[test]
    fn texture_coordinate_controls_change_plugged_texture_output() {
        let canvas = Size::new(40, 40);
        let rect = Rect::from_xywh(0, 0, 40, 40);
        let settings = TextureSettings::default();
        let base = render_graph(coordinate_texture_graph("voronoi", settings.clone(), [0.0, 0.0, 0.0, 1.0, 1.0]), canvas, rect);
        for transform in [
            [0.31, 0.0, 0.0, 1.0, 1.0],
            [0.0, -0.17, 0.0, 1.0, 1.0],
            [0.0, 0.0, 17.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 1.7, 1.0],
            [0.0, 0.0, 0.0, 1.0, 1.7],
        ] {
            let changed = render_graph(coordinate_texture_graph("voronoi", settings.clone(), transform), canvas, rect);
            assert_ne!(base.px, changed.px, "Texture Coordinate transform {transform:?} had no visible effect");
        }
    }

    #[test]
    fn every_procedural_texture_consumes_texture_coordinate_transform() {
        let canvas = Size::new(40, 32);
        let rect = Rect::from_xywh(0, 0, 40, 32);
        for kind in ["perlin", "noise3d", "voronoi", "stripe", "tv_static", "checker", "grid", "rings", "bricks"] {
            let settings = TextureSettings::default();
            let base = render_graph(coordinate_texture_graph(kind, settings.clone(), [0.0, 0.0, 0.0, 1.0, 1.0]), canvas, rect);
            let moved = render_graph(coordinate_texture_graph(kind, settings, [0.31, -0.17, 0.0, 1.0, 1.0]), canvas, rect);
            assert_ne!(base.px, moved.px, "{kind} ignored the Texture Coordinate transform");
        }
    }

    #[test]
    fn texture_coordinate_transform_has_no_tile_seams() {
        let size = Size::new(48, 32);
        let settings = TextureSettings::default();
        let transform = [0.13, -0.07, 23.0, 1.4, 0.8];
        let full = render_graph(coordinate_texture_graph("voronoi", settings.clone(), transform), size, Rect::from_xywh(0, 0, 48, 32));
        let left = render_graph(coordinate_texture_graph("voronoi", settings.clone(), transform), size, Rect::from_xywh(0, 0, 24, 32));
        let right = render_graph(coordinate_texture_graph("voronoi", settings, transform), size, Rect::from_xywh(24, 0, 48, 32));
        for y in 0..32 {
            for x in 0..48 {
                let tiled = if x < 24 { left.get(x, y) } else { right.get(x, y) };
                let whole = full.get(x, y);
                for channel in 0..4 {
                    close(tiled[channel], whole[channel]);
                }
            }
        }
    }

    #[test]
    fn coordinate_pipeline_has_no_tile_seams() {
        let size = Size::new(48, 32);
        let full = render_graph(mapped_texture_graph("voronoi", TextureSettings::default(), [0.13, -0.07, 23.0, 1.4, 0.8, 1.2]), size, Rect::from_xywh(0, 0, 48, 32));
        let left = render_graph(mapped_texture_graph("voronoi", TextureSettings::default(), [0.13, -0.07, 23.0, 1.4, 0.8, 1.2]), size, Rect::from_xywh(0, 0, 24, 32));
        let right = render_graph(mapped_texture_graph("voronoi", TextureSettings::default(), [0.13, -0.07, 23.0, 1.4, 0.8, 1.2]), size, Rect::from_xywh(24, 0, 48, 32));
        for y in 0..32 {
            for x in 0..48 {
                let tiled = if x < 24 { left.get(x, y) } else { right.get(x, y) };
                let whole = full.get(x, y);
                for channel in 0..4 {
                    close(tiled[channel], whole[channel]);
                }
            }
        }
    }

    #[test]
    fn unconnected_textures_keep_their_original_document_pixel_behaviour() {
        let canvas = Size::new(32, 24);
        let rect = Rect::from_xywh(0, 0, 32, 24);
        for kind in ["perlin", "noise3d", "voronoi", "stripe", "tv_static", "checker", "grid", "rings", "bricks"] {
            let settings = TextureSettings::default();
            let floating = render_graph(texture_graph(kind, settings.clone()), canvas, rect);
            let wired_to_image = render_graph(
                NodeGraph {
                    nodes: vec![node(NodeOp::Source, None), node(texture_op(kind, settings), Some(0))],
                    output: Some(1),
                    output_mask: None,
                },
                canvas,
                rect,
            );
            assert_eq!(floating.px, wired_to_image.px, "{kind} changed when an ordinary image input was connected");
            let mapped = render_graph(mapped_texture_graph(kind, TextureSettings::default(), [0.2, 0.1, 0.0, 1.0, 1.0, 1.0]), canvas, rect);
            assert_ne!(floating.px, mapped.px, "{kind} should use coordinates when coordinate data is connected");
        }
    }

    #[test]
    fn color_ramp_evaluator_matches_the_same_sampling_used_by_the_preview() {
        let canvas = Size::new(32, 8);
        let rect = Rect::from_xywh(0, 0, 32, 8);
        let ramp = ColorRampSettings {
            stops: vec![
                photocraft_doc::graph::ColorRampStop { position: 0.0, color: [0.05, 0.2, 0.8, 1.0] },
                photocraft_doc::graph::ColorRampStop { position: 0.5, color: [0.9, 0.1, 0.2, 1.0] },
                photocraft_doc::graph::ColorRampStop { position: 0.5, color: [0.1, 0.8, 0.3, 1.0] },
                photocraft_doc::graph::ColorRampStop { position: 1.0, color: [0.95, 0.9, 0.1, 1.0] },
            ],
            interpolation: "smooth".into(),
            reverse: false,
        };
        let pattern = render_graph(texture_graph("perlin", TextureSettings::default()), canvas, rect);
        let ramped = render_graph(
            NodeGraph {
                nodes: vec![
                    node(texture_op("perlin", TextureSettings::default()), None),
                    node(NodeOp::ColorRamp { settings: ramp.clone() }, Some(0)),
                ],
                output: Some(1),
                output_mask: None,
            },
            canvas,
            rect,
        );
        for (input, actual) in pattern.px.iter().zip(&ramped.px) {
            let luminance = 0.299 * input[0] + 0.587 * input[1] + 0.114 * input[2];
            let expected = ramp.sample(luminance);
            for channel in 0..4 {
                close(actual[channel], expected[channel]);
            }
        }
    }
}
