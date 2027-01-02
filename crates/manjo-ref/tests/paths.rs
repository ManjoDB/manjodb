//! Paths (RFC-0007), against the corpus and against brute force.

mod brute;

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
        "conditions" => database(
            include_str!("../../../spec/corpus/conditions/schema.json"),
            include_str!("../../../spec/corpus/conditions/data.jsonl"),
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
        if let Some(edges) = case["limits"]["counted_edges"].as_u64() {
            limits.counted_edges = edges;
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
        for number in ["total", "total_by_depth"] {
            assert_eq!(body.get(number), expect.get(number), "{name}");
        }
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

#[test]
fn random_graphs_agree_with_brute_force() {
    brute::agree(1500, database, |db, operation, request| {
        run(db, operation, request, Limits::default()).unwrap()
    });
}
