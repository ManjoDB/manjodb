//! Reading one state of the database, by name.

use std::collections::BTreeMap;

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId, Property, Value};
use manjo_graph::layout::{Direction, Properties, PropertyKey};
use manjo_mql::Code;
use manjo_store_redb::Reader;

use crate::error::{Error, Result};

/// A committed state of the database, with the schema it had then.
#[derive(Debug)]
pub struct Snapshot(pub(crate) manjo_graph::Snapshot<Reader>);

/// A node, with the names of its time.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Its ID.
    pub id: NodeId,
    /// The name of its type.
    pub node_type: String,
    /// Its properties, by name.
    pub properties: BTreeMap<String, Value>,
}

/// An edge, with the names of its time.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    /// Its ID.
    pub id: EdgeId,
    /// The name of its type.
    pub relationship_type: String,
    /// The node it starts at.
    pub from: NodeId,
    /// The node it ends at.
    pub to: NodeId,
    /// Its properties, by name.
    pub properties: BTreeMap<String, Value>,
}

pub(crate) fn unknown_type(what: &str, name: &str) -> Error {
    Error::mql(Code::UnknownType, format!("there is no {what} `{name}`"))
}

/// The declared properties of the type with this ID.
pub(crate) fn declared(catalog: &Catalog, id: CatalogId) -> Option<&BTreeMap<String, Property>> {
    let nodes = catalog.node_types().map(|(_, t)| (t.id, &t.properties));
    let edges = catalog.relationship_types();
    let edges = edges.map(|(_, t)| (t.id, &t.properties));
    let mut all = nodes.chain(edges);
    all.find(|(found, _)| *found == id)
        .map(|(_, properties)| properties)
}

/// The properties of an object, by name.
pub(crate) fn named(
    catalog: &Catalog,
    type_id: CatalogId,
    properties: Properties,
) -> BTreeMap<String, Value> {
    let declared = declared(catalog, type_id);
    let named = properties.into_iter().filter_map(|(key, value)| {
        let name = match key {
            PropertyKey::Declared(id) => {
                let mut all = declared?.iter();
                all.find(|(_, property)| property.id == id)?.0.clone()
            }
            PropertyKey::Undeclared(name) => name,
        };
        Some((name, value))
    });
    named.collect()
}

impl Snapshot {
    pub(crate) fn new(read: manjo_graph::Snapshot<Reader>) -> Self {
        Self(read)
    }

    /// The schema.
    pub fn catalog(&self) -> &Catalog {
        self.0.catalog()
    }

    /// How often the schema has changed.
    pub fn catalog_epoch(&self) -> u64 {
        self.0.epoch()
    }

    /// The number of the latest commit that changed something.
    ///
    /// # Errors
    ///
    /// `storage_failed` or `corrupt`. So for every method here.
    pub fn commit_seq(&self) -> Result<u64> {
        self.0.commit_seq().map_err(read_error)
    }

    /// Request IDs made at this time or before are refused, in milliseconds since
    /// 1970. 0 if no receipt was ever removed.
    ///
    /// # Errors
    ///
    /// As for [`Snapshot::commit_seq`].
    pub fn receipt_floor(&self) -> Result<u64> {
        self.0.receipt_floor().map_err(read_error)
    }

    /// The first commit that is still in the log.
    ///
    /// # Errors
    ///
    /// As for [`Snapshot::commit_seq`].
    pub fn log_floor(&self) -> Result<u64> {
        self.0.log_floor().map_err(read_error)
    }

    /// A node, or `None` if there is none with this ID.
    ///
    /// # Errors
    ///
    /// As for [`Snapshot::commit_seq`].
    pub fn node(&self, id: NodeId) -> Result<Option<Node>> {
        let found = self.0.node(id).map_err(read_error)?;
        Ok(found.map(|record| Node {
            id,
            node_type: name(self.catalog().node_type_name(record.type_id)),
            properties: named(self.catalog(), record.type_id, record.properties),
        }))
    }

    /// An edge, or `None` if there is none with this ID.
    ///
    /// # Errors
    ///
    /// As for [`Snapshot::commit_seq`].
    pub fn edge(&self, id: EdgeId) -> Result<Option<Edge>> {
        let found = self.0.edge(id).map_err(read_error)?;
        Ok(found.map(|record| Edge {
            id,
            relationship_type: name(self.catalog().relationship_type_name(record.type_id)),
            from: record.from,
            to: record.to,
            properties: named(self.catalog(), record.type_id, record.properties),
        }))
    }

    /// The nodes of a type, by ID.
    ///
    /// # Errors
    ///
    /// `unknown_type`, or as for [`Snapshot::commit_seq`].
    pub fn nodes(&self, node_type: &str) -> Result<impl Iterator<Item = Result<NodeId>> + '_> {
        let found = self.catalog().node_type(node_type);
        let found = found.ok_or_else(|| unknown_type("node type", node_type).of_read())?;
        let members = self.0.members(found.id).map_err(read_error)?;
        Ok(members.map(|member| member.map_err(read_error)))
    }

    /// The edges of a type, by ID. There is no list of them, so this reads all edges.
    ///
    /// # Errors
    ///
    /// `unknown_type`, or as for [`Snapshot::commit_seq`].
    pub fn edges(
        &self,
        relationship_type: &str,
    ) -> Result<impl Iterator<Item = Result<EdgeId>> + '_> {
        let found = self.catalog().relationship_type(relationship_type);
        let missing = || unknown_type("relationship type", relationship_type).of_read();
        let type_id = found.ok_or_else(missing)?.id;
        let edges = self.0.edges().map_err(read_error)?;
        Ok(edges.filter_map(move |edge| match edge {
            Ok((id, record)) => (record.type_id == type_id).then_some(Ok(id)),
            Err(error) => Some(Err(read_error(error))),
        }))
    }

    /// The first node with this value of an indexed property.
    ///
    /// # Errors
    ///
    /// `unknown_type`, `unknown_property` for one without an index, or as for
    /// [`Snapshot::commit_seq`].
    pub fn find(&self, node_type: &str, property: &str, value: &Value) -> Result<Option<NodeId>> {
        let found = self.catalog().node_type(node_type);
        let found = found.ok_or_else(|| unknown_type("node type", node_type).of_read())?;
        let indexed = found.properties.get(property);
        let indexed = indexed.filter(|property| property.index.is_some());
        let indexed = indexed.ok_or_else(|| {
            let message = format!("`{node_type}` has no indexed property `{property}`");
            Error::mql(Code::UnknownProperty, message).of_read()
        })?;
        self.0.find(indexed.id, value).map_err(read_error)
    }

    /// The edges of one type on one side of a node, by ID, each with the node
    /// across it.
    ///
    /// # Errors
    ///
    /// `unknown_type`, or as for [`Snapshot::commit_seq`].
    pub fn neighbors(
        &self,
        node: NodeId,
        direction: Direction,
        relationship_type: &str,
    ) -> Result<impl Iterator<Item = Result<(EdgeId, NodeId)>> + '_> {
        let found = self.catalog().relationship_type(relationship_type);
        let missing = || unknown_type("relationship type", relationship_type).of_read();
        let found = found.ok_or_else(missing)?;
        let ends = self
            .0
            .neighbors(node, direction, found.id)
            .map_err(read_error)?;
        Ok(ends.map(|end| end.map_err(read_error)))
    }
}

fn read_error(error: manjo_graph::Error) -> Error {
    Error::from(error).of_read()
}

/// The schema of a snapshot has every type that its data has.
fn name(found: Option<&str>) -> String {
    found.unwrap_or("?").to_owned()
}
