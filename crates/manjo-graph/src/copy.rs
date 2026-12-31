//! All of a database as a list of entries, and a new database from such a list
//! (RFC-0008 §3, §4).

use std::collections::BTreeMap;

use manjo_core::{CatalogId, Corrupt, Part};

use crate::graph::{Error, FORMAT, number};
use crate::layout::{
    CatalogRecord, EMPTY, EdgeRecord, Key, NodeRecord, decode_number, encode_number,
};
use crate::store::{self, Read, Store, Write};
use crate::sum;

/// Entries in one write, and about how many bytes.
const ENTRIES: usize = 20_000;
const BYTES: usize = 16 << 20;
/// How far the ID counters move ahead in a copy that goes back in time. IDs that were
/// given out after the copy was made then never come to mean other objects.
const AHEAD: u64 = 1 << 32;
/// How many values the metadata has, with the format.
const METADATA: u8 = 10;
/// The highest ID there can be (RFC-0001 §3.1).
const LAST_ID: u64 = (1 << 52) - 1;

/// What a list of entries holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    /// Which database it is.
    pub database: [u8; 16],
    /// Which history its commits belong to.
    pub timeline: [u8; 16],
    /// The last commit.
    pub commit_seq: u64,
    /// The epoch of the schema.
    pub catalog_epoch: u64,
    /// How many nodes there are of each type.
    pub nodes: BTreeMap<String, u64>,
    /// How many edges there are of each type.
    pub edges: BTreeMap<String, u64>,
}

impl Contents {
    /// How many nodes there are.
    pub fn all_nodes(&self) -> u64 {
        self.nodes.values().sum()
    }

    /// How many edges there are.
    pub fn all_edges(&self) -> u64 {
        self.edges.values().sum()
    }
}

/// Looks at entries as they go by, in key order.
#[derive(Debug, Default)]
struct Tally {
    contents: Contents,
    /// The metadata that has to be there, of what was seen.
    seen: u8,
    names: BTreeMap<CatalogId, String>,
    before: Vec<u8>,
}

fn damaged(bytes: &[u8]) -> impl Fn(Corrupt) -> Error {
    move |Corrupt| Error::Corrupt(format!("the entry under {bytes:02x?}"))
}

impl Tally {
    /// Notes an entry, and compares its checksum. Returns its key and its value.
    fn note<'v>(&mut self, bytes: &[u8], sealed: &'v [u8]) -> Result<(Key, &'v [u8]), Error> {
        let damaged = damaged(bytes);
        if bytes <= &self.before[..] {
            let what = format!("the entry under {bytes:02x?} is out of order");
            return Err(Error::Corrupt(what));
        }
        self.before.clear();
        self.before.extend(bytes);
        let key = Key::decode(bytes).map_err(&damaged)?;
        if key == Key::Meta("format".to_owned()) {
            // The one that has no checksum.
            if sealed != [EMPTY, &FORMAT.to_be_bytes()].concat() {
                return Err(damaged(Corrupt));
            }
            self.seen += 1;
            return Ok((key, sealed));
        }
        let sound = sum::unseal(bytes, sealed).map_err(&damaged)?;
        // The checksum comes last.
        let value = &sealed[..sound.as_ref().len()];
        let contents = &mut self.contents;
        let id = || {
            let id = value.strip_prefix(EMPTY).ok_or(Corrupt)?;
            <[u8; 16]>::try_from(id).map_err(|_| Corrupt)
        };
        let count = match &key {
            Key::Meta(name) => {
                self.seen += 1;
                match &name[..] {
                    "database_uuid" => contents.database = id().map_err(&damaged)?,
                    "timeline_id" => contents.timeline = id().map_err(&damaged)?,
                    "commit_seq" => {
                        contents.commit_seq = decode_number(value).map_err(&damaged)?;
                    }
                    "catalog_epoch" => {
                        contents.catalog_epoch = decode_number(value).map_err(&damaged)?;
                    }
                    "next_node_id" | "next_edge_id" | "next_catalog_id" | "log_floor"
                    | "receipt_floor" => {}
                    _ => return Err(damaged(Corrupt)),
                }
                None
            }
            Key::Catalog { sort, id } => {
                let object = CatalogRecord::decode(*sort, value).map_err(&damaged)?;
                if let CatalogRecord::Part(
                    Part::NodeType { name, .. } | Part::RelationshipType { name, .. },
                ) = object
                {
                    self.names.insert(*id, name);
                }
                None
            }
            Key::Node(_) => {
                let record = NodeRecord::decode(value).map_err(&damaged)?;
                Some((&mut contents.nodes, record.type_id))
            }
            Key::Edge(_) => {
                let record = EdgeRecord::decode(value).map_err(&damaged)?;
                Some((&mut contents.edges, record.type_id))
            }
            _ => None,
        };
        if let Some((counts, type_id)) = count {
            let name = self.names.get(&type_id).ok_or_else(|| damaged(Corrupt))?;
            match counts.get_mut(name) {
                Some(count) => *count += 1,
                None => drop(counts.insert(name.clone(), 1)),
            }
        }
        Ok((key, value))
    }

    fn finish(self) -> Result<Contents, Error> {
        if self.seen != METADATA {
            return Err(Error::Corrupt("some of the metadata is missing".to_owned()));
        }
        Ok(self.contents)
    }
}

/// Gives `each` every entry of the latest state in key order, but for the log: its key,
/// and its value with the checksum, which was compared. In what it gives, the log begins
/// after the last commit.
///
/// # Errors
///
/// The error of `each`, any error of the store, or [`Error::Corrupt`] for anything that
/// is damaged. What was given before is of no use then.
pub fn dump<S: Store, E: From<Error>>(
    from: &S,
    mut each: impl FnMut(&[u8], &[u8]) -> Result<(), E>,
) -> Result<Contents, E> {
    let read = from.read().map_err(Error::Store)?;
    let next = number(&read, "commit_seq")? + 1;
    let mut tally = Tally::default();
    for entry in read.range(&[], None).map_err(Error::Store)? {
        let (key, sealed) = entry.map_err(Error::Store)?;
        let (bytes, sealed) = (key.as_ref(), sealed.as_ref());
        match tally.note(bytes, sealed)?.0 {
            Key::Log(_) => {}
            Key::Meta(name) if name == "log_floor" => {
                each(bytes, &sum::seal(bytes, &encode_number(next)))?;
            }
            _ => each(bytes, sealed)?,
        }
    }
    Ok(tally.finish()?)
}

/// Reads entries that [`dump`] gave, and keeps nothing.
///
/// # Errors
///
/// The error of an entry, and [`Error::Corrupt`] for one that is damaged.
pub fn examine<E: From<Error>>(
    entries: impl Iterator<Item = Result<(Vec<u8>, Vec<u8>), E>>,
) -> Result<Contents, E> {
    let mut tally = Tally::default();
    for entry in entries {
        let (key, sealed) = entry?;
        tally.note(&key, &sealed)?;
    }
    Ok(tally.finish()?)
}

/// Fills an empty store with entries that [`dump`] gave. The copy gets a new timeline,
/// and its ID counters move ahead. It still has to be checked. Returns what the entries
/// said, so with the old timeline.
///
/// # Errors
///
/// The error of an entry, any error of the store, [`Error::Corrupt`] for an entry that is
/// damaged or out of order, and [`Error::Exhausted`] if there are no IDs left.
pub fn load<T: Store, E: From<Error> + From<store::Error>>(
    to: &T,
    entries: impl Iterator<Item = Result<(Vec<u8>, Vec<u8>), E>>,
    timeline: [u8; 16],
) -> Result<Contents, E> {
    let mut entries = entries.peekable();
    let mut tally = Tally::default();
    while entries.peek().is_some() {
        to.write(|write| {
            let mut bytes = 0;
            for _ in 0..ENTRIES {
                let Some(entry) = entries.next() else { break };
                let (key, sealed) = entry?;
                bytes += key.len() + sealed.len();
                let (decoded, value) = tally.note(&key, &sealed)?;
                put(write, &decoded, &key, value, &sealed, timeline)?;
                if bytes > BYTES {
                    break;
                }
            }
            Ok::<_, E>(())
        })?;
    }
    Ok(tally.finish()?)
}

fn put(
    write: &mut impl Write,
    key: &Key,
    bytes: &[u8],
    value: &[u8],
    sealed: &[u8],
    timeline: [u8; 16],
) -> Result<(), Error> {
    match key {
        // It is not part of a copy.
        Key::Log(_) => Err(damaged(bytes)(Corrupt)),
        Key::Meta(name) if name == "timeline_id" => {
            sum::put(write, bytes, &[EMPTY, &timeline].concat())
        }
        Key::Meta(name) if name == "next_node_id" || name == "next_edge_id" => {
            let next = decode_number(value).map_err(damaged(bytes))?;
            let next = next.checked_add(AHEAD).filter(|next| *next <= LAST_ID);
            sum::put(write, bytes, &encode_number(next.ok_or(Error::Exhausted)?))
        }
        _ => Ok(write.put(bytes, sealed)?),
    }
}
