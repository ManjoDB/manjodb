//! Checks a database against the invariants of plan §22.1: I1 to I6, and I8. I7 is
//! about what a crash leaves, and the fault tests use this for it.
//!
//! **In memory that does not grow with the data.** What is derived must be the same
//! set as what the records call for. So one pass adds up a fingerprint of each entry
//! on both sides. If two sums differ, a second pass looks each entry up and says
//! which one it is.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher as _, Hash, RandomState};

use manjo_core::{CatalogId, Corrupt, EdgeId, NodeId};

use crate::graph::{Element, Error, Graph, Result, expired, is_unrecorded, number, sides};
use crate::layout::{
    CATALOGS, CatalogRecord, Direction, EMPTY, EdgeRecord, Key, LogEntry, NodeRecord, Properties,
    PropertyKey, Receipt, State, after, decode_block, decode_next_catalog_id, decode_number,
};
use crate::schema::{Rules, Schema, next_id, put_together};
use crate::store::{Read, Store};
use crate::sum;

mod detail;
mod quick;

/// More than this many problems are only counted.
const PROBLEMS: usize = 100;
/// The most objects that the log may change again later. Each takes some memory while
/// the log is read, because only its last change can be compared.
const PENDING: usize = 1_000_000;

/// How much to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// The counters, the catalog, and a sample of everything else.
    Quick,
    /// Everything.
    Full,
}

/// What a problem is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// The IDs, counters, and floors of the database.
    Metadata,
    /// The schema.
    Catalog,
    /// A node.
    Node,
    /// An edge.
    Edge,
    /// The lists of edges at each node.
    Adjacency,
    /// The lists of nodes of each type.
    Membership,
    /// The indexes.
    Index,
    /// What a client was told.
    Receipt,
    /// The log of commits.
    Log,
    /// Something that belongs to none of these.
    Unknown,
}

impl Kind {
    /// The name in reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Catalog => "catalog",
            Self::Node => "node",
            Self::Edge => "edge",
            Self::Adjacency => "adjacency",
            Self::Membership => "membership",
            Self::Index => "index",
            Self::Receipt => "receipt",
            Self::Log => "log",
            Self::Unknown => "unknown",
        }
    }

    /// Whether it follows from the records, and so can be made again.
    pub fn is_derived(self) -> bool {
        matches!(self, Self::Adjacency | Self::Membership | Self::Index)
    }

    /// The kind of a stored key, by its first byte.
    pub(crate) fn of(key: &[u8]) -> Self {
        match key.first() {
            Some(1) => Self::Metadata,
            Some(2) => Self::Catalog,
            Some(3) => Self::Node,
            Some(4) => Self::Edge,
            Some(5) => Self::Adjacency,
            Some(6) => Self::Membership,
            Some(7) => Self::Index,
            Some(9) => Self::Receipt,
            Some(10) => Self::Log,
            _ => Self::Unknown,
        }
    }
}

/// Something that is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// What it is about.
    pub kind: Kind,
    /// What is wrong, for people.
    pub what: String,
    /// The node or edge, if it is about one.
    pub element: Option<Element>,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.what)
    }
}

/// What a check has found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// What is wrong, at most 100. A sound database has nothing here.
    pub problems: Vec<Problem>,
    /// How many more there are.
    pub more: u64,
    /// How many of all are about something that nothing else can give back.
    others: u64,
    /// How much was looked at: nodes, edges, receipts, and log entries.
    pub checked: BTreeMap<&'static str, u64>,
    /// What could not be checked, or was not.
    pub unchecked: Vec<String>,
}

impl Report {
    /// Whether nothing is wrong, as far as was checked.
    pub fn is_sound(&self) -> bool {
        self.problems.is_empty()
    }

    /// Whether all that is wrong can be made again from the records.
    pub fn can_be_rebuilt(&self) -> bool {
        self.others == 0
    }
}

/// The problems of a full check, as text. `log` says whether to compare the records
/// with the log.
///
/// # Errors
///
/// As for [`inspect`].
pub fn check<S: Store>(graph: &Graph<S>, log: bool) -> Result<Vec<String>> {
    let report = full(graph.store(), log)?;
    Ok(report.problems.iter().map(Problem::to_string).collect())
}

/// Checks a database, and describes what is wrong with it.
///
/// # Errors
///
/// When the store cannot be read. What is stored in it never causes one.
pub fn inspect<S: Store>(graph: &Graph<S>, depth: Depth) -> Result<Report> {
    match depth {
        Depth::Quick => quick::sample(graph.store()),
        Depth::Full => full(graph.store(), true),
    }
}

/// Two different ways to hash, so that two sets with the same sums are the same.
#[derive(Debug, Default)]
struct Hashes([RandomState; 2]);

/// A set of entries that were seen, in any order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seen {
    count: u64,
    sums: [u64; 2],
}

impl Seen {
    fn add(&mut self, hashes: &Hashes, entry: &impl Hash) {
        self.count += 1;
        for (sum, hash) in self.sums.iter_mut().zip(&hashes.0) {
            *sum = sum.wrapping_add(hash.hash_one(entry));
        }
    }
}

/// One derived family: what is there, and what the records call for.
#[derive(Clone, Copy, Debug, Default)]
struct Derived {
    there: Seen,
    needed: Seen,
    /// Whether something about it was odd in itself.
    odd: bool,
}

impl Derived {
    fn differs(&self) -> bool {
        self.odd || self.there != self.needed
    }
}

/// The objects of one family, as the log tells of them.
#[derive(Clone, Copy, Debug, Default)]
struct Told {
    /// The highest ID so far. A higher one is a new object, because IDs only rise.
    highest: u64,
    /// How many there are.
    live: i64,
}

struct Check<'a, R> {
    read: &'a R,
    report: Report,
    /// The epoch after the log entries seen so far.
    epoch: Option<u64>,
    /// Receipts of requests made until then may be gone.
    receipt_floor: u64,
    /// Objects that are not as the log had them, unless a later entry says so. `None`
    /// if there were too many.
    pending: Option<HashSet<Vec<u8>>>,
    /// The catalog, the nodes, and the edges.
    told: [Told; 3],
}

/// The counters, in the order in which the metadata lists them.
struct Counters {
    next_node: u64,
    next_edge: u64,
    epoch: u64,
    commit_seq: u64,
    log_floor: u64,
}

fn full<S: Store>(store: &S, log: bool) -> Result<Report> {
    let read = store.read()?;
    let mut check = Check::new(&read);
    let counters = check.counters();
    // Without a schema that makes sense, nothing can be held against it.
    let schema = check.schema(counters.epoch)?;
    let rules = schema.as_ref().map(|schema| &schema.rules);
    let hashes = Hashes::default();
    let [mut ends, mut members, mut indexed] = [Derived::default(); 3];
    let (mut nodes, mut edges, mut receipts, mut objects) = (0_u64, 0_u64, 0_u64, 0_u64);
    let mut next_log = counters.log_floor;
    let mut last_index: Option<(Vec<u8>, NodeId)> = None;
    let mut blocks = Blocks::new(&read)?;

    for entry in read.range(&[], None)? {
        let (key, value) = entry?;
        let bytes = key.as_ref();
        let kind = Kind::of(bytes);
        let Ok(key) = Key::decode(bytes) else {
            check.problem(kind, None, format!("the key {bytes:02x?} is not one"));
            continue;
        };
        if key == Key::Meta("format".to_owned()) {
            // It has no checksum, and opening the graph has checked it.
            continue;
        }
        let Ok(value) = sum::unseal(bytes, value) else {
            let what = format!("the checksum of {key:?} is wrong");
            check.problem(kind, element(&key), what);
            continue;
        };
        let value = value.as_ref();
        match key {
            Key::Meta(name) => check.meta(&name, value),
            // Checked together, before all else.
            Key::Catalog { .. } => objects += 1,
            Key::Node(id) => {
                nodes += 1;
                let Some(record) = check.node(id, value, counters.next_node, rules) else {
                    continue;
                };
                members.needed.add(&hashes, &(record.type_id, id));
                for (index, value, _) in rules.map_or(Vec::new(), |rules| rules.entries(&record)) {
                    indexed.needed.add(&hashes, &(index, value, id));
                }
            }
            Key::Edge(id) => {
                edges += 1;
                let Some(record) = check.edge(id, value, counters.next_edge, rules) else {
                    continue;
                };
                for (side, neighbor) in sides(&record) {
                    let entry = (side.node, side.direction, side.type_id, id, neighbor);
                    ends.needed.add(&hashes, &entry);
                }
                // The lists below show only one end at a time.
                if rules.is_some_and(|rules| !any_pair(rules, record.type_id)) {
                    check.joins(id, &record, rules)?;
                }
            }
            Key::Block {
                node,
                direction,
                type_id,
                last,
            } => {
                let Ok(block) = decode_block(value) else {
                    check.problem(kind, None, format!("the block {bytes:02x?} is damaged"));
                    ends.odd = true;
                    continue;
                };
                ends.odd |= !blocks.fits((node, direction, type_id), last, &block, rules)?;
                for (edge, neighbor) in block {
                    let entry = (node, direction, type_id, edge, neighbor);
                    ends.there.add(&hashes, &entry);
                }
            }
            Key::Member { type_id, node } => {
                members.odd |= value != EMPTY;
                members.there.add(&hashes, &(type_id, node));
            }
            Key::Index {
                index,
                value: of,
                node,
            } => {
                indexed.odd |= value != EMPTY;
                let holds = [&index.get().to_be_bytes()[..], &of].concat();
                indexed.there.add(&hashes, &(index, of, node));
                let on = rules.and_then(|rules| rules.indexes.get(&index));
                if on.is_some_and(|on| on.unique)
                    && let Some((_, other)) = last_index.as_ref().filter(|(last, _)| *last == holds)
                {
                    check.twice(index, *other, node, rules)?;
                }
                last_index = Some((holds, node));
            }
            Key::Receipt(_) => {
                receipts += 1;
                check.receipt(value, counters.commit_seq);
            }
            Key::Log(number) => {
                if number != next_log {
                    let what = format!("log entry {next_log} is missing");
                    check.problem(Kind::Log, None, what);
                }
                next_log = number + 1;
                check.log(number, value, log)?;
            }
        }
    }

    let entries = next_log - counters.log_floor;
    if next_log != counters.commit_seq + 1 {
        let (last, commit_seq) = (next_log.saturating_sub(1), counters.commit_seq);
        let what = format!("the log ends at {last}, and the last commit is {commit_seq}");
        check.problem(Kind::Log, None, what);
    }
    if ends.differs() {
        detail::ends(&mut check, rules)?;
    }
    if members.differs() {
        detail::members(&mut check)?;
    }
    if let Some(rules) = rules.filter(|_| indexed.differs()) {
        detail::indexes(&mut check, rules)?;
    }
    if log {
        check.logged(&counters, [objects, nodes, edges])?;
    }
    if receipts > 0 {
        let what = "what the receipts say, because nothing else knows it";
        check.report.unchecked.push(what.to_owned());
    }
    check.report.checked = [
        ("nodes", nodes),
        ("edges", edges),
        ("receipts", receipts),
        ("log entries", entries),
    ]
    .into();
    Ok(check.report)
}

fn element(key: &Key) -> Option<Element> {
    match *key {
        Key::Node(id) => Some(Element::Node(id)),
        Key::Edge(id) => Some(Element::Edge(id)),
        _ => None,
    }
}

/// Whether each source type of a relationship may be joined with each of its targets.
/// Then an edge is allowed if each of its ends is.
fn any_pair(rules: &Rules, type_id: CatalogId) -> bool {
    let Some(pairs) = rules.edges.get(&type_id) else {
        return true;
    };
    let from: HashSet<_> = pairs.iter().map(|(from, _)| from).collect();
    let to: HashSet<_> = pairs.iter().map(|(_, to)| to).collect();
    pairs.len() == from.len() * to.len()
}

/// The blocks as they go by, side by side with the nodes. Both are in the order of the
/// nodes' IDs.
struct Blocks<'r, R: Read + 'r> {
    nodes: R::Entries<'r>,
    /// The node that was read last, with its type.
    node: Option<(NodeId, Option<CatalogId>)>,
    /// The list that the last block belongs to, and its last edge.
    before: Option<(List, EdgeId)>,
}

/// The node, the direction, and the type of a list of edges.
type List = (NodeId, Direction, CatalogId);

impl<'r, R: Read> Blocks<'r, R> {
    fn new(read: &'r R) -> Result<Self> {
        Ok(Self {
            nodes: read.range(&[3], Some(&[4]))?,
            node: None,
            before: None,
        })
    }

    /// The type of a node, which must not come before the last one. The outer `None`
    /// is for one that is not there, and the inner for one that is damaged.
    fn type_of(&mut self, id: NodeId) -> Result<Option<Option<CatalogId>>> {
        while self.node.is_none_or(|(at, _)| at < id) {
            let Some(entry) = self.nodes.next() else {
                return Ok(None);
            };
            let (key, value) = entry?;
            let Ok(Key::Node(at)) = Key::decode(key.as_ref()) else {
                continue;
            };
            let value = sum::unseal(key.as_ref(), value);
            let record = value.and_then(|value| NodeRecord::decode(value.as_ref()));
            self.node = Some((at, record.ok().map(|record| record.type_id)));
        }
        Ok(self
            .node
            .filter(|(at, _)| *at == id)
            .map(|(_, type_id)| type_id))
    }

    /// Whether a block is where a search would look for its edges, at a node that may
    /// have them.
    fn fits(
        &mut self,
        list: List,
        last: Option<EdgeId>,
        block: &[(EdgeId, NodeId)],
        rules: Option<&Rules>,
    ) -> Result<bool> {
        let mut before = self.before.filter(|(of, _)| *of == list).map(|(_, id)| id);
        let mut ordered = !block.is_empty();
        for (id, _) in block {
            ordered &= before.is_none_or(|before| before < *id);
            before = Some(*id);
        }
        ordered &= last.is_none_or(|last| before.is_some_and(|id| id <= last));
        // The next block starts after the name of this one.
        self.before = last.or(before).map(|id| (list, id));

        let (node, direction, type_id) = list;
        let allowed = match self.type_of(node)? {
            None => false,
            // That is a problem of its own.
            Some(None) => true,
            Some(Some(of)) => rules.is_none_or(|rules| {
                let pairs = rules.edges.get(&type_id).into_iter().flatten();
                let mut ends = pairs.map(|(from, to)| match direction {
                    Direction::Out => from,
                    Direction::In => to,
                });
                ends.any(|end| *end == of)
            }),
        };
        Ok(ordered && allowed)
    }
}

/// What is wrong with the properties of an object, if anything is.
fn misfit(
    rules: Option<&Rules>,
    type_id: CatalogId,
    properties: &Properties,
) -> Option<&'static str> {
    let demands = rules?.types.get(&type_id)?;
    for (key, value) in properties {
        match demands.allows(key, value) {
            Ok(()) => {}
            Err(Error::WrongKind { .. }) => return Some("has a value of the wrong kind"),
            Err(Error::TooLong) => return Some("has a text that is too long"),
            Err(_) if matches!(key, PropertyKey::Undeclared(_)) => {
                return Some("has a property that is not allowed, or should be declared");
            }
            Err(_) => return Some("has a property its type lacks"),
        }
    }
    let missing = demands
        .declared
        .iter()
        .any(|(id, on)| on.required && !properties.contains_key(&PropertyKey::Declared(*id)));
    missing.then_some("lacks a required property")
}

impl<'a, R: Read> Check<'a, R> {
    fn new(read: &'a R) -> Self {
        Self {
            read,
            report: Report::default(),
            epoch: None,
            receipt_floor: 0,
            pending: Some(HashSet::new()),
            told: [Told::default(); 3],
        }
    }

    fn problem(&mut self, kind: Kind, element: Option<Element>, what: String) {
        self.report.others += u64::from(!kind.is_derived());
        if self.report.problems.len() == PROBLEMS {
            self.report.more += 1;
            return;
        }
        let problem = Problem {
            kind,
            what,
            element,
        };
        self.report.problems.push(problem);
    }

    /// Whether more problems would only be counted.
    fn is_full(&self) -> bool {
        self.report.problems.len() == PROBLEMS
    }

    /// The value of a key, or that its checksum is wrong.
    fn get(&self, key: &Key) -> Result<Option<std::result::Result<Vec<u8>, Corrupt>>> {
        self.get_raw(&key.encode())
    }

    fn get_raw(&self, key: &[u8]) -> Result<Option<std::result::Result<Vec<u8>, Corrupt>>> {
        let found = self.read.get(key)?.map(|bytes| sum::unseal(key, bytes));
        Ok(found.map(|bytes| bytes.map(|bytes| bytes.as_ref().to_vec())))
    }

    fn counters(&mut self) -> Counters {
        let names = [
            "next_node_id",
            "next_edge_id",
            "catalog_epoch",
            "commit_seq",
            "log_floor",
            "receipt_floor",
        ];
        let read = self.read;
        let numbers = names.map(|name| match number(read, name) {
            Ok(number) => number,
            Err(error) => {
                self.problem(Kind::Metadata, None, error.to_string());
                0
            }
        });
        let [
            next_node,
            next_edge,
            epoch,
            commit_seq,
            log_floor,
            receipt_floor,
        ] = numbers;
        self.receipt_floor = receipt_floor;
        Counters {
            next_node,
            next_edge,
            epoch,
            commit_seq,
            log_floor,
        }
    }

    /// The catalog, put together from its objects.
    fn schema(&mut self, epoch: u64) -> Result<Option<Schema>> {
        let mut objects = Vec::new();
        let mut whole = true;
        for entry in self.read.range(CATALOGS, after(CATALOGS).as_deref())? {
            let (key, value) = entry?;
            let bytes = key.as_ref();
            // A bad key or checksum is noted later, with those of all else.
            let (Ok(Key::Catalog { sort, id }), Ok(value)) =
                (Key::decode(bytes), sum::unseal(bytes, value))
            else {
                whole = false;
                continue;
            };
            match CatalogRecord::decode(sort, value.as_ref()) {
                Ok(object) => objects.push((id, object)),
                Err(Corrupt) => {
                    let what = format!("catalog object {} is damaged", id.get());
                    self.problem(Kind::Catalog, None, what);
                    whole = false;
                }
            }
        }
        let next = match next_id(self.read) {
            Ok(next) => next,
            Err(Error::Corrupt(what)) => {
                self.problem(Kind::Metadata, None, what);
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        match put_together(epoch, objects, next) {
            Ok((catalog, migrations)) => Ok(whole.then(|| Schema::new(epoch, catalog, migrations))),
            Err(problems) => {
                for problem in problems {
                    self.problem(Kind::Catalog, None, problem);
                }
                Ok(None)
            }
        }
    }

    fn meta(&mut self, name: &str, value: &[u8]) {
        let fine = match name {
            "database_uuid" | "timeline_id" => value.len() == 17,
            "next_catalog_id" => decode_next_catalog_id(value).is_ok(),
            "next_node_id" | "next_edge_id" | "catalog_epoch" | "commit_seq" | "log_floor"
            | "receipt_floor" => decode_number(value).is_ok(),
            _ => false,
        };
        if !fine {
            let what = format!("`{name}` is unknown or damaged");
            self.problem(Kind::Metadata, None, what);
        }
    }

    /// Checks the record of a node by itself.
    fn node(
        &mut self,
        id: NodeId,
        value: &[u8],
        next: u64,
        rules: Option<&Rules>,
    ) -> Option<NodeRecord> {
        let mut wrong = |what: String| {
            let what = format!("node {id} {what}");
            self.problem(Kind::Node, Some(id.into()), what);
        };
        if id.get() >= next {
            wrong(format!("is past the counter {next}"));
        }
        let Ok(record) = NodeRecord::decode(value) else {
            wrong("is damaged".to_owned());
            return None;
        };
        if rules.is_some_and(|rules| !rules.nodes.contains_key(&record.type_id)) {
            wrong("has a type the schema lacks".to_owned());
        }
        if let Some(what) = misfit(rules, record.type_id, &record.properties) {
            wrong(what.to_owned());
        }
        Some(record)
    }

    /// Checks the record of an edge by itself.
    fn edge(
        &mut self,
        id: EdgeId,
        value: &[u8],
        next: u64,
        rules: Option<&Rules>,
    ) -> Option<EdgeRecord> {
        let mut wrong = |what: String| {
            let what = format!("edge {id} {what}");
            self.problem(Kind::Edge, Some(id.into()), what);
        };
        if id.get() >= next {
            wrong(format!("is past the counter {next}"));
        }
        let Ok(record) = EdgeRecord::decode(value) else {
            wrong("is damaged".to_owned());
            return None;
        };
        if rules.is_some_and(|rules| !rules.edges.contains_key(&record.type_id)) {
            wrong("has a type the schema lacks".to_owned());
        }
        if let Some(what) = misfit(rules, record.type_id, &record.properties) {
            wrong(what.to_owned());
        }
        Some(record)
    }

    /// Looks up both nodes of an edge. Returns whether they are there, of types that
    /// it may join.
    fn joins(&mut self, id: EdgeId, record: &EdgeRecord, rules: Option<&Rules>) -> Result<bool> {
        let mut types = Vec::new();
        let mut there = true;
        for node in [record.from, record.to] {
            match self
                .get(&Key::Node(node))?
                .map(|bytes| NodeRecord::decode(&bytes?))
            {
                Some(Ok(node)) => types.push(node.type_id),
                Some(Err(_)) => {}
                None => {
                    let what = format!("edge {id} names node {node}, which is gone");
                    self.problem(Kind::Edge, Some(id.into()), what);
                    there = false;
                }
            }
        }
        if let [from, to] = types[..]
            && rules.is_some_and(|rules| !rules.allows(record.type_id, from, to))
        {
            let what = format!("edge {id} joins types the schema does not");
            self.problem(Kind::Edge, Some(id.into()), what);
            return Ok(false);
        }
        Ok(there)
    }

    /// Two nodes are under one value of a unique index. It is only an entry too many
    /// if one of them does not hold the value.
    fn twice(
        &mut self,
        index: CatalogId,
        one: NodeId,
        other: NodeId,
        rules: Option<&Rules>,
    ) -> Result {
        let Some(rules) = rules else { return Ok(()) };
        let mut held = Vec::new();
        for node in [one, other] {
            let record = self.get(&Key::Node(node))?;
            let record = record.and_then(|bytes| NodeRecord::decode(&bytes.ok()?).ok());
            let entries = record.map_or(Vec::new(), |record| rules.entries(&record));
            held.extend(entries.into_iter().filter(|entry| entry.0 == index));
        }
        if let [(_, a, _), (_, b, _)] = &held[..]
            && a == b
        {
            let what = format!("node {other} repeats a value of a unique property");
            self.problem(Kind::Node, Some(other.into()), what);
        }
        Ok(())
    }

    fn receipt(&mut self, value: &[u8], commit_seq: u64) {
        match Receipt::decode(value) {
            Ok(receipt) if receipt.commit_seq > commit_seq => {
                let ahead = receipt.commit_seq;
                let what = format!("a receipt names commit {ahead}, after the last one");
                self.problem(Kind::Receipt, None, what);
            }
            Ok(_) => {}
            Err(_) => self.problem(Kind::Receipt, None, "a receipt is damaged".to_owned()),
        }
    }

    /// Checks a log entry, and with `compare` holds what it changed against the
    /// records.
    fn log(&mut self, number: u64, value: &[u8], compare: bool) -> Result {
        let Ok(entry) = LogEntry::decode(value) else {
            let what = format!("log entry {number} is damaged");
            self.problem(Kind::Log, None, what);
            return Ok(());
        };
        let of_schema = |key: &Key| matches!(key, Key::Catalog { .. });
        let changes = entry.changes.iter().any(|change| of_schema(&change.key));
        let epoch = match self.epoch {
            Some(epoch) => epoch + u64::from(changes),
            None if number == 1 => u64::from(changes),
            // Older entries are gone, so there is nothing to compare it with.
            None => entry.catalog_epoch,
        };
        if entry.catalog_epoch != epoch {
            let found = entry.catalog_epoch;
            let what = format!("log entry {number} has epoch {found}, not {epoch}");
            self.problem(Kind::Log, None, what);
        }
        self.epoch = Some(epoch);
        let receipt = self.get(&Key::Receipt(entry.request))?;
        match receipt.map(|bytes| Receipt::decode(&bytes?)) {
            Some(Ok(receipt))
                if receipt.state == State::Committed && receipt.commit_seq == number => {}
            Some(_) => {
                let what = format!("the receipt of commit {number} is not its own");
                self.problem(Kind::Receipt, None, what);
            }
            None if is_unrecorded(&entry.request) => {}
            None if expired(&entry.request, self.receipt_floor) => {}
            None => {
                let what = format!("commit {number} has no receipt");
                self.problem(Kind::Receipt, None, what);
            }
        }
        if !compare {
            return Ok(());
        }
        let before = self.told.map(|told| told.highest);
        for change in entry.changes {
            let (family, id) = match change.key {
                Key::Catalog { id, .. } => (0, u64::from(id.get())),
                Key::Node(id) => (1, id.get()),
                Key::Edge(id) => (2, id.get()),
                _ => continue,
            };
            let told = &mut self.told[family];
            told.highest = told.highest.max(id);
            match change.value {
                Some(_) if id > before[family] => told.live += 1,
                Some(_) => {}
                None => told.live -= 1,
            }
            if self.pending.is_none() {
                continue;
            }
            let key = change.key.encode();
            let found = self.get_raw(&key)?;
            // A wrong checksum is noted by itself.
            let same = match (&found, &change.value) {
                (Some(Err(_)), _) => true,
                (Some(Ok(found)), Some(value)) => found == value,
                (None, None) => true,
                _ => false,
            };
            if let Some(pending) = &mut self.pending {
                match same {
                    true => drop(pending.remove(&key)),
                    false => drop(pending.insert(key)),
                }
                if pending.len() > PENDING {
                    self.pending = None;
                }
            }
        }
        Ok(())
    }

    /// What is left to say once all of the log was read. `there` counts the objects of
    /// the catalog, the nodes, and the edges.
    fn logged(&mut self, counters: &Counters, there: [u64; 3]) -> Result {
        match self.pending.take() {
            None => {
                let what = "the records against the log, which changes too many of them again";
                self.report.unchecked.push(what.to_owned());
            }
            Some(pending) => {
                let mut keys: Vec<Vec<u8>> = pending.into_iter().collect();
                keys.sort();
                for key in keys {
                    let kind = Kind::of(&key);
                    if let Ok(key) = Key::decode(&key) {
                        let what = match self.get(&key)? {
                            Some(_) => format!("{key:?} is not what the log says"),
                            None => format!("{key:?} is in the log and gone"),
                        };
                        self.problem(kind, element(&key), what);
                    }
                }
            }
        }
        if counters.log_floor > 1 {
            let floor = counters.log_floor;
            self.report.unchecked.push(format!(
                "against the log, what has not changed since it begins, at commit {floor}"
            ));
            return Ok(());
        }
        let kinds = [
            (Kind::Catalog, "objects in the catalog"),
            (Kind::Node, "nodes"),
            (Kind::Edge, "edges"),
        ];
        for (((kind, name), there), told) in kinds.into_iter().zip(there).zip(self.told) {
            if i64::try_from(there) != Ok(told.live) {
                let live = told.live;
                let what = format!("there are {there} {name}, and {live} by the log");
                self.problem(kind, None, what);
            }
        }
        let logged = self.epoch.unwrap_or(0);
        if logged != counters.epoch {
            let what = format!("the log ends at epoch {logged}, not {}", counters.epoch);
            self.problem(Kind::Metadata, None, what);
        }
        Ok(())
    }
}
