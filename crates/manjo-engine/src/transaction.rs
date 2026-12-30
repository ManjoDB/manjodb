//! Writing from Rust, by name.

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId, Value};
use manjo_graph::Element;
use manjo_graph::layout::{Properties, PropertyKey};
use manjo_mql::Code;
use manjo_store_redb::Writer;

use crate::error::{Error, Result, not_found};
use crate::snapshot::{Edge, Node, declared, named, unknown_type};

/// One write from Rust. What it reads includes its own changes. Each call is a
/// step: if several rules are broken in the end, the object of the earliest step is
/// the one reported.
pub struct Transaction<'x, 'a, 't> {
    tx: &'x mut manjo_graph::Transaction<'a, Writer<'t>>,
}

impl<'x, 'a, 't> Transaction<'x, 'a, 't> {
    pub(crate) fn new(tx: &'x mut manjo_graph::Transaction<'a, Writer<'t>>) -> Self {
        Self { tx }
    }

    /// The schema.
    pub fn catalog(&self) -> &Catalog {
        self.tx.catalog()
    }

    fn failed(&self, error: manjo_graph::Error) -> Error {
        Error::of_graph(error, Some(self.tx.catalog()))
    }

    pub(crate) fn check(&mut self) -> Result {
        let checked = self.tx.check();
        checked.map_err(|error| self.failed(error))
    }

    /// A node.
    ///
    /// # Errors
    ///
    /// `storage_failed` or `corrupt`.
    pub fn node(&self, id: NodeId) -> Result<Option<Node>> {
        let found = self.tx.node(id).map_err(|error| self.failed(error))?;
        let catalog = self.tx.catalog();
        Ok(found.map(|record| Node {
            id,
            node_type: catalog
                .node_type_name(record.type_id)
                .unwrap_or("?")
                .to_owned(),
            properties: named(catalog, record.type_id, record.properties),
        }))
    }

    /// An edge.
    ///
    /// # Errors
    ///
    /// `storage_failed` or `corrupt`.
    pub fn edge(&self, id: EdgeId) -> Result<Option<Edge>> {
        let found = self.tx.edge(id).map_err(|error| self.failed(error))?;
        let catalog = self.tx.catalog();
        let name = |id| catalog.relationship_type_name(id).unwrap_or("?").to_owned();
        Ok(found.map(|record| Edge {
            id,
            relationship_type: name(record.type_id),
            from: record.from,
            to: record.to,
            properties: named(catalog, record.type_id, record.properties),
        }))
    }

    /// Adds a node.
    ///
    /// # Errors
    ///
    /// `unknown_type`, `unknown_property`, `type_mismatch`, or `value_too_long`.
    pub fn add_node<'n>(
        &mut self,
        node_type: &str,
        properties: impl IntoIterator<Item = (&'n str, Value)>,
    ) -> Result<NodeId> {
        self.tx.next_step();
        let found = self.tx.catalog().node_type(node_type);
        let type_id = found
            .ok_or_else(|| unknown_type("node type", node_type))?
            .id;
        let properties = self.keys(type_id, properties)?;
        let added = self.tx.add_node(type_id, properties);
        added.map_err(|error| self.failed(error))
    }

    /// Adds an edge between two nodes.
    ///
    /// # Errors
    ///
    /// `not_found` for a node that is not there, `endpoint_not_allowed` for types
    /// the schema does not join, or as for [`Transaction::add_node`].
    pub fn add_edge<'n>(
        &mut self,
        relationship_type: &str,
        from: NodeId,
        to: NodeId,
        properties: impl IntoIterator<Item = (&'n str, Value)>,
    ) -> Result<EdgeId> {
        self.tx.next_step();
        let found = self.tx.catalog().relationship_type(relationship_type);
        let missing = || unknown_type("relationship type", relationship_type);
        let type_id = found.ok_or_else(missing)?.id;
        let properties = self.keys(type_id, properties)?;
        let added = self.tx.add_edge(type_id, from, to, properties);
        added.map_err(|error| match error {
            manjo_graph::Error::NotAllowed => {
                let message = format!("`{relationship_type}` does not join these two nodes");
                Error::mql(Code::EndpointNotAllowed, message)
            }
            error => self.failed(error),
        })
    }

    /// Sets a property of a node or an edge.
    ///
    /// # Errors
    ///
    /// `not_found`, or as for [`Transaction::add_node`].
    pub fn set(&mut self, object: impl Into<Element>, name: &str, value: Value) -> Result {
        self.change(object.into(), name, Some(value))
    }

    /// Removes a property of a node or an edge, if it is there.
    ///
    /// # Errors
    ///
    /// `not_found` or `unknown_property`.
    pub fn clear(&mut self, object: impl Into<Element>, name: &str) -> Result {
        self.change(object.into(), name, None)
    }

    /// Removes an edge.
    ///
    /// # Errors
    ///
    /// `not_found`.
    pub fn remove_edge(&mut self, id: EdgeId) -> Result {
        self.tx.next_step();
        let removed = self.tx.remove_edge(id);
        removed.map_err(|error| self.failed(error))
    }

    /// Removes a node, and its edges if `with_edges` says so.
    ///
    /// # Errors
    ///
    /// `not_found`, or `has_incident_edges`.
    pub fn remove_node(&mut self, id: NodeId, with_edges: bool) -> Result {
        self.tx.next_step();
        let removed = self.tx.remove_node(id, with_edges);
        removed.map_err(|error| self.failed(error))
    }

    fn change(&mut self, element: Element, name: &str, value: Option<Value>) -> Result {
        self.tx.next_step();
        let type_id = match element {
            Element::Node(id) => self.tx.node(id).map(|found| found.map(|r| r.type_id)),
            Element::Edge(id) => self.tx.edge(id).map(|found| found.map(|r| r.type_id)),
        };
        let type_id = type_id.map_err(|error| self.failed(error))?;
        let type_id = type_id.ok_or_else(|| not_found(element))?;
        let key = self.key(type_id, name)?;
        let set = self.tx.set(element, key, value);
        set.map_err(|error| self.failed(error))
    }

    /// How a property of a type is stored.
    fn key(&self, type_id: CatalogId, name: &str) -> Result<PropertyKey> {
        let catalog = self.tx.catalog();
        let property = declared(catalog, type_id).and_then(|all| all.get(name));
        let key = match property {
            Some(property) => PropertyKey::Declared(property.id),
            None => PropertyKey::Undeclared(name.to_owned()),
        };
        if self.tx.allows(type_id, &key) {
            return Ok(key);
        }
        let of = catalog.node_type_name(type_id);
        let of = of.or_else(|| catalog.relationship_type_name(type_id));
        let message = format!("`{}` has no property `{name}`", of.unwrap_or("?"));
        Err(Error::mql(Code::UnknownProperty, message))
    }

    fn keys<'n>(
        &self,
        type_id: CatalogId,
        properties: impl IntoIterator<Item = (&'n str, Value)>,
    ) -> Result<Properties> {
        let given = properties.into_iter();
        let keyed = given.map(|(name, value)| Ok((self.key(type_id, name)?, value)));
        keyed.collect()
    }
}
