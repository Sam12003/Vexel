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
        NodeOp::Source => {}
        NodeOp::Adjust(adj) => cx.apply_layer_adjustment(layer.id, adj, &mut result),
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