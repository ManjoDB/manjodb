//! `reach` and `shortest_path` (RFC-0007), against the corpus and brute force. The
//! comparison with `manjo-ref` is in `manjo-faults`.

#[path = "../../manjo-ref/tests/brute/mod.rs"]
mod brute;
mod common;

use std::time::Duration;

use common::*;
use manjo_engine::{Database, Error, Options, Outcome};
use serde_json::{Value as Json, json};

const CASES: &str = include_str!("../../../spec/corpus/paths/cases.json");

fn options(change: impl FnOnce(&mut Options)) -> Options {
    let mut options = Options::default();
    change(&mut options);
    options
}
fn named(name: &str, options: Options) -> Database {
    match name {
        "reference" => database(SCHEMA, DATA, options),
        "paths" => database(
            include_str!("../../../spec/corpus/paths/schema.json"),
            include_str!("../../../spec/corpus/paths/data.jsonl"),
            options,
        ),
        "conditions" => database(
            include_str!("../../../spec/corpus/conditions/schema.json"),
            include_str!("../../../spec/corpus/conditions/data.jsonl"),
            options,
        ),
        other => panic!("no fixture {other}"),
    }
}
fn run(db: &Database, operation: &str, request: &Json) -> Result<Json, Error> {
    match operation {
        "reach" => db.reach(request),
        "shortest_path" => db.shortest_path(request),
        other => panic!("no operation {other}"),
    }
}

#[test]
fn the_corpus_cases_hold() {
    let file: Json = serde_json::from_str(CASES).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 90);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let limit = case["limits"]["examined_edges"].as_u64();
        let db = named(
            case["fixture"].as_str().unwrap(),
            options(|o| o.examined_edges = limit.unwrap_or(o.examined_edges)),
        );
        let operation = case["operation"].as_str().unwrap();
        let expect = &case["expect"];
        let body = match run(&db, operation, &case["request"]) {
            Ok(body) => body,
            Err(error) => {
                assert_eq!(expect["error"], error.code.name(), "{name}: {error}");
                assert_eq!(error.outcome, Outcome::NotApplicable, "{name}");
                continue;
            }
        };
        assert!(expect["error"].is_null(), "{name}: {body}");
        if operation == "reach" {
            let results = body["results"].as_array().unwrap().iter();
            let results =
                results.map(|r| json!([r["depth"], r["node"], r["position"], r["path"]["edges"]]));
            assert_eq!(results.collect::<Json>(), expect["results"], "{name}");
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
fn random_graphs_agree_with_brute_force() {
    let open = |schema: &str, data: &str| database(schema, data, Options::default());
    brute::agree(500, open, |db, operation, request| {
        run(db, operation, request).unwrap()
    });
}

#[test]
fn each_budget_holds_on_both_sides_of_its_limit() {
    let request = json!({"start": {"id": "1"}, "max_depth": 3,
                         "steps": [{"direction": "out", "types": ["KNOWS"]}]});
    let ask = |change: &dyn Fn(&mut Options)| {
        let db = named("reference", options(|o| change(o)));
        db.reach(&request).map_err(|error| error.code.name())
    };
    let all = ask(&|_| {}).unwrap();
    let examined = all["meta"]["examined_edges"].as_u64().unwrap();
    assert!(ask(&|o| o.examined_edges = examined).is_ok());
    assert_eq!(
        ask(&|o| o.examined_edges = examined - 1),
        Err("budget_exceeded")
    );
    let mut body = all.clone();
    body.as_object_mut().unwrap().remove("meta");
    let bytes = body.to_string().len();
    assert!(ask(&|o| o.output_bytes = bytes).is_ok());
    assert_eq!(ask(&|o| o.output_bytes = bytes - 1), Err("budget_exceeded"));
    assert_eq!(
        ask(&|o| o.read_time = Duration::ZERO),
        Err("deadline_exceeded")
    );

    let db = named("reference", Options::default());
    let mut few = request.clone();
    let count = all["results"].as_array().unwrap().len();
    few["max_nodes"] = json!(count);
    assert!(db.reach(&few).is_ok());
    few["max_nodes"] = json!(count - 1);
    assert_eq!(db.reach(&few).unwrap_err().code.name(), "budget_exceeded");
}

#[test]
fn a_hub_is_refused_with_its_number_of_edges() {
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]},
        "S": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    let db = database(schema, "", options(|o| o.examined_edges = 700));
    db.write_tx(|tx| {
        let hub = tx.add_node("T", [])?;
        let other = tx.add_node("T", [])?;
        for n in 0..701 {
            tx.add_edge(if n % 2 == 0 { "R" } else { "S" }, hub, other, [])?;
        }
        Ok(())
    })
    .unwrap();
    let ask = |types: &[&str]| {
        db.reach(&json!({"start": {"id": "1"}, "max_depth": 1,
                         "steps": [{"direction": "out", "types": types}]}))
    };
    let refused = ask(&["R", "S"]).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert!(
        refused.message.contains("node 1 has 701 edges"),
        "{refused}"
    );
    // Each type alone fits, and of parallel edges the first is the path.
    let body = ask(&["S"]).unwrap();
    assert_eq!(body["results"][0]["path"]["edges"], json!(["2"]));
}

#[test]
fn a_mistake_says_what_would_be_right() {
    let db = named("paths", Options::default());
    let ask = |start: Json, step: &str, direction: &str| {
        let request = json!({"start": start, "max_depth": 3,
                             "steps": [{"direction": direction, "types": [step]}]});
        db.reach(&request).unwrap_err().message
    };
    let ore = json!({"type": "Material", "key": "name", "value": "ore"});
    assert!(ask(ore.clone(), "CONSUMES", "out").contains("Process → Material"));
    assert!(ask(ore.clone(), "CONSUME", "in").contains("CONSUMES"));
    let process = json!({"type": "Process", "key": "name", "value": "smelt"});
    assert!(ask(process, "CONSUMES", "out").contains("has no unique property"));
    // A value can be private, so it is not repeated.
    let secret = json!({"type": "Material", "key": "name", "value": "secret"});
    let message = ask(secret, "CONSUMES", "in");
    assert!(
        message.contains("`start`") && !message.contains("secret"),
        "{message}"
    );
}
