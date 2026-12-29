//! Reading and writing the graph. One write is one transaction of the store, and
//! keeps the records and everything derived from them in step.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

use manjo_core::{Catalog, CatalogId, Corrupt, EdgeId, NodeId, Value, encode_ordered};

use crate::ends::{self, Side};
use crate::layout::{
    self, Direction, EMPTY, EdgeRecord, Key, LogChange, LogEntry, NodeRecord, Properties,
    PropertyKey, Receipt, State, decode_block, decode_number, encode_number,
};
use crate::store::{self, Read, Store, Write};
use crate::sum::{self, Sound};

/// The layout this code reads and writes. 0 while it is not frozen.
const FORMAT: u32 = 0;
/// The most an indexed value may take in its ordered form (RFC-0001 §7).
const INDEXED_BYTES: usize = 480;

/// A node or an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Element {
    /// A node.
    Node(NodeId),
    /// An edge.
    Edge(EdgeId),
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
        /// One of the nodes.
        node: NodeId,
    },
    /// An indexed value is too long.
    TooLong,
    /// The request ID was used for something else.
    Conflict,
    /// There are no IDs left.
    Exhausted,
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
            Self::TooLong => write!(f, "an indexed value takes over {INDEXED_BYTES} bytes"),
            Self::Conflict => f.write_str("this request ID was used for another request"),
            Self::Exhausted => f.write_str("there are no IDs left"),
        }
    }
}

impl std::error::Error for Error {}

impl From<store::Error> for Error {
    fn from(error: store::Error) -> Self {
        Self::Store(error)
    }
}

/// The result of an operation on the graph.
pub type Result<T = ()> = std::result::Result<T, Error>;

fn damaged(what: impl fmt::Display) -> impl FnOnce(Corrupt) -> Error {
    move |_| Error::Corrupt(what.to_string())
}

/// What the schema says, by ID.
#[derive(Debug, Default)]
pub(crate) struct Rules {
    /// The indexed properties of each node type, and whether each is unique.
    ///
    /// The catalog gives an index no ID of its own yet (RFC-0001 §6.2), so the
    /// property's ID stands for it.
    pub nodes: HashMap<CatalogId, Vec<(CatalogId, bool)>>,
    /// The node types each relationship type may join, as (from, to).
    pub edges: HashMap<CatalogId, HashSet<(CatalogId, CatalogId)>>,
}

impl Rules {
    fn new(catalog: &Catalog) -> Self {
        let mut rules = Self::default();
        for (_, node_type) in catalog.node_types() {
            let indexed = node_type.properties.values().filter(|p| p.indexed);
            let indexed = indexed.map(|p| (p.id, p.unique)).collect();
            rules.nodes.insert(node_type.id, indexed);
        }
        for (_, relationship) in catalog.relationship_types() {
            let endpoints = relationship.endpoints().collect();
            rules.edges.insert(relationship.id, endpoints);
        }
        rules
    }

    pub fn allows(&self, type_id: CatalogId, from: CatalogId, to: CatalogId) -> bool {
        let pairs = self.edges.get(&type_id);
        pairs.is_some_and(|pairs| pairs.contains(&(from, to)))
    }

    /// The index entries a node must have, in their ordered form.
    pub fn entries(&self, record: &NodeRecord) -> Vec<(CatalogId, Vec<u8>, bool)> {
        let indexed = self.nodes.get(&record.type_id).into_iter().flatten();
        let entries = indexed.filter_map(|&(property, unique)| {
            let value = record.properties.get(&PropertyKey::Declared(property))?;
            let mut ordered = Vec::new();
            encode_ordered(value, &mut ordered);
            Some((property, ordered, unique))
        });
        entries.collect()
    }
}

/// A graph on a store.
#[derive(Debug)]
pub struct Graph<S> {
    store: S,
    pub(crate) rules: Rules,
    keeps: Keeps,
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

fn meta(name: &str) -> Vec<u8> {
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
fn scan<'r, R: Read>(
    read: &'r R,
    prefix: &[u8],
) -> Result<impl Iterator<Item = Result<(Key, Sound<R::Bytes<'r>>)>> + use<'r, R>> {
    let entries = read.range(prefix, layout::after(prefix).as_deref())?;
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
    /// Opens the graph in this store, or makes an empty one. The schema must be
    /// the one it was made with; it is not stored yet.
    ///
    /// # Errors
    ///
    /// [`Error::Format`] for a layout this code does not know, and
    /// [`Error::Corrupt`] for a store that holds something else.
    pub fn open(store: S, catalog: Catalog, uuid: [u8; 16]) -> Result<Self> {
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
                sum::put(write, &meta("database_uuid"), &[EMPTY, &uuid].concat())?;
                let numbers = [
                    ("next_node_id", 1),
                    ("next_edge_id", 1),
                    ("catalog_epoch", 1),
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
            rules: Rules::new(&catalog),
            keeps: Keeps {
                receipts: true,
                log: true,
            },
        })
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
        Ok(Snapshot(self.store.read()?))
    }

    /// Runs `work` once for each request ID, and commits what it changed with the
    /// receipt and the log entry. `work` returns the body of the receipt. A
    /// request that has committed before gets its first receipt again, and
    /// `work` does not run.
    ///
    /// # Errors
    ///
    /// The error of `work`, [`Error::Conflict`] or [`Error::NotUnique`], or any
    /// error of the store. Nothing is changed, unless the store's error is
    /// uncertain.
    pub fn write(
        &self,
        request: &Request,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<Vec<u8>>,
    ) -> Result<Receipt> {
        self.store.write(|write| {
            let found = match self.keeps.receipts {
                true => receipt(write, request.id)?,
                false => None,
            };
            if let Some(found) = found {
                let same = found.fingerprint == request.fingerprint;
                return match found.state {
                    State::Committed if same => Ok(found),
                    _ => Err(Error::Conflict),
                };
            }
            let mut transaction = Transaction {
                next_node: number(write, "next_node_id")?,
                next_edge: number(write, "next_edge_id")?,
                write,
                rules: &self.rules,
                keeps: self.keeps,
                touched: BTreeMap::new(),
                unique: BTreeSet::new(),
            };
            let body = work(&mut transaction)?;
            transaction.commit(request, body)
        })
    }
}

/// A committed state of the graph.
#[derive(Debug)]
pub struct Snapshot<R>(R);

impl<R: Read> Snapshot<R> {
    /// The number of the latest commit that changed something.
    ///
    /// # Errors
    ///
    /// Any error of the store, or [`Error::Corrupt`]. So for every method here.
    pub fn commit_seq(&self) -> Result<u64> {
        number(&self.0, "commit_seq")
    }

    /// The highest node ID given out so far, or 0. The node may be gone.
    pub fn highest_node(&self) -> Result<u64> {
        Ok(number(&self.0, "next_node_id")?.saturating_sub(1))
    }

    /// A node.
    pub fn node(&self, id: NodeId) -> Result<Option<NodeRecord>> {
        node(&self.0, id)
    }

    /// An edge.
    pub fn edge(&self, id: EdgeId) -> Result<Option<EdgeRecord>> {
        edge(&self.0, id)
    }

    /// Every node, by ID.
    pub fn nodes(&self) -> Result<impl Iterator<Item = Result<(NodeId, NodeRecord)>> + use<'_, R>> {
        let entries = scan(&self.0, layout::NODES)?;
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
        let entries = scan(&self.0, layout::EDGES)?;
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
        let entries = scan(
            &self.0,
            &layout::adjacent(node, Some((direction, Some(type_id)))),
        )?;
        Ok(entries.flat_map(|entry| {
            let block = entry.and_then(|(key, bytes)| {
                let ends = decode_block(bytes.as_ref());
                ends.map_err(|_| Error::Corrupt(format!("the block {key:?}")))
            });
            let (ends, error) = match block {
                Ok(ends) => (ends, None),
                Err(error) => (Vec::new(), Some(Err(error))),
            };
            ends.into_iter().map(Ok).chain(error)
        }))
    }

    /// The nodes of a type, by ID.
    pub fn members(
        &self,
        type_id: CatalogId,
    ) -> Result<impl Iterator<Item = Result<NodeId>> + use<'_, R>> {
        let entries = scan(&self.0, &layout::members(type_id))?;
        Ok(entries.map(|entry| match entry?.0 {
            Key::Member { node, .. } => Ok(node),
            _ => Err(Error::Corrupt("a membership entry".to_owned())),
        }))
    }

    /// The first node with this value of an indexed property.
    pub fn find(&self, property: CatalogId, value: &Value) -> Result<Option<NodeId>> {
        let mut ordered = Vec::new();
        encode_ordered(value, &mut ordered);
        holders(&self.0, property, &ordered)?.next().transpose()
    }

    /// What became of a request.
    pub fn receipt(&self, request: &[u8; 16]) -> Result<Option<Receipt>> {
        receipt(&self.0, *request)
    }

    /// What a commit changed.
    pub fn log(&self, commit_seq: u64) -> Result<Option<LogEntry>> {
        let bytes = sum::get(&self.0, &Key::Log(commit_seq).encode())?;
        let entry = bytes.map(|bytes| LogEntry::decode(bytes.as_ref()));
        let entry = entry.transpose();
        entry.map_err(damaged(format!("log entry {commit_seq}")))
    }
}

/// One write. Every change keeps the derived entries in step with the records.
pub struct Transaction<'a, W> {
    write: &'a mut W,
    rules: &'a Rules,
    keeps: Keeps,
    next_node: u64,
    next_edge: u64,
    /// The record of each changed object before the first change, by key.
    touched: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    /// The values given to unique properties, to be checked at the end.
    unique: BTreeSet<(CatalogId, Vec<u8>)>,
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

    /// Adds a node.
    ///
    /// # Errors
    ///
    /// [`Error::NotAllowed`] for an unknown type, and [`Error::TooLong`].
    pub fn add_node(&mut self, type_id: CatalogId, properties: Properties) -> Result<NodeId> {
        if !self.rules.nodes.contains_key(&type_id) {
            return Err(Error::NotAllowed);
        }
        let id = NodeId::new(self.next_node).ok_or(Error::Exhausted)?;
        let record = NodeRecord {
            type_id,
            properties,
        };
        self.save_node(id, None, &record)?;
        self.next_node += 1;
        let member = Key::Member { type_id, node: id };
        sum::put(self.write, &member.encode(), EMPTY)?;
        Ok(id)
    }

    /// Adds an edge between two nodes.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] for a node that is not there, and
    /// [`Error::NotAllowed`] for types the schema does not join.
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
        if !self.rules.allows(type_id, source, target) {
            return Err(Error::NotAllowed);
        }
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
        Ok(id)
    }

    /// Sets a property, or removes it with `None`.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], and [`Error::TooLong`].
    pub fn set(&mut self, element: Element, key: PropertyKey, value: Option<Value>) -> Result {
        let change = |properties: &mut Properties| match value {
            Some(value) => drop(properties.insert(key, value)),
            None => drop(properties.remove(&key)),
        };
        match element {
            Element::Node(id) => {
                let before = node(self.write, id)?.ok_or(Error::NotFound(element))?;
                let mut after = before.clone();
                change(&mut after.properties);
                self.save_node(id, Some(&before), &after)
            }
            Element::Edge(id) => {
                let mut record = edge(self.write, id)?.ok_or(Error::NotFound(element))?;
                change(&mut record.properties);
                self.save(Key::Edge(id), Some(&record.encode()))
            }
        }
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
        }
        for edge in edges {
            self.remove_edge(edge)?;
        }
        for (index, value, _) in self.rules.entries(&record) {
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
        let old = before.map(|record| self.rules.entries(record));
        let old = old.unwrap_or_default();
        let new = self.rules.entries(after);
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
            if entry.2 {
                self.unique.insert((entry.0, entry.1.clone()));
            }
        }
        self.save(Key::Node(id), Some(&after.encode()))
    }

    /// Stores or removes a record, and remembers what it was.
    fn save(&mut self, key: Key, value: Option<&[u8]>) -> Result {
        let key = key.encode();
        if !self.touched.contains_key(&key) {
            let before = sum::get(self.write, &key)?.map(|bytes| bytes.as_ref().to_vec());
            self.touched.insert(key.clone(), before);
        }
        match value {
            Some(value) => sum::put(self.write, &key, value)?,
            None => self.write.delete(&key)?,
        }
        Ok(())
    }

    fn commit(self, request: &Request, body: Vec<u8>) -> Result<Receipt> {
        for (property, value) in &self.unique {
            let mut nodes = holders(self.write, *property, value)?;
            let _first = nodes.next().transpose()?;
            if let Some(node) = nodes.next().transpose()? {
                let property = *property;
                return Err(Error::NotUnique { property, node });
            }
        }
        // An object that ends as it began has not changed, and one that did not
        // outlive the write was never there.
        let mut changes = Vec::new();
        for (key, before) in self.touched {
            let value = sum::get(self.write, &key)?.map(|bytes| bytes.as_ref().to_vec());
            if value != before {
                let key = Key::decode(&key).map_err(damaged("a key"))?;
                changes.push(LogChange { key, value });
            }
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
        let receipt = Receipt {
            state: State::Committed,
            fingerprint: request.fingerprint,
            principal: request.principal.clone(),
            commit_seq,
            time: request.time,
            body,
        };
        if self.keeps.receipts {
            let key = Key::Receipt(request.id).encode();
            sum::put(self.write, &key, &receipt.encode())?;
        }
        Ok(receipt)
    }
}
