//! `reach` and `shortest_path` (RFC-0007).
//!
//! The search looks at pairs of a node and a position in the pattern, nearest first.
//! It keeps each pair once, with the edge that led there and the pair before it. The
//! pairs of one depth stay in the order of their paths, compared edge by edge, and
//! the edges of a node come by ID. So the first path to a pair is the one that the
//! contract asks for, and nothing has to be compared. An edge that fails the condition
//! of its step (RFC-0010) is passed over before that, so all of this still holds.
//!
//! One path to another node is searched for from both ends, in `paths/meet.rs`.

mod meet;

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use manjo_core::{CatalogId, EdgeId, NodeId, Value, value_to_json};
use manjo_graph::layout::{Direction, Properties, PropertyKey};
use manjo_graph::{Element, Snapshot};
use manjo_mql::Code as Mql;
use manjo_store_redb::Reader;
use serde_json::{Map, Value as Json, json};

use crate::bounds::{Going, Taken, Watch, Within, cancelled};
use crate::database::{Database, Options};
use crate::error::{Error, Result};
use crate::path_request::{Hop, Parser, Request, Shown};
use crate::snapshot::declared;
use crate::value::{Alone, Scope};

impl Database {
    /// Finds everything that can be reached from a node, with one shortest path to
    /// each. Takes and gives the JSON of RFC-0007.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0007 §4 and §7, `storage_failed`, or `corrupt`. There is
    /// never a partial result.
    pub fn reach(&self, request: &Json) -> Result<Json> {
        self.freely().reach(request)
    }

    /// Finds one shortest path between two nodes. Takes and gives the JSON of
    /// RFC-0007.
    ///
    /// # Errors
    ///
    /// As for [`Database::reach`]. That there is no path is not an error.
    pub fn shortest_path(&self, request: &Json) -> Result<Json> {
        self.freely().shortest_path(request)
    }
}

impl Within<'_> {
    /// As [`Database::reach`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn reach(&self, request: &Json) -> Result<Json> {
        self.path(request, &["max_nodes", "nearest", "include_start"], reach)
    }

    /// As [`Database::shortest_path`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn shortest_path(&self, request: &Json) -> Result<Json> {
        self.path(request, &["target", "min_depth"], shortest_path)
    }

    fn path(
        &self,
        request: &Json,
        own: &[&str],
        run: fn(&Request, &mut Search<'_>) -> Result<Json>,
    ) -> Result<Json> {
        let options = &self.db.options;
        let snapshot = self
            .db
            .graph
            .read()
            .map_err(|error| Error::from(error).of_read())?;
        let watch = self.watch(options.read_time);
        let answer = Parser {
            snapshot: &snapshot,
        }
        .request(request, own)
        .and_then(|request| {
            let most = match request.nearest {
                Some(_) => options.counted_edges,
                None => options.examined_edges,
            };
            let mut search = Search {
                snapshot: &snapshot,
                options,
                most: self.edges(most),
                watch,
                memory: self.memory(),
                arrivals: Vec::new(),
                examined: 0,
                complete: true,
                nodes: BTreeSet::new(),
                edges: BTreeSet::new(),
            };
            let body = run(&request, &mut search)?;
            search.respond(body, &request)
        });
        answer.map_err(Error::of_read)
    }
}

fn reach(request: &Request, search: &mut Search<'_>) -> Result<Json> {
    search.run(request)?;
    // The start is searched through, and is no result however it is met again.
    let results = search.arrivals.iter().enumerate();
    let results = results.filter(|(at, found)| match found.node == request.start {
        true => *at == 0 && request.include_start,
        false => request.ends[found.place],
    });
    let mut results: Vec<usize> = results.map(|(at, _)| at).collect();
    let total = results.len();
    if request.nearest.is_none() && total > request.max_nodes {
        let message = format!(
            "{} results, and at most {} were asked for; narrow the request, or ask for the `nearest`",
            results.len(),
            request.max_nodes
        );
        return Err(Error::mql(Mql::BudgetExceeded, message));
    }
    // The search goes depth by depth, so only the depths that are shown need an order.
    let depth = |at: &usize| search.arrivals[*at].depth;
    let mut by_depth = vec![0; results.last().map_or(0, |at| depth(at) + 1)];
    for at in &results {
        by_depth[depth(at)] += 1;
    }
    if let Some(nearest) = request.nearest {
        let last = results.get(nearest).map(depth);
        results.truncate(last.map_or(total, |last| by_depth[..=last].iter().sum()));
    }
    results.sort_by_key(|at| {
        let found = &search.arrivals[*at];
        (found.depth, found.node, found.place)
    });
    results.truncate(request.nearest.unwrap_or(total));
    let results = results.into_iter().map(|at| {
        let found = &search.arrivals[at];
        let (node, depth) = (found.node.to_string(), found.depth);
        let position = position(request, found);
        json!({"node": node, "depth": depth, "position": position, "path": search.trace(at)})
    });
    let results: Vec<Json> = results.collect();
    let mut body = json!({"results": results, "complete": search.complete});
    if request.nearest.is_some() {
        body["total"] = json!(total);
        body["total_by_depth"] = json!(by_depth);
    }
    Ok(body)
}

fn shortest_path(request: &Request, search: &mut Search<'_>) -> Result<Json> {
    let found = match request.target {
        // The way back to the start has one end only.
        Some(target) if target != request.start => search.meet(request, target)?,
        _ => search.run(request)?,
    };
    Ok(match found {
        Some(at) => json!({
            "outcome": "found",
            "position": position(request, &search.arrivals[at]),
            "path": search.trace(at),
        }),
        None => json!({
            "outcome": "no_path_within_depth",
            "position": null,
            "path": null,
            "complete": search.complete,
        }),
    })
}

/// The name of a position: 0 at the start, then the number of the step, or `finish`.
fn position(request: &Request, found: &Arrival) -> Json {
    match found.place {
        _ if found.depth == 0 => json!(0),
        place if place == request.steps.len() => json!("finish"),
        place => json!(place + 1),
    }
}

/// The first path to a node at a position.
#[derive(Clone, Copy, Debug)]
struct Arrival {
    node: NodeId,
    /// The step that led here, from 0. The number of steps stands for `finish`.
    place: usize,
    depth: usize,
    /// The last edge, and where in the list the path was before it.
    by: Option<(EdgeId, usize)>,
}

/// About what an arrival takes, in all the places that know of it. The lists double
/// when they are full, so this is for the worst moment.
const BYTES: usize = 160;

struct Search<'s> {
    snapshot: &'s Snapshot<Reader>,
    options: &'s Options,
    /// How many edges it may look at.
    most: u64,
    watch: Watch,
    memory: Taken,
    /// Each pair once, nearest first. An arrival looks at an edge at least once, so
    /// the budget for edges also bounds this list.
    arrivals: Vec<Arrival>,
    examined: u64,
    /// Whether nothing was left to go on from.
    complete: bool,
    /// What the answer names.
    nodes: BTreeSet<NodeId>,
    edges: BTreeSet<EdgeId>,
}

impl Search<'_> {
    /// Searches until nothing new can be found, or a path to the target is. Returns
    /// where that path ends.
    fn run(&mut self, request: &Request) -> Result<Option<usize>> {
        let last = request.steps.len() - 1;
        self.arrivals.push(Arrival {
            node: request.start,
            place: last,
            depth: 0,
            by: None,
        });
        if request.target == Some(request.start) && !request.must_leave {
            return Ok(Some(0));
        }
        let mut known: HashSet<(NodeId, usize)> = HashSet::new();
        // Being back at the start after whole rounds is nothing new, unless the way
        // back is what is wanted.
        if request.target != Some(request.start) {
            known.insert((request.start, last));
        }
        // The arrivals of the depth before, from which the pattern can go on.
        let mut open = vec![0];
        for depth in 1..=request.max_depth {
            let place = (depth - 1) % request.steps.len();
            let finish = request.finish.as_ref().filter(|_| place == 0);
            let (mut next, mut target) = (Vec::new(), [None, None]);
            for before in open {
                let node = self.arrivals[before].node;
                let hops = [
                    Some((&request.steps[place], place)),
                    finish.map(|hop| (hop, last + 1)),
                ];
                for (kind, (hop, place)) in hops.into_iter().flatten().enumerate() {
                    self.hop(
                        request,
                        node,
                        hop,
                        hop.direction,
                        |search, edge, neighbor| {
                            if !known.insert((neighbor, place)) {
                                return;
                            }
                            let at = search.arrivals.len();
                            search.arrivals.push(Arrival {
                                node: neighbor,
                                place,
                                depth,
                                by: Some((edge, before)),
                            });
                            if place <= last {
                                next.push(at);
                            }
                            if request.target == Some(neighbor) && request.ends[place] {
                                target[kind].get_or_insert(at);
                            }
                        },
                    )?;
                }
            }
            // At equal depth a step comes before `finish`.
            if let Some(at) = target[0].or(target[1]) {
                return Ok(Some(at));
            }
            open = next;
        }
        self.complete = open.is_empty();
        Ok(None)
    }

    fn in_time(&self) -> Result {
        match self.watch.look() {
            Going::On => Ok(()),
            Going::Late => {
                let message = "the search takes too long";
                Err(Error::mql(Mql::DeadlineExceeded, message))
            }
            Going::Stopped => Err(cancelled()),
        }
    }

    /// Visits the edges that a hop can take from a node, by ID over all its types. `way`
    /// is the direction of the hop, or the other one to go back.
    fn hop(
        &mut self,
        request: &Request,
        node: NodeId,
        hop: &Hop,
        way: Direction,
        mut visit: impl FnMut(&mut Self, EdgeId, NodeId),
    ) -> Result {
        let snapshot = self.snapshot;
        // A hub is refused before its edges are read.
        let left = self.most - self.examined;
        let most = left.saturating_mul(10);
        let mut edges = 0;
        let mut lists = Vec::with_capacity(hop.types.len());
        for of in &hop.types {
            edges += snapshot.degree_from(node, way, *of, None, most)?;
            lists.push(snapshot.neighbors(node, way, *of)?.peekable());
        }
        if edges > left {
            let more = if edges > most { "more than " } else { "" };
            let message = format!(
                "node {node} has {more}{} edges for one step, and this search may look at {left} more of its {}; narrow the request",
                edges.min(most),
                self.most
            );
            return Err(Error::mql(Mql::BudgetExceeded, message));
        }
        loop {
            // The list whose next edge has the lowest ID. There are few lists. An error
            // has none, and so comes first.
            let next = lists.iter_mut().enumerate().filter_map(|(n, list)| {
                let edge = list.peek()?.as_ref().ok().map(|(edge, _)| *edge);
                Some((edge, n))
            });
            let Some((n, end)) = next.min().and_then(|(_, n)| Some((n, lists[n].next()?))) else {
                return Ok(());
            };
            let (edge, neighbor) = end?;
            if self.examined.is_multiple_of(32) {
                self.in_time()?;
                self.memory.grow(self.arrivals.len() * BYTES)?;
            }
            self.examined += 1;
            if let Some(begin) = hop.conditions
                && !self.passes(request, begin + n, edge)?
            {
                continue;
            }
            visit(self, edge, neighbor);
        }
    }

    /// Whether a condition of the request is true of an edge. Unknown is not true.
    fn passes(&self, request: &Request, at: usize, edge: EdgeId) -> Result<bool> {
        let gone = || manjo_graph::Error::Corrupt(format!("edge {edge} is gone"));
        let record = self.snapshot.edge(edge)?.ok_or_else(gone)?;
        let condition = &request.conditions.all[at];
        let scope = Scope {
            records: &Alone(Rc::new(record)),
            variables: std::slice::from_ref(&condition.edge),
            arguments: &request.arguments,
            slots: &[Some(Element::Edge(edge))],
        };
        Ok(scope.truth(&condition.expr)?.is_true())
    }

    /// The path to an arrival. Its nodes and edges become part of the answer.
    fn trace(&mut self, mut at: usize) -> Json {
        let (mut nodes, mut edges) = (Vec::new(), Vec::new());
        loop {
            let arrival = self.arrivals[at];
            nodes.push(arrival.node.to_string());
            self.nodes.insert(arrival.node);
            let Some((edge, before)) = arrival.by else {
                break;
            };
            edges.push(edge.to_string());
            self.edges.insert(edge);
            at = before;
        }
        nodes.reverse();
        edges.reverse();
        json!({"nodes": nodes, "edges": edges})
    }

    /// The properties that were asked for. One that an object lacks is null.
    fn shown(&self, shown: &Shown, of: CatalogId, properties: &Properties) -> Json {
        let declared = declared(self.snapshot.catalog(), of);
        let shown = shown.get(&of).into_iter().flatten().map(|name| {
            let id = declared
                .and_then(|all| all.get(name))
                .map(|property| property.id);
            let key = id.map_or_else(
                || PropertyKey::Undeclared(name.clone()),
                PropertyKey::Declared,
            );
            let value = properties.get(&key).map_or(Json::Null, value_to_json);
            (name.clone(), value)
        });
        Json::Object(shown.collect())
    }

    /// Adds the objects that the answer names, and the numbers every answer has.
    fn respond(&self, mut body: Json, request: &Request) -> Result<Json> {
        let (snapshot, catalog) = (self.snapshot, self.snapshot.catalog());
        let gone = |what: String| manjo_graph::Error::Corrupt(format!("{what} is gone"));
        let (mut nodes, mut edges) = (Map::new(), Map::new());
        for (n, id) in self.nodes.iter().enumerate() {
            // Each is read from the store, and there can be many.
            if n % 32 == 31 {
                self.in_time()?;
            }
            let node = snapshot
                .node(*id)?
                .ok_or_else(|| gone(format!("node {id}")))?;
            let shown = self.shown(&request.nodes, node.type_id, &node.properties);
            let of = catalog.node_type_name(node.type_id);
            nodes.insert(id.to_string(), json!({"type": of, "properties": shown}));
        }
        for (n, id) in self.edges.iter().enumerate() {
            if n % 32 == 31 {
                self.in_time()?;
            }
            let edge = snapshot
                .edge(*id)?
                .ok_or_else(|| gone(format!("edge {id}")))?;
            let shown = self.shown(&request.edges, edge.type_id, &edge.properties);
            let of = catalog.relationship_type_name(edge.type_id);
            edges.insert(id.to_string(), json!({"type": of, "properties": shown}));
        }
        body["objects"] = json!({"nodes": nodes, "edges": edges});
        let most = self.options.output_bytes;
        if body.to_string().len() > most {
            let message = format!("the answer takes more than {most} bytes; narrow the request");
            return Err(Error::mql(Mql::BudgetExceeded, message));
        }
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        body["meta"] = json!({
            "commit_seq": number(snapshot.commit_seq()?),
            "catalog_epoch": number(snapshot.epoch()),
            "examined_edges": number(self.examined),
        });
        Ok(body)
    }
}
