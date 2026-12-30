//! What a migration that changes many objects costs in one transaction, whose log
//! entry is one value (M4 task T2, RFC-0001 §13).

use std::time::Instant;

use manjo_core::{Catalog, NodeId, Value};
use manjo_graph::layout::{Key, Properties, PropertyKey};
use manjo_graph::store::{Read as _, Store};
use manjo_graph::{Element, Graph, Request};

use crate::place::{Job, Kind, Place, Result, open, written};

const SCHEMA: &str = r#"{"format": 1, "nodeTypes": {"Item": {"properties": {
  "key": {"kind": "string"},
  "note": {"kind": "string"},
  "size": {"kind": "int", "optional": true}}}}}"#;
/// How many nodes one write makes when the store is filled.
const BATCH: u64 = 10_000;

/// Sets one property on every node, as a migration that fills a new property does.
struct Rewrite {
    objects: u64,
    /// The longest text in an object. On average it is half as long.
    text: usize,
    log: bool,
}

struct Cost {
    seconds: f64,
    /// The most memory it took beyond what was in use before.
    memory: f64,
    written: f64,
    entry: f64,
    read: f64,
}

impl Job for Rewrite {
    type Output = Cost;

    fn run<S: Store>(self, store: S) -> Result<Cost> {
        let catalog = Catalog::from_schema_document(SCHEMA)?;
        let item = catalog.node_type("Item").ok_or("no Item")?;
        let (type_id, id) = (item.id, |name: &str| {
            PropertyKey::Declared(item.properties[name].id)
        });
        let (key, note, size) = (id("key"), id("note"), id("size"));
        let graph = Graph::open(store, catalog.clone(), [0; 16])?.keeping(true, self.log);
        let request = |n: u64| Request {
            id: u128::from(n).to_be_bytes(),
            fingerprint: [7; 32],
            principal: "service-account".to_owned(),
            time: 0,
        };
        for from in (0..self.objects).step_by(BATCH as usize) {
            graph.write(&request(from), |tx| {
                for n in from..self.objects.min(from + BATCH) {
                    let properties = Properties::from([
                        (key.clone(), Value::String(format!("team/service-{n:08}"))),
                        (
                            note.clone(),
                            Value::String("n".repeat(n as usize % self.text)),
                        ),
                    ]);
                    tx.add_node(type_id, properties)?;
                }
                Ok(Vec::new())
            })?;
        }

        let before = (memory(), written());
        let began = Instant::now();
        let receipt = graph.write(&request(u64::MAX), |tx| {
            for n in 1..=self.objects {
                let node = Element::Node(NodeId::new(n).expect("it is not 0"));
                tx.set(node, size.clone(), Some(Value::Int(n.cast_signed())))?;
            }
            Ok(Vec::new())
        })?;
        let seconds = began.elapsed().as_secs_f64();
        let (memory, written) = (memory_peak() - before.0, written() - before.1);

        let bytes = Key::Log(receipt.commit_seq).encode();
        let snapshot = graph.store().read()?;
        let entry = snapshot
            .get(&bytes)?
            .map_or(0, |bytes| bytes.as_ref().len()) as f64;
        drop(snapshot);
        let began = Instant::now();
        let changes = graph.read()?.log(receipt.commit_seq)?;
        let read = began.elapsed().as_secs_f64();
        if self.log && changes.map(|entry| entry.changes.len() as u64) != Some(self.objects) {
            return Err("the log entry lacks changes".into());
        }
        Ok(Cost {
            seconds,
            memory,
            written,
            entry,
            read,
        })
    }
}

/// Memory in use, and forgets the most that ever was. Linux only.
fn memory() -> f64 {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
    status("VmRSS:")
}

fn memory_peak() -> f64 {
    status("VmHWM:")
}

fn status(name: &str) -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(name));
    let kilobytes = line.and_then(|line| line.trim().strip_suffix(" kB")?.parse().ok());
    kilobytes.unwrap_or(f64::NAN) * 1024.0
}

/// Measures one number of objects, with the log and without.
pub fn run(kind: Kind, objects: u64, text: usize) -> Result<String> {
    let mut lines = vec![format!(
        "{:<24}{:>9}{:>12}{:>12}{:>10}{:>10}",
        "", "write s", "memory MB", "written MB", "entry MB", "read s"
    )];
    for log in [false, true] {
        let place = Place::new(None)?;
        let cost = open(kind, &place.0, Rewrite { objects, text, log })?;
        lines.push(format!(
            "{:<24}{:>9.2}{:>12.0}{:>12.0}{:>10.1}{:>10.2}",
            format!("{objects} {}", if log { "with log" } else { "without" }),
            cost.seconds,
            cost.memory / 1e6,
            cost.written / 1e6,
            cost.entry / 1e6,
            cost.read,
        ));
    }
    Ok(lines.join("\n"))
}
