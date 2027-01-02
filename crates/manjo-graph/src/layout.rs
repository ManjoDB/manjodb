//! The stored bytes: RFC-0001 §6, format 1. Any change here needs a new format.
//!
//! Decoders are strict. They accept only what the encoders write, never panic,
//! and check every length against what is there before they allocate.

use std::collections::BTreeMap;

use manjo_core::{
    CatalogId, Corrupt, EdgeId, Kind, NodeId, Part, Value, decode_value, encode_value,
};

type Result<T> = std::result::Result<T, Corrupt>;

/// The version byte that starts every stored value.
const VERSION: u8 = 1;

const META: u8 = 0x01;
const CATALOG: u8 = 0x02;
const NODE: u8 = 0x03;
const EDGE: u8 = 0x04;
const ADJACENT: u8 = 0x05;
const MEMBER: u8 = 0x06;
const INDEX: u8 = 0x07;
const RECEIPT: u8 = 0x09;
pub(crate) const LOG: u8 = 0x0a;

/// Ends the key of an open block. No edge has this ID.
const OPEN: u64 = u64::MAX;

/// Which way an edge goes, seen from one of its nodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Direction {
    /// The node is the source.
    Out,
    /// The node is the target.
    In,
}

impl Direction {
    /// Both, in the order of their keys.
    pub const BOTH: [Self; 2] = [Self::Out, Self::In];

    /// The other one.
    #[must_use]
    pub fn reversed(self) -> Self {
        match self {
            Self::Out => Self::In,
            Self::In => Self::Out,
        }
    }
}

/// What an object of the catalog is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sort {
    /// A node type.
    NodeType,
    /// A relationship type.
    RelationshipType,
    /// A declared property.
    Property,
    /// A pair of node types that a relationship type may join.
    Endpoint,
    /// An index.
    Index,
    /// That a migration was applied.
    Migration,
}

impl Sort {
    /// All, in the order of their bytes, which start at 1.
    const ALL: [Self; 6] = [
        Self::NodeType,
        Self::RelationshipType,
        Self::Property,
        Self::Endpoint,
        Self::Index,
        Self::Migration,
    ];

    fn of(part: &Part) -> Self {
        match part {
            Part::NodeType { .. } => Self::NodeType,
            Part::RelationshipType { .. } => Self::RelationshipType,
            Part::Property { .. } => Self::Property,
            Part::Endpoint { .. } => Self::Endpoint,
            Part::Index { .. } => Self::Index,
        }
    }
}

/// A key of the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A number or name about the whole database.
    Meta(String),
    /// An object of the catalog.
    Catalog {
        /// What it is.
        sort: Sort,
        /// Its ID.
        id: CatalogId,
    },
    /// A node's record.
    Node(NodeId),
    /// An edge's record.
    Edge(EdgeId),
    /// Some of the edges at a node.
    Block {
        /// The node.
        node: NodeId,
        /// Which way the edges go from it.
        direction: Direction,
        /// Their type.
        type_id: CatalogId,
        /// No edge in the block is after this one. `None` for the open block,
        /// which comes last.
        last: Option<EdgeId>,
    },
    /// That a node has a type.
    Member {
        /// The type.
        type_id: CatalogId,
        /// The node.
        node: NodeId,
    },
    /// That a node has a value.
    Index {
        /// The index.
        index: CatalogId,
        /// The value in its ordered form (RFC-0001 §7).
        value: Vec<u8>,
        /// The node.
        node: NodeId,
    },
    /// What became of a request.
    Receipt([u8; 16]),
    /// What a commit changed.
    Log(u64),
}

impl Key {
    /// The bytes. Their order is the order that range scans rely on.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        match self {
            Self::Meta(name) => {
                out.push(META);
                out.extend(name.as_bytes());
            }
            Self::Catalog { sort, id } => {
                out.extend([CATALOG, *sort as u8 + 1]);
                out.extend(id.get().to_be_bytes());
            }
            Self::Node(id) => {
                out.push(NODE);
                out.extend(id.get().to_be_bytes());
            }
            Self::Edge(id) => {
                out.push(EDGE);
                out.extend(id.get().to_be_bytes());
            }
            Self::Block {
                node,
                direction,
                type_id,
                last,
            } => {
                out = adjacent(*node, Some((*direction, Some(*type_id))));
                out.extend(last.map_or(OPEN, EdgeId::get).to_be_bytes());
            }
            Self::Member { type_id, node } => {
                out = members(*type_id);
                out.extend(node.get().to_be_bytes());
            }
            Self::Index { index, value, node } => {
                out = indexed(*index, value);
                out.extend(node.get().to_be_bytes());
            }
            Self::Receipt(request) => {
                out.push(RECEIPT);
                out.extend(request);
            }
            Self::Log(commit_seq) => {
                out.push(LOG);
                out.extend(commit_seq.to_be_bytes());
            }
        }
        out
    }

    /// Reads a key.
    ///
    /// # Errors
    ///
    /// For bytes that [`Key::encode`] does not write.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Input(bytes);
        let key = match input.byte()? {
            META => {
                let name = std::mem::take(&mut input.0);
                if name.is_empty() || !name.is_ascii() {
                    return Err(Corrupt);
                }
                Self::Meta(name.iter().map(|&byte| char::from(byte)).collect())
            }
            CATALOG => {
                let sort = usize::from(input.byte()?).checked_sub(1);
                let sort = sort.and_then(|sort| Sort::ALL.get(sort));
                Self::Catalog {
                    sort: *sort.ok_or(Corrupt)?,
                    id: input.catalog()?,
                }
            }
            NODE => Self::Node(input.node()?),
            EDGE => Self::Edge(input.edge()?),
            ADJACENT => Self::Block {
                node: input.node()?,
                direction: match input.byte()? {
                    0 => Direction::Out,
                    1 => Direction::In,
                    _ => return Err(Corrupt),
                },
                type_id: input.catalog()?,
                last: match input.u64()? {
                    OPEN => None,
                    last => Some(EdgeId::new(last).ok_or(Corrupt)?),
                },
            },
            MEMBER => Self::Member {
                type_id: input.catalog()?,
                node: input.node()?,
            },
            INDEX => {
                let index = input.catalog()?;
                let value = input.0.len().checked_sub(8).ok_or(Corrupt)?;
                Self::Index {
                    index,
                    value: input.take(value)?.to_vec(),
                    node: input.node()?,
                }
            }
            RECEIPT => Self::Receipt(input.array()?),
            LOG => Self::Log(input.u64()?),
            _ => return Err(Corrupt),
        };
        input.end()?;
        Ok(key)
    }
}

/// The start of the adjacency keys of a node, or of one direction of it, or of
/// one type in that direction.
pub fn adjacent(node: NodeId, of: Option<(Direction, Option<CatalogId>)>) -> Vec<u8> {
    let mut out = vec![ADJACENT];
    out.extend(node.get().to_be_bytes());
    if let Some((direction, type_id)) = of {
        out.push(match direction {
            Direction::Out => 0,
            Direction::In => 1,
        });
        if let Some(type_id) = type_id {
            out.extend(type_id.get().to_be_bytes());
        }
    }
    out
}

/// The start of every catalog object's key.
pub const CATALOGS: &[u8] = &[CATALOG];
/// The start of every node's key.
pub const NODES: &[u8] = &[NODE];
/// The start of every edge's key.
pub const EDGES: &[u8] = &[EDGE];

/// The start of the membership keys of a type.
pub fn members(type_id: CatalogId) -> Vec<u8> {
    let mut out = vec![MEMBER];
    out.extend(type_id.get().to_be_bytes());
    out
}

/// The start of the keys of the nodes with a value in an index.
pub fn indexed(index: CatalogId, value: &[u8]) -> Vec<u8> {
    let mut out = vec![INDEX];
    out.extend(index.get().to_be_bytes());
    out.extend(value);
    out
}

/// The first key after every key that starts like this.
pub fn after(prefix: &[u8]) -> Option<Vec<u8>> {
    let last = prefix.iter().rposition(|&byte| byte != 0xff)?;
    let mut out = prefix[..=last].to_vec();
    out[last] += 1;
    Some(out)
}

/// A property of a stored object. Declared ones come first, by ID, and then the
/// rest, by the bytes of their names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropertyKey {
    /// One the schema declares.
    Declared(CatalogId),
    /// One it does not, on a type that allows them.
    Undeclared(String),
}

/// The properties of an object.
pub type Properties = BTreeMap<PropertyKey, Value>;

/// That a migration was applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationRecord {
    /// Its place in the sequence, from 1.
    pub number: u32,
    /// The checksum of its file.
    pub checksum: [u8; 32],
    /// The epoch it produced.
    pub epoch: u64,
}

/// An object of the catalog, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogRecord {
    /// A part of the schema.
    Part(Part),
    /// That a migration was applied.
    Migration(MigrationRecord),
}

impl CatalogRecord {
    /// What it is, which is in its key.
    pub fn sort(&self) -> Sort {
        match self {
            Self::Part(part) => Sort::of(part),
            Self::Migration(_) => Sort::Migration,
        }
    }

    /// The bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        match self {
            Self::Part(part) => match part {
                Part::NodeType {
                    name,
                    allows_undeclared,
                } => {
                    encode_name(name, &mut out);
                    out.push(u8::from(*allows_undeclared));
                }
                Part::RelationshipType {
                    name,
                    allows_undeclared,
                } => {
                    encode_name(name, &mut out);
                    // Parallel edges are always allowed so far.
                    out.extend([u8::from(*allows_undeclared), 0]);
                }
                Part::Property {
                    owner,
                    name,
                    kind,
                    optional,
                } => {
                    out.extend(owner.get().to_be_bytes());
                    encode_name(name, &mut out);
                    out.extend([kind_tag(*kind), u8::from(*optional)]);
                }
                Part::Endpoint {
                    relationship,
                    from,
                    to,
                } => {
                    for id in [relationship, from, to] {
                        out.extend(id.get().to_be_bytes());
                    }
                }
                Part::Index { property, unique } => {
                    out.extend(property.get().to_be_bytes());
                    out.push(u8::from(*unique));
                }
            },
            Self::Migration(migration) => {
                out.extend(migration.number.to_be_bytes());
                out.extend(migration.checksum);
                out.extend(migration.epoch.to_be_bytes());
            }
        }
        out
    }

    /// Reads an object that its key says is of this sort.
    ///
    /// # Errors
    ///
    /// For bytes that [`CatalogRecord::encode`] does not write.
    pub fn decode(sort: Sort, bytes: &[u8]) -> Result<Self> {
        let mut input = Input::value(bytes)?;
        let record = match sort {
            Sort::NodeType => Self::Part(Part::NodeType {
                name: input.name()?,
                allows_undeclared: input.flag()?,
            }),
            Sort::RelationshipType => {
                let part = Part::RelationshipType {
                    name: input.name()?,
                    allows_undeclared: input.flag()?,
                };
                if input.byte()? != 0 {
                    return Err(Corrupt);
                }
                Self::Part(part)
            }
            Sort::Property => Self::Part(Part::Property {
                owner: input.catalog()?,
                name: input.name()?,
                kind: match input.byte()? {
                    1 => Kind::Boolean,
                    2 => Kind::Int,
                    3 => Kind::Float,
                    4 => Kind::String,
                    _ => return Err(Corrupt),
                },
                optional: input.flag()?,
            }),
            Sort::Endpoint => Self::Part(Part::Endpoint {
                relationship: input.catalog()?,
                from: input.catalog()?,
                to: input.catalog()?,
            }),
            Sort::Index => Self::Part(Part::Index {
                property: input.catalog()?,
                unique: input.flag()?,
            }),
            Sort::Migration => Self::Migration(MigrationRecord {
                number: input.u32()?,
                checksum: input.array()?,
                epoch: input.u64()?,
            }),
        };
        input.end()?;
        Ok(record)
    }
}

/// The tag that a value of this kind starts with (RFC-0001 §4).
fn kind_tag(kind: Kind) -> u8 {
    match kind {
        Kind::Boolean => 1,
        Kind::Int => 2,
        Kind::Float => 3,
        Kind::String => 4,
    }
}

/// A node, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeRecord {
    /// Its type.
    pub type_id: CatalogId,
    /// Its properties.
    pub properties: Properties,
}

impl NodeRecord {
    /// The bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        out.extend(self.type_id.get().to_be_bytes());
        encode_properties(&self.properties, &mut out);
        out
    }

    /// Reads a record.
    ///
    /// # Errors
    ///
    /// For bytes that [`NodeRecord::encode`] does not write.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Input::value(bytes)?;
        let record = Self {
            type_id: input.catalog()?,
            properties: input.properties()?,
        };
        input.end()?;
        Ok(record)
    }
}

/// An edge, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdgeRecord {
    /// Its type.
    pub type_id: CatalogId,
    /// The node it starts at.
    pub from: NodeId,
    /// The node it ends at.
    pub to: NodeId,
    /// Its properties.
    pub properties: Properties,
}

impl EdgeRecord {
    /// The bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        out.extend(self.type_id.get().to_be_bytes());
        out.extend(self.from.get().to_be_bytes());
        out.extend(self.to.get().to_be_bytes());
        encode_properties(&self.properties, &mut out);
        out
    }

    /// Reads a record.
    ///
    /// # Errors
    ///
    /// For bytes that [`EdgeRecord::encode`] does not write.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Input::value(bytes)?;
        let record = Self {
            type_id: input.catalog()?,
            from: input.node()?,
            to: input.node()?,
            properties: input.properties()?,
        };
        input.end()?;
        Ok(record)
    }
}

/// The most ends in one block.
pub const BLOCK: usize = 250;

/// A block of ends: each edge with the node across it, in the order of the edges.
///
/// # Panics
///
/// In a debug build, for a block that [`decode_block`] would refuse.
pub fn encode_block(ends: &[(EdgeId, NodeId)]) -> Vec<u8> {
    debug_assert!((1..=BLOCK).contains(&ends.len()) && ends.is_sorted());
    let mut out = Vec::with_capacity(1 + ends.len() * 16);
    out.push(VERSION);
    for (edge, neighbor) in ends {
        out.extend(edge.get().to_be_bytes());
        out.extend(neighbor.get().to_be_bytes());
    }
    out
}

/// How many ends a block has, without reading them.
///
/// # Errors
///
/// For bytes that cannot be a block.
pub fn block_length(bytes: &[u8]) -> Result<usize> {
    let ends = Input::value(bytes)?.0.len();
    match ends % 16 == 0 && (16..=BLOCK * 16).contains(&ends) {
        true => Ok(ends / 16),
        false => Err(Corrupt),
    }
}

/// Reads a block.
///
/// # Errors
///
/// For bytes that [`encode_block`] does not write: an empty block, one with too
/// many ends, or one whose edges are not in order.
pub fn decode_block(bytes: &[u8]) -> Result<Vec<(EdgeId, NodeId)>> {
    let mut input = Input::value(bytes)?;
    if input.0.is_empty() || input.0.len() > BLOCK * 16 {
        return Err(Corrupt);
    }
    let mut ends: Vec<(EdgeId, NodeId)> = Vec::with_capacity(input.0.len() / 16);
    while !input.0.is_empty() {
        let (edge, neighbor) = (input.edge()?, input.node()?);
        if ends.last().is_some_and(|(last, _)| *last >= edge) {
            return Err(Corrupt);
        }
        ends.push((edge, neighbor));
    }
    Ok(ends)
}

/// The value of a numeric metadata key.
pub fn encode_number(number: u64) -> Vec<u8> {
    let mut out = vec![VERSION];
    out.extend(number.to_be_bytes());
    out
}

/// Reads the value of a numeric metadata key.
///
/// # Errors
///
/// For bytes that [`encode_number`] does not write.
pub fn decode_number(bytes: &[u8]) -> Result<u64> {
    let mut input = Input::value(bytes)?;
    let number = input.u64()?;
    input.end()?;
    Ok(number)
}

/// The value of `next_catalog_id`.
pub fn encode_next_catalog_id(id: u32) -> Vec<u8> {
    let mut out = vec![VERSION];
    out.extend(id.to_be_bytes());
    out
}

/// Reads the value of `next_catalog_id`.
///
/// # Errors
///
/// For bytes that [`encode_next_catalog_id`] does not write.
pub fn decode_next_catalog_id(bytes: &[u8]) -> Result<u32> {
    let mut input = Input::value(bytes)?;
    let id = input.u32()?;
    input.end()?;
    Ok(id)
}

/// The value of a key that says all by being there.
pub const EMPTY: &[u8] = &[VERSION];

/// What became of a request ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Its write was committed.
    Committed,
    /// It must never commit.
    Fence,
}

/// The stored receipt of a request (RFC-0001 §6.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// What became of it.
    pub state: State,
    /// What the request asked for. Zero for a fence.
    pub fingerprint: [u8; 32],
    /// Who asked.
    pub principal: String,
    /// The commit, or the latest one if this changed nothing. 0 for a fence.
    pub commit_seq: u64,
    /// When, in milliseconds since 1970.
    pub time: i64,
    /// What the client was told (RFC-0004 §5.2). Empty for a fence.
    pub body: Vec<u8>,
}

impl Receipt {
    /// The bytes.
    ///
    /// # Panics
    ///
    /// If the principal is 64 KiB or longer, or the body 4 GiB.
    pub fn encode(&self) -> Vec<u8> {
        let state = match self.state {
            State::Committed => 1,
            State::Fence => 2,
        };
        let mut out = vec![VERSION, state];
        out.extend(self.fingerprint);
        encode_name(&self.principal, &mut out);
        out.extend(self.commit_seq.to_be_bytes());
        out.extend(self.time.to_be_bytes());
        encode_bytes(&self.body, &mut out);
        out
    }

    /// Reads a receipt.
    ///
    /// # Errors
    ///
    /// For bytes that [`Receipt::encode`] does not write, and for a fence that
    /// says more than a fence can.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Input::value(bytes)?;
        let receipt = Self {
            state: match input.byte()? {
                1 => State::Committed,
                2 => State::Fence,
                _ => return Err(Corrupt),
            },
            fingerprint: input.array()?,
            principal: input.name()?,
            commit_seq: input.u64()?,
            time: input.u64()?.cast_signed(),
            body: input.bytes()?.to_vec(),
        };
        input.end()?;
        let silent =
            receipt.fingerprint == [0; 32] && receipt.commit_seq == 0 && receipt.body.is_empty();
        if receipt.state == State::Fence && !silent {
            return Err(Corrupt);
        }
        Ok(receipt)
    }
}

/// One changed object in a log entry: its record, or `None` if it was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogChange {
    /// The object: a node, an edge, or an object of the catalog.
    pub key: Key,
    /// Its record after the commit.
    pub value: Option<Vec<u8>>,
}

impl LogChange {
    /// The bytes it takes in an entry.
    pub fn size(&self) -> usize {
        let value = self.value.as_ref().map_or(0, |value| 4 + value.len());
        1 + 4 + self.key.encode().len() + value
    }
}

/// What one commit changed (RFC-0001 §6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// The request that made it.
    pub request: [u8; 16],
    /// Who asked.
    pub principal: String,
    /// When, in milliseconds since 1970.
    pub time: i64,
    /// The schema it was made under, or the one it made.
    pub catalog_epoch: u64,
    /// Each changed object once, in key order.
    pub changes: Vec<LogChange>,
}

impl LogEntry {
    /// The most bytes an entry may take (RFC-0001 §6.4).
    pub const LIMIT: usize = 256 << 20;

    /// What an entry takes before its changes.
    pub fn header(principal: &str) -> usize {
        // The version, the request, a length, the time, the epoch, and the count.
        1 + 16 + 2 + principal.len() + 8 + 8 + 4
    }

    /// The bytes.
    ///
    /// # Panics
    ///
    /// If a change is to something other than a node, an edge, or an object of the
    /// catalog, or a length does not fit its field.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        out.extend(self.request);
        encode_name(&self.principal, &mut out);
        out.extend(self.time.to_be_bytes());
        out.extend(self.catalog_epoch.to_be_bytes());
        let count = u32::try_from(self.changes.len()).expect("a commit is limited");
        out.extend(count.to_be_bytes());
        for change in &self.changes {
            out.push(match (&change.key, &change.value) {
                (Key::Node(_), Some(_)) => 1,
                (Key::Node(_), None) => 2,
                (Key::Edge(_), Some(_)) => 3,
                (Key::Edge(_), None) => 4,
                (Key::Catalog { .. }, Some(_)) => 5,
                (Key::Catalog { .. }, None) => 6,
                _ => unreachable!("only records are logged"),
            });
            encode_bytes(&change.key.encode(), &mut out);
            if let Some(value) = &change.value {
                encode_bytes(value, &mut out);
            }
        }
        out
    }

    /// Reads only when an entry was made.
    ///
    /// # Errors
    ///
    /// For bytes that begin like no entry.
    pub fn time(bytes: &[u8]) -> Result<i64> {
        let mut input = Input::value(bytes)?;
        let _request: [u8; 16] = input.array()?;
        input.name()?;
        Ok(input.u64()?.cast_signed())
    }

    /// Reads an entry.
    ///
    /// # Errors
    ///
    /// For bytes that [`LogEntry::encode`] does not write, and for changes out of
    /// order.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Input::value(bytes)?;
        let request = input.array()?;
        let principal = input.name()?;
        let time = input.u64()?.cast_signed();
        let catalog_epoch = input.u64()?;
        let count = input.u32()?;
        // Not reserved: the count is not to be trusted.
        let mut changes = Vec::new();
        let mut before: &[u8] = &[];
        for _ in 0..count {
            let operation = input.byte()?;
            let bytes = input.bytes()?;
            if bytes <= before {
                return Err(Corrupt);
            }
            before = bytes;
            let key = Key::decode(bytes)?;
            let value = match (operation, &key) {
                (1, Key::Node(_)) | (3, Key::Edge(_)) | (5, Key::Catalog { .. }) => {
                    Some(input.bytes()?.to_vec())
                }
                (2, Key::Node(_)) | (4, Key::Edge(_)) | (6, Key::Catalog { .. }) => None,
                _ => return Err(Corrupt),
            };
            changes.push(LogChange { key, value });
        }
        input.end()?;
        Ok(Self {
            request,
            principal,
            time,
            catalog_epoch,
            changes,
        })
    }
}

fn encode_name(name: &str, out: &mut Vec<u8>) {
    let length = u16::try_from(name.len()).expect("a name is short");
    out.extend(length.to_be_bytes());
    out.extend(name.as_bytes());
}

fn encode_bytes(bytes: &[u8], out: &mut Vec<u8>) {
    let length = u32::try_from(bytes.len()).expect("a stored part is under 4 GiB");
    out.extend(length.to_be_bytes());
    out.extend(bytes);
}

fn encode_properties(properties: &Properties, out: &mut Vec<u8>) {
    let count = u16::try_from(properties.len()).expect("an object has few properties");
    out.extend(count.to_be_bytes());
    for (key, value) in properties {
        match key {
            PropertyKey::Declared(id) => {
                out.push(0);
                out.extend(id.get().to_be_bytes());
            }
            PropertyKey::Undeclared(name) => {
                out.push(1);
                encode_name(name, out);
            }
        }
        encode_value(value, out);
    }
}

/// What is left to read.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    /// A stored value, after its version byte.
    fn value(bytes: &'a [u8]) -> Result<Self> {
        let mut input = Self(bytes);
        match input.byte()? {
            VERSION => Ok(input),
            _ => Err(Corrupt),
        }
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(length).ok_or(Corrupt)?;
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk().ok_or(Corrupt)?;
        self.0 = rest;
        Ok(*head)
    }

    fn byte(&mut self) -> Result<u8> {
        self.array().map(|[byte]| byte)
    }

    fn flag(&mut self) -> Result<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Corrupt),
        }
    }

    fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_be_bytes)
    }

    fn node(&mut self) -> Result<NodeId> {
        NodeId::new(self.u64()?).ok_or(Corrupt)
    }

    fn edge(&mut self) -> Result<EdgeId> {
        EdgeId::new(self.u64()?).ok_or(Corrupt)
    }

    fn catalog(&mut self) -> Result<CatalogId> {
        CatalogId::new(self.u32()?).ok_or(Corrupt)
    }

    fn name(&mut self) -> Result<String> {
        let length = u16::from_be_bytes(self.array()?);
        let bytes = self.take(length.into())?;
        let name = std::str::from_utf8(bytes).map_err(|_| Corrupt)?;
        Ok(name.to_owned())
    }

    fn bytes(&mut self) -> Result<&'a [u8]> {
        let length = usize::try_from(self.u32()?).map_err(|_| Corrupt)?;
        self.take(length)
    }

    fn properties(&mut self) -> Result<Properties> {
        let count = u16::from_be_bytes(self.array()?);
        let mut properties = Properties::new();
        for _ in 0..count {
            let key = match self.byte()? {
                0 => PropertyKey::Declared(self.catalog()?),
                1 => PropertyKey::Undeclared(self.name()?),
                _ => return Err(Corrupt),
            };
            let in_order = properties
                .last_key_value()
                .is_none_or(|(last, _)| *last < key);
            if !in_order {
                return Err(Corrupt);
            }
            properties.insert(key, decode_value(&mut self.0)?);
        }
        Ok(properties)
    }

    fn end(&self) -> Result<()> {
        match self.0 {
            [] => Ok(()),
            _ => Err(Corrupt),
        }
    }
}
