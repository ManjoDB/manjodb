//! What a migration that changes many objects costs in one transaction, whose log
//! entry is one value (M4 task T2, RFC-0001 §13).

use std::time::Instant;

use manjo_core::{Catalog, Change, NodeId, Step, Target, Value};
use manjo_graph::layout::{Key, Properties, PropertyKey};
use manjo_graph::store::{Read as _, Store};
use manjo_graph::{Element, Graph, Limits, Request};

use crate::place::{Job, Kind, Place, Result, graph, open, written};

const SCHEMA: &str = r#"{"format": 1, "nodeTypes": {"Item": {"properties": {
  "key": {"kind": "string"},
  "note": {"kind": "string"},
  "size": {"kind": "int", "optional": true}}}}}"#;
/// How many nodes one write makes when the store is filled.
const BATCH: u64 = 10_000;

fn request(n: u64) -> Request {
    Request {
        id: u128::from(n).to_be_bytes(),
        fingerprint: [7; 32],
        principal: "service-account".to_owned(),
        time: 0,
    }
}

/// Makes the nodes, many in each write.
fn fill<S: Store>(graph: &Graph<S>, objects: u64, text: usize) -> Result<()> {
    let catalog = graph.read()?.catalog().clone();
    let item = catalog.node_type("Item").ok_or("no Item")?;
    let key = |name: &str| PropertyKey::Declared(item.properties[name].id);
    for from in (0..objects).step_by(BATCH as usize) {
        graph.write(&request(from), |tx| {
            for n in from..objects.min(from + BATCH) {
                let name = Value::String(format!("team/service-{n:08}"));
                let note = Value::String("n".repeat(n as usize % text));
                let given = Properties::from([(key("key"), name), (key("note"), note)]);
                tx.add_node(item.id, given)?;
            }
            Ok(Vec::new())
        })?;
    }
    Ok(())
}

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
        let size = PropertyKey::Declared(item.properties["size"].id);
        let graph = graph(store, &catalog)?.keeping(true, self.log);
        fill(&graph, self.objects, self.text)?;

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

/// What each kind of migration step costs on a type with many nodes.
struct Steps {
    objects: u64,
}

impl Job for Steps {
    type Output = Vec<(&'static str, f64, f64)>;

    fn run<S: Store>(self, store: S) -> Result<Self::Output> {
        let catalog = Catalog::from_schema_document(SCHEMA)?;
        let graph = graph(store, &catalog)?;
        fill(&graph, self.objects, 100)?;
        let on = || Target::Node("Item".to_owned());
        let name = |name: &str| name.to_owned();
        let cases = [
            (
                "check a value that is required",
                Change::RequireProperty {
                    on: on(),
                    name: name("note"),
                },
            ),
            (
                "build a unique index",
                Change::CreateIndex {
                    on: on(),
                    name: name("key"),
                    unique: true,
                },
            ),
            (
                "drop the index",
                Change::DropIndex {
                    on: on(),
                    name: name("key"),
                },
            ),
            (
                "drop a property from every node",
                Change::DropProperty {
                    on: on(),
                    name: name("note"),
                },
            ),
            ("drop the type with its nodes", Change::DropType(on())),
        ];
        let limits = Limits {
            examined: u64::MAX,
            changed: usize::MAX,
            deadline: None,
        };
        let mut costs = Vec::new();
        for ((what, change), n) in cases.into_iter().zip(1..) {
            let step = Step {
                change,
                accept_data_loss: true,
            };
            let before = memory();
            let began = Instant::now();
            graph.write(&request(u64::MAX - n), |tx| {
                tx.change_schema(&[step], limits)?;
                Ok(Vec::new())
            })?;
            let seconds = began.elapsed().as_secs_f64();
            costs.push((what, seconds, memory_peak() - before));
        }
        Ok(costs)
    }
}

/// Measures the steps of a migration, one by one.
pub fn steps(kind: Kind, objects: u64) -> Result<String> {
    let place = Place::new(None)?;
    let costs = open(kind, &place.0, Steps { objects })?;
    let mut lines = vec![format!("{objects} nodes{:>32}{:>12}", "s", "memory MB")];
    let costs = costs
        .into_iter()
        .map(|(what, seconds, memory)| format!("{what:<34}{seconds:>9.2}{:>12.0}", memory / 1e6));
    lines.extend(costs);
    Ok(lines.join("\n"))
}
