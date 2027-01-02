//! Reading and checking a path request (RFC-0007 §2, §4, and RFC-0010).

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{
    Catalog, CatalogId, Kind, NodeId, Property, Value, encode_ordered, value_from_json,
};
use manjo_graph::layout::Direction;
use manjo_graph::{INDEXED_BYTES, Snapshot};
use manjo_mql::ir::{Conditions, Constant};
use manjo_mql::{Code as Mql, conditions, exact_float};
use manjo_store_redb::Reader;
use serde_json::{Map, Value as Json};

use crate::database::Parameters;
use crate::error::{Code, Error, Result};

const STEPS: usize = 8;
const TYPES: usize = 16;
const DEPTH: u64 = 32;
/// The most results.
const NODES: u64 = 10_000;
/// Properties of one type in `show`, as in a document.
const SHOWN: usize = 64;

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new(Code::InvalidRequest, message)
}

/// One hop: which way, and by which types.
#[derive(Debug)]
pub(crate) struct Hop {
    pub direction: Direction,
    pub types: Vec<CatalogId>,
    /// The text of the condition that an edge has to pass.
    condition: Option<String>,
    /// Where the conditions of the request begin that are for these types, one for each.
    pub conditions: Option<usize>,
}

/// Property names to return, by type.
pub(crate) type Shown = BTreeMap<CatalogId, Vec<String>>;

/// What `reach` and `shortest_path` ask for.
#[derive(Debug)]
pub(crate) struct Request {
    pub start: NodeId,
    /// `shortest_path` only.
    pub target: Option<NodeId>,
    /// The repeating steps.
    pub steps: Vec<Hop>,
    pub finish: Option<Hop>,
    /// Whether a path may end after each step, and at last after `finish`.
    pub ends: Vec<bool>,
    pub max_depth: usize,
    pub max_nodes: usize,
    /// `reach` only: show at most this many, and count all.
    pub nearest: Option<usize>,
    pub include_start: bool,
    /// `min_depth: 1`: a path of no hops does not count.
    pub must_leave: bool,
    pub nodes: Shown,
    pub edges: Shown,
    pub conditions: Conditions,
    pub arguments: Vec<Constant>,
}

type Fields = Map<String, Json>;

/// The names that a request, or a part of it, may have.
pub(crate) fn object<'j>(json: &'j Json, what: &str, names: &[&str]) -> Result<&'j Fields> {
    let fields = json.as_object();
    let fields = fields.ok_or_else(|| invalid(format!("{what} is an object")))?;
    match fields.keys().find(|name| !names.contains(&name.as_str())) {
        Some(name) => Err(invalid(format!("{what} has no field `{name}`"))),
        None => Ok(fields),
    }
}

pub(crate) fn list<'j>(json: Option<&'j Json>, what: &str, most: usize) -> Result<&'j [Json]> {
    let items = json.and_then(Json::as_array).map(Vec::as_slice);
    let items = items.filter(|items| (1..=most).contains(&items.len()));
    items.ok_or_else(|| invalid(format!("`{what}` is a list of 1 to {most} entries")))
}

pub(crate) fn number(fields: &Fields, name: &str, least: u64, most: u64) -> Result<Option<u64>> {
    let Some(json) = fields.get(name) else {
        return Ok(None);
    };
    let number = json.as_u64().filter(|n| (least..=most).contains(n));
    let number = number.map(Some);
    number.ok_or_else(|| invalid(format!("`{name}` is a whole number from {least} to {most}")))
}

fn required<'j>(fields: &'j Fields, name: &str) -> Result<&'j Json> {
    let found = fields.get(name);
    found.ok_or_else(|| invalid(format!("`{name}` is required")))
}

/// Reads requests against one state of the database.
pub(crate) struct Parser<'s> {
    pub snapshot: &'s Snapshot<Reader>,
}

impl Parser<'_> {
    fn catalog(&self) -> &Catalog {
        self.snapshot.catalog()
    }

    /// `own` are the fields that only this operation has.
    pub fn request(&self, json: &Json, own: &[&str]) -> Result<Request> {
        let both = [
            "start",
            "steps",
            "finish",
            "ends_at",
            "max_depth",
            "show",
            "params",
        ];
        let names = [&both, own].concat();
        let fields = object(json, "the request", &names)?;
        let max_nodes = number(fields, "max_nodes", 1, NODES)?.unwrap_or(NODES);
        let nearest = number(fields, "nearest", 0, NODES)?;
        if nearest.is_some() && fields.contains_key("max_nodes") {
            return Err(invalid("give `nearest` or `max_nodes`, and not both"));
        }
        let include_start = match fields.get("include_start") {
            None => false,
            Some(Json::Bool(include)) => *include,
            Some(_) => return Err(invalid("`include_start` is true or false")),
        };
        let must_leave = number(fields, "min_depth", 0, 1)? == Some(1);
        let target = match own.contains(&"target") {
            true => Some(required(fields, "target")?),
            false => None,
        };

        let steps = list(fields.get("steps"), "steps", STEPS)?.iter();
        let mut steps = steps
            .map(|step| self.hop(step))
            .collect::<Result<Vec<_>>>()?;
        let mut finish = fields
            .get("finish")
            .map(|step| self.hop(step))
            .transpose()?;
        let ends = ends(fields.get("ends_at"), steps.len(), finish.is_some())?;
        let max_depth = number(fields, "max_depth", 1, DEPTH)?;
        let max_depth = max_depth.ok_or_else(|| invalid("`max_depth` is required"))?;
        let (nodes, edges) = self.show(fields.get("show"))?;
        let conditions = self.conditions(&mut steps, finish.as_mut())?;
        let arguments = conditions.arguments(&parameters(fields.get("params"))?);
        let arguments = arguments.map_err(|error| Error::mql(error.code, error.message))?;
        let start = self.node_at(required(fields, "start")?, "start")?;
        self.check_hops(start, &steps, finish.as_ref())?;
        let target = target
            .map(|json| self.node_at(json, "target"))
            .transpose()?;
        Ok(Request {
            start,
            target,
            steps,
            finish,
            ends,
            max_depth: max_depth as usize,
            max_nodes: max_nodes as usize,
            nearest: nearest.map(|nearest| nearest as usize),
            include_start,
            must_leave,
            nodes,
            edges,
            conditions,
            arguments,
        })
    }

    /// Binds the condition of each step to each of its types, and says where to find
    /// them. A type without a property that is named is refused: all of its edges would
    /// drop out without a word.
    fn conditions(&self, steps: &mut [Hop], finish: Option<&mut Hop>) -> Result<Conditions> {
        let last = steps.len();
        let mut hops: Vec<&mut Hop> = steps.iter_mut().chain(finish).collect();
        let mut begin = 0;
        for hop in &mut hops {
            if hop.condition.is_some() {
                hop.conditions = Some(begin);
                begin += hop.types.len();
            }
        }
        let all = hops.iter().enumerate().flat_map(|(n, hop)| {
            let text = hop.condition.iter();
            text.flat_map(move |text| hop.types.iter().map(move |of| (n, text.as_str(), *of)))
        });
        let all: Vec<(usize, &str, CatalogId)> = all.collect();
        let name = |of| self.catalog().relationship_type_name(of).unwrap_or("?");
        let given: Vec<(&str, &str)> = all.iter().map(|(_, text, of)| (*text, name(*of))).collect();
        conditions(&given, self.catalog()).map_err(|(at, error)| {
            let place = match all[at].0 {
                n if n == last => "`finish`".to_owned(),
                n => format!("step {}", n + 1),
            };
            let message = format!("the condition of {place}: {}", error.message);
            Error::mql(error.code, message)
        })
    }

    fn hop(&self, json: &Json) -> Result<Hop> {
        let step = object(json, "a step", &["direction", "types", "where"])?;
        let direction = match step.get("direction").and_then(Json::as_str) {
            Some("out") => Direction::Out,
            Some("in") => Direction::In,
            _ => return Err(invalid(r#"the direction of a step is "in" or "out""#)),
        };
        let mut types = Vec::new();
        for name in list(step.get("types"), "types", TYPES)? {
            let name = name.as_str();
            let name = name.ok_or_else(|| invalid("`types` holds names of relationship types"))?;
            let id = self.relationship_type(name)?;
            if types.contains(&id) {
                return Err(invalid(format!("a step has `{name}` twice")));
            }
            types.push(id);
        }
        let condition = match step.get("where") {
            None => None,
            Some(Json::String(text)) => Some(text.clone()),
            Some(_) => return Err(invalid("`where` is the text of a condition")),
        };
        Ok(Hop {
            direction,
            types,
            condition,
            conditions: None,
        })
    }

    fn relationship_type(&self, name: &str) -> Result<CatalogId> {
        let found = self.catalog().relationship_type(name).map(|found| found.id);
        found.ok_or_else(|| {
            let all = self.catalog().relationship_types().map(|(name, _)| name);
            unknown("relationship type", name, all)
        })
    }

    /// The node that `start` or `target` names.
    fn node_at(&self, json: &Json, field: &str) -> Result<NodeId> {
        let what = format!("`{field}`");
        let form = || {
            invalid(format!(
                "{what} is an `id`, or a `type`, a `key`, and a `value`"
            ))
        };
        if json.get("id").is_some() {
            let place = object(json, &what, &["id"])?;
            let id = place["id"].as_str().ok_or_else(form)?;
            let id: NodeId = id.parse().map_err(|_| {
                let message = format!("{what}: an ID is a whole number from 1, as a string");
                Error::mql(Mql::InvalidId, message)
            })?;
            let there = self.snapshot.node(id)?.is_some();
            let missing = || Error::mql(Mql::NotFound, format!("{what}: there is no node {id}"));
            return there.then_some(id).ok_or_else(missing);
        }
        let place = object(json, &what, &["type", "key", "value"])?;
        let text = |name: &str| place.get(name).and_then(Json::as_str).ok_or_else(form);
        let (type_name, key) = (text("type")?, text("key")?);
        let node_type = self.catalog().node_type(type_name).ok_or_else(|| {
            let all = self.catalog().node_types().map(|(name, _)| name);
            unknown("node type", type_name, all)
        })?;
        let property = node_type.properties.get(key).ok_or_else(|| {
            let message = format!("{what}: `{type_name}` has no property `{key}`");
            Error::mql(Mql::UnknownProperty, message)
        })?;
        if !property.unique {
            let unique = node_type.properties.iter().filter(|(_, p)| p.unique);
            let unique: Vec<&str> = unique.map(|(name, _)| name.as_str()).collect();
            let message = match unique.is_empty() {
                true => format!("{what}: `{type_name}` has no unique property; use an `id`"),
                false => format!(
                    "{what}: `{type_name}.{key}` is not unique; use {}",
                    unique.join(" or ")
                ),
            };
            return Err(Error::mql(Mql::PropertyNotUnique, message));
        }
        let value = place.get("value").ok_or_else(form)?;
        let value = value_from_json(value).map_err(|_| {
            let message = format!("{what}: the value is not a Boolean, string, int, or float");
            Error::new(Code::InvalidValue, message)
        })?;
        let value = as_kind(value, property.kind).ok_or_else(|| {
            let message = format!("{what}: the value is not of the kind of `{type_name}.{key}`");
            Error::mql(Mql::ParameterKind, message)
        })?;
        let mut ordered = Vec::new();
        encode_ordered(&value, &mut ordered);
        let found = match ordered.len() <= INDEXED_BYTES {
            true => self.snapshot.find(property.id, &value)?,
            // No node can hold it.
            false => None,
        };
        // The value may be private, so it is not repeated.
        let missing = || {
            Error::mql(
                Mql::NotFound,
                format!("{what}: no {type_name} has this `{key}`"),
            )
        };
        found.ok_or_else(missing)
    }

    /// The pairs of node types that an edge type joins, as a hop sees them.
    fn across(&self, direction: Direction, type_id: CatalogId) -> Vec<(CatalogId, CatalogId)> {
        let mut types = self.catalog().relationship_types();
        let found = types.find(|(_, found)| found.id == type_id);
        let pairs = found.into_iter().flat_map(|(_, found)| found.endpoints());
        let seen = pairs.map(|(from, to)| match direction {
            Direction::Out => (from, to),
            Direction::In => (to, from),
        });
        seen.collect()
    }

    /// Refuses a step that no path could ever take, going by the schema alone.
    fn check_hops(&self, start: NodeId, steps: &[Hop], finish: Option<&Hop>) -> Result {
        let start = self.snapshot.node(start)?.map(|node| node.type_id);
        // Every pair of a node type and the step that comes next, starting from one.
        let mut open: Vec<(CatalogId, usize)> = start.map(|of| (of, 0)).into_iter().collect();
        let mut known: BTreeSet<(CatalogId, usize)> = open.iter().copied().collect();
        while let Some((here, step)) = open.pop() {
            for of in &steps[step].types {
                for (near, far) in self.across(steps[step].direction, *of) {
                    let next = (far, (step + 1) % steps.len());
                    if near == here && known.insert(next) {
                        open.push(next);
                    }
                }
            }
        }
        for (hop, at) in steps.iter().zip(0..).chain(finish.map(|hop| (hop, 0))) {
            for of in &hop.types {
                let across = self.across(hop.direction, *of);
                if !across.iter().any(|(near, _)| known.contains(&(*near, at))) {
                    return Err(self.impossible(hop, *of, &known, at));
                }
            }
        }
        Ok(())
    }

    fn impossible(
        &self,
        hop: &Hop,
        of: CatalogId,
        known: &BTreeSet<(CatalogId, usize)>,
        at: usize,
    ) -> Error {
        let node = |id| self.catalog().node_type_name(id).unwrap_or("?");
        let edge = self.catalog().relationship_type_name(of).unwrap_or("?");
        let here = known.iter().filter(|(_, step)| *step == at);
        let here: Vec<&str> = here.map(|(id, _)| node(*id)).collect();
        let here = match here.is_empty() {
            true => "here, because an earlier step can never match".to_owned(),
            false => format!("from {}", here.join(" or ")),
        };
        let ways = self.across(Direction::Out, of).into_iter();
        let ways: Vec<String> = ways
            .map(|(a, b)| format!("{} → {}", node(a), node(b)))
            .collect();
        let word = match hop.direction {
            Direction::Out => "out",
            Direction::In => "in",
        };
        let message = format!(
            "`{edge}` cannot be followed `{word}` {here}. It goes {}.",
            ways.join(", ")
        );
        Error::mql(Mql::EndpointNotAllowed, message)
    }

    pub fn show(&self, json: Option<&Json>) -> Result<(Shown, Shown)> {
        let mut shown = (Shown::new(), Shown::new());
        let Some(json) = json else {
            return Ok(shown);
        };
        for (group, types) in object(json, "`show`", &["nodes", "edges"])? {
            let types = types.as_object();
            let types = types.ok_or_else(|| invalid(format!("`show.{group}` is an object")))?;
            for (name, list) in types {
                let (id, declared, open): (_, &BTreeMap<String, Property>, _) = match group.as_str()
                {
                    "nodes" => {
                        let found = self.catalog().node_type(name).ok_or_else(|| {
                            let all = self.catalog().node_types().map(|(name, _)| name);
                            unknown("node type", name, all)
                        })?;
                        (found.id, &found.properties, found.allows_undeclared)
                    }
                    _ => {
                        let found = self.catalog().relationship_type(name).ok_or_else(|| {
                            let all = self.catalog().relationship_types();
                            unknown("relationship type", name, all.map(|(name, _)| name))
                        })?;
                        (found.id, &found.properties, found.allows_undeclared)
                    }
                };
                let names = names(list, name, declared, open)?;
                match group.as_str() {
                    "nodes" => shown.0.insert(id, names),
                    _ => shown.1.insert(id, names),
                };
            }
        }
        Ok(shown)
    }
}

fn parameters(json: Option<&Json>) -> Result<Parameters> {
    let mut given = Parameters::new();
    let Some(json) = json else {
        return Ok(given);
    };
    let fields = json.as_object();
    for (name, json) in fields.ok_or_else(|| invalid("`params` is an object"))? {
        let value = match json.is_null() {
            true => None,
            false => Some(value_from_json(json).map_err(|_| {
                let message =
                    format!("the value of `${name}` is not a Boolean, string, int, or float");
                Error::new(Code::InvalidValue, message)
            })?),
        };
        given.insert(name.clone(), value);
    }
    Ok(given)
}

/// The property names of one type in `show`.
fn names(
    json: &Json,
    of: &str,
    declared: &BTreeMap<String, Property>,
    open: bool,
) -> Result<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    for name in list(Some(json), of, SHOWN)? {
        let name = name.as_str();
        let name = name.ok_or_else(|| invalid("`show` holds property names"))?;
        let may_be = open && !name.is_empty() && !name.starts_with(['_', '$']);
        if !declared.contains_key(name) && !may_be {
            let message = format!("`{of}` has no property `{name}`");
            return Err(Error::mql(Mql::UnknownProperty, message));
        }
        if names.iter().any(|known| known == name) {
            return Err(invalid(format!("`show` has `{of}.{name}` twice")));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

pub(crate) fn unknown<'c>(what: &str, name: &str, all: impl Iterator<Item = &'c str>) -> Error {
    let all: Vec<&str> = all.collect();
    let message = format!(
        "the schema has no {what} `{name}`. It has {}",
        all.join(", ")
    );
    Error::mql(Mql::UnknownType, message)
}

/// Whether a path may end after each step, and after `finish`.
fn ends(json: Option<&Json>, steps: usize, finish: bool) -> Result<Vec<bool>> {
    let Some(json) = json else {
        return Ok(vec![true; steps + 1]);
    };
    let mut ends = vec![false; steps + 1];
    for json in list(Some(json), "ends_at", STEPS + 1)? {
        let place = match json {
            Json::String(word) if word == "finish" && finish => Some(steps),
            Json::Number(n) => {
                let n = n.as_u64().filter(|n| (1..=steps as u64).contains(n));
                n.map(|n| n as usize - 1)
            }
            _ => None,
        };
        let message = format!("`ends_at`: the request has no position {json}");
        let place = place.ok_or_else(|| invalid(message))?;
        if std::mem::replace(&mut ends[place], true) {
            return Err(invalid(format!("`ends_at` has {json} twice")));
        }
    }
    Ok(ends)
}

/// The value as this kind. An int stands for the same float, as in a document.
pub(crate) fn as_kind(value: Value, kind: Kind) -> Option<Value> {
    match (kind, value) {
        (Kind::Float, Value::Int(int)) => exact_float(int).map(Value::Float),
        (Kind::Boolean, value @ Value::Bool(_))
        | (Kind::Int, value @ Value::Int(_))
        | (Kind::Float, value @ Value::Float(_))
        | (Kind::String, value @ Value::String(_)) => Some(value),
        _ => None,
    }
}
