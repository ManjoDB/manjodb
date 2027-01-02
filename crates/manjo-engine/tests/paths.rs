//! `reach` and `shortest_path` (RFC-0007), against the corpus and brute force. The
//! comparison with `manjo-ref` is in `manjo-faults`.

#[path = "../../manjo-ref/tests/brute/mod.rs"]
mod brute;
mod common;

use std::time::Duration;

use common::*;
use manjo_core::Value;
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
    assert_eq!(cases.len(), 100);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let limit = |name: &str| case["limits"][name].as_u64();
        let db = named(
            case["fixture"].as_str().unwrap(),
            options(|o| {
                o.examined_edges = limit("examined_edges").unwrap_or(o.examined_edges);
                o.counted_edges = limit("counted_edges").unwrap_or(o.counted_edges);
            }),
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
            for number in ["total", "total_by_depth"] {
                assert_eq!(body.get(number), expect.get(number), "{name}");
            }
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

/// A start that 600 others point at, and a target behind the last of them. Node 1 is the
/// start, 602 the target, and 603 points at nothing and is pointed at by nobody.
fn wide(limit: u64) -> Database {
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    let db = database(schema, "", options(|o| o.examined_edges = limit));
    db.write_tx(|tx| {
        let start = tx.add_node("T", [])?;
        let mut last = start;
        for _ in 0..600 {
            last = tx.add_node("T", [])?;
            tx.add_edge("R", last, start, [])?;
        }
        let target = tx.add_node("T", [])?;
        tx.add_node("T", [])?;
        tx.add_edge("R", target, last, [])?;
        // Another way of the same length, whose edges come later.
        let other = tx.add_node("T", [])?;
        tx.add_edge("R", other, start, [])?;
        tx.add_edge("R", target, other, [])?;
        Ok(())
    })
    .unwrap();
    db
}
fn way(from: u64, to: u64, direction: &str, depth: u64) -> Json {
    json!({"start": {"id": from.to_string()}, "target": {"id": to.to_string()}, "max_depth": depth,
           "steps": [{"direction": direction, "types": ["R"]}]})
}

#[test]
fn a_path_is_searched_from_the_side_with_fewer_edges() {
    let db = wide(20);
    // Against the edges from a node with 601 of them, and the same way back.
    for (from, to, direction, edges) in [
        (1, 602, "in", json!(["600", "601"])),
        (602, 1, "out", json!(["601", "600"])),
    ] {
        let body = db.shortest_path(&way(from, to, direction, 5)).unwrap();
        assert_eq!(body["path"]["edges"], edges, "{body}");
        let examined = body["meta"]["examined_edges"].as_u64().unwrap();
        assert!(examined <= 10, "{examined} edges");
    }
}

/// `reach` searches from the start only, and names the same path to each node. These
/// graphs are dense enough for many ways of one length, which meet in the middle.
#[test]
fn one_path_is_the_one_that_reach_names() {
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "A": {"endpoints": [{"from": "T", "to": "T"}], "properties": {"v": {"kind": "int"}}},
        "B": {"endpoints": [{"from": "T", "to": "T"}], "properties": {"v": {"kind": "int"}}}}}"#;
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut roll = move |sides: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % sides
    };
    let (mut found, mut ruled_out) = (0, 0);
    for round in 0..80 {
        let nodes = 8 + roll(20);
        let db = database(schema, "", Options::default());
        db.write_tx(|tx| {
            let all = (0..nodes).map(|_| tx.add_node("T", []));
            let all = all.collect::<Result<Vec<_>, _>>()?;
            for _ in 0..nodes * (2 + roll(3)) {
                let of = ["A", "B"][roll(2) as usize];
                let [from, to] = [(); 2].map(|()| all[roll(nodes) as usize]);
                let value = i64::try_from(roll(4)).unwrap();
                tx.add_edge(of, from, to, [("v", Value::Int(value))])?;
            }
            Ok(())
        })
        .unwrap();
        for _ in 0..6 {
            let mut step = || {
                let direction = ["in", "out"][roll(2) as usize];
                let types = [vec!["A"], vec!["B"], vec!["A", "B"]][roll(3) as usize].clone();
                let mut step = json!({"direction": direction, "types": types});
                if roll(4) == 0 {
                    step["where"] = json!("e.v > 0");
                }
                step
            };
            let steps: Vec<Json> = [step(), step(), step()].into();
            let finish = step();
            let steps = &steps[..1 + roll(3) as usize];
            let (start, depth) = ((1 + roll(nodes)).to_string(), 1 + roll(9));
            let mut request = json!({"start": {"id": start}, "steps": steps, "max_depth": depth});
            let mut ends: Vec<Json> = (1..=steps.len()).map(|n| json!(n)).collect();
            if roll(2) == 0 {
                request["finish"] = finish;
                ends.push(json!("finish"));
            }
            if roll(2) == 0 {
                let one = ends.swap_remove(roll(ends.len() as u64) as usize);
                request["ends_at"] = json!([one]);
            }
            let near = db.reach(&request).unwrap();
            let mut far = request.clone();
            far["max_depth"] = json!(32);
            let far = db.reach(&far).unwrap();
            // The results are in order of depth, and then of position.
            let first = |body: &Json, id: &str| {
                let results = body["results"].as_array().unwrap();
                results.iter().find(|result| result["node"] == id).cloned()
            };
            for target in (1..=nodes).map(|id| id.to_string()) {
                if request["start"]["id"] == target.as_str() {
                    continue;
                }
                let mut one = request.clone();
                one["target"] = json!({"id": target});
                let body = db.shortest_path(&one).unwrap();
                match first(&near, &target) {
                    Some(result) => {
                        found += 1;
                        assert_eq!(body["path"], result["path"], "round {round}: {one}");
                        assert_eq!(body["position"], result["position"], "round {round}: {one}");
                    }
                    None => {
                        assert_eq!(body["path"], Json::Null, "round {round}: {one}");
                        if body["complete"] == true {
                            ruled_out += 1;
                            assert!(first(&far, &target).is_none(), "round {round}: {one}");
                        }
                    }
                }
            }
        }
    }
    assert!(
        found > 1000 && ruled_out > 300,
        "{found} found, {ruled_out} ruled out"
    );
}

#[test]
fn no_path_from_one_side_is_no_path_at_all() {
    // Nothing leads to node 603, which the search from the start could not know.
    let body = wide(20).shortest_path(&way(1, 603, "in", 1)).unwrap();
    assert_eq!(body["outcome"], "no_path_within_depth");
    assert_eq!(body["complete"], true);
    // A longer one exists, so nothing is promised.
    let body = wide(2000).shortest_path(&way(1, 602, "in", 1)).unwrap();
    assert_eq!(
        (&body["path"], &body["complete"]),
        (&Json::Null, &json!(false))
    );
}

#[test]
fn a_path_between_two_hubs_is_refused_with_both_numbers() {
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    let db = database(schema, "", options(|o| o.examined_edges = 30));
    db.write_tx(|tx| {
        let (one, two) = (tx.add_node("T", [])?, tx.add_node("T", [])?);
        for n in 0..90 {
            let other = tx.add_node("T", [])?;
            tx.add_edge("R", one, other, [])?;
            if n < 50 {
                tx.add_edge("R", other, two, [])?;
            }
        }
        Ok(())
    })
    .unwrap();
    let refused = db.shortest_path(&way(1, 2, "out", 4)).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    for part in ["90 edges", "50 edges", "30 more"] {
        assert!(refused.message.contains(part), "{refused}");
    }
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
