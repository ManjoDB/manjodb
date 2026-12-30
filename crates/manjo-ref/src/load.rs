//! Fixtures: a header line with the ID counters, then one node or edge per line.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use manjo_core::{
    Catalog, EdgeId, Kind, NodeId, Property, Value, encode_ordered, parse_strict, value_from_json,
    value_to_json,
};
use serde_json::{Map, Value as Json, json};

use crate::database::{Data, Database, Edge, Node, Properties};

pub(crate) const STRING_BYTES: usize = 64 * 1024;
pub(crate) const INDEXED_BYTES: usize = 480;

/// Why data was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    /// The line at fault, from 1.
    pub line: usize,
    /// What is wrong with it.
    pub message: String,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for LoadError {}

type Result<T, E = String> = std::result::Result<T, E>;

/// The values already held by each unique property, as (type, property, value).
type Unique = BTreeSet<(u32, u32, Vec<u8>)>;

impl Database {
    /// Loads data that satisfies the catalog. `uuid` tells databases apart, so
    /// that a cursor from one is not accepted by another.
    ///
    /// The first line is `{"next_node_id": n, "next_edge_id": n}`. Each later
    /// line is `{"node": "1", "type": …, "properties": …}` or
    /// `{"edge": "1", "type": …, "from": "1", "to": "2", "properties": …}`, with
    /// values in their wire form. A node comes before the edges that join it.
    ///
    /// # Errors
    ///
    /// The first line that is malformed or that the catalog does not allow.
    pub fn load(catalog: Catalog, uuid: [u8; 16], jsonl: &str) -> Result<Self, LoadError> {
        let mut lines = jsonl
            .lines()
            .enumerate()
            .filter(|(_, text)| !text.trim().is_empty());
        let at = |line: usize| {
            move |message| LoadError {
                line: line + 1,
                message,
            }
        };

        let Some((first, header)) = lines.next() else {
            return Err(at(0)("the data is empty".to_owned()));
        };
        let (next_node, next_edge) = counters(header).map_err(at(first))?;
        let data = Data::empty(next_node, next_edge);
        let mut database = Self::new(catalog, uuid, data);
        let mut unique = Unique::new();
        for (number, text) in lines {
            database.add_line(text, &mut unique).map_err(at(number))?;
        }
        Ok(database)
    }

    fn add_line(&mut self, text: &str, unique: &mut Unique) -> Result<()> {
        let json = parse_strict(text).map_err(|e| e.to_string())?;
        let object = json.as_object().ok_or("expected an object")?;
        let type_name = string(object, "type")?;
        if object.contains_key("node") {
            only(object, &["node", "type", "properties"])?;
            let id: NodeId = id(object, "node")?;
            if id.get() >= self.data.next_node || self.data.nodes.contains_key(&id) {
                return Err(format!("node {id} repeats or passes the counter"));
            }
            let node_type = self
                .catalog
                .node_type(type_name)
                .ok_or_else(|| format!("no node type `{type_name}`"))?;
            let properties =
                properties(object, &node_type.properties, node_type.allows_undeclared)?;
            for (name, declared) in node_type.properties.iter().filter(|(_, p)| p.unique) {
                if let Some(value) = properties.get(name) {
                    let mut key = Vec::new();
                    encode_ordered(value, &mut key);
                    if !unique.insert((node_type.id.get(), declared.id.get(), key)) {
                        return Err(format!("`{name}` is unique, and this value repeats"));
                    }
                }
            }
            let type_id = node_type.id;
            self.data.nodes.insert(
                id,
                Node {
                    type_id,
                    properties,
                },
            );
        } else {
            only(object, &["edge", "type", "from", "to", "properties"])?;
            let id: EdgeId = self::id(object, "edge")?;
            if id.get() >= self.data.next_edge || self.data.edges.contains_key(&id) {
                return Err(format!("edge {id} repeats or passes the counter"));
            }
            let relationship = self
                .catalog
                .relationship_type(type_name)
                .ok_or_else(|| format!("no relationship type `{type_name}`"))?;
            let end = |key: &str| -> Result<(NodeId, &Node)> {
                let node_id: NodeId = self::id(object, key)?;
                let node = self
                    .data
                    .nodes
                    .get(&node_id)
                    .ok_or(format!("no node {node_id}"))?;
                Ok((node_id, node))
            };
            let ((from, source), (to, destination)) = (end("from")?, end("to")?);
            if !relationship.allows(source.type_id, destination.type_id) {
                return Err(format!("`{type_name}` does not join these types"));
            }
            let properties = properties(
                object,
                &relationship.properties,
                relationship.allows_undeclared,
            )?;
            let type_id = relationship.id;
            self.data.insert_edge(
                id,
                Edge {
                    type_id,
                    from,
                    to,
                    properties,
                },
            );
        }
        Ok(())
    }
}

impl Database {
    /// The data in the form [`Database::load`] reads, in ID order.
    pub fn dump(&self) -> String {
        let properties = |properties: &Properties| -> Map<String, Json> {
            properties
                .iter()
                .map(|(name, value)| (name.clone(), value_to_json(value)))
                .collect()
        };
        let data = &self.data;
        let mut lines =
            vec![json!({"next_node_id": data.next_node, "next_edge_id": data.next_edge})];
        for (id, node) in &data.nodes {
            lines.push(json!({
                "node": id.to_string(),
                "type": self.catalog.node_type_name(node.type_id),
                "properties": properties(&node.properties),
            }));
        }
        for (id, edge) in &data.edges {
            lines.push(json!({
                "edge": id.to_string(),
                "type": self.catalog.relationship_type_name(edge.type_id),
                "from": edge.from.to_string(),
                "to": edge.to.to_string(),
                "properties": properties(&edge.properties),
            }));
        }
        lines.iter().map(|line| format!("{line}\n")).collect()
    }
}

fn counters(text: &str) -> Result<(u64, u64)> {
    let json = parse_strict(text).map_err(|e| e.to_string())?;
    let object = json.as_object().ok_or("expected an object")?;
    only(object, &["next_node_id", "next_edge_id"])?;
    let counter = |key| object.get(key).and_then(Json::as_u64);
    match (counter("next_node_id"), counter("next_edge_id")) {
        (Some(node @ 1..), Some(edge @ 1..)) => Ok((node, edge)),
        _ => Err("the first line gives `next_node_id` and `next_edge_id`".to_owned()),
    }
}

fn only(object: &Map<String, Json>, keys: &[&str]) -> Result<()> {
    match object.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!("unknown key `{key}`")),
        None => Ok(()),
    }
}

fn string<'a>(object: &'a Map<String, Json>, key: &str) -> Result<&'a str> {
    object
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("`{key}` is a string"))
}

fn id<T: std::str::FromStr>(object: &Map<String, Json>, key: &str) -> Result<T> {
    string(object, key)?
        .parse()
        .map_err(|_| format!("`{key}` is not an ID"))
}

pub(crate) fn fits(kind: Kind, value: &Value) -> bool {
    matches!(
        (kind, value),
        (Kind::Boolean, Value::Bool(_))
            | (Kind::Int, Value::Int(_))
            | (Kind::Float, Value::Float(_))
            | (Kind::String, Value::String(_))
    )
}

/// The `properties` of a line, checked against its type.
fn properties(
    object: &Map<String, Json>,
    declared: &BTreeMap<String, Property>,
    allows_undeclared: bool,
) -> Result<Properties> {
    let mut found = Properties::new();
    let given = match object.get("properties") {
        None => None,
        Some(json) => Some(json.as_object().ok_or("`properties` is an object")?),
    };
    for (name, json) in given.into_iter().flatten() {
        let value = value_from_json(json).map_err(|e| format!("`{name}`: {e}"))?;
        if matches!(&value, Value::String(text) if text.len() > STRING_BYTES) {
            return Err(format!("`{name}` is over 64 KiB"));
        }
        match declared.get(name) {
            Some(property) if !fits(property.kind, &value) => {
                return Err(format!("`{name}` has the wrong kind"));
            }
            Some(property) if property.index.is_some() => {
                let mut key = Vec::new();
                encode_ordered(&value, &mut key);
                if key.len() > INDEXED_BYTES {
                    return Err(format!("`{name}` is too long to index"));
                }
            }
            Some(_) => {}
            None if allows_undeclared && !name.is_empty() && !name.starts_with(['_', '$']) => {}
            None => return Err(format!("`{name}` is not a property of this type")),
        }
        found.insert(name.clone(), value);
    }
    match declared
        .iter()
        .find(|(name, property)| !property.optional && !found.contains_key(*name))
    {
        Some((name, _)) => Err(format!("the required `{name}` is missing")),
        None => Ok(found),
    }
}
