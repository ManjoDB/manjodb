//! Reading and writing the graph. One write is one transaction of the store, and
//! keeps the records and everything derived from them in step.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use manjo_core::{
    Catalog, CatalogError, CatalogId, Corrupt, EdgeId, NodeId, Part, Value, encode_ordered,
};

use crate::ends::{self, Side};
use crate::layout::{
    self, CatalogRecord, Direction, EMPTY, EdgeRecord, Key, LogChange, LogEntry, NodeRecord,
    Properties, PropertyKey, Receipt, State, decode_block, decode_number, encode_next_catalog_id,
    encode_number,
};
use crate::schema::{Migrations, Schema, Schemas};
use crate::store::{self, Read, Store, Write};
use crate::sum::{self, Sound};

mod migrate;
mod requests;

pub(crate) use requests::expired;

pub use migrate::Limits;
pub use requests::{Windows, made};

/// The layout this code reads and writes. 0 was a prototype.
pub const FORMAT: u32 = 1;
/// The most an indexed value may take in its ordered form (RFC-0001 §7).
pub const INDEXED_BYTES: usize = 480;

/// A node or an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Element {
    /// A node.
    Node(NodeId),
    /// An edge.
    Edge(EdgeId),
}

impl From<NodeId> for Element {
    fn from(id: NodeId) -> Self {
        Self::Node(id)
    }
}

impl From<EdgeId> for Element {
    fn from(id: EdgeId) -> Self {
        Self::Edge(id)
    }
}

impl fmt::Display for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node(id) => write!(f, "node {id}"),
            Self::Edge(id) => write!(f, "edge {id}"),
        }
    }
}

/// Why the graph could not do something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The store failed.
    Store(store::Error),
    /// The stored data is not what this code writes.
    Corrupt(String),
    /// The database has a layout this code does not know.
    Format(u32),
    /// There is no such object.
    NotFound(Element),
    /// The schema does not allow it.
    NotAllowed,
    /// The node still has edges.
    HasEdges(NodeId),
    /// Two nodes hold one value of a unique property.
    NotUnique {
        /// The property.
        property: CatalogId,
        /// The one of them that this write touched first.
        node: NodeId,
    },
    /// A value has another kind than its property.
    WrongKind {
        /// The property.
        property: CatalogId,
    },
    /// An object lacks a required property.
    Missing {
        /// The property.
        property: CatalogId,
        /// The object.
        element: Element,
    },
    /// A text is too long, or too long to be indexed.
    TooLong,
    /// An object has more properties than a record can hold.
    TooMany,
    /// The request ID was used for something else.
    Conflict,
    /// Somebody was told that this request never happened, so it never will.
    Fenced,
    /// The request ID is so old that nobody knows any more whether it was used.
    Expired,
    /// There are no IDs left.
    Exhausted,
    /// One write changes more than a log entry can hold.
    TooMuch,
    /// One write changes more objects than it was allowed to.
    TooManyObjects,
    /// A change of the schema was refused.
    Schema(Box<CatalogError>),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Corrupt(what) => write!(f, "the stored data is damaged: {what}"),
            Self::Format(format) => write!(f, "the database has the unknown format {format}"),
            Self::NotFound(element) => write!(f, "there is no {element}"),
            Self::NotAllowed => f.write_str("the schema does not allow this"),
            Self::HasEdges(node) => write!(f, "node {node} still has edges"),
            Self::NotUnique { property, node } => {
                let property = property.get();
                write!(
                    f,
                    "node {node} repeats a value of unique property {property}"
                )
            }
            Self::WrongKind { property } => {
                write!(f, "property {} has another kind", property.get())
            }
            Self::Missing { property, element } => {
                write!(
                    f,
                    "{element} lacks the required property {}",
                    property.get()
                )
            }
            Self::TooLong => write!(
                f,
                "a text takes over 64 KiB, or over {INDEXED_BYTES} bytes in an index"
            ),
            Self::TooMany => f.write_str("an object has at most 65,535 properties"),
            Self::Conflict => f.write_str("this request ID was used for another request"),
            Self::Fenced => f.write_str("this request ID was fenced; use a new one"),
            Self::Expired => {
                f.write_str("this request ID has expired; check the data, then use a new one")
            }
            Self::Exhausted => f.write_str("there are no IDs left"),
            Self::TooMuch => {
                let limit = LogEntry::LIMIT >> 20;
                write!(f, "one write changes more than {limit} MiB")
            }
            Self::TooManyObjects => f.write_str("one write changes too many objects"),
            Self::Schema(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<store::Error> for Error {
    fn from(error: store::Error) -> Self {
        Self::Store(error)
    }
}

impl From<CatalogError> for Error {
    fn from(error: CatalogError) -> Self {
        Self::Schema(Box::new(error))
    }
}

/// The result of an operation on the graph.
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

fn damaged(what: impl fmt::Display) -> impl FnOnce(Corrupt) -> Error {
    move |_| Error::Corrupt(what.to_string())
}

/// A graph on a store.
#[derive(Debug)]
pub struct Graph<S> {
    store: S,
    schemas: Schemas,
    keeps: Keeps,
    /// The most bytes a log entry may take.
    limit: usize,
    /// The number and the time of the oldest log entry, once it was looked at.
    oldest: Mutex<Option<(u64, i64)>>,
}

/// The random IDs of a new database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Which database it is. A restored copy keeps it.
    pub database: [u8; 16],
    /// Which history its commits belong to. A restored copy starts a new one.
    pub timeline: [u8; 16],
}

/// What a commit stores besides the graph. Always both, except in measurements.
#[derive(Clone, Copy, Debug)]
struct Keeps {
    receipts: bool,
    log: bool,
}

/// Who asks for a write, and how to know it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The request ID.
    pub id: [u8; 16],
    /// What tells this request from another that uses its ID by mistake.
    pub fingerprint: [u8; 32],
    /// Who asks.
    pub principal: String,
    /// The time, in milliseconds since 1970.
    pub time: i64,
}

pub(crate) fn meta(name: &str) -> Vec<u8> {
    Key::Meta(name.to_owned()).encode()
}

pub(crate) fn number(read: &impl Read, name: &str) -> Result<u64> {
    let bytes = sum::get(read, &meta(name))?;
    let bytes = bytes.ok_or_else(|| Error::Corrupt(format!("`{name}` is missing")))?;
    decode_number(bytes.as_ref()).map_err(damaged(name))
}

fn node(read: &impl Read, id: NodeId) -> Result<Option<NodeRecord>> {
    let bytes = sum::get(read, &Key::Node(id).encode())?;
    let record = bytes.map(|bytes| NodeRecord::decode(bytes.as_ref()));
    record.transpose().map_err(damaged(Element::Node(id)))
}

fn edge(read: &impl Read, id: EdgeId) -> Result<Option<EdgeRecord>> {
    let bytes = sum::get(read, &Key::Edge(id).encode())?;
    let record = bytes.map(|bytes| EdgeRecord::decode(bytes.as_ref()));
    record.transpose().map_err(damaged(Element::Edge(id)))
}

fn receipt(read: &impl Read, request: [u8; 16]) -> Result<Option<Receipt>> {
    let bytes = sum::get(read, &Key::Receipt(request).encode())?;
    let receipt = bytes.map(|bytes| Receipt::decode(bytes.as_ref()));
    receipt.transpose().map_err(damaged("a receipt"))
}

/// The entries whose keys start like this.
pub(crate) fn scan<'r, R: Read>(
    read: &'r R,
    prefix: &[u8],
) -> Result<impl Iterator<Item = Result<(Key, Sound<R::Bytes<'r>>)>> + use<'r, R>> {
    scan_from(read, prefix, prefix)
}

/// The same, from a key on.
fn scan_from<'r, R: Read>(
    read: &'r R,
    prefix: &[u8],
    from: &[u8],
) -> Result<impl Iterator<Item = Result<(Key, Sound<R::Bytes<'r>>)>> + use<'r, R>> {
    let entries = read.range(from, layout::after(prefix).as_deref())?;
    Ok(entries.map(|entry| {
        let (key, value) = entry?;
        let bytes = key.as_ref();
        let value = sum::unseal(bytes, value).map_err(|_| sum::wrong(bytes))?;
        let key = Key::decode(bytes).map_err(damaged("a key"))?;
        Ok((key, value))
    }))
}

/// Both sides of an edge, each with the node across it.
pub(crate) fn sides(record: &EdgeRecord) -> [(Side, NodeId); 2] {
    let side = |node, direction| Side {
        node,
        direction,
        type_id: record.type_id,
    };
    [
        (side(record.from, Direction::Out), record.to),
        (side(record.to, Direction::In), record.from),
    ]
}

/// Where a list of nodes starts, whose keys end in the ID of the node.
fn starting(prefix: &[u8], from: Option<NodeId>) -> Vec<u8> {
    let mut start = prefix.to_vec();
    start.extend(from.iter().flat_map(|node| node.get().to_be_bytes()));
    start
}

/// The start of the keys of a node's blocks, and the key where to begin.
fn blocks(
    node: NodeId,
    direction: Direction,
    type_id: CatalogId,
    from: Option<EdgeId>,
) -> (Vec<u8>, Vec<u8>) {
    let prefix = layout::adjacent(node, Some((direction, Some(type_id))));
    // A block is named after its last edge.
    let block = |last| Key::Block {
        node,
        direction,
        type_id,
        last: Some(last),
    };
    let start = from.map_or_else(|| prefix.clone(), |edge| block(edge).encode());
    (prefix, start)
}

/// The nodes that hold a value in an index.
fn holders<'r, R: Read>(
    read: &'r R,
    index: CatalogId,
    value: &[u8],
) -> Result<impl Iterator<Item = Result<NodeId>> + use<'r, R>> {
    let entries = scan(read, &layout::indexed(index, value))?;
    Ok(entries.map(|entry| match entry?.0 {
        Key::Index { node, .. } => Ok(node),
        _ => Err(Error::Corrupt("an index entry".to_owned())),
    }))
}

impl<S: Store> Graph<S> {
    /// Opens the graph in this store, or makes an empty one with these IDs. An
    /// empty one has no types: [`Graph::migrate`] and [`Graph::push`] give it some.
    ///
    /// # Errors
    ///
    /// [`Error::Format`] for a layout this code does not know, and
    /// [`Error::Corrupt`] for a store that holds something else.
    pub fn open(store: S, new: Identity) -> Result<Self> {
        let made = store.read()?.get(&meta("format"))?.map(|bytes| {
            let bytes = bytes.as_ref();
            let digits = bytes.strip_prefix(EMPTY).and_then(|b| b.try_into().ok());
            digits.map(u32::from_be_bytes)
        });
        match made {
            Some(Some(FORMAT)) => {}
            Some(Some(format)) => return Err(Error::Format(format)),
            Some(None) => return Err(Error::Corrupt("`format`".to_owned())),
            None => store.write(|write| {
                if write.range(&[], None)?.next().is_some() {
                    let what = "it holds data, and none of it says what format";
                    return Err(Error::Corrupt(what.to_owned()));
                }
                // Without a checksum, so that any version can read it.
                write.put(&meta("format"), &[EMPTY, &FORMAT.to_be_bytes()].concat())?;
                for (name, id) in [
                    ("database_uuid", new.database),
                    ("timeline_id", new.timeline),
                ] {
                    sum::put(write, &meta(name), &[EMPTY, &id].concat())?;
                }
                let first = encode_next_catalog_id(1);
                sum::put(write, &meta("next_catalog_id"), &first)?;
                let numbers = [
                    ("next_node_id", 1),
                    ("next_edge_id", 1),
                    ("catalog_epoch", 0),
                    ("commit_seq", 0),
                    ("log_floor", 1),
                    ("receipt_floor", 0),
                ];
                for (name, number) in numbers {
                    sum::put(write, &meta(name), &encode_number(number))?;
                }
                Ok(())
            })?,
        }
        Ok(Self {
            store,
            schemas: Schemas::default(),
            keeps: Keeps {
                receipts: true,
                log: true,
            },
            limit: LogEntry::LIMIT,
            oldest: Mutex::default(),
        })
    }

    /// Gives a database without a schema this one, as its first commit. A
    /// database that has a schema must have this one. Unlike [`Graph::push`], it
    /// keeps the IDs that the catalog has. For tests and tools.
    ///
    /// # Errors
    ///
    /// [`Error::Conflict`] for a database with another schema, and any error of
    /// the store.
    pub fn with_schema(self, catalog: &Catalog) -> Result<Self> {
        let read = self.read()?;
        let (epoch, same) = (read.epoch(), read.catalog() == catalog);
        drop(read);
        match (epoch, same) {
            (0, _) => {
                let request = Request {
                    id: [0xff; 16],
                    fingerprint: [0; 32],
                    principal: String::new(),
                    time: 0,
                };
                self.write(&request, |tx| {
                    // There is no data yet that could break it.
                    tx.set_catalog(catalog.clone(), Migrations::new())?;
                    Ok(Vec::new())
                })?;
                Ok(self)
            }
            (_, true) => Ok(self),
            _ => Err(Error::Conflict),
        }
    }

    /// Stores receipts and the log only if asked to. Without receipts, a repeated
    /// request runs again; so this is for measuring only.
    #[cfg(feature = "lab")]
    #[must_use]
    pub fn keeping(mut self, receipts: bool, log: bool) -> Self {
        self.keeps = Keeps { receipts, log };
        self
    }

    /// The store underneath.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Gives the store back.
    pub fn into_store(self) -> S {
        self.store
    }

    /// The latest committed state.
    ///
    /// # Errors
    ///
    /// Any error of the store.
    pub fn read(&self) -> Result<Snapshot<S::Reader<'_>>> {
        let read = self.store.read()?;
        let schema = self.schemas.of(&read)?;
        Ok(Snapshot { read, schema })
    }

    /// Runs `work` once for each request ID, and commits what it changed with the
    /// receipt and the log entry. `work` returns the body of the receipt. A
    /// request that has committed before gets its first receipt again, and
    /// `work` does not run.
    ///
    /// # Errors
    ///
    /// The error of `work`, [`Error::Conflict`], [`Error::Missing`] or
    /// [`Error::NotUnique`], or any error of the store. Nothing is changed, unless
    /// the store's error is uncertain.
    pub fn write(
        &self,
        request: &Request,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<Vec<u8>>,
    ) -> Result<Receipt> {
        self.write_as(request, work)
    }

    /// The same, for `work` with an error of its own.
    ///
    /// # Errors
    ///
    /// As for [`Graph::write`].
    pub fn write_as<E: From<Error>>(
        &self,
        request: &Request,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<Vec<u8>, E>,
    ) -> Result<Receipt, E> {
        self.run(|transaction| {
            let found = match transaction.keeps.receipts {
                true => requests::answer(transaction.write, request)?,
                false => None,
            };
            if let Some(found) = found {
                return Ok(Done::Before(found));
            }
            let body = work(transaction)?;
            let commit_seq = transaction.commit(request)?;
            let receipt = Receipt {
                state: State::Committed,
                fingerprint: request.fingerprint,
                principal: request.principal.clone(),
                commit_seq,
                time: request.time,
                body,
            };
            if transaction.keeps.receipts {
                let key = Key::Receipt(request.id).encode();
                let put = sum::put(transaction.write, &key, &receipt.encode());
                put?;
            }
            Ok(Done::Now(receipt))
        })
    }

    /// Commits what `work` changed, without a receipt: nobody can ask for it again.
    /// Returns what `work` returned, and the number of the latest commit. The ID of
    /// the request must be from [`unrecorded_id`].
    ///
    /// # Errors
    ///
    /// As for [`Graph::write`], but never [`Error::Conflict`].
    pub fn write_unrecorded<T, E: From<Error>>(
        &self,
        request: &Request,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<T, E>,
    ) -> Result<(T, u64), E> {
        debug_assert!(is_unrecorded(&request.id));
        self.run(|transaction| {
            let done = work(transaction)?;
            Ok(Done::Now((done, transaction.commit(request)?)))
        })
    }

    /// Runs `work` and everything a commit checks and writes, and then undoes it all.
    ///
    /// # Errors
    ///
    /// As for [`Graph::write_unrecorded`].
    pub fn dry_run<T, E: From<Error>>(
        &self,
        request: &Request,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut kept = None;
        let undone = self.run(|transaction| -> Result<Done<()>, E> {
            let done = work(transaction)?;
            transaction.commit(request)?;
            kept = Some(done);
            // Any error undoes it. Nobody sees this one.
            Err(Error::Conflict.into())
        });
        match (kept, undone) {
            (Some(done), _) => Ok(done),
            (None, Err(error)) => Err(error),
            (None, Ok(())) => unreachable!("it never commits"),
        }
    }

    fn run<T, E: From<Error>>(
        &self,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<Done<T>, E>,
    ) -> Result<T, E> {
        let done = self.store.write(|write| {
            let start = |write: &S::Writer<'_>| {
                let node = number(write, "next_node_id")?;
                Ok((
                    self.schemas.of(write)?,
                    node,
                    number(write, "next_edge_id")?,
                ))
            };
            let start = start(write).map_err(|error: Error| Carried(error.into()));
            let (schema, next_node, next_edge) = start?;
            let mut transaction = Transaction {
                next_node,
                next_edge,
                epoch: schema.epoch,
                schema,
                write,
                limit: self.limit,
                most: usize::MAX,
                keeps: self.keeps,
                changed: BTreeMap::new(),
                step: 0,
                touched: BTreeMap::new(),
                checked: false,
                new_schema: None,
            };
            let done = work(&mut transaction).map_err(Carried)?;
            Ok((done, transaction.new_schema))
        });
        let (done, new_schema) = done.map_err(|Carried(error)| error)?;
        // Only now is it sure that there is such an epoch.
        if let Some(schema) = new_schema {
            self.schemas.add(&schema);
        }
        match done {
            Done::Now(done) | Done::Before(done) => Ok(done),
        }
    }
}

/// How a write ended: just now, or when it was first sent.
enum Done<T> {
    Now(T),
    Before(T),
}

/// Any error, on its way through the store.
struct Carried<E>(E);

impl<E: From<Error>> From<store::Error> for Carried<E> {
    fn from(error: store::Error) -> Self {
        Self(Error::Store(error).into())
    }
}

/// An ID for a write that keeps no receipt, from 16 random bytes: a UUID of
/// version 8, while requests have version 7. So `check` knows that nothing is
/// missing, and nobody takes it for a request.
pub fn unrecorded_id(mut random: [u8; 16]) -> [u8; 16] {
    random[6] = 0x80 | random[6] & 0x0f;
    random[8] = 0x80 | random[8] & 0x3f;
    random
}

/// Whether an ID is from [`unrecorded_id`].
pub(crate) fn is_unrecorded(id: &[u8; 16]) -> bool {
    id[6] >> 4 == 8
}

/// A committed state of the graph, with the schema it had then.
#[derive(Debug)]
pub struct Snapshot<R> {
    read: R,
    schema: Arc<Schema>,
}

impl<R: Read> Snapshot<R> {
    /// The schema.
    pub fn catalog(&self) -> &Catalog {
        &self.schema.catalog
    }

    /// How many migrations were applied.
    pub fn migrations(&self) -> usize {
        self.schema.migrations.len()
    }

    pub(crate) fn store(&self) -> &R {
        &self.read
    }

    /// How often the schema has changed.
    pub fn epoch(&self) -> u64 {
        self.schema.epoch
    }

    /// The number of the latest commit that changed something.
    ///
    /// # Errors
    ///
    /// Any error of the store, or [`Error::Corrupt`]. So for every method here.
    pub fn commit_seq(&self) -> Result<u64> {
        number(&self.read, "commit_seq")
    }

    /// The ID of the database.
    pub fn database(&self) -> Result<[u8; 16]> {
        let bytes = sum::get(&self.read, &meta("database_uuid"))?;
        let id = bytes.and_then(|bytes| bytes.as_ref().strip_prefix(EMPTY)?.try_into().ok());
        id.ok_or_else(|| Error::Corrupt("the ID of the database".to_owned()))
    }

    /// The history its commits belong to. A restore begins a new one.
    pub fn timeline(&self) -> Result<[u8; 16]> {
        let bytes = sum::get(&self.read, &meta("timeline_id"))?;
        let id = bytes.and_then(|bytes| bytes.as_ref().strip_prefix(EMPTY)?.try_into().ok());
        id.ok_or_else(|| Error::Corrupt("the ID of the timeline".to_owned()))
    }

    /// The highest node ID given out so far, or 0. The node may be gone.
    pub fn highest_node(&self) -> Result<u64> {
        Ok(number(&self.read, "next_node_id")?.saturating_sub(1))
    }

    /// A node.
    pub fn node(&self, id: NodeId) -> Result<Option<NodeRecord>> {
        node(&self.read, id)
    }

    /// An edge.
    pub fn edge(&self, id: EdgeId) -> Result<Option<EdgeRecord>> {
        edge(&self.read, id)
    }

    /// Every node, by ID.
    pub fn nodes(&self) -> Result<impl Iterator<Item = Result<(NodeId, NodeRecord)>> + use<'_, R>> {
        let entries = scan(&self.read, layout::NODES)?;
        Ok(entries.map(|entry| match entry? {
            (Key::Node(id), bytes) => {
                let record = NodeRecord::decode(bytes.as_ref());
                Ok((id, record.map_err(damaged(Element::Node(id)))?))
            }
            _ => Err(Error::Corrupt("a node".to_owned())),
        }))
    }

    /// Every edge, by ID.
    pub fn edges(&self) -> Result<impl Iterator<Item = Result<(EdgeId, EdgeRecord)>> + use<'_, R>> {
        let entries = scan(&self.read, layout::EDGES)?;
        Ok(entries.map(|entry| match entry? {
            (Key::Edge(id), bytes) => {
                let record = EdgeRecord::decode(bytes.as_ref());
                Ok((id, record.map_err(damaged(Element::Edge(id)))?))
            }
            _ => Err(Error::Corrupt("an edge".to_owned())),
        }))
    }

    /// The edges of one type on one side of a node, by ID, each with the node
    /// across it.
    pub fn neighbors(
        &self,
        node: NodeId,
        direction: Direction,
        type_id: CatalogId,
    ) -> Result<impl Iterator<Item = Result<(EdgeId, NodeId)>> + use<'_, R>> {
        self.neighbors_from(node, direction, type_id, None)
    }

    /// The same, from this edge on. What comes before it is mostly not read.
    pub fn neighbors_from(
        &self,
        node: NodeId,
        direction: Direction,
        type_id: CatalogId,
        from: Option<EdgeId>,
    ) -> Result<impl Iterator<Item = Result<(EdgeId, NodeId)>> + use<'_, R>> {
        let (prefix, start) = blocks(node, direction, type_id, from);
        let entries = scan_from(&self.read, &prefix, &start)?;
        let ends = entries.flat_map(|entry| {
            let block = entry.and_then(|(key, bytes)| {
                let ends = decode_block(bytes.as_ref());
                ends.map_err(|_| Error::Corrupt(format!("the block {key:?}")))
            });
            let (ends, error) = match block {
                Ok(ends) => (ends, None),
                Err(error) => (Vec::new(), Some(Err(error))),
            };
            ends.into_iter().map(Ok).chain(error)
        });
        Ok(ends.skip_while(move |end| matches!(end, Ok((edge, _)) if Some(*edge) < from)))
    }

    /// How many edges [`Snapshot::neighbors_from`] would give. It reads the blocks
    /// and not the edges in them, and stops once it is sure of more than `most`.
    pub fn degree_from(
        &self,
        node: NodeId,
        direction: Direction,
        type_id: CatalogId,
        from: Option<EdgeId>,
        most: u64,
    ) -> Result<u64> {
        let (prefix, start) = blocks(node, direction, type_id, from);
        let mut count = 0;
        for entry in scan_from(&self.read, &prefix, &start)? {
            let (key, bytes) = entry?;
            let ends = layout::block_length(bytes.as_ref());
            let ends = ends.map_err(|_| Error::Corrupt(format!("the block {key:?}")))?;
            // The cursor can be anywhere in the first block.
            let first = count == 0 && from.is_some();
            count += match first {
                true => {
                    let ends = decode_block(bytes.as_ref());
                    let ends = ends.map_err(|_| Error::Corrupt(format!("the block {key:?}")))?;
                    ends.iter().filter(|(edge, _)| Some(*edge) >= from).count() as u64
                }
                false => ends as u64,
            };
            if count > most {
                break;
            }
        }
        Ok(count)
    }

    /// The nodes of a type, by ID.
    pub fn members(
        &self,
        type_id: CatalogId,
    ) -> Result<impl Iterator<Item = Result<NodeId>> + use<'_, R>> {
        self.members_from(type_id, None)
    }

    /// The same, from this node on.
    pub fn members_from(
        &self,
        type_id: CatalogId,
        from: Option<NodeId>,
    ) -> Result<impl Iterator<Item = Result<NodeId>> + use<'_, R>> {
        let prefix = layout::members(type_id);
        let entries = scan_from(&self.read, &prefix, &starting(&prefix, from))?;
        Ok(entries.map(|entry| match entry?.0 {
            Key::Member { node, .. } => Ok(node),
            _ => Err(Error::Corrupt("a membership entry".to_owned())),
        }))
    }

    /// The first node with this value of an indexed property. A property without an
    /// index is [`Error::NotAllowed`].
    pub fn find(&self, property: CatalogId, value: &Value) -> Result<Option<NodeId>> {
        let mut ordered = Vec::new();
        encode_ordered(value, &mut ordered);
        let index = self.schema.rules.index_on(property);
        let index = index.ok_or(Error::NotAllowed)?;
        holders(&self.read, index, &ordered)?.next().transpose()
    }

    /// The nodes that hold this value of an indexed property, by ID, from this one
    /// on. A property without an index is [`Error::NotAllowed`].
    pub fn holders_from(
        &self,
        property: CatalogId,
        value: &Value,
        from: Option<NodeId>,
    ) -> Result<impl Iterator<Item = Result<NodeId>> + use<'_, R>> {
        let mut ordered = Vec::new();
        encode_ordered(value, &mut ordered);
        let index = self.schema.rules.index_on(property);
        let prefix = layout::indexed(index.ok_or(Error::NotAllowed)?, &ordered);
        let entries = scan_from(&self.read, &prefix, &starting(&prefix, from))?;
        Ok(entries.map(|entry| match entry?.0 {
            Key::Index { node, .. } => Ok(node),
            _ => Err(Error::Corrupt("an index entry".to_owned())),
        }))
    }

    /// What became of a request.
    pub fn receipt(&self, request: &[u8; 16]) -> Result<Option<Receipt>> {
        receipt(&self.read, *request)
    }

    /// The receipt of a request that has committed, or `None` if it may still run.
    ///
    /// # Errors
    ///
    /// [`Error::Expired`], [`Error::Fenced`], [`Error::Conflict`], or any error of the
    /// store.
    pub fn answer(&self, request: &Request) -> Result<Option<Receipt>> {
        requests::answer(&self.read, request)
    }

    /// What is known of a request, whatever it asked for: its receipt, or its fence.
    ///
    /// # Errors
    ///
    /// [`Error::Expired`], [`Error::Conflict`] for the request of somebody else, or
    /// any error of the store.
    pub fn known(&self, request: &Request) -> Result<Option<Receipt>> {
        requests::known(&self.read, request)
    }

    /// The time at or before which request IDs are refused, or 0.
    pub fn receipt_floor(&self) -> Result<u64> {
        number(&self.read, "receipt_floor")
    }

    /// The first commit that is still in the log.
    pub fn log_floor(&self) -> Result<u64> {
        number(&self.read, "log_floor")
    }

    /// What a commit changed.
    pub fn log(&self, commit_seq: u64) -> Result<Option<LogEntry>> {
        let bytes = sum::get(&self.read, &Key::Log(commit_seq).encode())?;
        let entry = bytes.map(|bytes| LogEntry::decode(bytes.as_ref()));
        let entry = entry.transpose();
        entry.map_err(damaged(format!("log entry {commit_seq}")))
    }
}

/// What a write did to an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// It is new.
    Created,
    /// Its record differs. Gaining or losing an edge does not change a node.
    Updated,
    /// It is gone.
    Removed,
}

/// The count of an object's properties has 16 bits.
fn few(properties: &Properties) -> Result {
    match u16::try_from(properties.len()) {
        Ok(_) => Ok(()),
        Err(_) => Err(Error::TooMany),
    }
}

/// One write. Every change keeps the derived entries in step with the records.
pub struct Transaction<'a, W> {
    write: &'a mut W,
    schema: Arc<Schema>,
    /// The epoch before this write.
    epoch: u64,
    limit: usize,
    keeps: Keeps,
    pub(crate) next_node: u64,
    pub(crate) next_edge: u64,
    /// The record of each changed object before the first change, by key.
    changed: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    step: usize,
    /// Which step first gave an object its properties, or some of them, and the
    /// type of the object. These are checked at the end.
    touched: BTreeMap<Element, (usize, CatalogId)>,
    /// Whether they were checked, and nothing has touched them since.
    checked: bool,
    /// The most objects that may change.
    most: usize,
    /// The schema that this write has made, once it is about to commit.
    new_schema: Option<Arc<Schema>>,
}

impl<W: Write> Transaction<'_, W> {
    /// A node, as this write sees it.
    ///
    /// # Errors
    ///
    /// Any error of the store, or [`Error::Corrupt`].
    pub fn node(&self, id: NodeId) -> Result<Option<NodeRecord>> {
        node(self.write, id)
    }

    /// Refuses the write once it has changed more objects than this, those that
    /// end as they began included. Without it, only memory is a limit.
    pub fn allow_objects(&mut self, most: usize) {
        self.most = most;
    }

    /// The epoch of the schema, as this write sees it.
    pub fn catalog_epoch(&self) -> u64 {
        self.schema.epoch
    }

    /// Whether objects of a type may have this property.
    pub fn allows(&self, type_id: CatalogId, key: &PropertyKey) -> bool {
        let demands = self.schema.rules.types.get(&type_id);
        demands.is_some_and(|demands| demands.has(key))
    }

    /// An edge, as this write sees it.
    ///
    /// # Errors
    ///
    /// Any error of the store, or [`Error::Corrupt`].
    pub fn edge(&self, id: EdgeId) -> Result<Option<EdgeRecord>> {
        edge(self.write, id)
    }

    /// Up to two nodes that hold this value of an indexed property, as this write
    /// sees them. A unique property can have two until the end of the write.
    ///
    /// # Errors
    ///
    /// [`Error::NotAllowed`] for a property without an index, and any error of the
    /// store.
    pub fn find(&self, property: CatalogId, value: &Value) -> Result<Vec<NodeId>> {
        let index = self.schema.rules.index_on(property);
        let mut ordered = Vec::new();
        encode_ordered(value, &mut ordered);
        let found = holders(self.write, index.ok_or(Error::NotAllowed)?, &ordered)?;
        found.take(2).collect()
    }

    /// What this write has done to each object so far, by ID. An object that is as
    /// it was, or that did not outlive the write, is not there.
    ///
    /// # Errors
    ///
    /// Any error of the store, or [`Error::Corrupt`].
    pub fn effects(&self) -> Result<Vec<(Element, CatalogId, Effect)>> {
        let mut effects = Vec::new();
        for (key, before) in &self.changed {
            let after = sum::get(self.write, key)?.map(|bytes| bytes.as_ref().to_vec());
            if after == *before {
                continue;
            }
            let effect = match (before, &after) {
                (None, _) => Effect::Created,
                (Some(_), Some(_)) => Effect::Updated,
                (Some(_), None) => Effect::Removed,
            };
            let Some(record) = after.as_ref().or(before.as_ref()) else {
                continue;
            };
            let key = Key::decode(key).map_err(damaged("a key"))?;
            let (element, type_id) = match key {
                Key::Node(id) => {
                    let record = NodeRecord::decode(record);
                    let element = Element::Node(id);
                    (element, record.map_err(damaged(element))?.type_id)
                }
                Key::Edge(id) => {
                    let record = EdgeRecord::decode(record);
                    let element = Element::Edge(id);
                    (element, record.map_err(damaged(element))?.type_id)
                }
                _ => continue,
            };
            effects.push((element, type_id, effect));
        }
        Ok(effects)
    }

    /// Says that what follows belongs to another step. If several rules are broken
    /// in the end, the object of the earliest step is the one reported.
    pub fn next_step(&mut self) {
        self.step += 1;
    }

    fn touch(&mut self, element: Element, type_id: CatalogId) {
        self.checked = false;
        self.touched.entry(element).or_insert((self.step, type_id));
    }

    /// Whether the properties of a new object are allowed, one by one.
    fn allowed(&self, type_id: CatalogId, properties: &Properties) -> Result {
        let demands = self.schema.rules.types.get(&type_id);
        let demands = demands.ok_or(Error::NotAllowed)?;
        let mut all = properties.iter();
        all.try_for_each(|(key, value)| demands.allows(key, value))?;
        few(properties)
    }

    /// The schema, as this write sees it.
    pub fn catalog(&self) -> &Catalog {
        &self.schema.catalog
    }

    /// Stores a schema. It must be made from the one before, so that what stays
    /// keeps its ID and what is new gets one never used before. The data must fit
    /// it already.
    pub(crate) fn set_catalog(&mut self, catalog: Catalog, migrations: Migrations) -> Result {
        debug_assert!(catalog.next_id() >= self.schema.catalog.next_id());
        let (old, new) = (self.schema.catalog.to_parts(), catalog.to_parts());
        let object = |id: CatalogId, part: &Part| {
            let record = CatalogRecord::Part(part.clone());
            let sort = record.sort();
            (Key::Catalog { sort, id }, record.encode())
        };
        for (&id, part) in &old {
            let (key, _) = object(id, part);
            let after = new.get(&id).map(|part| object(id, part));
            if after.is_none_or(|(after, _)| after != key) {
                self.save(key, None)?;
            }
        }
        for (&id, part) in &new {
            if old.get(&id) != Some(part) {
                let (key, value) = object(id, part);
                self.save(key, Some(&value))?;
            }
        }
        // One write is one epoch, however often it changes the schema.
        self.schema = Arc::new(Schema::new(self.epoch + 1, catalog, migrations));
        self.checked = false;
        Ok(())
    }

    /// Adds a node.
    ///
    /// # Errors
    ///
    /// [`Error::NotAllowed`] for an unknown type, or a property it does not have,
    /// [`Error::WrongKind`], [`Error::TooLong`], and [`Error::TooMany`].
    pub fn add_node(&mut self, type_id: CatalogId, properties: Properties) -> Result<NodeId> {
        if !self.schema.rules.nodes.contains_key(&type_id) {
            return Err(Error::NotAllowed);
        }
        self.allowed(type_id, &properties)?;
        let id = NodeId::new(self.next_node).ok_or(Error::Exhausted)?;
        let record = NodeRecord {
            type_id,
            properties,
        };
        self.save_node(id, None, &record)?;
        self.next_node += 1;
        let member = Key::Member { type_id, node: id };
        sum::put(self.write, &member.encode(), EMPTY)?;
        self.touch(Element::Node(id), type_id);
        Ok(id)
    }

    /// Adds an edge between two nodes.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] for a node that is not there, and
    /// [`Error::NotAllowed`] for types the schema does not join. For its
    /// properties, as for [`Self::add_node`].
    pub fn add_edge(
        &mut self,
        type_id: CatalogId,
        from: NodeId,
        to: NodeId,
        properties: Properties,
    ) -> Result<EdgeId> {
        let type_of = |id| -> Result<CatalogId> {
            let found = node(self.write, id)?.ok_or(Error::NotFound(Element::Node(id)))?;
            Ok(found.type_id)
        };
        let (source, target) = (type_of(from)?, type_of(to)?);
        if !self.schema.rules.allows(type_id, source, target) {
            return Err(Error::NotAllowed);
        }
        self.allowed(type_id, &properties)?;
        let id = EdgeId::new(self.next_edge).ok_or(Error::Exhausted)?;
        let record = EdgeRecord {
            type_id,
            from,
            to,
            properties,
        };
        self.save(Key::Edge(id), Some(&record.encode()))?;
        self.next_edge += 1;
        for (side, neighbor) in sides(&record) {
            ends::add(self.write, side, id, neighbor)?;
        }
        self.touch(Element::Edge(id), type_id);
        Ok(id)
    }

    /// Sets a property, or removes it with `None`.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`]. Otherwise as for [`Self::add_node`].
    pub fn set(&mut self, element: Element, key: PropertyKey, value: Option<Value>) -> Result {
        let schema = Arc::clone(&self.schema);
        let change = |type_id: CatalogId, properties: &mut Properties| {
            let demands = schema.rules.types.get(&type_id);
            let demands = demands.ok_or(Error::NotAllowed)?;
            match value {
                Some(value) => {
                    demands.allows(&key, &value)?;
                    properties.insert(key, value);
                }
                None if demands.has(&key) => drop(properties.remove(&key)),
                None => return Err(Error::NotAllowed),
            }
            few(properties)
        };
        let type_id = match element {
            Element::Node(id) => {
                let before = node(self.write, id)?.ok_or(Error::NotFound(element))?;
                let mut after = before.clone();
                change(before.type_id, &mut after.properties)?;
                self.save_node(id, Some(&before), &after)?;
                before.type_id
            }
            Element::Edge(id) => {
                let mut record = edge(self.write, id)?.ok_or(Error::NotFound(element))?;
                change(record.type_id, &mut record.properties)?;
                self.save(Key::Edge(id), Some(&record.encode()))?;
                record.type_id
            }
        };
        self.touch(element, type_id);
        Ok(())
    }

    /// Removes an edge.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`].
    pub fn remove_edge(&mut self, id: EdgeId) -> Result {
        let missing = Error::NotFound(Element::Edge(id));
        let record = edge(self.write, id)?.ok_or(missing)?;
        for (side, _) in sides(&record) {
            ends::remove(self.write, side, id)?;
        }
        self.save(Key::Edge(id), None)
    }

    /// Removes a node, and its edges if asked to.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], and [`Error::HasEdges`] unless asked to remove them.
    pub fn remove_node(&mut self, id: NodeId, with_edges: bool) -> Result {
        let missing = Error::NotFound(Element::Node(id));
        let record = node(self.write, id)?.ok_or(missing)?;
        // A self-loop is found from both sides.
        let mut edges = BTreeSet::new();
        for entry in scan(self.write, &layout::adjacent(id, None))? {
            if !with_edges {
                return Err(Error::HasEdges(id));
            }
            let (key, block) = entry?;
            let ends = decode_block(block.as_ref());
            let ends = ends.map_err(damaged(format!("the block {key:?}")))?;
            edges.extend(ends.into_iter().map(|(edge, _)| edge));
            if edges.len() > self.most {
                return Err(Error::TooManyObjects);
            }
        }
        for edge in edges {
            self.remove_edge(edge)?;
        }
        for (index, value, _) in self.schema.rules.entries(&record) {
            let entry = Key::Index {
                index,
                value,
                node: id,
            };
            self.write.delete(&entry.encode())?;
        }
        let member = Key::Member {
            type_id: record.type_id,
            node: id,
        };
        self.write.delete(&member.encode())?;
        self.save(Key::Node(id), None)
    }

    /// Stores a node's record and moves its index entries.
    fn save_node(&mut self, id: NodeId, before: Option<&NodeRecord>, after: &NodeRecord) -> Result {
        let old = before.map(|record| self.schema.rules.entries(record));
        let old = old.unwrap_or_default();
        let new = self.schema.rules.entries(after);
        // Before anything changes: the caller may go on after an error.
        if new.iter().any(|(_, value, _)| value.len() > INDEXED_BYTES) {
            return Err(Error::TooLong);
        }
        let key = |(index, value, _): &(CatalogId, Vec<u8>, bool)| {
            let entry = Key::Index {
                index: *index,
                value: value.clone(),
                node: id,
            };
            entry.encode()
        };
        for entry in old.iter().filter(|entry| !new.contains(entry)) {
            self.write.delete(&key(entry))?;
        }
        for entry in new.iter().filter(|entry| !old.contains(entry)) {
            sum::put(self.write, &key(entry), EMPTY)?;
        }
        self.save(Key::Node(id), Some(&after.encode()))
    }

    /// Stores or removes a record, and remembers what it was.
    fn save(&mut self, key: Key, value: Option<&[u8]>) -> Result {
        let key = key.encode();
        if !self.changed.contains_key(&key) {
            let before = sum::get(self.write, &key)?.map(|bytes| bytes.as_ref().to_vec());
            self.changed.insert(key.clone(), before);
            if self.changed.len() > self.most {
                return Err(Error::TooManyObjects);
            }
        }
        match value {
            Some(value) => sum::put(self.write, &key, value)?,
            None => self.write.delete(&key)?,
        }
        Ok(())
    }

    /// Required properties and unique values. Of several failures, the one of the
    /// earliest step is reported; then nodes before edges, by ID; then required
    /// before unique; then by the ID of the property (RFC-0002 §6).
    ///
    /// The commit does this too, unless it was done and nothing has changed since.
    ///
    /// # Errors
    ///
    /// [`Error::Missing`] or [`Error::NotUnique`].
    pub fn check(&mut self) -> Result {
        if !self.checked {
            self.check_touched()?;
            self.checked = true;
        }
        Ok(())
    }

    fn check_touched(&self) -> Result {
        let types = &self.schema.rules.types;
        let mut touched: Vec<_> = self.touched.iter().collect();
        touched.sort_unstable_by_key(|&(element, (step, _))| (step, element));
        for (&element, (_, type_id)) in touched {
            let Some(demands) = types.get(type_id).filter(|demands| demands.deferred) else {
                continue;
            };
            let properties = match element {
                Element::Node(id) => node(self.write, id)?.map(|record| record.properties),
                Element::Edge(id) => edge(self.write, id)?.map(|record| record.properties),
            };
            // It may be gone again.
            let Some(properties) = properties else {
                continue;
            };
            let value = |property: CatalogId| properties.get(&PropertyKey::Declared(property));
            for (&property, declared) in &demands.declared {
                if declared.required && value(property).is_none() {
                    return Err(Error::Missing { property, element });
                }
            }
            let Element::Node(id) = element else {
                continue;
            };
            for (&property, declared) in &demands.declared {
                let (Some(index), Some(value)) = (declared.unique, value(property)) else {
                    continue;
                };
                let mut ordered = Vec::new();
                encode_ordered(value, &mut ordered);
                for holder in holders(self.write, index, &ordered)? {
                    if holder? != id {
                        return Err(Error::NotUnique { property, node: id });
                    }
                }
            }
        }
        Ok(())
    }

    /// Writes the log entry and the counters. Returns the number of the latest
    /// commit, which is this one if it changed anything.
    fn commit(&mut self, request: &Request) -> Result<u64> {
        self.check()?;
        // An object that ends as it began has not changed, and one that did not
        // outlive the write was never there.
        let mut changes = Vec::new();
        let mut size = LogEntry::header(&request.principal);
        for (key, before) in std::mem::take(&mut self.changed) {
            let value = sum::get(self.write, &key)?.map(|bytes| bytes.as_ref().to_vec());
            if value != before {
                let key = Key::decode(&key).map_err(damaged("a key"))?;
                let change = LogChange { key, value };
                size += change.size();
                // Before the rest takes even more memory.
                if size > self.limit {
                    return Err(Error::TooMuch);
                }
                changes.push(change);
            }
        }
        let of_schema = |change: &LogChange| matches!(change.key, Key::Catalog { .. });
        if changes.iter().any(of_schema) {
            let schema = &self.schema;
            self.new_schema = Some(Arc::clone(schema));
            let next = encode_next_catalog_id(schema.catalog.next_id());
            sum::put(self.write, &meta("next_catalog_id"), &next)?;
            let epoch = encode_number(schema.epoch);
            sum::put(self.write, &meta("catalog_epoch"), &epoch)?;
        }
        // IDs are never used twice, not even those of objects that are gone.
        let counters = [
            ("next_node_id", self.next_node),
            ("next_edge_id", self.next_edge),
        ];
        for (name, next) in counters {
            if number(self.write, name)? != next {
                sum::put(self.write, &meta(name), &encode_number(next))?;
            }
        }
        let mut commit_seq = number(self.write, "commit_seq")?;
        if !changes.is_empty() {
            commit_seq += 1;
            let entry = LogEntry {
                request: request.id,
                principal: request.principal.clone(),
                time: request.time,
                catalog_epoch: number(self.write, "catalog_epoch")?,
                changes,
            };
            if self.keeps.log {
                sum::put(self.write, &Key::Log(commit_seq).encode(), &entry.encode())?;
            }
            sum::put(self.write, &meta("commit_seq"), &encode_number(commit_seq))?;
        }
        Ok(commit_seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Memory;

    #[test]
    fn a_write_too_large_for_the_log_changes_nothing() {
        let schema = r#"{"format": 1, "nodeTypes": {"T": {}}}"#;
        let catalog = Catalog::from_schema_document(schema).unwrap();
        let new = Identity {
            database: [1; 16],
            timeline: [2; 16],
        };
        let db = Graph::open(Memory::default(), new).unwrap();
        let mut db = db.with_schema(&catalog).unwrap();
        let id = catalog.node_type("T").unwrap().id;
        let request = |n| Request {
            id: [n; 16],
            fingerprint: [n; 32],
            principal: "me".to_owned(),
            time: 0,
        };
        let node = LogChange {
            key: Key::Node(NodeId::new(1).unwrap()),
            value: Some(
                NodeRecord {
                    type_id: id,
                    properties: Properties::new(),
                }
                .encode(),
            ),
        };
        db.limit = LogEntry::header("me") + 3 * node.size();
        let add = |db: &Graph<Memory>, n, nodes| {
            db.write(&request(n), |tx| {
                for _ in 0..nodes {
                    tx.add_node(id, Properties::new())?;
                }
                Ok(Vec::new())
            })
        };
        assert_eq!(add(&db, 1, 4), Err(Error::TooMuch));
        assert_eq!(db.read().unwrap().nodes().unwrap().count(), 0);
        add(&db, 1, 3).unwrap();
        let read = db.read().unwrap();
        assert_eq!(read.nodes().unwrap().count(), 3);
        let entry = read.log(2).unwrap().unwrap();
        assert_eq!(entry.encode().len(), db.limit, "the limit is exact");
    }
}
