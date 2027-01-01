//! VEXEL: runs a layer's node graph, working backwards from Output.
use crate::ctx::Ctx;
use crate::{Buffer, BufferAlloc};
use craft_cms::math::invert;
use photocraft_color::blend::BlendMode;
use photocraft_doc::Layer;
use photocraft_doc::graph::{NodeOp, OUTPUT_CHANNEL_STRIDE};

pub(crate) fn evaluate<A: BufferAlloc>(layer: &Layer, source: &Buffer, cx: &Ctx, alloc: &A) -> Result<Buffer, A::Error> {
    let count = layer.nodes.nodes.len();
    // Each node can be evaluated as its normal Image output or as one of the
    // three channel outputs exposed by an RGB Split node.
    let mut done: Vec<[Option<Buffer>; 4]> =
        (0..count).map(|_| std::array::from_fn(|_| None)).collect();
    let mut visiting = vec![[false; 4]; count];
    let mut output = match layer.nodes.output {
        Some(i) => run(i, layer, source, cx, alloc, &mut done, &mut visiting)?,
        None => alloc.filled(source.rect, [0.0; 4])?, // nothing connected
    };

    // Output's mask is applied once, after the complete image branch has been evaluated.
    // Keeping this separate from per-node masks makes the final layer mask predictable.
    if let Some(mask_node) = layer.nodes.output_mask {
        let mask = run(mask_node, layer, source, cx, alloc, &mut done, &mut visiting)?;
        for (pixel, mask_pixel) in output.px.iter_mut().zip(&mask.px) {
            let brightness = 0.299 * mask_pixel[0]
                + 0.587 * mask_pixel[1]
                + 0.114 * mask_pixel[2];
            pixel[3] *= brightness.clamp(0.0, 1.0) * mask_pixel[3];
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
    done: &mut [[Option<Buffer>; 4]],
    visiting: &mut [[bool; 4]],
) -> Result<Buffer, A::Error> {
    // Encoded source references use the node index in the low digits and
    // (1, 2, 3) in the high digits for Red, Green and Blue respectively.
    let output_channel = i / OUTPUT_CHANNEL_STRIDE;
    let node_index = i % OUTPUT_CHANNEL_STRIDE;

    if output_channel > 3 || node_index >= layer.nodes.nodes.len() {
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
            let input = alloc.clone(&result)?;
            let area = input.rect;
            let row = area.width() as usize;
            let (sin, cos) = angle.to_radians().sin_cos();
            let scale = scale.max(0.01);
            let (cx, cy) = (width / 2.0, height / 2.0);

            for (index, pixel) in result.px.iter_mut().enumerate() {
                // Where this pixel comes from: undo the move, the rotation, then the scale
                let px = (area.x0 + (index % row.max(1)) as i32) as f32 + 0.5 - cx - x;
                let py = (area.y0 + (index / row.max(1)) as i32) as f32 + 0.5 - cy - y;
                let sx = ((px * cos + py * sin) / scale + cx).floor() as i32;
                let sy = ((py * cos - px * sin) / scale + cy).floor() as i32;

                let inside = sx >= area.x0 && sx < area.x1 && sy >= area.y0 && sy < area.y1;
                *pixel = if inside { input.get(sx, sy) } else { [0.0; 4] };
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
                let width = rect.width() as usize;
                let height = rect.height() as usize;
                let passes = if mode == "fast" { (*quality).clamp(1, 3) as usize } else { 1 };
                let mut current = input;
                for _ in 0..passes {
                    let mut horizontal = alloc.filled(rect, [0.0; 4])?;
                    for y in 0..height {
                        for x in 0..width {
                            let mut sum = [0.0_f32; 4];
                            let mut weight_sum = 0.0_f32;
                            for dx in -r..=r {
                                let sx = x as i32 + dx;
                                if sx < 0 || sx >= width as i32 { continue; }
                                let weight = if mode == "gaussian" {
                                    let sigma = (r as f32 / 2.0).max(0.5);
                                    (-0.5 * (dx as f32 / sigma).powi(2)).exp()
                                } else { 1.0 };
                                let pixel = current.get(rect.x0 + sx, rect.y0 + y as i32);
                                for c in 0..4 { sum[c] += pixel[c] * weight; }
                                weight_sum += weight;
                            }
                            let out = &mut horizontal.px[y * width + x];
                            for c in 0..4 { out[c] = sum[c] / weight_sum.max(1e-6); }
                        }
                    }
                    let mut vertical = alloc.filled(rect, [0.0; 4])?;
                    for y in 0..height {
                        for x in 0..width {
                            let mut sum = [0.0_f32; 4];
                            let mut weight_sum = 0.0_f32;
                            for dy in -r..=r {
                                let sy = y as i32 + dy;
                                if sy < 0 || sy >= height as i32 { continue; }
                                let weight = if mode == "gaussian" {
                                    let sigma = (r as f32 / 2.0).max(0.5);
                                    (-0.5 * (dy as f32 / sigma).powi(2)).exp()
                                } else { 1.0 };
                                let pixel = horizontal.get(rect.x0 + x as i32, rect.y0 + sy);
                                for c in 0..4 { sum[c] += pixel[c] * weight; }
                                weight_sum += weight;
                            }
                            let out = &mut vertical.px[y * width + x];
                            for c in 0..4 { out[c] = sum[c] / weight_sum.max(1e-6); }
                        }
                    }
                    current = vertical;
                }
                result = current;
            }
        }
        NodeOp::Texture { kind, scale, seed, z } => {
            let rect = result.rect;
            let width = rect.width() as usize;
            let height = rect.height() as usize;
            let scale = scale.max(0.001);
            fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
                let mut n = (x as u32).wrapping_mul(0x8da6_b343)
                    ^ (y as u32).wrapping_mul(0xd816_3841)
                    ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ seed;
                n ^= n >> 13; n = n.wrapping_mul(0x85eb_ca6b); n ^= n >> 16;
                n as f32 / u32::MAX as f32
            }
            fn smooth_noise(x: f32, y: f32, z: f32, seed: u32) -> f32 {
                let (ix, iy, iz) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
                let (fx, fy, fz) = (x.fract(), y.fract(), z.fract());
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
            for (index, pixel) in result.px.iter_mut().enumerate() {
                let x = (rect.x0 + (index % width.max(1)) as i32) as f32 / scale;
                let y = (rect.y0 + (index / width.max(1)) as i32) as f32 / scale;
                let value = match kind.as_str() {
                    "stripe" => if (x * std::f32::consts::PI).sin() > 0.0 { 1.0 } else { 0.0 },
                    "checker" => if (x.floor() as i32 + y.floor() as i32).rem_euclid(2) == 0 { 1.0 } else { 0.0 },
                    "grid" => {
                        let line = x.fract() < 0.08 || y.fract() < 0.08;
                        if line { 0.0 } else { 1.0 }
                    }
                    "rings" => {
                        let dx = x - (width as f32 / scale) * 0.5;
                        let dy = y - (height as f32 / scale) * 0.5;
                        if ((dx*dx + dy*dy).sqrt() * std::f32::consts::PI).sin() > 0.0 { 1.0 } else { 0.0 }
                    }
                    "bricks" => {
                        let row = y.floor() as i32;
                        let offset = if row.rem_euclid(2) == 0 { 0.0 } else { 0.5 };
                        if (x + offset).fract() < 0.92 && y.fract() < 0.92 { 0.75 } else { 0.15 }
                    }
                    "tv_static" => hash3(x.floor() as i32, y.floor() as i32, 0, *seed),
                    "voronoi" => {
                        let (cx, cy) = (x.floor() as i32, y.floor() as i32);
                        let mut nearest = 10.0_f32;
                        for oy in -1..=1 { for ox in -1..=1 {
                            let px = cx + ox; let py = cy + oy;
                            let fx = px as f32 + hash3(px, py, 0, *seed);
                            let fy = py as f32 + hash3(px, py, 1, *seed);
                            nearest = nearest.min(((x-fx).powi(2)+(y-fy).powi(2)).sqrt());
                        }}
                        (nearest * 1.8).clamp(0.0, 1.0)
                    }
                    "noise3d" => smooth_noise(x, y, *z / scale, *seed),
                    _ => {
                        let mut n = 0.0; let mut amp = 0.5; let mut freq = 1.0;
                        for octave in 0..4 {
                            n += smooth_noise(x*freq, y*freq, *z, seed.wrapping_add(octave)) * amp;
                            amp *= 0.5; freq *= 2.0;
                        }
                        n.clamp(0.0, 1.0)
                    }
                };
                *pixel = [value, value, value, 1.0];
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
    // A selected RGB output converts only its chosen component to grayscale.
    if output_channel > 0 && !(node.off && matches!(&node.op, NodeOp::RgbSplit)) {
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

/// A transform needs pixels from outside the piece being drawn, so work on the whole canvas.
pub(crate) fn work_area(layer: &Layer, rect: photocraft_geom::Rect) -> photocraft_geom::Rect {
    let mut area = rect;

    let mut padding = 0_i32;
    for node in &layer.nodes.nodes {
        match &node.op {
            NodeOp::Transform { width, height, .. } => {
                area = photocraft_geom::Rect::new(area.x0.min(0), area.y0.min(0), area.x1.max(*width as i32), area.y1.max(*height as i32));
            }
            NodeOp::Blur { radius, .. } if !node.off => padding = padding.max(radius.ceil() as i32 * 3),
            _ => {}
        }
    }
    if padding > 0 {
        area = photocraft_geom::Rect::new(area.x0 - padding, area.y0 - padding, area.x1 + padding, area.y1 + padding);
    }

    area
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
