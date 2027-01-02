//! Making the data equal to lists (RFC-0013 §2). Written to be read next to the RFC:
//! the steps are those of §2.2, in order, each over all of the data.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{
    Catalog, CatalogId, EdgeId, Kind, NodeId, NodeType, Property, Value, encode_ordered,
    value_from_json,
};
use manjo_mql::{Code, Span, exact_float, sync_fingerprint};
use serde_json::{Map, Value as Json};

use crate::database::{Data, Database, Edge, Element, Node, Properties};
use crate::load::{INDEXED_BYTES, STRING_BYTES};
use crate::page::Limits;
use crate::paths::{PathError, fail, invalid, known, object};
use crate::receipt::Receipt;
use crate::write::{check, count};

type Result<T = ()> = std::result::Result<T, PathError>;

/// A unique property of a node type.
struct Key {
    type_id: CatalogId,
    name: String,
    kind: Kind,
}

struct NodeList {
    key: Key,
    rows: Vec<Properties>,
}

struct EdgeList {
    type_id: CatalogId,
    from: Key,
    to: Key,
    rows: Vec<(Value, Value, Properties)>,
}

struct Lists {
    nodes: Vec<NodeList>,
    edges: Vec<EdgeList>,
    remove_others: bool,
}

impl Database {
    /// Makes the data equal to lists, once for each request ID.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0013 §2.4, or of a request ID. Then nothing is changed.
    pub fn sync(&mut self, request_id: &str, request: &Json, limits: Limits) -> Result<Receipt> {
        let fingerprint = sync_fingerprint(request);
        let id = self.admit(request_id)?;
        if let Some(receipt) = self.replay(&id, &fingerprint)? {
            return Ok(receipt);
        }
        let (data, receipt) = self.synced(request, limits)?;
        Ok(self.commit(id, fingerprint, data, receipt))
    }

    /// The receipt that [`Self::sync`] would give, and nothing is changed.
    ///
    /// # Errors
    ///
    /// As there, but for the request ID.
    pub fn dry_run_sync(&self, request: &Json, limits: Limits) -> Result<Receipt> {
        let (_, mut receipt) = self.synced(request, limits)?;
        receipt.dry_run = true;
        Ok(receipt)
    }

    fn synced(&self, request: &Json, limits: Limits) -> Result<(Data, Receipt)> {
        // 1
        let lists = lists(request, &self.catalog)?;
        let mut data = self.data.clone();
        // 2
        if lists.remove_others {
            for list in &lists.nodes {
                remove_unnamed(&mut data, list, &lists.edges)?;
            }
        }
        // The objects that were given a value, with the step that did it.
        let mut touched: Vec<Element> = Vec::new();
        // 3
        for list in &lists.nodes {
            for row in &list.rows {
                let changed = put_node(&mut data, &self.catalog, list, row)?;
                touched.extend(changed.map(Element::Node));
            }
        }
        // 4
        let mut named: BTreeSet<EdgeId> = BTreeSet::new();
        for list in &lists.edges {
            for (from, to, properties) in &list.rows {
                let from = find(&data, &self.catalog, &list.from, from)?;
                let to = find(&data, &self.catalog, &list.to, to)?;
                let same = data.edges.iter().find(|(id, edge)| {
                    !named.contains(id)
                        && edge.type_id == list.type_id
                        && (edge.from, edge.to) == (from, to)
                        && edge.properties == *properties
                });
                let id = match same {
                    Some((id, _)) => *id,
                    None => {
                        let id = EdgeId::new(data.next_edge).expect("counters start above zero");
                        data.next_edge += 1;
                        long(properties)?;
                        let edge = Edge {
                            type_id: list.type_id,
                            from,
                            to,
                            properties: properties.clone(),
                        };
                        data.insert_edge(id, edge);
                        touched.push(Element::Edge(id));
                        id
                    }
                };
                named.insert(id);
            }
        }
        // 5
        if lists.remove_others {
            for list in &lists.edges {
                for id in between(&data, list) {
                    if !named.contains(&id) {
                        data.remove_edge(id);
                    }
                }
            }
        }
        // 6
        check(&self.catalog, &data, steps(&touched))?;
        let nodes = self.data.nodes.keys().chain(data.nodes.keys());
        let edges = self.data.edges.keys().chain(data.edges.keys());
        let all = nodes.map(|id| Element::Node(*id));
        let all: BTreeSet<Element> = all.chain(edges.map(|id| Element::Edge(*id))).collect();
        let receipt = count(self, &data, all, limits, Span::default())?;
        Ok((data, receipt))
    }
}

/// What `check` asks for: each object is a step of its own, and has no place.
fn steps(touched: &[Element]) -> impl Iterator<Item = (Element, usize, Span)> + '_ {
    let all = touched.iter().enumerate();
    all.map(|(step, element)| (*element, step, Span::default()))
}

/// The edges of a type between the node types that a list names.
fn between(data: &Data, list: &EdgeList) -> Vec<EdgeId> {
    let all = data.edges.iter().filter(|(_, edge)| {
        edge.type_id == list.type_id
            && data.nodes[&edge.from].type_id == list.from.type_id
            && data.nodes[&edge.to].type_id == list.to.type_id
    });
    all.map(|(id, _)| *id).collect()
}

fn remove_unnamed(data: &mut Data, list: &NodeList, edges: &[EdgeList]) -> Result {
    let named = |node: &Node| {
        let key = node.properties.get(&list.key.name);
        list.rows.iter().any(|row| row.get(&list.key.name) == key)
    };
    let unnamed: Vec<NodeId> = data
        .nodes
        .iter()
        .filter(|(_, node)| node.type_id == list.key.type_id && !named(node))
        .map(|(id, _)| *id)
        .collect();
    for id in unnamed {
        let listed: BTreeSet<EdgeId> = edges.iter().flat_map(|list| between(data, list)).collect();
        for edge in data.incident(id) {
            if !listed.contains(&edge) {
                let message = format!("node {id} has edges that the request does not name");
                return Err(fail(Code::HasIncidentEdges, message));
            }
            data.remove_edge(edge);
        }
        data.nodes.remove(&id);
    }
    Ok(())
}

/// Adds or changes the node of a row, unless it is the same already.
fn put_node(
    data: &mut Data,
    catalog: &Catalog,
    list: &NodeList,
    row: &Properties,
) -> Result<Option<NodeId>> {
    long(row)?;
    let declared = declared(catalog, list.key.type_id);
    for (name, value) in row {
        let mut key = Vec::new();
        encode_ordered(value, &mut key);
        let indexed = declared
            .and_then(|of| of.properties.get(name))
            .is_some_and(|property| property.index.is_some());
        if indexed && key.len() > INDEXED_BYTES {
            let message = format!("`{name}` is too long to index");
            return Err(fail(Code::ValueTooLong, message));
        }
    }
    let key = row.get(&list.key.name);
    // Its key never changes here, so a row finds the node that had it from the start.
    let found = data.nodes.iter().find(|(_, node)| {
        node.type_id == list.key.type_id && node.properties.get(&list.key.name) == key
    });
    let id = match found {
        Some((_, node)) if node.properties == *row => return Ok(None),
        Some((id, _)) => *id,
        None => {
            let id = NodeId::new(data.next_node).expect("counters start above zero");
            data.next_node += 1;
            id
        }
    };
    let node = Node {
        type_id: list.key.type_id,
        properties: row.clone(),
    };
    data.nodes.insert(id, node);
    Ok(Some(id))
}

fn long(properties: &Properties) -> Result {
    for (name, value) in properties {
        if matches!(value, Value::String(text) if text.len() > STRING_BYTES) {
            return Err(fail(Code::ValueTooLong, format!("`{name}` is over 64 KiB")));
        }
    }
    Ok(())
}

fn declared(catalog: &Catalog, id: CatalogId) -> Option<&NodeType> {
    let mut types = catalog.node_types();
    types.find(|(_, of)| of.id == id).map(|(_, of)| of)
}

/// The node that an end of an edge names.
fn find(data: &Data, catalog: &Catalog, key: &Key, value: &Value) -> Result<NodeId> {
    let all = data.nodes.iter().filter(|(_, node)| {
        node.type_id == key.type_id && node.properties.get(&key.name) == Some(value)
    });
    let all: Vec<NodeId> = all.map(|(id, _)| *id).collect();
    match all[..] {
        [] => Err(fail(Code::NotFound, "an end of this edge is not there")),
        [id] => Ok(id),
        // The data breaks its rules already.
        _ => {
            let all: Vec<Element> = data.nodes.keys().map(|id| Element::Node(*id)).collect();
            check(catalog, data, steps(&all))?;
            Err(fail(Code::AmbiguousMatch, "two nodes hold this value"))
        }
    }
}

// The request.

fn lists(request: &Json, catalog: &Catalog) -> Result<Lists> {
    let fields = object(request, "the request")?;
    known(fields, &["nodes", "edges", "remove_others"])?;
    let none = Json::Object(Map::new());
    let nodes = object(fields.get("nodes").unwrap_or(&none), "`nodes`")?;
    let edges = object(fields.get("edges").unwrap_or(&none), "`edges`")?;
    if nodes.is_empty() && edges.is_empty() {
        return Err(invalid("the request names no type"));
    }
    let remove_others = match fields.get("remove_others") {
        None => false,
        Some(Json::Bool(remove)) => *remove,
        Some(_) => return Err(invalid("`remove_others` is true or false")),
    };
    let nodes = nodes.iter().map(|(of, list)| node_list(catalog, of, list));
    let nodes = nodes.collect::<Result<_>>()?;
    let edges = edges.iter().map(|(of, list)| edge_list(catalog, of, list));
    Ok(Lists {
        nodes,
        edges: edges.collect::<Result<_>>()?,
        remove_others,
    })
}

fn rows(list: &Map<String, Json>) -> Result<&[Json]> {
    let rows = list.get("rows").and_then(Json::as_array);
    rows.map(Vec::as_slice)
        .ok_or_else(|| invalid("`rows` is a list"))
}

fn key(catalog: &Catalog, of: &str, name: Option<&Json>) -> Result<Key> {
    let name = name.and_then(Json::as_str);
    let name = name.ok_or_else(|| invalid("`key` is the name of a property"))?;
    let node_type = catalog.node_type(of).ok_or_else(|| {
        let message = format!("the schema has no node type `{of}`");
        fail(Code::UnknownType, message)
    })?;
    let property = node_type.properties.get(name).ok_or_else(|| {
        let message = format!("`{of}` has no property `{name}`");
        fail(Code::UnknownProperty, message)
    })?;
    if !property.unique {
        let message = format!("`{of}.{name}` is not unique");
        return Err(fail(Code::PropertyNotUnique, message));
    }
    Ok(Key {
        type_id: node_type.id,
        name: name.to_owned(),
        kind: property.kind,
    })
}

fn node_list(catalog: &Catalog, of: &str, list: &Json) -> Result<NodeList> {
    let list = object(list, of)?;
    known(list, &["key", "rows"])?;
    let key = key(catalog, of, list.get("key"))?;
    let node_type = declared(catalog, key.type_id).expect("the key is one of its properties");
    let mut found: Vec<Properties> = Vec::new();
    for row in rows(list)? {
        let row = properties(row, &node_type.properties, node_type.allows_undeclared)?;
        let Some(value) = row.get(&key.name) else {
            return Err(invalid(format!("a row lacks its `{}`", key.name)));
        };
        if found
            .iter()
            .any(|other| other.get(&key.name) == Some(value))
        {
            return Err(invalid(format!("two rows have the same `{}`", key.name)));
        }
        found.push(row);
    }
    Ok(NodeList { key, rows: found })
}

fn edge_list(catalog: &Catalog, of: &str, list: &Json) -> Result<EdgeList> {
    let list = object(list, of)?;
    known(list, &["from", "to", "rows"])?;
    let relationship = catalog.relationship_type(of).ok_or_else(|| {
        let message = format!("the schema has no relationship type `{of}`");
        fail(Code::UnknownType, message)
    })?;
    let end = |side: &str| {
        let end = list.get(side);
        let end = end.ok_or_else(|| invalid(format!("`{side}` is required")))?;
        let end = object(end, side)?;
        known(end, &["type", "key"])?;
        let of = end.get("type").and_then(Json::as_str);
        let of = of.ok_or_else(|| invalid("`type` is the name of a node type"))?;
        key(catalog, of, end.get("key"))
    };
    let (from, to) = (end("from")?, end("to")?);
    if !relationship.allows(from.type_id, to.type_id) {
        let message = format!("`{of}` does not join these types");
        return Err(fail(Code::EndpointNotAllowed, message));
    }
    let mut found = Vec::new();
    for row in rows(list)? {
        let row = object(row, "a row")?;
        known(row, &["from", "to", "properties"])?;
        let end = |side: &str, key: &Key| {
            let value = row.get(side).filter(|value| !value.is_null());
            let value = value.ok_or_else(|| invalid(format!("a row lacks its `{side}`")))?;
            self::value(value, Some(key.kind))
        };
        let (from, to) = (end("from", &from)?, end("to", &to)?);
        let none = Json::Object(Map::new());
        let given = row.get("properties").unwrap_or(&none);
        let given = properties(
            given,
            &relationship.properties,
            relationship.allows_undeclared,
        )?;
        found.push((from, to, given));
    }
    Ok(EdgeList {
        type_id: relationship.id,
        from,
        to,
        rows: found,
    })
}

fn properties(row: &Json, declared: &BTreeMap<String, Property>, open: bool) -> Result<Properties> {
    let mut found = Properties::new();
    for (name, json) in object(row, "a row")? {
        let property = declared.get(name);
        let may_be = open && (1..=256).contains(&name.len()) && !name.starts_with(['_', '$']);
        if property.is_none() && !may_be {
            let message = format!("there is no property `{name}`");
            return Err(fail(Code::UnknownProperty, message));
        }
        if !json.is_null() {
            let value = value(json, property.map(|property| property.kind))?;
            found.insert(name.clone(), value);
        }
    }
    Ok(found)
}

/// A value, as the kind of its property.
fn value(json: &Json, kind: Option<Kind>) -> Result<Value> {
    let value = value_from_json(json).map_err(|_| PathError {
        code: "P0002",
        name: "invalid_value",
        message: "this is no value of ManjoDB".to_owned(),
    })?;
    let fits = match (kind, value) {
        (None, value) => Some(value),
        (Some(Kind::Float), Value::Int(int)) => exact_float(int).map(Value::Float),
        (Some(Kind::Boolean), value @ Value::Bool(_))
        | (Some(Kind::Int), value @ Value::Int(_))
        | (Some(Kind::Float), value @ Value::Float(_))
        | (Some(Kind::String), value @ Value::String(_)) => Some(value),
        _ => None,
    };
    fits.ok_or_else(|| fail(Code::ParameterKind, "the value is of another kind"))
}
