//! The data: records, and adjacency in both directions.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{Catalog, CatalogId, EdgeId, NodeId, Value};

use crate::Receipt;

pub(crate) type Properties = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub type_id: CatalogId,
    pub properties: Properties,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    pub type_id: CatalogId,
    pub from: NodeId,
    pub to: NodeId,
    pub properties: Properties,
}

/// A node or an edge. Nodes order before edges, then by ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Element {
    Node(NodeId),
    Edge(EdgeId),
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

/// Everything a write can change. A write works on a copy, and the copy replaces
/// this only if every step and check passes.
#[derive(Clone, Debug)]
pub(crate) struct Data {
    pub nodes: BTreeMap<NodeId, Node>,
    pub edges: BTreeMap<EdgeId, Edge>,
    pub adjacency: BTreeSet<Adjacency>,
    /// The number the next node gets.
    pub next_node: u64,
    /// The number the next edge gets.
    pub next_edge: u64,
}

impl Data {
    pub(crate) fn empty(next_node: u64, next_edge: u64) -> Self {
        Self {
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            adjacency: BTreeSet::new(),
            next_node,
            next_edge,
        }
    }

    pub(crate) fn contains(&self, element: Element) -> bool {
        match element {
            Element::Node(id) => self.nodes.contains_key(&id),
            Element::Edge(id) => self.edges.contains_key(&id),
        }
    }

    pub(crate) fn properties(&self, element: Element) -> Option<&Properties> {
        match element {
            Element::Node(id) => self.nodes.get(&id).map(|n| &n.properties),
            Element::Edge(id) => self.edges.get(&id).map(|e| &e.properties),
        }
    }

    pub(crate) fn properties_mut(&mut self, element: Element) -> Option<&mut Properties> {
        match element {
            Element::Node(id) => self.nodes.get_mut(&id).map(|n| &mut n.properties),
            Element::Edge(id) => self.edges.get_mut(&id).map(|e| &mut e.properties),
        }
    }

    pub(crate) fn insert_edge(&mut self, id: EdgeId, edge: Edge) {
        self.adjacency
            .insert((edge.from, End::Source, edge.type_id, id, edge.to));
        self.adjacency
            .insert((edge.to, End::Destination, edge.type_id, id, edge.from));
        self.edges.insert(id, edge);
    }

    pub(crate) fn remove_edge(&mut self, id: EdgeId) {
        if let Some(edge) = self.edges.remove(&id) {
            self.adjacency
                .remove(&(edge.from, End::Source, edge.type_id, id, edge.to));
            self.adjacency
                .remove(&(edge.to, End::Destination, edge.type_id, id, edge.from));
        }
    }

    /// The edges of one type at one end of a node, with the node across each.
    pub(crate) fn neighbors(
        &self,
        node: NodeId,
        end: End,
        type_id: CatalogId,
    ) -> impl Iterator<Item = (EdgeId, NodeId)> + '_ {
        let first = EdgeId::new(1).zip(NodeId::new(1));
        first
            .map(|(edge, other)| self.adjacency.range((node, end, type_id, edge, other)..))
            .into_iter()
            .flatten()
            .take_while(move |entry| (entry.0, entry.1, entry.2) == (node, end, type_id))
            .map(|entry| (entry.3, entry.4))
    }

    /// The edges at either end of a node.
    pub(crate) fn incident(&self, node: NodeId) -> BTreeSet<EdgeId> {
        self.adjacency
            .iter()
            .filter(|entry| entry.0 == node)
            .map(|entry| entry.3)
            .collect()
    }
}

/// A database held in memory.
#[derive(Clone, Debug)]
pub struct Database {
    pub(crate) catalog: Catalog,
    pub(crate) uuid: [u8; 16],
    /// How often it went back to a backup.
    pub(crate) restores: u64,
    pub(crate) data: Data,
    /// Advances with every catalog change.
    pub(crate) epoch: u64,
    /// Advances with every commit that changes something.
    pub(crate) commit_seq: u64,
    /// The receipt of each committed request, with its fingerprint.
    pub(crate) receipts: BTreeMap<String, ([u8; 32], Receipt)>,
    /// The server clock, if it has been set.
    pub(crate) now: Option<u64>,
    /// Requests made at or before this time have expired.
    pub(crate) receipt_floor: Option<u64>,
    /// Request IDs that must never commit.
    pub(crate) fences: BTreeSet<String>,
    /// When the newest request with a receipt or a fence was made.
    pub(crate) newest: Option<u64>,
    /// The checksum of each applied migration, in order.
    pub(crate) migrations: Vec<String>,
}

impl Database {
    /// A database as it is after one schema push.
    pub(crate) fn new(catalog: Catalog, uuid: [u8; 16], data: Data) -> Self {
        Self {
            catalog,
            uuid,
            restores: 0,
            data,
            epoch: 1,
            commit_seq: 0,
            receipts: BTreeMap::new(),
            migrations: Vec::new(),
            now: None,
            receipt_floor: None,
            fences: BTreeSet::new(),
            newest: None,
        }
    }

    /// Makes this what an import of its own export gives (RFC-0008 §6, §7): the same
    /// objects, and no memory of requests.
    pub fn forget_requests(&mut self, restores: u64) {
        self.restores = restores;
        self.receipts.clear();
        self.fences.clear();
        (self.receipt_floor, self.newest) = (None, None);
    }

    /// Makes this, a copy from earlier, what a restore gives (RFC-0008 §4): no cursor
    /// is accepted any more, and new objects get IDs that nobody can have seen.
    /// `restores` counts all restores so far, of any copy.
    pub fn begin_new_history(&mut self, restores: u64) {
        self.restores = restores;
        self.data.next_node += 1 << 32;
        self.data.next_edge += 1 << 32;
    }
}
