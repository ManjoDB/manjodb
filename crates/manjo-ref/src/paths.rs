//! Paths (RFC-0007): what can be reached from a node, and the shortest way to one.
//!
//! The search goes one hop at a time and keeps what it finds in the order found.
//! With edges visited by ascending ID, the first path to anything is also the
//! shortest whose edge IDs come first, which is how the RFC defines a witness. An edge
//! that fails the condition of its step (RFC-0010) is passed over, as if it were gone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use manjo_core::{
    CatalogId, EdgeId, Kind, NodeId, Property, Value, value_from_json, value_to_json,
};
use manjo_mql::ir::{Conditions, Constant};
use manjo_mql::{Code, Diagnostic, Span, conditions};
use serde_json::{Map, Value as Json, json};

use crate::database::{Database, Element, End, Properties};
use crate::page::Limits;
use crate::read::Query;

const STEPS: usize = 8;
const TYPES: usize = 16;
const DEPTH: u64 = 32;
const NODES: u64 = 10_000;
/// Properties of one type in `show`, as in an MQL `show`.
const SHOWN: usize = 64;

/// Why a path request was refused. It has no place in a document to point to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathError {
    /// The stable code in `spec/errors.json`.
    pub code: &'static str,
    /// The stable name.
    pub name: &'static str,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MANJO-{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PathError {}

impl From<Diagnostic> for PathError {
    fn from(diagnostic: Diagnostic) -> Self {
        fail(diagnostic.code, diagnostic.message)
    }
}

type Result<T = ()> = std::result::Result<T, PathError>;

pub(crate) fn fail(code: Code, message: impl Into<String>) -> PathError {
    PathError {
        code: code.code(),
        name: code.name(),
        message: message.into(),
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> PathError {
    PathError {
        code: "P0001",
        name: "invalid_request",
        message: message.into(),
    }
}

/// Where in the pattern a path is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Position {
    /// After this many steps of the current round, from 1. 0 is the start.
    Step(usize),
    /// After the `finish` step.
    Finish,
}

impl Position {
    fn to_json(self) -> Json {
        match self {
            Self::Step(n) => json!(n),
            Self::Finish => json!("finish"),
        }
    }
}

struct Step {
    end: End,
    types: Vec<CatalogId>,
    /// What an edge has to pass, as text.
    test: Option<String>,
    /// The place of the condition for each type, if there is a test.
    conditions: Vec<usize>,
}

/// The parts both operations share.
struct Request {
    start: NodeId,
    steps: Vec<Step>,
    finish: Option<Step>,
    /// `None` accepts every position.
    ends_at: Option<BTreeSet<Position>>,
    max_depth: usize,
    show: Show,
    conditions: Conditions,
    arguments: Vec<Constant>,
}

/// Property names, by node type and by relationship type.
#[derive(Default)]
pub(crate) struct Show {
    pub nodes: BTreeMap<CatalogId, Vec<String>>,
    edges: BTreeMap<CatalogId, Vec<String>>,
}

/// Something the search found, and how.
struct Found {
    node: NodeId,
    position: Position,
    depth: usize,
    /// The edge taken, and the place in the list of what it was taken from.
    from: Option<(EdgeId, usize)>,
}

struct Search {
    found: Vec<Found>,
    /// Whether the depth limit stopped nothing.
    complete: bool,
    examined: u64,
}

impl Search {
    /// The nodes and edges from the start to this place in the list.
    fn path(&self, mut at: usize) -> (Vec<NodeId>, Vec<EdgeId>) {
        let (mut nodes, mut edges) = (vec![self.found[at].node], Vec::new());
        while let Some((edge, before)) = self.found[at].from {
            edges.push(edge);
            nodes.push(self.found[before].node);
            at = before;
        }
        nodes.reverse();
        edges.reverse();
        (nodes, edges)
    }
}

impl Database {
    /// Finds every node that can be reached, once for each position of the
    /// pattern, with one shortest path to each. Takes and gives the JSON of
    /// RFC-0007.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0007 §4 and §7. There is never a partial result.
    pub fn reach(&self, request: &Json, limits: Limits) -> Result<Json> {
        let fields = object(request, "the request")?;
        only(fields, &["max_nodes", "nearest", "include_start"])?;
        let max_nodes = whole(fields, "max_nodes", 1, NODES)?.unwrap_or(NODES);
        let nearest = whole(fields, "nearest", 0, NODES)?;
        if nearest.is_some() && fields.contains_key("max_nodes") {
            return Err(invalid("give `nearest` or `max_nodes`, and not both"));
        }
        let limits = match nearest {
            Some(_) => Limits {
                examined_edges: limits.counted_edges,
                ..limits
            },
            None => limits,
        };
        let include_start = match fields.get("include_start") {
            None => false,
            Some(Json::Bool(include)) => *include,
            Some(_) => return Err(invalid("`include_start` is true or false")),
        };
        let request = self.request(fields)?;
        let search = self.search(&request, &limits, None, false)?;

        let mut rows: Vec<usize> = (0..search.found.len())
            .filter(|&at| {
                let found = &search.found[at];
                if found.node == request.start {
                    return include_start && found.from.is_none();
                }
                request.ends(found.position)
            })
            .collect();
        if nearest.is_none() && rows.len() as u64 > max_nodes {
            let message = format!(
                "more than {max_nodes} results; narrow the request, or ask for the `nearest`"
            );
            return Err(fail(Code::BudgetExceeded, message));
        }
        rows.sort_by_key(|&at| {
            let found = &search.found[at];
            (found.depth, found.node, found.position)
        });

        let total = rows.len();
        let mut by_depth = vec![0; rows.last().map_or(0, |&at| search.found[at].depth + 1)];
        for &at in &rows {
            by_depth[search.found[at].depth] += 1;
        }
        rows.truncate(nearest.map_or(total, |nearest| nearest as usize));

        let mut objects = Objects::default();
        let results: Vec<Json> = rows
            .into_iter()
            .map(|at| {
                let found = &search.found[at];
                json!({
                    "node": found.node.to_string(),
                    "depth": found.depth,
                    "position": found.position.to_json(),
                    "path": objects.path(search.path(at)),
                })
            })
            .collect();
        let mut body = json!({"results": results, "complete": search.complete});
        if nearest.is_some() {
            body["total"] = json!(total);
            body["total_by_depth"] = json!(by_depth);
        }
        self.respond(body, &objects, &request.show, search.examined, &limits)
    }

    /// Finds one shortest path to a target. Takes and gives the JSON of RFC-0007.
    ///
    /// # Errors
    ///
    /// Any error of RFC-0007 §4 and §7. Finding no path is not an error.
    pub fn shortest_path(&self, request: &Json, limits: Limits) -> Result<Json> {
        let fields = object(request, "the request")?;
        only(fields, &["target", "min_depth"])?;
        let must_leave = whole(fields, "min_depth", 0, 1)? == Some(1);
        let target = fields
            .get("target")
            .ok_or_else(|| invalid("`target` is required"))?;
        let request = self.request(fields)?;
        let target = self.node_at(target, "target")?;

        let search = self.search(&request, &limits, Some(target), must_leave)?;
        let hit = search.found.iter().enumerate().position(|(at, found)| {
            found.node == target
                && match at {
                    0 => !must_leave,
                    _ => request.ends(found.position),
                }
        });
        let mut objects = Objects::default();
        let body = match hit {
            Some(at) => json!({
                "outcome": "found",
                "position": search.found[at].position.to_json(),
                "path": objects.path(search.path(at)),
            }),
            None => json!({
                "outcome": "no_path_within_depth",
                "position": null,
                "path": null,
                "complete": search.complete,
            }),
        };
        self.respond(body, &objects, &request.show, search.examined, &limits)
    }

    /// Goes out from the start, one hop at a time. With a target, it stops after
    /// the hop that reaches it.
    fn search(
        &self,
        request: &Request,
        limits: &Limits,
        target: Option<NodeId>,
        must_leave: bool,
    ) -> Result<Search> {
        let rounds = request.steps.len();
        let start = Found {
            node: request.start,
            position: Position::Step(0),
            depth: 0,
            from: None,
        };
        let mut search = Search {
            found: vec![start],
            complete: true,
            examined: 0,
        };
        if target == Some(request.start) && !must_leave {
            return Ok(search);
        }
        // The start counts as the end of a round, unless a way back to it is wanted.
        let mut seen = BTreeSet::new();
        if target != Some(request.start) {
            seen.insert((request.start, Position::Step(rounds)));
        }

        let mut level = 0..1;
        for depth in 1..=request.max_depth {
            let next = (depth - 1) % rounds;
            let mut hops = vec![(&request.steps[next], Position::Step(next + 1))];
            if next == 0 {
                hops.extend(request.finish.iter().map(|step| (step, Position::Finish)));
            }
            // A repeating step comes before `finish` at the same depth.
            let before = search.found.len();
            let mut finished = Vec::new();
            for at in level {
                let node = search.found[at].node;
                for &(step, position) in &hops {
                    for (edge, neighbor) in
                        self.hop(node, request, step, limits, &mut search.examined)?
                    {
                        if !seen.insert((neighbor, position)) {
                            continue;
                        }
                        let found = Found {
                            node: neighbor,
                            position,
                            depth,
                            from: Some((edge, at)),
                        };
                        match position {
                            Position::Finish => finished.push(found),
                            Position::Step(_) => search.found.push(found),
                        }
                    }
                }
            }
            level = before..search.found.len();
            search.found.extend(finished);
            let reached = |f: &Found| Some(f.node) == target && request.ends(f.position);
            if search.found[before..].iter().any(reached) {
                return Ok(search);
            }
        }
        search.complete = level.is_empty();
        Ok(search)
    }

    /// The edges a step can take from a node, by ascending ID over all its types.
    fn hop(
        &self,
        node: NodeId,
        request: &Request,
        step: &Step,
        limits: &Limits,
        examined: &mut u64,
    ) -> Result<BTreeMap<EdgeId, NodeId>> {
        let mut hops = BTreeMap::new();
        for (n, type_id) in step.types.iter().enumerate() {
            for (edge, neighbor) in self.data.neighbors(node, step.end, *type_id) {
                limits.in_time(Span::default())?;
                *examined += 1;
                if *examined > limits.examined_edges {
                    let most = limits.examined_edges;
                    let message = format!("more than {most} edges examined; narrow the request");
                    return Err(fail(Code::BudgetExceeded, message));
                }
                let passes = step.conditions.get(n).is_none_or(|at| {
                    let condition = &request.conditions.all[*at];
                    let query = Query {
                        data: &self.data,
                        variables: std::slice::from_ref(&condition.edge),
                        parameters: &request.conditions.parameters,
                        arguments: &request.arguments,
                    };
                    let record = vec![Some(Element::Edge(edge))];
                    query.truth(&record, &condition.expr).is_true()
                });
                if passes {
                    hops.insert(edge, neighbor);
                }
            }
        }
        Ok(hops)
    }

    /// Adds the objects and the numbers every response has.
    fn respond(
        &self,
        mut body: Json,
        objects: &Objects,
        show: &Show,
        examined: u64,
        limits: &Limits,
    ) -> Result<Json> {
        let shown = |names: Option<&Vec<String>>, properties: &Properties| -> Json {
            let names = names.into_iter().flatten();
            let entries = names.map(|name| {
                let value = properties.get(name).map_or(Json::Null, value_to_json);
                (name.clone(), value)
            });
            Json::Object(entries.collect())
        };
        let nodes: Map<String, Json> = objects
            .nodes
            .iter()
            .filter_map(|id| {
                let node = self.data.nodes.get(id)?;
                let properties = shown(show.nodes.get(&node.type_id), &node.properties);
                let type_name = self.catalog.node_type_name(node.type_id)?;
                let object = json!({"type": type_name, "properties": properties});
                Some((id.to_string(), object))
            })
            .collect();
        let edges: Map<String, Json> = objects
            .edges
            .iter()
            .filter_map(|id| {
                let edge = self.data.edges.get(id)?;
                let properties = shown(show.edges.get(&edge.type_id), &edge.properties);
                let type_name = self.catalog.relationship_type_name(edge.type_id)?;
                let object = json!({"type": type_name, "properties": properties});
                Some((id.to_string(), object))
            })
            .collect();
        body["objects"] = json!({"nodes": nodes, "edges": edges});
        let size = body.to_string().len();
        if size > limits.output_bytes {
            let most = limits.output_bytes;
            let message = format!("the result is over {most} bytes; narrow the request");
            return Err(fail(Code::BudgetExceeded, message));
        }
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        body["meta"] = json!({
            "commit_seq": number(self.commit_seq),
            "catalog_epoch": number(self.epoch),
            "examined_edges": number(examined),
        });
        Ok(body)
    }

    // Reading the request.

    fn request(&self, fields: &Map<String, Json>) -> Result<Request> {
        let steps = list(fields.get("steps"), "steps", STEPS)?;
        let mut steps: Vec<Step> = steps.iter().map(|s| self.step(s)).collect::<Result<_>>()?;
        let mut finish = fields.get("finish").map(|s| self.step(s)).transpose()?;
        let ends_at = match fields.get("ends_at") {
            None => None,
            Some(json) => {
                let mut ends = BTreeSet::new();
                for json in list(Some(json), "ends_at", STEPS + 1)? {
                    let step = json.as_u64().and_then(|n| usize::try_from(n).ok());
                    let position = match step {
                        Some(n) if (1..=steps.len()).contains(&n) => Position::Step(n),
                        None if json == "finish" && finish.is_some() => Position::Finish,
                        _ => {
                            let message = format!("`ends_at`: the request has no position {json}");
                            return Err(invalid(message));
                        }
                    };
                    if !ends.insert(position) {
                        return Err(invalid(format!("`ends_at` repeats {json}")));
                    }
                }
                Some(ends)
            }
        };
        let max_depth = whole(fields, "max_depth", 1, DEPTH)?
            .and_then(|depth| usize::try_from(depth).ok())
            .ok_or_else(|| invalid("`max_depth` is required"))?;
        let show = self.show(fields.get("show"))?;
        let conditions = self.conditions(&mut steps, finish.as_mut())?;
        let arguments = conditions.arguments(&params(fields.get("params"))?)?;
        let start = fields
            .get("start")
            .ok_or_else(|| invalid("`start` is required"))?;
        let start = self.node_at(start, "start")?;
        self.check_steps(start, &steps, finish.as_ref())?;
        Ok(Request {
            start,
            steps,
            finish,
            ends_at,
            max_depth,
            show,
            conditions,
            arguments,
        })
    }

    /// Reads the condition of each step, once for each of its types, because a name can
    /// stand for another property there.
    fn conditions(&self, steps: &mut [Step], finish: Option<&mut Step>) -> Result<Conditions> {
        let mut tests = Vec::new();
        let mut places = Vec::new();
        let named = steps
            .iter_mut()
            .zip(1..)
            .map(|(step, n)| (step, format!("step {n}")));
        let finish = finish.map(|step| (step, "`finish`".to_owned()));
        for (step, name) in named.chain(finish) {
            let Some(test) = &step.test else { continue };
            for id in &step.types {
                let of = self.catalog.relationship_type_name(*id).unwrap_or_default();
                step.conditions.push(tests.len());
                tests.push((test.as_str(), of));
                places.push(name.clone());
            }
        }
        conditions(&tests, &self.catalog).map_err(|(at, error)| {
            let message = format!("the condition of {}: {}", places[at], error.message);
            fail(error.code, message)
        })
    }

    fn step(&self, json: &Json) -> Result<Step> {
        let step = object(json, "a step")?;
        known(step, &["direction", "types", "where"])?;
        let end = match step.get("direction").and_then(Json::as_str) {
            Some("out") => End::Source,
            Some("in") => End::Destination,
            _ => return Err(invalid(r#"the direction of a step is "in" or "out""#)),
        };
        let mut types = Vec::new();
        for name in list(step.get("types"), "types", TYPES)? {
            let name = name
                .as_str()
                .ok_or_else(|| invalid("`types` holds the names of relationship types"))?;
            let id = self.relationship_type(name)?;
            if types.contains(&id) {
                return Err(invalid(format!("`{name}` is in a step twice")));
            }
            types.push(id);
        }
        let test = match step.get("where") {
            None => None,
            Some(Json::String(test)) => Some(test.clone()),
            Some(_) => return Err(invalid("the `where` of a step is a text")),
        };
        Ok(Step {
            end,
            types,
            test,
            conditions: Vec::new(),
        })
    }

    fn relationship_type(&self, name: &str) -> Result<CatalogId> {
        let found = self.catalog.relationship_type(name);
        found.map(|found| found.id).ok_or_else(|| {
            let message = format!("the schema has no relationship type `{name}`");
            fail(Code::UnknownType, message)
        })
    }

    /// The node that `start` or `target` names.
    fn node_at(&self, json: &Json, field: &str) -> Result<NodeId> {
        let place = object(json, &format!("`{field}`"))?;
        let text = |key: &str| {
            let text = place.get(key).and_then(Json::as_str);
            text.ok_or_else(|| {
                let message = format!("`{field}` is an `id`, or a `type`, a `key`, and a `value`");
                invalid(message)
            })
        };
        if place.contains_key("id") {
            known(place, &["id"])?;
            let id: NodeId = text("id")?.parse().map_err(|_| {
                let message = format!("`{field}`: an ID is a whole number from 1, as a string");
                fail(Code::InvalidId, message)
            })?;
            return match self.data.nodes.contains_key(&id) {
                true => Ok(id),
                false => {
                    let message = format!("`{field}`: there is no node with ID {id}");
                    Err(fail(Code::NotFound, message))
                }
            };
        }
        known(place, &["type", "key", "value"])?;
        let (type_name, key) = (text("type")?, text("key")?);
        let node_type = self.catalog.node_type(type_name).ok_or_else(|| {
            let message = format!("`{field}`: the schema has no node type `{type_name}`");
            fail(Code::UnknownType, message)
        })?;
        let property = node_type.properties.get(key).ok_or_else(|| {
            let message = format!("`{field}`: `{type_name}` has no property `{key}`");
            fail(Code::UnknownProperty, message)
        })?;
        if !property.unique {
            let message = format!("`{field}`: `{type_name}.{key}` is not unique");
            return Err(fail(Code::PropertyNotUnique, message));
        }
        let value = place
            .get("value")
            .ok_or_else(|| invalid(format!("`{field}` has no `value`")))?;
        let value = value_from_json(value).map_err(|_| PathError {
            code: "P0002",
            name: "invalid_value",
            message: format!("`{field}`: the value is not a Boolean, string, int, or float"),
        })?;
        let value = as_kind(value, property.kind).ok_or_else(|| {
            let message = format!("`{field}`: the value is not of the kind of `{type_name}.{key}`");
            fail(Code::ParameterKind, message)
        })?;
        let mut nodes = self.data.nodes.iter();
        let found =
            nodes.find(|(_, n)| n.type_id == node_type.id && n.properties.get(key) == Some(&value));
        // The value may be private, so it is not repeated.
        found.map(|(id, _)| *id).ok_or_else(|| {
            let message = format!("`{field}`: no {type_name} has this `{key}`");
            fail(Code::NotFound, message)
        })
    }

    /// Refuses a step that no path could ever take, going by the schema alone.
    fn check_steps(&self, start: NodeId, steps: &[Step], finish: Option<&Step>) -> Result {
        let pairs = |id: CatalogId| {
            let name = self.catalog.relationship_type_name(id);
            let found = name.and_then(|name| self.catalog.relationship_type(name));
            found.into_iter().flat_map(|found| found.endpoints())
        };
        let across = |step: &Step, id: CatalogId| {
            let end = step.end;
            pairs(id).map(move |(from, to)| match end {
                End::Source => (from, to),
                End::Destination => (to, from),
            })
        };
        // The node types a path can be at before each step, over all rounds.
        let mut at: Vec<BTreeSet<CatalogId>> = vec![BTreeSet::new(); steps.len()];
        at[0].extend(self.data.nodes.get(&start).map(|node| node.type_id));
        loop {
            let size = |at: &[BTreeSet<CatalogId>]| at.iter().map(BTreeSet::len).sum::<usize>();
            let before = size(&at);
            for (n, step) in steps.iter().enumerate() {
                let hops = step.types.iter().flat_map(|id| across(step, *id));
                let next: Vec<CatalogId> = hops
                    .filter(|(near, _)| at[n].contains(near))
                    .map(|(_, far)| far)
                    .collect();
                at[(n + 1) % steps.len()].extend(next);
            }
            if size(&at) == before {
                break;
            }
        }
        let finish = finish.map(|step| (step, 0));
        for (step, n) in steps.iter().zip(0..).chain(finish) {
            for id in &step.types {
                if across(step, *id).any(|(near, _)| at[n].contains(&near)) {
                    continue;
                }
                let node_type = |id| self.catalog.node_type_name(id).unwrap_or_default();
                let here: Vec<&str> = at[n].iter().map(|id| node_type(*id)).collect();
                let allowed: Vec<String> = pairs(*id)
                    .map(|(from, to)| format!("{} → {}", node_type(from), node_type(to)))
                    .collect();
                let direction = match step.end {
                    End::Source => "out",
                    End::Destination => "in",
                };
                let here = match here.is_empty() {
                    true => "here, because an earlier step can never match".to_owned(),
                    false => format!("from {}", here.join(" or ")),
                };
                let message = format!(
                    "`{}` cannot be followed `{direction}` {here}. It goes {}.",
                    self.catalog.relationship_type_name(*id).unwrap_or_default(),
                    allowed.join(", ")
                );
                return Err(fail(Code::EndpointNotAllowed, message));
            }
        }
        Ok(())
    }

    pub(crate) fn show(&self, json: Option<&Json>) -> Result<Show> {
        let mut show = Show::default();
        let Some(json) = json else {
            return Ok(show);
        };
        let groups = object(json, "`show`")?;
        known(groups, &["nodes", "edges"])?;
        for (group, types) in groups {
            for (type_name, names) in object(types, &format!("`show.{group}`"))? {
                let (id, declared, open): (_, &BTreeMap<String, Property>, _) = if group == "nodes"
                {
                    let found = self.catalog.node_type(type_name).ok_or_else(|| {
                        let message = format!("`show`: the schema has no node type `{type_name}`");
                        fail(Code::UnknownType, message)
                    })?;
                    (found.id, &found.properties, found.allows_undeclared)
                } else {
                    let id = self.relationship_type(type_name)?;
                    let Some(found) = self.catalog.relationship_type(type_name) else {
                        continue;
                    };
                    (id, &found.properties, found.allows_undeclared)
                };
                let mut shown: Vec<String> = Vec::new();
                for name in list(Some(names), type_name, SHOWN)? {
                    let name = name
                        .as_str()
                        .ok_or_else(|| invalid("`show` holds property names"))?;
                    let undeclared = open && !name.is_empty() && !name.starts_with(['_', '$']);
                    if !declared.contains_key(name) && !undeclared {
                        let message = format!("`{type_name}` has no property `{name}`");
                        return Err(fail(Code::UnknownProperty, message));
                    }
                    if shown.iter().any(|other| other == name) {
                        return Err(invalid(format!("`show` repeats `{type_name}.{name}`")));
                    }
                    shown.push(name.to_owned());
                }
                let by_type = match group.as_str() {
                    "nodes" => &mut show.nodes,
                    _ => &mut show.edges,
                };
                by_type.insert(id, shown);
            }
        }
        Ok(show)
    }
}

impl Request {
    fn ends(&self, position: Position) -> bool {
        let ends = self.ends_at.as_ref();
        ends.is_none_or(|ends| ends.contains(&position))
    }
}

/// The nodes and edges a response names.
#[derive(Default)]
struct Objects {
    nodes: BTreeSet<NodeId>,
    edges: BTreeSet<EdgeId>,
}

impl Objects {
    fn path(&mut self, (nodes, edges): (Vec<NodeId>, Vec<EdgeId>)) -> Json {
        self.nodes.extend(&nodes);
        self.edges.extend(&edges);
        let nodes: Vec<String> = nodes.iter().map(NodeId::to_string).collect();
        let edges: Vec<String> = edges.iter().map(EdgeId::to_string).collect();
        json!({"nodes": nodes, "edges": edges})
    }
}

/// The value as this kind. An int stands for the same float, as in MQL.
fn as_kind(value: Value, kind: Kind) -> Option<Value> {
    match (kind, value) {
        (Kind::Float, Value::Int(int)) => manjo_mql::exact_float(int).map(Value::Float),
        (kind, value) => crate::load::fits(kind, &value).then_some(value),
    }
}

pub(crate) fn object<'a>(json: &'a Json, what: &str) -> Result<&'a Map<String, Json>> {
    json.as_object()
        .ok_or_else(|| invalid(format!("{what} is an object")))
}

pub(crate) fn known(object: &Map<String, Json>, keys: &[&str]) -> Result {
    match object.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(invalid(format!("unknown field `{key}`"))),
        None => Ok(()),
    }
}

/// Refuses fields that neither operation has, or only the other one.
fn only(fields: &Map<String, Json>, own: &[&str]) -> Result {
    let shared = [
        "start",
        "steps",
        "finish",
        "ends_at",
        "max_depth",
        "show",
        "params",
    ];
    known(fields, &[&shared, own].concat())
}

/// The values of parameters. `None` is a `null`.
fn params(json: Option<&Json>) -> Result<BTreeMap<String, Option<Value>>> {
    let Some(json) = json else {
        return Ok(BTreeMap::new());
    };
    let given = object(json, "`params`")?.iter().map(|(name, json)| {
        let value = match json {
            Json::Null => None,
            json => Some(value_from_json(json).map_err(|_| PathError {
                code: "P0002",
                name: "invalid_value",
                message: format!("`${name}` is not a Boolean, string, int, or float"),
            })?),
        };
        Ok((name.clone(), value))
    });
    given.collect()
}

/// A list of 1 to `most` items.
pub(crate) fn list<'a>(json: Option<&'a Json>, name: &str, most: usize) -> Result<&'a [Json]> {
    json.and_then(Json::as_array)
        .filter(|items| (1..=most).contains(&items.len()))
        .map(Vec::as_slice)
        .ok_or_else(|| invalid(format!("`{name}` is a list of 1 to {most}")))
}

pub(crate) fn whole(
    fields: &Map<String, Json>,
    name: &str,
    least: u64,
    most: u64,
) -> Result<Option<u64>> {
    let Some(json) = fields.get(name) else {
        return Ok(None);
    };
    let number = json.as_u64().filter(|n| (least..=most).contains(n));
    let message = || invalid(format!("`{name}` is a whole number from {least} to {most}"));
    number.map(Some).ok_or_else(message)
}
