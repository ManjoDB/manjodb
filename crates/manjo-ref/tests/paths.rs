//! Paths (RFC-0007), against the corpus and against brute force.

use std::collections::BTreeMap;
use std::time::Instant;

use manjo_core::{Catalog, parse_strict};
use manjo_ref::{Database, Limits, PathError};
use serde_json::{Value as Json, json};

const CASES: &str = include_str!("../../../spec/corpus/paths/cases.json");

fn database(schema: &str, data: &str) -> Database {
    let catalog = Catalog::from_schema_document(schema).unwrap();
    Database::load(catalog, [7; 16], data).unwrap()
}
fn fixture(name: &str) -> Database {
    match name {
        "paths" => database(
            include_str!("../../../spec/corpus/paths/schema.json"),
            include_str!("../../../spec/corpus/paths/data.jsonl"),
        ),
        "reference" => database(
            include_str!("../../../spec/corpus/reference/schema.json"),
            include_str!("../../../spec/corpus/reference/data.jsonl"),
        ),
        other => panic!("no fixture {other}"),
    }
}
fn run(db: &Database, operation: &str, request: &Json, limits: Limits) -> Result<Json, PathError> {
    match operation {
        "reach" => db.reach(request, limits),
        "shortest_path" => db.shortest_path(request, limits),
        other => panic!("no operation {other}"),
    }
}
/// Results as the corpus writes them.
fn compact(body: &Json) -> Json {
    let results = body["results"].as_array().unwrap();
    let results = results
        .iter()
        .map(|r| json!([r["depth"], r["node"], r["position"], r["path"]["edges"]]));
    results.collect()
}

#[test]
fn the_corpus_cases_hold() {
    let file = parse_strict(CASES).unwrap();
    for case in file["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut limits = Limits::default();
        if let Some(edges) = case["limits"]["examined_edges"].as_u64() {
            limits.examined_edges = edges;
        }
        let db = fixture(case["fixture"].as_str().unwrap());
        let operation = case["operation"].as_str().unwrap();
        let expect = &case["expect"];
        let body = match run(&db, operation, &case["request"], limits) {
            Ok(body) => body,
            Err(error) => {
                assert_eq!(json!(error.name), expect["error"], "{name}: {error}");
                continue;
            }
        };
        assert!(expect["error"].is_null(), "{name}: {body}");
        if operation == "reach" {
            assert_eq!(compact(&body), expect["results"], "{name}");
        } else if expect["path"].is_null() {
            assert_eq!(body["path"], Json::Null, "{name}");
            assert_eq!(body["outcome"], "no_path_within_depth", "{name}");
        } else {
            let found = json!([body["position"], body["path"]["edges"]]);
            assert_eq!(found, expect["path"], "{name}");
            assert_eq!(body["outcome"], "found", "{name}");
            assert!(body.get("complete").is_none(), "{name}");
            continue;
        }
        assert_eq!(body["complete"], expect["complete"], "{name}");
    }
}

#[test]
fn a_response_holds_each_object_once_with_what_was_asked_for() {
    let request = json!({
        "start": {"type": "Material", "key": "name", "value": "wire"},
        "steps": [{"direction": "in", "types": ["NEEDS"]}],
        "max_depth": 1,
        "show": {"nodes": {"Material": ["name"]}, "edges": {"NEEDS": ["quantity"]}}
    });
    let db = fixture("paths");
    assert_eq!(
        db.reach(&request, Limits::default()).unwrap(),
        json!({
            "results": [{"node": "8", "depth": 1, "position": 1,
                         "path": {"nodes": ["3", "8"], "edges": ["9"]}}],
            "complete": false,
            "objects": {
                "nodes": {"3": {"type": "Material", "properties": {"name": "wire"}},
                          "8": {"type": "Order", "properties": {}}},
                "edges": {"9": {"type": "NEEDS", "properties": {"quantity": 20}}}
            },
            "meta": {"commit_seq": 0, "catalog_epoch": 1, "examined_edges": 1}
        })
    );
    // A missing property is null, not absent.
    let ore = json!({"id": "1"});
    let mut other = request;
    other["start"] = ore;
    let body = db.reach(&other, Limits::default()).unwrap();
    let edge = &body["objects"]["edges"]["10"]["properties"];
    assert_eq!(edge, &json!({"quantity": null}));
}

#[test]
fn a_reversed_step_says_which_way_the_type_goes() {
    let request = json!({
        "start": {"id": "1"}, "max_depth": 3,
        "steps": [{"direction": "out", "types": ["CONSUMES"]}]
    });
    let error = fixture("paths").reach(&request, Limits::default());
    let message = error.unwrap_err().message;
    assert!(message.contains("Process → Material"), "{message}");
}

#[test]
fn time_and_output_are_limited() {
    let db = fixture("reference");
    let request = json!({"start": {"id": "1"}, "max_depth": 3,
                         "steps": [{"direction": "out", "types": ["KNOWS"]}]});
    let refused = |limits| db.reach(&request, limits).unwrap_err().name;
    let late = Limits {
        deadline: Some(Instant::now()),
        ..Limits::default()
    };
    assert_eq!(refused(late), "deadline_exceeded");
    let small = Limits {
        output_bytes: 50,
        ..Limits::default()
    };
    assert_eq!(refused(small), "budget_exceeded");
}

/// A small generator, so that a failure can be repeated.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

/// An edge: its type, source, and destination. Its ID is its place, from 1.
type Edge = (&'static str, u64, u64);

fn step(dice: &mut Dice) -> Json {
    let direction = ["in", "out"][dice.roll(2) as usize];
    let types = [json!(["A"]), json!(["B"]), json!(["B", "A"])][dice.roll(3) as usize].clone();
    json!({"direction": direction, "types": types})
}

/// Every hop from a node by a step, as (edge, node).
fn hops(edges: &[Edge], node: u64, step: &Json) -> Vec<(u64, u64)> {
    let types = step["types"].as_array().unwrap();
    let numbered = edges.iter().zip(1..);
    let found = numbered.filter(|((name, ..), _)| types.iter().any(|t| t == name));
    let ends = found.map(|(&(_, from, to), id)| match step["direction"] == "in" {
        true => (id, to, from),
        false => (id, from, to),
    });
    let mine = ends.filter(|(_, near, _)| *near == node);
    mine.map(|(id, _, far)| (id, far)).collect()
}

/// Lists every walk, and keeps the shortest and then first to each node at each
/// position. Position 99 is `finish`.
fn brute(edges: &[Edge], request: &Json, depth: usize) -> BTreeMap<(usize, u64, usize), Vec<u64>> {
    let steps = request["steps"].as_array().unwrap();
    let mut best: BTreeMap<(u64, usize), Vec<u64>> = BTreeMap::new();
    let mut walks = vec![(1, Vec::new())];
    for taken in 0..depth {
        let mut longer = Vec::new();
        for (node, walk) in &walks {
            let mut go = |step: &Json, position| {
                for (edge, far) in hops(edges, *node, step) {
                    let mut path = walk.clone();
                    path.push(edge);
                    let kept = best.entry((far, position)).or_insert_with(|| path.clone());
                    if (path.len(), &path) < (kept.len(), kept) {
                        kept.clone_from(&path);
                    }
                    if position != 99 {
                        longer.push((far, path));
                    }
                }
            };
            go(&steps[taken % steps.len()], taken % steps.len() + 1);
            if taken % steps.len() == 0 && !request["finish"].is_null() {
                go(&request["finish"], 99);
            }
        }
        walks = longer;
    }
    let keyed = best.into_iter();
    keyed
        .map(|((n, p), path)| ((path.len(), n, p), path))
        .collect()
}

fn ids(json: &Json) -> Vec<u64> {
    let ids = json.as_array().unwrap().iter();
    ids.map(|id| id.as_str().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn random_graphs_agree_with_brute_force() {
    let schema = json!({"format": 1, "nodeTypes": {"N": {}}, "relationshipTypes": {
        "A": {"endpoints": [{"from": "N", "to": "N"}]},
        "B": {"endpoints": [{"from": "N", "to": "N"}]}}})
    .to_string();
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let position = |p: &Json| p.as_u64().map_or(99, |p| p as usize);
    for round in 0..1500 {
        let nodes = 2 + dice.roll(4);
        let count = 1 + dice.roll(7);
        let edges: Vec<Edge> = (0..count)
            .map(|_| {
                let name = ["A", "B"][dice.roll(2) as usize];
                (name, 1 + dice.roll(nodes), 1 + dice.roll(nodes))
            })
            .collect();
        let mut lines = vec![json!({"next_node_id": nodes + 1, "next_edge_id": count + 1})];
        lines.extend((1..=nodes).map(|n| json!({"node": n.to_string(), "type": "N"})));
        lines.extend(edges.iter().zip(1..).map(|((name, from, to), id)| {
            let id: u64 = id;
            json!({"edge": id.to_string(), "type": name,
                   "from": from.to_string(), "to": to.to_string()})
        }));
        let lines: Vec<String> = lines.iter().map(Json::to_string).collect();
        let db = database(&schema, &lines.join("\n"));

        let depth = 1 + dice.roll(5) as usize;
        let steps: Vec<Json> = (0..=dice.roll(3)).map(|_| step(&mut dice)).collect();
        let mut request = json!({"start": {"id": "1"}, "steps": steps, "max_depth": depth});
        if dice.roll(2) == 0 {
            request["finish"] = step(&mut dice);
        }
        let expected = brute(&edges, &request, depth);
        let why = format!("round {round}: {edges:?} {request}");

        let body = db.reach(&request, Limits::default()).unwrap();
        let rows = body["results"].as_array().unwrap().iter();
        let found: Vec<_> = rows
            .map(|r| {
                let node: u64 = r["node"].as_str().unwrap().parse().unwrap();
                let key = (
                    r["depth"].as_u64().unwrap() as usize,
                    node,
                    position(&r["position"]),
                );
                (key, ids(&r["path"]["edges"]))
            })
            .collect();
        // The start is searched through, and never a result.
        let others = expected
            .clone()
            .into_iter()
            .filter(|((_, n, _), _)| *n != 1);
        assert_eq!(found, others.collect::<Vec<_>>(), "{why}");

        for target in 1..=nodes {
            request["target"] = json!({"id": target.to_string()});
            request["min_depth"] = json!(1);
            let body = db.shortest_path(&request, Limits::default()).unwrap();
            // The keys order by depth, then position for one node.
            let nearest = expected.iter().find(|((_, n, _), _)| *n == target);
            match nearest {
                Some(((_, _, p), path)) => {
                    assert_eq!(ids(&body["path"]["edges"]), *path, "{why} to {target}");
                    assert_eq!(position(&body["position"]), *p, "{why} to {target}");
                }
                None => assert_eq!(body["path"], Json::Null, "{why} to {target}"),
            }
        }
    }
}
