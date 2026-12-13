//! The data: records, and adjacency in both directions.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId, Value};

/// The epoch of a database whose schema was pushed once.
pub(crate) const EPOCH: u64 = 1;

pub(crate) type Properties = BTreeMap<String, Value>;

#[derive(Debug)]
pub(crate) struct Node {
    pub type_id: CatalogId,
    pub properties: Properties,
}

#[derive(Debug)]
pub(crate) struct Edge {
    pub type_id: CatalogId,
    pub from: NodeId,
    pub to: NodeId,
    pub properties: Properties,
}

/// Which end of an edge an adjacency entry belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum End {
    Source,
    Destination,
}

/// A node, one of its ends, a relationship type, an edge, and the node across it.
/// Ordered, so the edges of one type at one node come in edge ID order.
pub(crate) type Adjacency = (NodeId, End, CatalogId, EdgeId, NodeId);

/// A database held in memory.
#[derive(Debug)]
pub struct Database {
    pub(crate) catalog: Catalog,
    pub(crate) uuid: [u8; 16],
    pub(crate) nodes: BTreeMap<NodeId, Node>,
    pub(crate) edges: BTreeMap<EdgeId, Edge>,
    pub(crate) adjacency: BTreeSet<Adjacency>,
}

impl Database {
    pub(crate) fn empty(catalog: Catalog, uuid: [u8; 16]) -> Self {
        Self {
            catalog,
            uuid,
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            adjacency: BTreeSet::new(),
        }
    }

    pub(crate) fn insert_edge(&mut self, id: EdgeId, edge: Edge) {
        self.adjacency
            .insert((edge.from, End::Source, edge.type_id, id, edge.to));
        self.adjacency
            .insert((edge.to, End::Destination, edge.type_id, id, edge.from));
        self.edges.insert(id, edge);
    }

    /// Removes an edge. False if there is none with this ID.
    pub fn remove_edge(&mut self, id: EdgeId) -> bool {
        let Some(edge) = self.edges.remove(&id) else {
            return false;
        };
        self.adjacency
            .remove(&(edge.from, End::Source, edge.type_id, id, edge.to));
        self.adjacency
            .remove(&(edge.to, End::Destination, edge.type_id, id, edge.from));
        true
    }
}
