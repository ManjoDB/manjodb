//! `sync` (RFC-0013 §2): makes the database equal to lists, in one write.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use manjo_core::{
    Catalog, CatalogId, EdgeId, Kind, NodeId, Property, Value, encode_ordered, value_from_json,
};
use manjo_graph::layout::{Direction, EdgeRecord, Properties, PropertyKey};
use manjo_graph::{Element, INDEXED_BYTES, Snapshot, Transaction, store};
use manjo_mql::{Code as Mql, sync_fingerprint};
use manjo_store_redb::Reader;
use serde_json::{Map, Value as Json};

use crate::bounds::{Going, Watch, Within, cancelled};
use crate::database::Database;
use crate::error::{Code, Error, Result};
use crate::path_request::{as_kind, invalid, object, unknown};
use crate::receipt::Receipt;
use crate::write::{Work, changes};

/// The longest name of a property that no schema declares.
const NAME_BYTES: usize = 256;

impl Database {
    /// Makes the nodes and edges of some types equal to lists, completely or not at all.
    /// Takes the JSON of RFC-0013 §2. Like [`Database::write_once`], it happens at most
    /// once for a request ID.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0013 §2.4, and those of [`Database::write_once`].
    pub fn sync(&self, request_id: &str, request: &Json) -> Result<Receipt> {
        self.freely().sync(request_id, request)
    }

    /// Says what [`Database::sync`] would do, and changes nothing.
    ///
    /// # Errors
    ///
    /// As there, but for the request ID.
    pub fn dry_run_sync(&self, request: &Json) -> Result<Receipt> {
        self.freely().dry_run_sync(request)
    }
}

impl Within<'_> {
    /// As [`Database::sync`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`, after which nothing is changed.
    pub fn sync(&self, request_id: &str, request: &Json) -> Result<Receipt> {
        self.once(request_id, sync_fingerprint(request), &Work::Lists(request))
    }

    /// As [`Database::dry_run_sync`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn dry_run_sync(&self, request: &Json) -> Result<Receipt> {
        self.try_out(&Work::Lists(request))
    }

    /// All of a `sync` but its commit. Nobody else can write meanwhile, so the last commit
    /// is what there was before.
    pub(crate) fn lists<W: store::Write>(
        &self,
        tx: &mut Transaction<'_, W>,
        request: &Json,
    ) -> Result<Receipt> {
        let watch = self.watch(self.db.options.write_time);
        let before = self.db.graph.read()?;
        let lists = Lists::read(request, before.catalog())?;
        let most = self.db.options.changed_objects;
        tx.allow_objects(most);
        let mut run = Run {
            tx,
            before: &before,
            watch: &watch,
            gone: HashSet::new(),
            rows: BTreeMap::new(),
        };
        if lists.remove_others {
            run.remove_nodes(&lists)?;
        }
        for list in &lists.nodes {
            for (row, properties) in list.rows.iter().enumerate() {
                let place = Place::node(list, row);
                run.in_time()?;
                run.tx.next_step();
                run.put_node(list, properties, place)?;
            }
        }
        let mut others = Vec::new();
        for list in &lists.edges {
            others.extend(run.put_edges(list, lists.remove_others)?);
        }
        for edge in others {
            run.tx.remove_edge(edge)?;
        }
        run.check()?;
        let receipt = changes(run.tx, most)?;
        // The last moment at which a write can be stopped.
        run.in_time()?;
        Ok(receipt)
    }
}

/// Where in the request something is, for messages.
#[derive(Clone, Debug)]
struct Place(String);

impl Place {
    fn node(list: &NodeList, row: usize) -> Self {
        Self(format!("nodes.{}.rows[{row}]", list.name))
    }

    fn edge(list: &EdgeList, row: usize) -> Self {
        Self(format!("edges.{}.rows[{row}]", list.name))
    }

    /// The same error, which says where.
    fn of(&self, error: Error) -> Error {
        Error {
            message: format!("`{}`: {}", self.0, error.message),
            ..error
        }
    }
}

/// A `sync` on its way.
struct Run<'r, 'a, W> {
    tx: &'r mut Transaction<'a, W>,
    before: &'r Snapshot<Reader>,
    watch: &'r Watch,
    /// Edges that were there before, and are not any more.
    gone: HashSet<EdgeId>,
    /// Which row each changed object is from.
    rows: BTreeMap<Element, Place>,
}

impl<W: store::Write> Run<'_, '_, W> {
    fn in_time(&self) -> Result {
        match self.watch.look() {
            Going::On => Ok(()),
            Going::Late => Err(Error::mql(
                Mql::DeadlineExceeded,
                "the write takes too long",
            )),
            Going::Stopped => Err(cancelled()),
        }
    }

    fn failed(&self, error: manjo_graph::Error) -> Error {
        Error::of_graph(error, Some(self.before.catalog()))
    }

    /// Whether an old node is of this type.
    fn is(&self, id: NodeId, type_id: CatalogId) -> Result<bool> {
        Ok(self
            .before
            .node(id)?
            .is_some_and(|node| node.type_id == type_id))
    }

    /// Removes the nodes that no row names, and with them the edges that the request is
    /// about.
    fn remove_nodes(&mut self, lists: &Lists) -> Result {
        for list in &lists.nodes {
            let named: HashSet<Vec<u8>> = list.rows.iter().map(|row| list.key.bytes(row)).collect();
            for id in self.before.members(list.key.type_id)? {
                let id = id?;
                self.in_time()?;
                let node = self.before.node(id)?;
                let node = node.ok_or_else(|| gone(Element::Node(id)))?;
                if named.contains(&list.key.bytes(&node.properties)) {
                    continue;
                }
                for edges in &lists.edges {
                    self.remove_edges(id, list.key.type_id, edges)?;
                }
                let removed = self.tx.remove_node(id, false);
                removed.map_err(|error| match error {
                    manjo_graph::Error::HasEdges(_) => {
                        let message = format!(
                            "`nodes.{}`: no row names node {id}, and it has edges that the request does not name",
                            list.name
                        );
                        Error::mql(Mql::HasIncidentEdges, message)
                    }
                    error => self.failed(error),
                })?;
            }
        }
        Ok(())
    }

    /// Removes the edges of a list at one node, whose type is `of`.
    fn remove_edges(&mut self, id: NodeId, of: CatalogId, list: &EdgeList) -> Result {
        let sides = [
            (Direction::Out, list.from.type_id, list.to.type_id),
            (Direction::In, list.to.type_id, list.from.type_id),
        ];
        for (direction, here, there) in sides {
            if of != here {
                continue;
            }
            for end in self.before.neighbors(id, direction, list.type_id)? {
                let (edge, neighbor) = end?;
                if !self.gone.contains(&edge) && self.is(neighbor, there)? {
                    self.tx.remove_edge(edge)?;
                    self.gone.insert(edge);
                }
            }
        }
        Ok(())
    }

    /// Adds the node of a row, or makes the one that is there equal to it.
    fn put_node(&mut self, list: &NodeList, row: &Properties, place: Place) -> Result {
        let key = &row[&PropertyKey::Declared(list.key.property)];
        let found = match list.key.fits(key) {
            true => self.before.find(list.key.property, key)?,
            false => None,
        };
        let Some(id) = found else {
            let added = self.tx.add_node(list.key.type_id, row.clone());
            let id = added.map_err(|error| place.of(self.failed(error)))?;
            self.rows.insert(Element::Node(id), place);
            return Ok(());
        };
        let element = Element::Node(id);
        let old = self.before.node(id)?.ok_or_else(|| gone(element))?;
        let names: BTreeSet<&PropertyKey> = old.properties.keys().chain(row.keys()).collect();
        for name in names {
            let value = row.get(name);
            if old.properties.get(name) != value {
                let set = self.tx.set(element, name.clone(), value.cloned());
                set.map_err(|error| place.of(self.failed(error)))?;
                self.rows.insert(element, place.clone());
            }
        }
        Ok(())
    }

    /// Adds the edges that are not there yet. Returns those that no row names, if they
    /// are asked for.
    fn put_edges(&mut self, list: &EdgeList, others: bool) -> Result<Vec<EdgeId>> {
        let mut ends = Vec::with_capacity(list.rows.len());
        for (row, (from, to, _)) in list.rows.iter().enumerate() {
            self.in_time()?;
            let place = Place::edge(list, row);
            ends.push((
                self.end(&list.from, from, "from", &place)?,
                self.end(&list.to, to, "to", &place)?,
            ));
        }
        let sources: BTreeSet<NodeId> = match others {
            true => self
                .before
                .members(list.from.type_id)?
                .collect::<Result<_, _>>()?,
            false => ends.iter().map(|(from, _)| *from).collect(),
        };
        let mut there = self.edges_from(sources, list)?;
        for (row, ((_, _, properties), (from, to))) in list.rows.iter().zip(ends).enumerate() {
            self.in_time()?;
            self.tx.next_step();
            let record = EdgeRecord {
                type_id: list.type_id,
                from,
                to,
                properties: properties.clone(),
            };
            let same = there.get_mut(&record.encode());
            if same.and_then(VecDeque::pop_front).is_some() {
                continue;
            }
            let added = self.tx.add_edge(list.type_id, from, to, record.properties);
            let place = Place::edge(list, row);
            let id = added.map_err(|error| place.of(self.failed(error)))?;
            self.rows.insert(Element::Edge(id), place);
        }
        let mut rest: Vec<EdgeId> = there.into_values().flatten().collect();
        rest.sort_unstable();
        Ok(if others { rest } else { Vec::new() })
    }

    /// The edges of a list that go out from these nodes and are still there, by their
    /// record. Equal ones are in the order of their IDs.
    fn edges_from(
        &self,
        sources: BTreeSet<NodeId>,
        list: &EdgeList,
    ) -> Result<HashMap<Vec<u8>, VecDeque<EdgeId>>> {
        let mut found: HashMap<Vec<u8>, VecDeque<EdgeId>> = HashMap::new();
        for source in sources {
            self.in_time()?;
            for end in self
                .before
                .neighbors(source, Direction::Out, list.type_id)?
            {
                let (edge, neighbor) = end?;
                if self.gone.contains(&edge) || !self.is(neighbor, list.to.type_id)? {
                    continue;
                }
                let record = self.before.edge(edge)?;
                let record = record.ok_or_else(|| gone(Element::Edge(edge)))?;
                found.entry(record.encode()).or_default().push_back(edge);
            }
        }
        Ok(found)
    }

    /// The node at an end of an edge, which a row may have added.
    fn end(&mut self, key: &Key, value: &Value, side: &str, place: &Place) -> Result<NodeId> {
        let found = match key.fits(value) {
            true => self.tx.find(key.property, value)?,
            false => Vec::new(),
        };
        match found[..] {
            [id] => Ok(id),
            [] => {
                let message = format!("the node at `{side}` is not there");
                Err(place.of(Error::mql(Mql::NotFound, message)))
            }
            // Two rows gave the same value to a unique property.
            _ => {
                self.check()?;
                let message = format!("two nodes hold the value at `{side}`");
                Err(place.of(Error::mql(Mql::AmbiguousMatch, message)))
            }
        }
    }

    /// Required and unique properties. Of several failures, the one of the first row.
    fn check(&mut self) -> Result {
        let Err(error) = self.tx.check() else {
            return Ok(());
        };
        let element = match &error {
            manjo_graph::Error::Missing { element, .. } => Some(*element),
            manjo_graph::Error::NotUnique { node, .. } => Some(Element::Node(*node)),
            _ => None,
        };
        let place = element.and_then(|element| self.rows.get(&element));
        let error = self.failed(error);
        Err(match place {
            Some(place) => place.of(error),
            None => error,
        })
    }
}

fn gone(element: Element) -> Error {
    manjo_graph::Error::Corrupt(format!("{element} is gone")).into()
}

// The request.

/// A unique property of a node type.
struct Key {
    type_id: CatalogId,
    property: CatalogId,
    kind: Kind,
}

impl Key {
    /// Whether a node can hold this value at all.
    fn fits(&self, value: &Value) -> bool {
        let mut ordered = Vec::new();
        encode_ordered(value, &mut ordered);
        ordered.len() <= INDEXED_BYTES
    }

    /// The value of the key in a form that can be compared. Empty if it is missing.
    fn bytes(&self, properties: &Properties) -> Vec<u8> {
        let mut ordered = Vec::new();
        if let Some(value) = properties.get(&PropertyKey::Declared(self.property)) {
            encode_ordered(value, &mut ordered);
        }
        ordered
    }
}

struct NodeList {
    name: String,
    key: Key,
    rows: Vec<Properties>,
}

struct EdgeList {
    name: String,
    type_id: CatalogId,
    from: Key,
    to: Key,
    /// The values that name the ends, and the properties.
    rows: Vec<(Value, Value, Properties)>,
}

struct Lists {
    nodes: Vec<NodeList>,
    edges: Vec<EdgeList>,
    remove_others: bool,
}

type Fields = Map<String, Json>;

impl Lists {
    fn read(request: &Json, catalog: &Catalog) -> Result<Self> {
        let fields = object(request, "the request", &["nodes", "edges", "remove_others"])?;
        let types = |name: &str| match fields.get(name) {
            None => Ok(None),
            Some(types) => {
                let types = types.as_object();
                let message = format!("`{name}` is an object that names types");
                types.map(Some).ok_or_else(|| invalid(message))
            }
        };
        let (nodes, edges) = (types("nodes")?, types("edges")?);
        if nodes.is_none_or(Map::is_empty) && edges.is_none_or(Map::is_empty) {
            return Err(invalid("`nodes` or `edges` has to name a type"));
        }
        let remove_others = match fields.get("remove_others") {
            None => false,
            Some(Json::Bool(remove)) => *remove,
            Some(_) => return Err(invalid("`remove_others` is true or false")),
        };
        let nodes = nodes.into_iter().flatten();
        let edges = edges.into_iter().flatten();
        Ok(Self {
            nodes: nodes
                .map(|(name, list)| node_list(catalog, name, list))
                .collect::<Result<_>>()?,
            edges: edges
                .map(|(name, list)| edge_list(catalog, name, list))
                .collect::<Result<_>>()?,
            remove_others,
        })
    }
}

fn node_list(catalog: &Catalog, name: &str, list: &Json) -> Result<NodeList> {
    let what = format!("`nodes.{name}`");
    let fields = object(list, &what, &["key", "rows"])?;
    let key = key(catalog, name, fields.get("key"), &what)?;
    let node_type = catalog.node_type(name);
    let node_type = node_type.ok_or_else(|| invalid("the type of the key is there"))?;
    let mut list = NodeList {
        name: name.to_owned(),
        key,
        rows: Vec::new(),
    };
    let mut known = HashSet::new();
    for (row, json) in rows(fields, &what)?.iter().enumerate() {
        let place = Place::node(&list, row);
        let open = node_type.allows_undeclared;
        let found = properties(json, &node_type.properties, open, &place)?;
        if !found.contains_key(&PropertyKey::Declared(list.key.property)) {
            return Err(place.of(invalid("the row lacks its key")));
        }
        if !known.insert(list.key.bytes(&found)) {
            return Err(place.of(invalid("an earlier row has the same key")));
        }
        list.rows.push(found);
    }
    Ok(list)
}

fn edge_list(catalog: &Catalog, name: &str, list: &Json) -> Result<EdgeList> {
    let what = format!("`edges.{name}`");
    let fields = object(list, &what, &["from", "to", "rows"])?;
    let of = catalog.relationship_type(name).ok_or_else(|| {
        let all = catalog.relationship_types().map(|(name, _)| name);
        unknown("relationship type", name, all)
    })?;
    let end = |side: &str| -> Result<Key> {
        let what = format!("`edges.{name}.{side}`");
        let end = fields.get(side);
        let end = end.ok_or_else(|| invalid(format!("{what} is required")))?;
        let end = object(end, &what, &["type", "key"])?;
        let node_type = end.get("type").and_then(Json::as_str);
        let node_type =
            node_type.ok_or_else(|| invalid(format!("{what}: `type` names a node type")))?;
        key(catalog, node_type, end.get("key"), &what)
    };
    let (from, to) = (end("from")?, end("to")?);
    if !of.allows(from.type_id, to.type_id) {
        let message = format!("{what}: the schema has no `{name}` between these node types");
        return Err(Error::mql(Mql::EndpointNotAllowed, message));
    }
    let mut list = EdgeList {
        name: name.to_owned(),
        type_id: of.id,
        from,
        to,
        rows: Vec::new(),
    };
    let none = Json::Object(Fields::new());
    for (row, json) in rows(fields, &what)?.iter().enumerate() {
        let place = Place::edge(&list, row);
        let fields = object(json, "the row", &["from", "to", "properties"]);
        let fields = fields.map_err(|error| place.of(error))?;
        let end = |side: &str, key: &Key| {
            let value = fields.get(side).filter(|value| !value.is_null());
            let message = format!("`{side}` is required");
            let value = value.ok_or_else(|| place.of(invalid(message)))?;
            self::value(value, side, Some(key.kind), &place)
        };
        let (from, to) = (end("from", &list.from)?, end("to", &list.to)?);
        let given = fields.get("properties").unwrap_or(&none);
        let given = properties(given, &of.properties, of.allows_undeclared, &place)?;
        list.rows.push((from, to, given));
    }
    Ok(list)
}

fn rows<'j>(fields: &'j Fields, what: &str) -> Result<&'j [Json]> {
    let rows = fields.get("rows").and_then(Json::as_array);
    rows.map(Vec::as_slice)
        .ok_or_else(|| invalid(format!("{what}: `rows` is a list")))
}

fn key(catalog: &Catalog, of: &str, name: Option<&Json>, what: &str) -> Result<Key> {
    let name = name.and_then(Json::as_str);
    let name = name.ok_or_else(|| invalid(format!("{what}: `key` names a property")))?;
    let node_type = catalog.node_type(of).ok_or_else(|| {
        let all = catalog.node_types().map(|(name, _)| name);
        unknown("node type", of, all)
    })?;
    let property = node_type.properties.get(name).ok_or_else(|| {
        let message = format!("{what}: `{of}` has no property `{name}`");
        Error::mql(Mql::UnknownProperty, message)
    })?;
    if !property.unique {
        let message = format!("{what}: `{of}.{name}` is not unique, so it cannot be the key");
        return Err(Error::mql(Mql::PropertyNotUnique, message));
    }
    Ok(Key {
        type_id: node_type.id,
        property: property.id,
        kind: property.kind,
    })
}

/// The properties of a row. One that is null is missing.
fn properties(
    json: &Json,
    declared: &BTreeMap<String, Property>,
    open: bool,
    place: &Place,
) -> Result<Properties> {
    let fields = json.as_object();
    let fields = fields.ok_or_else(|| place.of(invalid("this is not an object")))?;
    let mut found = Properties::new();
    for (name, json) in fields {
        let property = declared.get(name);
        let may_be =
            open && (1..=NAME_BYTES).contains(&name.len()) && !name.starts_with(['_', '$']);
        let key = match property {
            Some(property) => PropertyKey::Declared(property.id),
            None if may_be => PropertyKey::Undeclared(name.clone()),
            None => {
                let message = format!("the type has no property `{name}`");
                return Err(place.of(Error::mql(Mql::UnknownProperty, message)));
            }
        };
        if !json.is_null() {
            let kind = property.map(|property| property.kind);
            found.insert(key, value(json, name, kind, place)?);
        }
    }
    Ok(found)
}

fn value(json: &Json, name: &str, kind: Option<Kind>, place: &Place) -> Result<Value> {
    let value = value_from_json(json).map_err(|_| {
        let message = format!("`{name}` is not a Boolean, string, int, or float");
        place.of(Error::new(Code::InvalidValue, message))
    })?;
    let Some(kind) = kind else {
        return Ok(value);
    };
    as_kind(value, kind).ok_or_else(|| {
        let message = format!("the value of `{name}` is of another kind than in the schema");
        place.of(Error::mql(Mql::ParameterKind, message))
    })
}
