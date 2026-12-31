//! What several tests need: the data of the corpus in both databases.
#![allow(dead_code, reason = "no test uses all of it")]

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use manjo_core::{value_from_json, value_to_json};
use manjo_engine::{Catalog, Database, Error, Options, Parameters, Receipt, Snapshot, Value};
use manjo_ref::Limits;
use serde_json::{Map, Value as Json, json};

pub const SCHEMA: &str = include_str!("../../../../spec/corpus/reference/schema.json");
pub const DATA: &str = include_str!("../../../../spec/corpus/reference/data.jsonl");

/// A request ID for each number. All are made when the tests start.
pub fn request(n: u64) -> String {
    static START: LazyLock<u128> = LazyLock::new(|| {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.unwrap().as_millis()
    });
    let time = format!("{:012x}", *START);
    format!("{}-{}-7cc3-9d1e-{n:012x}", &time[..8], &time[8..])
}
pub fn parameters(object: &Json) -> Parameters {
    let entries = object.as_object().into_iter().flatten();
    let entries = entries.map(|(name, value)| {
        let value = (!value.is_null()).then(|| value_from_json(value).unwrap());
        (name.clone(), value)
    });
    entries.collect()
}
pub fn sound(db: &Database) {
    assert_eq!(db.check().unwrap(), Vec::<String>::new());
}

/// The data as `manjo-ref` dumps its own, without the counters.
pub fn dump(read: &Snapshot) -> String {
    let properties = |properties: &BTreeMap<String, Value>| -> Map<String, Json> {
        let all = properties.iter();
        all.map(|(name, value)| (name.clone(), value_to_json(value)))
            .collect()
    };
    let (mut nodes, mut edges) = (BTreeMap::new(), BTreeMap::new());
    for (name, _) in read.catalog().node_types() {
        for id in read.nodes(name).unwrap() {
            let node = read.node(id.unwrap()).unwrap().unwrap();
            let line = json!({"node": node.id.to_string(), "type": node.node_type,
                              "properties": properties(&node.properties)});
            nodes.insert(node.id, line);
        }
    }
    for (name, _) in read.catalog().relationship_types() {
        for id in read.edges(name).unwrap() {
            let edge = read.edge(id.unwrap()).unwrap().unwrap();
            let line = json!({"edge": edge.id.to_string(), "type": edge.relationship_type,
                              "from": edge.from.to_string(), "to": edge.to.to_string(),
                              "properties": properties(&edge.properties)});
            edges.insert(edge.id, line);
        }
    }
    let lines = nodes.values().chain(edges.values());
    lines.map(|line| format!("{line}\n")).collect()
}
pub fn dump_ref(db: &manjo_ref::Database) -> String {
    db.dump().split_once('\n').unwrap().1.to_owned()
}

/// Both databases, with the same schema, and with the data of the corpus.
pub fn fixture(options: Options) -> (Database, manjo_ref::Database) {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let reference = manjo_ref::Database::load(catalog, [7; 16], DATA).unwrap();
    let db = database(SCHEMA, DATA, options);
    assert_eq!(dump(&db.snapshot().unwrap()), dump_ref(&reference));
    (db, reference)
}

/// A database with this schema and data. The data has the form that `manjo-ref`
/// loads, or is empty.
pub fn database(schema: &str, data: &str, options: Options) -> Database {
    let store = manjo_store_redb::Redb::in_memory().unwrap();
    let db = Database::on(store, options).unwrap();
    db.push(schema, false).unwrap();
    db.write_tx(|tx| {
        let id = |line: &Json, key: &str| -> u64 { line[key].as_str().unwrap().parse().unwrap() };
        for line in data.lines().skip(1) {
            let line: Json = serde_json::from_str(line).unwrap();
            // Some lines have no properties.
            let given = line["properties"].as_object().into_iter().flatten();
            let given: Vec<(&str, Value)> = given
                .map(|(name, value)| (name.as_str(), value_from_json(value).unwrap()))
                .collect();
            let of = line["type"].as_str().unwrap();
            if line.get("node").is_some() {
                assert_eq!(tx.add_node(of, given)?.get(), id(&line, "node"));
                continue;
            }
            let ends = ["from", "to"].map(|end| id(&line, end).to_string().parse().unwrap());
            // The data leaves out some IDs, which are used up here.
            loop {
                let edge = tx.add_edge(of, ends[0], ends[1], given.clone())?;
                if edge.get() == id(&line, "edge") {
                    break;
                }
                tx.remove_edge(edge)?;
            }
        }
        Ok(())
    })
    .unwrap();
    db
}

/// What a client would see of either: the receipt, or the code and the place. The
/// number of the commit is left out: the engine has made some to begin with.
pub fn seen(done: Result<Receipt, Error>) -> Json {
    match done {
        Ok(receipt) => {
            let mut body = receipt.to_json();
            body.as_object_mut().unwrap().remove("commit_seq");
            body
        }
        Err(error) => {
            assert_eq!(error.outcome.name(), "not_committed", "{error}");
            let span = error.span.unwrap_or_default();
            json!([error.code.code(), error.code.name(), span.start, span.end])
        }
    }
}
pub fn seen_ref(done: Result<manjo_ref::Receipt, manjo_mql::Diagnostic>) -> Json {
    match done {
        Ok(receipt) => {
            let mut body = receipt.to_json();
            body.as_object_mut().unwrap().remove("commit_seq");
            body
        }
        Err(found) => {
            json!([
                found.code.code(),
                found.code.name(),
                found.span.start,
                found.span.end
            ])
        }
    }
}

/// Sends a document to both, which must answer alike and hold the same afterwards.
pub fn both(
    db: &Database,
    reference: &mut manjo_ref::Database,
    id: &str,
    mql: &str,
    given: &Parameters,
    case: &str,
) -> Json {
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let same = dump_ref(reference);
    let expected = seen_ref(reference.write(id, mql, given, Limits::default()));
    let done = db.write_once(id, mql, given);
    let commit = done.as_ref().ok().and_then(|receipt| receipt.commit_seq);
    let found = seen(done);
    assert_eq!(found, expected, "{case}\n{mql}\n{given:?}");
    let read = db.snapshot().unwrap();
    let data = dump_ref(reference);
    assert_eq!(dump(&read), data, "{case}\n{mql}\n{given:?}");
    let after = read.commit_seq().unwrap();
    assert_eq!(after, before + u64::from(data != same), "{case}\n{mql}");
    // Unless it is an old receipt, it names the latest commit.
    assert!(commit.is_none_or(|commit| commit <= after), "{case}");
    found
}
