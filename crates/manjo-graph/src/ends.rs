//! The ends of edges, kept in blocks (RFC-0001 §6.5).
//!
//! The ends of one type on one side of a node are a list in the order of their
//! edges. New edges have the highest IDs, so a new end goes last, into the open
//! block. A full block is closed under the ID of its last edge. So the first
//! block at or after an edge's ID is the only one that can hold its end.

use manjo_core::{CatalogId, Corrupt, EdgeId, NodeId};

use crate::graph::{Error, Result};
use crate::layout::{BLOCK, Direction, Key, adjacent, after, decode_block, encode_block};
use crate::store::{Read, Write};
use crate::sum;

/// One side of a node, and one type of edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub node: NodeId,
    pub direction: Direction,
    pub type_id: CatalogId,
}

impl Side {
    fn key(self, last: Option<EdgeId>) -> Vec<u8> {
        let Self {
            node,
            direction,
            type_id,
        } = self;
        let key = Key::Block {
            node,
            direction,
            type_id,
            last,
        };
        key.encode()
    }
}

type Block = Vec<(EdgeId, NodeId)>;

fn block(key: &[u8], value: &[u8]) -> Result<Block> {
    decode_block(value).map_err(|Corrupt| Error::Corrupt(format!("the block {key:02x?}")))
}

/// The block that holds the end of this edge, if any does.
fn holding(read: &impl Read, side: Side, edge: EdgeId) -> Result<Option<(Vec<u8>, Block)>> {
    let end = after(&adjacent(
        side.node,
        Some((side.direction, Some(side.type_id))),
    ));
    let mut blocks = read.range(&side.key(Some(edge)), end.as_deref())?;
    let Some(entry) = blocks.next() else {
        return Ok(None);
    };
    let (key, value) = entry?;
    let key = key.as_ref();
    let value = sum::unseal(key, value).map_err(|Corrupt| sum::wrong(key))?;
    Ok(Some((key.to_vec(), block(key, value.as_ref())?)))
}

/// The node across an edge, as this side has it.
pub(crate) fn find(read: &impl Read, side: Side, edge: EdgeId) -> Result<Option<NodeId>> {
    let found = holding(read, side, edge)?;
    let end = found.and_then(|(_, block)| block.into_iter().find(|(id, _)| *id == edge));
    Ok(end.map(|(_, neighbor)| neighbor))
}

/// Adds an end. The edge must be newer than all others of this side.
pub(crate) fn add(write: &mut impl Write, side: Side, edge: EdgeId, neighbor: NodeId) -> Result {
    let open = side.key(None);
    let mut ends = match sum::get(write, &open)? {
        Some(value) => block(&open, value.as_ref())?,
        None => Block::new(),
    };
    debug_assert!(ends.last().is_none_or(|(last, _)| *last < edge));
    ends.push((edge, neighbor));
    if ends.len() < BLOCK {
        return sum::put(write, &open, &encode_block(&ends));
    }
    sum::put(write, &side.key(Some(edge)), &encode_block(&ends))?;
    Ok(write.delete(&open)?)
}

/// Removes an end. A block that is empty goes too; one that is nearly empty
/// stays, and is not joined with the next.
pub(crate) fn remove(write: &mut impl Write, side: Side, edge: EdgeId) -> Result {
    let Some((key, mut ends)) = holding(write, side, edge)? else {
        return Ok(());
    };
    ends.retain(|(id, _)| *id != edge);
    match ends.is_empty() {
        true => Ok(write.delete(&key)?),
        false => sum::put(write, &key, &encode_block(&ends)),
    }
}
