//! Checks a whole database against the invariants of plan §22.1: I1 to I6, and
//! I8. I7 is about what a crash leaves, and the fault tests use this for it.

use std::collections::BTreeMap;

use manjo_core::{CatalogId, Corrupt};

use crate::ends;
use crate::graph::{Error, Graph, Result, expired, is_unrecorded, number, sides};
use crate::layout::{
    CATALOGS, CatalogRecord, EMPTY, EdgeRecord, Key, LogEntry, NodeRecord, Properties, PropertyKey,
    Receipt, State, after, decode_block, decode_next_catalog_id, decode_number,
};
use crate::schema::{Rules, Schema, next_id, put_together};
use crate::store::{Read, Store};
use crate::sum;

/// More than this many problems say no more than the first ones.
const PROBLEMS: usize = 100;

/// What a check has found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// What is wrong. A sound database has nothing here.
    pub problems: Vec<String>,
    /// What could not be checked.
    pub unchecked: Vec<String>,
}

/// The problems that [`inspect`] finds.
///
/// # Errors
///
/// As for [`inspect`].
pub fn check<S: Store>(graph: &Graph<S>, replay: bool) -> Result<Vec<String>> {
    Ok(inspect(graph, replay)?.problems)
}

/// Reads everything once and describes what is wrong. `replay` also makes the
/// records again from the log and compares them, which takes as much memory as the
/// records. It cannot do that once the oldest log entries are gone.
///
/// # Errors
///
/// When the store cannot be read. What is stored in it never causes one.
pub fn inspect<S: Store>(graph: &Graph<S>, replay: bool) -> Result<Report> {
    let read = graph.store().read()?;
    let mut check = Check {
        read: &read,
        problems: Vec::new(),
        epoch: None,
        receipt_floor: 0,
    };
    let counters = [
        "next_node_id",
        "next_edge_id",
        "catalog_epoch",
        "commit_seq",
        "log_floor",
        "receipt_floor",
    ];
    let numbers = counters.map(|name| match number(&read, name) {
        Ok(number) => number,
        Err(error) => {
            check.problem(error.to_string());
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
    check.receipt_floor = receipt_floor;
    // Without a schema that makes sense, nothing can be held against it.
    let schema = check.schema(epoch)?;
    let rules = schema.as_ref().map(|schema| &schema.rules);

    // Every entry that must be there is looked up. If there are also as many
    // entries as must be there, there are no others.
    let (mut ends, mut members, mut indexed) = (0_u64, 0_u64, 0_u64);
    let (mut nodes, mut edges, mut values) = (0_u64, 0_u64, 0_u64);
    let mut next_log = log_floor;
    let mut last_index: Option<Vec<u8>> = None;
    let mut records = (replay && log_floor == 1).then(BTreeMap::new);
    let mut unchecked = Vec::new();
    if replay && log_floor > 1 {
        unchecked.push(format!(
            "the records against the log, which begins at commit {log_floor}"
        ));
    }

    for entry in read.range(&[], None)? {
        let (key, value) = entry?;
        let bytes = key.as_ref();
        let Ok(key) = Key::decode(bytes) else {
            check.problem(format!("the key {bytes:02x?} is not one"));
            continue;
        };
        if key == Key::Meta("format".to_owned()) {
            // It has no checksum, and opening the graph has checked it.
            continue;
        }
        let Ok(value) = sum::unseal(bytes, value) else {
            check.problem(format!("the checksum of {key:?} is wrong"));
            continue;
        };
        let value = value.as_ref();
        match key {
            Key::Meta(name) => check.meta(&name, value),
            // Checked together, before all else.
            Key::Catalog { .. } => {}
            Key::Node(id) => {
                nodes += 1;
                if id.get() >= next_node {
                    check.problem(format!("node {id} is past the counter {next_node}"));
                }
                let Ok(record) = NodeRecord::decode(value) else {
                    check.problem(format!("node {id} is damaged"));
                    continue;
                };
                if rules.is_some_and(|rules| !rules.nodes.contains_key(&record.type_id)) {
                    check.problem(format!("node {id} has a type the schema lacks"));
                }
                if let Some(what) = misfit(rules, record.type_id, &record.properties) {
                    check.problem(format!("node {id} {what}"));
                }
                let type_id = record.type_id;
                check.expect(&Key::Member { type_id, node: id }, EMPTY)?;
                for (index, value, _) in rules.map_or(Vec::new(), |rules| rules.entries(&record)) {
                    values += 1;
                    let node = id;
                    check.expect(&Key::Index { index, value, node }, EMPTY)?;
                }
            }
            Key::Edge(id) => {
                edges += 1;
                if id.get() >= next_edge {
                    check.problem(format!("edge {id} is past the counter {next_edge}"));
                }
                let Ok(record) = EdgeRecord::decode(value) else {
                    check.problem(format!("edge {id} is damaged"));
                    continue;
                };
                let mut types = Vec::new();
                for node in [record.from, record.to] {
                    let found = check.get(&Key::Node(node))?;
                    match found.map(|bytes| NodeRecord::decode(&bytes?)) {
                        Some(Ok(node)) => types.push(node.type_id),
                        Some(Err(_)) => {}
                        None => {
                            check.problem(format!("edge {id} names node {node}, which is gone"))
                        }
                    }
                }
                if let Some(what) = misfit(rules, record.type_id, &record.properties) {
                    check.problem(format!("edge {id} {what}"));
                }
                if let [from, to] = types[..]
                    && rules.is_some_and(|rules| !rules.allows(record.type_id, from, to))
                {
                    check.problem(format!("edge {id} joins types the schema does not"));
                }
                for (side, neighbor) in sides(&record) {
                    match ends::find(&read, side, id) {
                        Ok(Some(found)) if found == neighbor => {}
                        Ok(Some(found)) => {
                            check.problem(format!("{side:?} has node {found} across edge {id}"));
                        }
                        Ok(None) => check.problem(format!("{side:?} lacks edge {id}")),
                        Err(Error::Corrupt(what)) => check.problem(what),
                        Err(error) => return Err(error),
                    }
                }
            }
            Key::Block { .. } => match decode_block(value) {
                // Their order needs no check: an edge out of its place is not found.
                Ok(block) => ends += block.len() as u64,
                Err(Corrupt) => check.problem(format!("{key:?} is damaged")),
            },
            Key::Member { .. } => members += 1,
            Key::Index {
                index,
                ref value,
                node,
            } => {
                indexed += 1;
                let holds = [&index.get().to_be_bytes()[..], value].concat();
                let on = rules.and_then(|rules| rules.indexes.get(&index));
                let unique = on.is_some_and(|on| on.unique);
                if unique && last_index.as_ref() == Some(&holds) {
                    check.problem(format!("node {node} repeats a value of a unique property"));
                }
                last_index = Some(holds);
            }
            Key::Receipt(_) => match Receipt::decode(value) {
                Ok(receipt) if receipt.commit_seq > commit_seq => {
                    let ahead = receipt.commit_seq;
                    check.problem(format!(
                        "a receipt names commit {ahead}, after the last one"
                    ));
                }
                Ok(_) => {}
                Err(_) => check.problem("a receipt is damaged".to_owned()),
            },
            Key::Log(number) => {
                if number != next_log {
                    check.problem(format!("log entry {next_log} is missing"));
                }
                next_log = number + 1;
                check.log(number, value, records.as_mut())?;
            }
        }
    }
    if next_log != commit_seq + 1 {
        let last = next_log.saturating_sub(1);
        check.problem(format!(
            "the log ends at {last}, and the last commit is {commit_seq}"
        ));
    }
    for (what, there, needed) in [
        ("ends of edges", ends, edges * 2),
        ("type entries", members, nodes),
        ("index entries", indexed, values),
    ] {
        if there != needed && (rules.is_some() || what != "index entries") {
            check.problem(format!("there are {there} {what}, not {needed}"));
        }
    }
    if let Some(records) = records {
        check.replayed(&records)?;
        let logged = check.epoch.unwrap_or(0);
        if logged != epoch {
            check.problem(format!("the log ends at epoch {logged}, not {epoch}"));
        }
    }
    Ok(Report {
        problems: check.problems,
        unchecked,
    })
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

struct Check<'a, R> {
    read: &'a R,
    problems: Vec<String>,
    /// The epoch after the log entries seen so far.
    epoch: Option<u64>,
    /// Receipts of requests made until then may be gone.
    receipt_floor: u64,
}

impl<R: Read> Check<'_, R> {
    fn problem(&mut self, problem: String) {
        if self.problems.len() < PROBLEMS {
            self.problems.push(problem);
        }
    }

    /// The value of a key, or that its checksum is wrong.
    fn get(&self, key: &Key) -> Result<Option<std::result::Result<Vec<u8>, Corrupt>>> {
        let key = key.encode();
        let found = self.read.get(&key)?.map(|bytes| sum::unseal(&key, bytes));
        Ok(found.map(|bytes| bytes.map(|bytes| bytes.as_ref().to_vec())))
    }

    /// Notes a problem unless the key is there with this value.
    fn expect(&mut self, key: &Key, value: &[u8]) -> Result {
        match self.get(key)? {
            Some(Ok(found)) if found == value => {}
            Some(_) => self.problem(format!("{key:?} has the wrong value")),
            None => self.problem(format!("{key:?} is missing")),
        }
        Ok(())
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
                    self.problem(format!("catalog object {} is damaged", id.get()));
                    whole = false;
                }
            }
        }
        let next = match next_id(self.read) {
            Ok(next) => next,
            Err(Error::Corrupt(what)) => {
                self.problem(what);
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        match put_together(epoch, objects, next) {
            Ok((catalog, migrations)) => Ok(whole.then(|| Schema::new(epoch, catalog, migrations))),
            Err(problems) => {
                problems
                    .into_iter()
                    .for_each(|problem| self.problem(problem));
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
            self.problem(format!("`{name}` is unknown or damaged"));
        }
    }

    /// Checks an entry against its receipt, and adds what it changed to the
    /// records.
    fn log(
        &mut self,
        number: u64,
        value: &[u8],
        records: Option<&mut BTreeMap<Vec<u8>, Vec<u8>>>,
    ) -> Result {
        let Ok(entry) = LogEntry::decode(value) else {
            self.problem(format!("log entry {number} is damaged"));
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
            self.problem(format!("log entry {number} has epoch {found}, not {epoch}"));
        }
        self.epoch = Some(epoch);
        let receipt = self.get(&Key::Receipt(entry.request))?;
        match receipt.map(|bytes| Receipt::decode(&bytes?)) {
            Some(Ok(receipt))
                if receipt.state == State::Committed && receipt.commit_seq == number => {}
            Some(_) => self.problem(format!("the receipt of commit {number} is not its own")),
            None if is_unrecorded(&entry.request) => {}
            None if expired(&entry.request, self.receipt_floor) => {}
            None => self.problem(format!("commit {number} has no receipt")),
        }
        if let Some(records) = records {
            for change in entry.changes {
                let key = change.key.encode();
                match change.value {
                    Some(value) => drop(records.insert(key, value)),
                    None => drop(records.remove(&key)),
                }
            }
        }
        Ok(())
    }

    /// Compares the records with those made again from the log.
    fn replayed(&mut self, records: &BTreeMap<Vec<u8>, Vec<u8>>) -> Result {
        let mut logged = records.iter();
        // The catalog, nodes, and edges are the families 2 to 4.
        for entry in self.read.range(CATALOGS, Some(&[5]))? {
            let (key, value) = entry?;
            let Ok(value) = sum::unseal(key.as_ref(), value) else {
                // Already noted.
                return Ok(());
            };
            let found = (key.as_ref(), value.as_ref());
            let wanted = logged.next().map(|(k, v)| (k.as_slice(), v.as_slice()));
            if wanted != Some(found) {
                let key = Key::decode(found.0);
                self.problem(format!("{key:?} is not what the log says"));
                return Ok(());
            }
        }
        if let Some((key, _)) = logged.next() {
            self.problem(format!("{:?} is in the log and gone", Key::decode(key)));
        }
        Ok(())
    }
}
