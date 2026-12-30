//! The same as the plain workload, but through the graph: what is checked is a
//! whole database, with its log and receipts.

use manjo_core::{Catalog, EdgeId, NodeId, Value, migration_checksum};
use manjo_graph::check::check;
use manjo_graph::layout::{Key, Properties, PropertyKey, decode_number};
use manjo_graph::store::{Read, Store, Write};
use manjo_graph::sum;
use manjo_graph::{Element, Error, Graph, Identity, Limits, Request, Transaction};
use serde_json::json;

use crate::Dice;
use crate::workload::Work;

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {
    "Service": {"properties": {
      "name": {"kind": "string", "unique": true, "optional": true},
      "size": {"kind": "int", "index": true, "optional": true},
      "note": {"kind": "string", "optional": true}}},
    "Team": {}},
  "relationshipTypes": {
    "CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]},
    "OWNED_BY": {"endpoints": [{"from": "Service", "to": "Team"}]}}}"#;

pub(crate) fn catalog() -> Catalog {
    Catalog::from_schema_document(SCHEMA).expect("the schema is valid")
}

/// Opens the graph in a store, or makes one with the schema, which is commit 1.
pub(crate) fn open<S: Store>(store: S) -> Result<Graph<S>, String> {
    let new = Identity {
        database: [7; 16],
        timeline: [8; 16],
    };
    let opened = Graph::open(store, new).and_then(|graph| {
        let epoch = graph.read()?.epoch();
        match epoch {
            0 => graph.with_schema(&catalog()),
            _ => Ok(graph),
        }
    });
    opened.map_err(|error| error.to_string())
}

/// The number of the last commit of this workload. The schema is not one of them.
pub(crate) fn last(read: &impl Read) -> Result<u64, String> {
    let key = Key::Meta("commit_seq".to_owned()).encode();
    let bytes = sum::get(read, &key).map_err(|error| error.to_string())?;
    let number = bytes.and_then(|bytes| decode_number(bytes.as_ref()).ok());
    let number = number.ok_or_else(|| "half-done: there is no commit number".to_owned())?;
    Ok(number.saturating_sub(1))
}

/// Makes commit `n`, which follows from the seed and the commits before it.
pub(crate) fn commit<S: Store>(
    graph: &Graph<S>,
    seed: u64,
    work: Work,
    n: u64,
) -> Result<(), String> {
    let mut dice = Dice::new(seed, n);
    let mut id = [0; 16];
    id[8..].copy_from_slice(&n.to_be_bytes());
    let request = Request {
        id,
        fingerprint: [n as u8; 32],
        principal: "crash".to_owned(),
        time: n as i64,
    };
    if work == Work::Migrations && n.is_multiple_of(EVERY) {
        return migrate(graph, &request, n / EVERY);
    }
    let steps = match dice.roll(10) {
        0 => 150,
        _ => dice.roll(12),
    };
    let done = graph.write(&request, |tx| {
        for _ in 0..steps {
            match step(tx, n, &mut dice) {
                // Aimed at something that is gone, or of the wrong type.
                Err(Error::NotFound(_) | Error::NotAllowed) => {}
                other => other?,
            }
        }
        // So that every commit changes something.
        let service = tx.catalog().clone();
        let service = service.node_type("Service").expect("it is in the schema");
        let name = PropertyKey::Declared(service.properties["name"].id);
        let name = (name, Value::String(format!("service-{n}")));
        tx.add_node(service.id, Properties::from([name]))?;
        Ok(n.to_be_bytes().repeat(dice.roll(40) as usize))
    });
    let receipt = done.map_err(|error| error.to_string())?;
    match receipt.commit_seq == n + 1 {
        true => Ok(()),
        false => Err(format!(
            "commit {} got number {}",
            n + 1,
            receipt.commit_seq
        )),
    }
}

/// One commit in this many is a migration, where there are any.
const EVERY: u64 = 4;

/// Applies the migration with this number. Three take turns: data and its index
/// go, they come back and fill, and all edges of a type go with their type.
fn migrate<S: Store>(graph: &Graph<S>, request: &Request, number: u64) -> Result<(), String> {
    let on = json!({"node": "Service"});
    let teams = json!([{"from": "Service", "to": "Team"}]);
    let steps = match number % 3 {
        1 => json!([
            {"op": "drop_index", "on": on, "name": "size"},
            {"op": "drop_property", "on": on, "name": "size", "accept_data_loss": true},
            {"op": "drop_index", "on": on, "name": "name"}]),
        2 => json!([
            {"op": "add_property", "on": on, "name": "size", "kind": "int", "optional": true},
            {"op": "create_index", "on": on, "name": "size"},
            {"op": "create_index", "on": on, "name": "name", "unique": true}]),
        _ => json!([
            {"op": "drop_relationship_type", "type": "OWNED_BY", "accept_data_loss": true},
            {"op": "create_relationship_type", "type": "OWNED_BY", "endpoints": teams}]),
    };
    let epoch = graph.read().map_err(|error| error.to_string())?.epoch();
    let mut file = json!({
        "format": 1, "number": number, "name": "m", "expected_epoch": epoch, "steps": steps
    });
    file["checksum"] = json!(migration_checksum(&file));
    match graph.migrate(&file.to_string(), request, Limits::default()) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(format!("migration {number} was there already")),
        Err(error) => Err(error.to_string()),
    }
}

fn step<W: Write>(tx: &mut Transaction<'_, W>, n: u64, dice: &mut Dice) -> manjo_graph::Result<()> {
    let catalog = tx.catalog().clone();
    let service = catalog.node_type("Service").expect("it is in the schema");
    let team = catalog.node_type("Team").expect("it is in the schema");
    // Roughly the IDs given out so far; some are gone, and some never were.
    let highest = 2 + n * 4;
    let mut node = || NodeId::new(1 + dice.roll(highest)).expect("it is not 0");
    let (one, other) = (node(), node());
    let edge = EdgeId::new(1 + dice.roll(highest)).expect("it is not 0");
    match dice.roll(12) {
        0..2 => drop(tx.add_node(service.id, Properties::new())?),
        2 => drop(tx.add_node(team.id, Properties::new())?),
        3..7 => {
            let name = ["CALLS", "OWNED_BY"][dice.roll(2) as usize];
            let edge_type = catalog.relationship_type(name).expect("it is there");
            tx.add_edge(edge_type.id, one, other, Properties::new())?;
        }
        7..10 => {
            let (name, value) = match dice.roll(3) {
                0 => ("size", Value::Int(dice.roll(20) as i64 - 10)),
                1 => ("note", Value::String("n".repeat(dice.roll(3000) as usize))),
                _ => ("note", Value::String(n.to_string())),
            };
            // Teams have no such properties, and a migration can have dropped one.
            let is_service = tx
                .node(one)?
                .is_some_and(|found| found.type_id == service.id);
            if let Some(property) = service.properties.get(name).filter(|_| is_service) {
                let key = PropertyKey::Declared(property.id);
                tx.set(Element::Node(one), key, Some(value))?;
            }
        }
        10 => tx.remove_edge(edge)?,
        _ => tx.remove_node(one, true)?,
    }
    Ok(())
}

/// Checks the invariants, and makes the records again from the log.
pub(crate) fn sound<S: Store>(graph: &Graph<S>) -> Result<(), String> {
    let problems = check(graph, true).map_err(|error| error.to_string())?;
    match problems.first() {
        None => Ok(()),
        Some(first) => Err(format!("half-done: {} problems: {first}", problems.len())),
    }
}
