//! Loads a dataset through ordinary writes.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Instant;

use manjo_core::{Catalog, CatalogId, NodeId, Property, Value, parse_strict, value_from_json};
use manjo_core::{EdgeId, value_to_json};
use manjo_graph::check::check;
use manjo_graph::layout::{Direction, Properties, PropertyKey};
use manjo_graph::store::{Memory, Store};
use manjo_graph::{Graph, Request, Snapshot, store::Read};
use manjo_ref::Database;
use manjo_store_lmdb::Lmdb;
use manjo_store_redb::Redb;
use serde_json::{Map, Value as Json, json};

type Failure = Box<dyn std::error::Error>;
type Result<T, E = Failure> = std::result::Result<T, E>;

/// Lines in one write.
const BATCH: usize = 1000;
const LMDB_LIMIT: usize = 32 << 30;

/// Loads the dataset into a new store of this kind, and checks it.
pub fn run(folder: &Path, store: &str, compare: bool) -> Result<String> {
    let schema = std::fs::read_to_string(folder.join("schema.json"))?;
    let place = std::env::temp_dir().join(format!("manjo-lab-{}", std::process::id()));
    let _clean = Folder(place.clone());
    std::fs::create_dir_all(&place)?;
    match store {
        "memory" => fill(folder, &schema, Memory::default(), None, compare),
        "redb" => {
            let file = place.join("data.redb");
            fill(folder, &schema, Redb::open(&file)?, Some(file), compare)
        }
        "lmdb" => {
            let store = Lmdb::open(&place, LMDB_LIMIT)?;
            fill(
                folder,
                &schema,
                store,
                Some(place.join("data.mdb")),
                compare,
            )
        }
        other => Err(format!("no store `{other}`").into()),
    }
}

/// Removes the folder of the store in the end.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fill<S: Store>(
    folder: &Path,
    schema: &str,
    store: S,
    file: Option<PathBuf>,
    compare: bool,
) -> Result<String> {
    let catalog = Catalog::from_schema_document(schema)?;
    let graph = Graph::open(store, catalog.clone(), [0; 16])?;
    let data = folder.join("data.jsonl");
    let mut lines = BufReader::new(File::open(&data)?).lines();
    lines.next().ok_or("the dataset is empty")??;

    let began = Instant::now();
    let (mut loaded, mut batch, mut number) = (0, Vec::with_capacity(BATCH), 0_u64);
    loop {
        let line = lines.next().transpose()?;
        let done = line.is_none();
        batch.extend(line);
        if batch.len() == BATCH || (done && !batch.is_empty()) {
            number += 1;
            write(&graph, &catalog, number, &batch)?;
            loaded += batch.len();
            batch.clear();
        }
        if done {
            break;
        }
    }
    let loading = began.elapsed().as_secs_f64();

    let began = Instant::now();
    let problems = check(&graph, compare)?;
    if !problems.is_empty() {
        return Err(problems.join("\n").into());
    }
    let checking = began.elapsed().as_secs_f64();
    let mut report =
        format!("{loaded} objects in {loading:.1} s, sound (checked in {checking:.1} s)");
    if let Some(file) = file {
        let size = std::fs::metadata(file)?.len();
        report += &format!(", {:.0} MB", size as f64 / 1e6);
    }
    if compare {
        let lists = same(&graph.read()?, &catalog, &std::fs::read_to_string(data)?)?;
        report += &format!(", same as the reference evaluator ({lists} lists of neighbors)");
    }
    Ok(report)
}

fn write<S: Store>(
    graph: &Graph<S>,
    catalog: &Catalog,
    number: u64,
    lines: &[String],
) -> Result<()> {
    let items = lines.iter().map(|line| Item::read(line, catalog));
    let items: Vec<Item> = items.collect::<Result<_>>()?;
    let mut id = [0; 16];
    id[8..].copy_from_slice(&number.to_be_bytes());
    let request = Request {
        id,
        fingerprint: [0; 32],
        principal: "lab".to_owned(),
        time: 0,
    };
    graph.write(&request, |tx| {
        for item in items {
            // The datasets number everything in order, as the graph does.
            let (given, expected) = match item.ends {
                None => (tx.add_node(item.type_id, item.properties)?.get(), item.id),
                Some((from, to)) => {
                    let id = tx.add_edge(item.type_id, from, to, item.properties)?;
                    (id.get(), item.id)
                }
            };
            assert_eq!(given, expected, "the dataset has a gap in its IDs");
        }
        Ok(Vec::new())
    })?;
    Ok(())
}

/// One line of a dataset.
struct Item {
    id: u64,
    type_id: CatalogId,
    ends: Option<(NodeId, NodeId)>,
    properties: Properties,
}

impl Item {
    fn read(line: &str, catalog: &Catalog) -> Result<Self> {
        let json = parse_strict(line)?;
        let text = |key: &str| {
            json[key]
                .as_str()
                .ok_or_else(|| format!("no `{key}`: {line}"))
        };
        let type_name = text("type")?;
        let unknown = || format!("no type `{type_name}`");
        let (id, type_id, declared, ends) = if json.get("node").is_some() {
            let node_type = catalog.node_type(type_name).ok_or_else(unknown)?;
            (text("node")?, node_type.id, &node_type.properties, None)
        } else {
            let edge_type = catalog.relationship_type(type_name).ok_or_else(unknown)?;
            let ends = (text("from")?.parse()?, text("to")?.parse()?);
            (
                text("edge")?,
                edge_type.id,
                &edge_type.properties,
                Some(ends),
            )
        };
        Ok(Self {
            id: id.parse()?,
            type_id,
            ends,
            properties: properties(json["properties"].as_object(), declared)?,
        })
    }
}

fn properties(
    given: Option<&Map<String, Json>>,
    declared: &BTreeMap<String, Property>,
) -> Result<Properties> {
    let entries = given.into_iter().flatten().map(|(name, value)| {
        let key = match declared.get(name) {
            Some(property) => PropertyKey::Declared(property.id),
            None => PropertyKey::Undeclared(name.clone()),
        };
        Ok((key, value_from_json(value)?))
    });
    entries.collect()
}

/// Compares everything with the reference evaluator. Returns how many lists of
/// neighbors were the same.
fn same<R: Read>(read: &Snapshot<R>, catalog: &Catalog, data: &str) -> Result<usize> {
    let oracle = Database::load(catalog.clone(), [0; 16], data)?.dump();
    let mut expected = oracle.lines();
    expected.next();
    let named = |properties: &Properties, declared: &BTreeMap<String, Property>| {
        let entries = properties.iter().map(|(key, value): (_, &Value)| {
            let name = match key {
                PropertyKey::Undeclared(name) => name.clone(),
                PropertyKey::Declared(id) => {
                    let found = declared.iter().find(|(_, p)| p.id == *id);
                    found.map_or_else(|| format!("{id:?}"), |(name, _)| name.clone())
                }
            };
            (name, value_to_json(value))
        });
        Json::Object(entries.collect())
    };
    let mut compare = |found: Json| {
        let found = found.to_string();
        match expected.next() {
            Some(line) if line == found => Ok(()),
            other => Err(format!("found {found}, and the evaluator has {other:?}")),
        }
    };
    // What each node's neighbors must be, from the evaluator's edges.
    let mut lists: BTreeMap<(NodeId, Direction, CatalogId), Vec<(EdgeId, NodeId)>> =
        BTreeMap::new();
    for node in read.nodes()? {
        let (id, record) = node?;
        let name = catalog
            .node_type_name(record.type_id)
            .ok_or("an unknown type")?;
        let declared = &catalog.node_type(name).ok_or("an unknown type")?.properties;
        compare(json!({
            "node": id.to_string(), "type": name,
            "properties": named(&record.properties, declared),
        }))?;
        for (_, relationship) in catalog.relationship_types() {
            for direction in Direction::BOTH {
                lists.insert((id, direction, relationship.id), Vec::new());
            }
        }
    }
    for edge in read.edges()? {
        let (id, record) = edge?;
        let name = catalog
            .relationship_type_name(record.type_id)
            .ok_or("an unknown type")?;
        let declared = &catalog
            .relationship_type(name)
            .ok_or("an unknown type")?
            .properties;
        compare(json!({
            "edge": id.to_string(), "type": name,
            "from": record.from.to_string(), "to": record.to.to_string(),
            "properties": named(&record.properties, declared),
        }))?;
        // The line was the evaluator's own, so these ends are too.
        for (at, direction, other) in [
            (record.from, Direction::Out, record.to),
            (record.to, Direction::In, record.from),
        ] {
            let list = lists.get_mut(&(at, direction, record.type_id));
            list.ok_or("an edge without its node")?.push((id, other));
        }
    }
    if let Some(line) = expected.next() {
        return Err(format!("the evaluator also has {line}").into());
    }
    for ((node, direction, type_id), list) in &lists {
        let found = read.neighbors(*node, *direction, *type_id)?;
        let found: Vec<_> = found.collect::<manjo_graph::Result<_>>()?;
        if found != *list {
            let count = (found.len(), list.len());
            return Err(format!("node {node} has {count:?} neighbors {direction:?}").into());
        }
    }
    Ok(lists.len())
}
