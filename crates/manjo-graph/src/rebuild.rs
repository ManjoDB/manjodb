//! Makes the derived entries again from the records (plan §17.6): the lists of edges,
//! the lists of nodes, and the indexes.

use manjo_core::Corrupt;

use crate::check::Kind;
use crate::graph::{Error, Result, sides};
use crate::layout::{EMPTY, EdgeRecord, Key, NodeRecord};
use crate::schema::{Rules, Schemas};
use crate::store::{Read, Store, Write};
use crate::{ends, sum};

/// Entries in one write, and about how many bytes.
const ENTRIES: usize = 20_000;
const BYTES: usize = 16 << 20;

/// Copies a database into an empty store, but for its derived entries, which it makes
/// again. What it is made from must be sound: check it before, and the copy after.
///
/// # Errors
///
/// Any error of either store, and [`Error::Corrupt`] for a record that is damaged.
pub fn rebuild<S: Store, T: Store>(from: &S, to: &T) -> Result<()> {
    let read = from.read()?;
    let schema = Schemas::default().of(&read)?;
    let mut entries = read.range(&[], None)?.peekable();
    while entries.peek().is_some() {
        to.write(|write| {
            let mut bytes = 0;
            for _ in 0..ENTRIES {
                let Some(entry) = entries.next() else { break };
                let (key, value) = entry?;
                let (key, value) = (key.as_ref(), value.as_ref());
                bytes += key.len() + value.len();
                copy(write, key, value, &schema.rules)?;
                if bytes > BYTES {
                    break;
                }
            }
            Ok::<_, Error>(())
        })?;
    }
    Ok(())
}

fn copy(write: &mut impl Write, bytes: &[u8], sealed: &[u8], rules: &Rules) -> Result {
    let damaged = |Corrupt| Error::Corrupt(format!("the entry under {bytes:02x?}"));
    if Kind::of(bytes).is_derived() {
        // Even its key may be damaged.
        return Ok(());
    }
    let key = Key::decode(bytes).map_err(damaged)?;
    if key == Key::Meta("format".to_owned()) {
        // It has no checksum.
        return Ok(write.put(bytes, sealed)?);
    }
    let value = sum::unseal(bytes, sealed).map_err(damaged)?;
    write.put(bytes, sealed)?;
    match key {
        Key::Node(node) => {
            let record = NodeRecord::decode(value.as_ref()).map_err(damaged)?;
            let type_id = record.type_id;
            sum::put(write, &Key::Member { type_id, node }.encode(), EMPTY)?;
            for (index, value, _) in rules.entries(&record) {
                sum::put(write, &Key::Index { index, value, node }.encode(), EMPTY)?;
            }
        }
        // They come by ID, as if each were new.
        Key::Edge(edge) => {
            let record = EdgeRecord::decode(value.as_ref()).map_err(damaged)?;
            for (side, neighbor) in sides(&record) {
                ends::add(write, side, edge, neighbor)?;
            }
        }
        _ => {}
    }
    Ok(())
}
