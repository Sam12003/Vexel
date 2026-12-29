//! VEXEL: runs a layer's node graph, working backwards from Output.
use crate::ctx::Ctx;
use crate::{Buffer, BufferAlloc};
use photocraft_color::blend::BlendMode;
use photocraft_doc::Layer;
use photocraft_doc::graph::NodeOp;

pub(crate) fn evaluate<A: BufferAlloc>(layer: &Layer, source: &Buffer, cx: &Ctx, alloc: &A) -> Result<Buffer, A::Error> {
    let count = layer.nodes.nodes.len();
    let mut done: Vec<Option<Buffer>> = (0..count).map(|_| None).collect();
    let mut visiting = vec![false; count];
    match layer.nodes.output {
        Some(i) => run(i, layer, source, cx, alloc, &mut done, &mut visiting),
        None => alloc.filled(source.rect, [0.0; 4]), // nothing connected
    }
}

fn run<A: BufferAlloc>(
    i: usize,
    layer: &Layer,
    source: &Buffer,
    cx: &Ctx,
    alloc: &A,
    done: &mut [Option<Buffer>],
    visiting: &mut [bool],
) -> Result<Buffer, A::Error> {
    // A node used by two branches is calculated once
    if let Some(Some(result)) = done.get(i) {
        return alloc.clone(result);
    }
    // Missing node or a loop: give nothing
    let Some(node) = layer.nodes.nodes.get(i) else { return alloc.filled(source.rect, [0.0; 4]) };
    if visiting.get(i).copied().unwrap_or(true) {
        return alloc.filled(source.rect, [0.0; 4]);
    }
    if let Some(flag) = visiting.get_mut(i) {
        *flag = true;
    }
    // Inputs first, then this node's own job
    let mut result = match (&node.op, node.input) {
        (NodeOp::Source, _) => alloc.clone(source)?,
        (_, Some(from)) => run(from, layer, source, cx, alloc, done, visiting)?,
        (_, None) => alloc.filled(source.rect, [0.0; 4])?,
    };
    match &node.op {
        _ if node.off => {}
        NodeOp::Source => {}
        NodeOp::Adjust(adj) => match node.mask {
            None => cx.apply_layer_adjustment(layer.id, adj, &mut result),
            Some(from) => {
                let mask = run(from, layer, source, cx, alloc, done, visiting)?;
                let before = alloc.clone(&result)?;
                cx.apply_layer_adjustment(layer.id, adj, &mut result);
                // Blend between untouched and adjusted by the mask
                for ((out, old), m) in result.px.iter_mut().zip(&before.px).zip(&mask.px) {
                    let amount = m[0].clamp(0.0, 1.0) * m[3];
                    for (o, b) in out.iter_mut().zip(old) {
                        *o = b + (*o - b) * amount;
                    }
                }
            }
        },
        NodeOp::ToMask => {
            for p in &mut result.px {
                let grey = 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
                *p = [grey, grey, grey, p[3]];
            }
        }
        NodeOp::Merge { opacity } => {
            if let Some(from) = node.top {
                let top = run(from, layer, source, cx, alloc, done, visiting)?;
                crate::composite::blend_into(&mut result, &top, BlendMode::Normal, *opacity);
            }
        }
    }
    if let Some(flag) = visiting.get_mut(i) {
        *flag = false;
    }
    if let Some(slot) = done.get_mut(i) {
        *slot = Some(alloc.clone(&result)?);
    }
    Ok(result)
}
