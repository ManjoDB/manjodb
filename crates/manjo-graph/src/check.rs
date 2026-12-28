//! Checks a whole database against the invariants of plan §22.1: I1 to I3, I6,
//! and I8. I7 is about what a crash leaves, and the fault tests use this for it.

use std::collections::BTreeMap;

use manjo_core::Corrupt;

use crate::ends;
use crate::graph::{Error, Graph, Result, number, sides};
use crate::layout::{
    EMPTY, EdgeRecord, Key, LogEntry, NodeRecord, Receipt, State, decode_block, decode_number,
};
use crate::store::{Read, Store};
use crate::sum;

/// More than this many problems say no more than the first ones.
const PROBLEMS: usize = 100;

/// Reads everything once and describes what is wrong. An empty list means that
/// the database is sound. `replay` also makes the records again from the log and
/// compares them, which takes as much memory as the records.
///
/// # Errors
///
/// When the store cannot be read. What is stored in it never causes one.
pub fn check<S: Store>(graph: &Graph<S>, replay: bool) -> Result<Vec<String>> {
    let read = graph.store().read()?;
    let mut check = Check {
        read: &read,
        problems: Vec::new(),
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
    let [next_node, next_edge, _, commit_seq, log_floor, _] = numbers;

    // Every entry that must be there is looked up. If there are also as many
    // entries as must be there, there are no others.
    let (mut ends, mut members, mut indexed) = (0_u64, 0_u64, 0_u64);
    let (mut nodes, mut edges, mut values) = (0_u64, 0_u64, 0_u64);
    let mut next_log = log_floor;
    let mut last_index: Option<Vec<u8>> = None;
    let mut records = replay.then(BTreeMap::new);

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
            Key::Node(id) => {
                nodes += 1;
                if id.get() >= next_node {
                    check.problem(format!("node {id} is past the counter {next_node}"));
                }
                let Ok(record) = NodeRecord::decode(value) else {
                    check.problem(format!("node {id} is damaged"));
                    continue;
                };
                if !graph.rules.nodes.contains_key(&record.type_id) {
                    check.problem(format!("node {id} has a type the schema lacks"));
                }
                let type_id = record.type_id;
                check.expect(&Key::Member { type_id, node: id }, EMPTY)?;
                for (index, value, _) in graph.rules.entries(&record) {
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
                if let [from, to] = types[..]
                    && !graph.rules.allows(record.type_id, from, to)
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
                let unique = graph
                    .rules
                    .nodes
                    .values()
                    .flatten()
                    .any(|p| *p == (index, true));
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
        if there != needed {
            check.problem(format!("there are {there} {what}, not {needed}"));
        }
    }
    if let Some(records) = records.filter(|_| log_floor == 1) {
        check.replayed(&records)?;
    }
    Ok(check.problems)
}

struct Check<'a, R> {
    read: &'a R,
    problems: Vec<String>,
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

    fn meta(&mut self, name: &str, value: &[u8]) {
        let fine = match name {
            "database_uuid" => value.len() == 17,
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
        let receipt = self.get(&Key::Receipt(entry.request))?;
        match receipt.map(|bytes| Receipt::decode(&bytes?)) {
            Some(Ok(receipt))
                if receipt.state == State::Committed && receipt.commit_seq == number => {}
            Some(_) => self.problem(format!("the receipt of commit {number} is not its own")),
            // Nothing removes old receipts yet.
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
        // Nodes and edges are the families 3 and 4.
        for entry in self.read.range(&[3], Some(&[5]))? {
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
