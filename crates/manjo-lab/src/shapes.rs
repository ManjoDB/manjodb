//! A graph with the shapes that gates S6 and S7 ask about (RFC-0006 §3).
//!
//! - **Ordinary nodes**, each with about ten edges.
//! - **Hubs**: one node for each power of ten, with that many `LINK` edges.
//! - **Mixed nodes**: each has 100 `LINK` edges, and among them a power of ten of
//!   `OTHER` edges.
//!
//! The edges of all of them are made in one shuffled order, as they would come
//! about in use. Made one node at a time, each node's edges would lie together.

use manjo_core::{Catalog, NodeId, Value};
use manjo_graph::layout::{Properties, PropertyKey};
use manjo_graph::store::Store;
use manjo_graph::{Graph, Request};
use serde_json::{Value as Json, json};

use crate::place::{Dice, Job, Kind, Place, Result, open};

pub(crate) const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {"Item": {"properties": {
    "key": {"kind": "string", "unique": true},
    "size": {"kind": "int"}}}},
  "relationshipTypes": {
    "LINK": {"endpoints": [{"from": "Item", "to": "Item"}]},
    "OTHER": {"endpoints": [{"from": "Item", "to": "Item"}]}}}"#;

/// `LINK` edges of each mixed node.
pub const MIXED_LINKS: u64 = 100;
const BATCH: usize = 2000;

/// Which nodes have the special shapes: `(edges, node)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shapes {
    pub hubs: Vec<(u64, u64)>,
    pub mixed: Vec<(u64, u64)>,
}

impl Shapes {
    /// The shapes up to a highest number of edges. They have the first IDs.
    pub fn new(highest: u64) -> Self {
        let sizes = || {
            (2..=6)
                .map(|power| 10_u64.pow(power))
                .filter(|n| *n <= highest)
        };
        let hubs: Vec<_> = sizes().zip(1..).collect();
        let first = hubs.len() as u64 + 1;
        Self {
            hubs,
            mixed: sizes().zip(first..).collect(),
        }
    }

    /// How many nodes have a special shape.
    pub fn special(&self) -> u64 {
        (self.hubs.len() + self.mixed.len()) as u64
    }

    pub fn to_json(&self) -> Json {
        json!({"hubs": self.hubs, "mixed": self.mixed})
    }

    pub fn from_json(json: &Json) -> Option<Self> {
        let pairs = |name: &str| -> Option<Vec<(u64, u64)>> {
            let pairs = json[name].as_array()?.iter();
            pairs
                .map(|p| Some((p[0].as_u64()?, p[1].as_u64()?)))
                .collect()
        };
        Some(Self {
            hubs: pairs("hubs")?,
            mixed: pairs("mixed")?,
        })
    }
}

/// Where each edge starts, and whether it is an `OTHER`, in a shuffled order.
pub fn sources(shapes: &Shapes, nodes: u64) -> Vec<(u64, bool)> {
    let mut dice = Dice(1);
    let mut sources: Vec<(u64, bool)> = Vec::new();
    for (edges, node) in &shapes.hubs {
        sources.extend((0..*edges).map(|_| (*node, false)));
    }
    for (edges, node) in &shapes.mixed {
        sources.extend((0..MIXED_LINKS).map(|_| (*node, false)));
        sources.extend((0..*edges).map(|_| (*node, true)));
    }
    for node in shapes.special() + 1..=nodes {
        sources.extend((0..10).map(|_| (node, dice.roll(4) == 0)));
    }
    for last in (1..sources.len()).rev() {
        sources.swap(last, dice.roll(last as u64 + 1) as usize);
    }
    sources
}

/// Makes the graph in a new folder.
pub fn run(kind: Kind, folder: &std::path::Path, nodes: u64, highest: u64) -> Result<String> {
    let shapes = Shapes::new(highest);
    if nodes < shapes.special() + 1000 {
        return Err("too few nodes".into());
    }
    let place = Place::new(Some(folder))?;
    std::fs::write(folder.join("schema.json"), SCHEMA)?;
    std::fs::write(folder.join("shapes.json"), shapes.to_json().to_string())?;
    let job = Make {
        catalog: place.catalog()?,
        shapes,
        nodes,
    };
    open(kind, folder, job)
}

pub(crate) struct Make {
    pub catalog: Catalog,
    pub shapes: Shapes,
    pub nodes: u64,
}

impl Job for Make {
    type Output = String;

    fn run<S: Store>(self, store: S) -> Result<String> {
        let began = std::time::Instant::now();
        let graph = Graph::open(store, self.catalog.clone(), [0; 16])?;
        let edges = self.fill(&graph)?;
        Ok(format!(
            "{} nodes and {edges} edges in {:.1} s",
            self.nodes,
            began.elapsed().as_secs_f64()
        ))
    }
}

impl Make {
    /// Returns how many edges there are.
    pub(crate) fn fill<S: Store>(&self, graph: &Graph<S>) -> Result<usize> {
        let item = self.catalog.node_type("Item").ok_or("no Item")?;
        let edge_type = |name| self.catalog.relationship_type(name).map(|t| t.id);
        let types = [
            edge_type("LINK").ok_or("no LINK")?,
            edge_type("OTHER").ok_or("no OTHER")?,
        ];
        let sources = sources(&self.shapes, self.nodes);
        let mut dice = Dice(2);
        let first = self.shapes.special() + 1;
        let ordinary = self.nodes - first + 1;

        let mut number = 0;
        let mut request = || {
            number += 1_u64;
            let mut id = [0; 16];
            id[8..].copy_from_slice(&number.to_be_bytes());
            Request {
                id,
                fingerprint: [0; 32],
                principal: "lab".to_owned(),
                time: 0,
            }
        };
        let declared = |name: &str| PropertyKey::Declared(item.properties[name].id);
        let ids: Vec<u64> = (1..=self.nodes).collect();
        for ids in ids.chunks(BATCH) {
            graph.write(&request(), |tx| {
                for id in ids {
                    let properties = Properties::from([
                        (declared("key"), Value::String(format!("item-{id}"))),
                        (declared("size"), Value::Int(id.cast_signed())),
                    ]);
                    let given = tx.add_node(item.id, properties)?;
                    debug_assert_eq!(given.get(), *id);
                }
                Ok(Vec::new())
            })?;
        }
        let id = |raw| NodeId::new(raw).expect("it is not 0");
        for sources in sources.chunks(BATCH) {
            graph.write(&request(), |tx| {
                for (from, other) in sources {
                    let to = id(first + dice.roll(ordinary));
                    let edge_type = types[usize::from(*other)];
                    tx.add_edge(edge_type, id(*from), to, Properties::new())?;
                }
                Ok(Vec::new())
            })?;
        }
        Ok(sources.len())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use manjo_graph::check::check;
    use manjo_graph::layout::Direction;
    use manjo_graph::store::Memory;

    pub(crate) fn small() -> (Graph<Memory>, Make) {
        let make = Make {
            catalog: Catalog::from_schema_document(SCHEMA).unwrap(),
            shapes: Shapes::new(1000),
            nodes: 1500,
        };
        let graph = Graph::open(Memory::default(), make.catalog.clone(), [0; 16]).unwrap();
        make.fill(&graph).unwrap();
        (graph, make)
    }

    #[test]
    fn the_special_nodes_have_the_edges_they_should() {
        let (graph, make) = small();
        assert_eq!(check(&graph, true).unwrap(), Vec::<String>::new());
        let read = graph.read().unwrap();
        let count = |node: u64, name: &str| {
            let edge_type = make.catalog.relationship_type(name).unwrap().id;
            let node = NodeId::new(node).unwrap();
            let found = read.neighbors(node, Direction::Out, edge_type).unwrap();
            found.count() as u64
        };
        assert_eq!(make.shapes.hubs, [(100, 1), (1000, 2)]);
        for (edges, node) in &make.shapes.hubs {
            assert_eq!((count(*node, "LINK"), count(*node, "OTHER")), (*edges, 0));
        }
        for (edges, node) in &make.shapes.mixed {
            let expected = (MIXED_LINKS, *edges);
            assert_eq!((count(*node, "LINK"), count(*node, "OTHER")), expected);
        }
    }

    #[test]
    fn shapes_are_read_back() {
        let shapes = Shapes::new(100_000);
        assert_eq!(Shapes::from_json(&shapes.to_json()), Some(shapes));
        assert_eq!(Shapes::from_json(&json!({})), None);
    }
}
