//! `find_nodes` (RFC-0009). The comparison with `manjo-ref` is in `manjo-faults`.

mod common;

use std::time::Duration;

use common::database;
use manjo_engine::{Database, Options, Outcome};
use serde_json::{Value as Json, json};

const CASES: &str = include_str!("../../../spec/corpus/find/cases.json");

fn fixture(options: Options) -> Database {
    let schema = include_str!("../../../spec/corpus/find/schema.json");
    database(
        schema,
        include_str!("../../../spec/corpus/find/data.jsonl"),
        options,
    )
}

#[test]
fn the_corpus_cases_hold() {
    let db = fixture(Options::default());
    let file: Json = serde_json::from_str(CASES).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert!(cases.len() >= 34);
    for case in cases {
        let (name, expect) = (&case["name"], &case["expect"]);
        let body = match db.find_nodes(&case["request"]) {
            Ok(body) => body,
            Err(error) => {
                assert_eq!(expect["error"], error.code.name(), "{name}: {error}");
                assert_eq!(error.outcome, Outcome::NotApplicable, "{name}");
                continue;
            }
        };
        assert!(expect["error"].is_null(), "{name}: {body}");
        let found = body["candidates"].as_array().unwrap().iter();
        let found = found.map(|c| json!([c["node"], c["match"], c["property"], c["text"]]));
        assert_eq!(found.collect::<Json>(), expect["candidates"], "{name}");
        assert_eq!(body["total"], expect["total"], "{name}");
        assert_eq!(body["has_more"], expect["has_more"] == true, "{name}");
        assert_eq!(body["words"], expect["words"], "{name}");
        let shown = body["candidates"].as_array().unwrap().iter();
        let shown: Vec<&Json> = shown.filter_map(|c| c.get("properties")).collect();
        let wanted = expect["properties"].as_array().into_iter().flatten();
        assert_eq!(shown, wanted.collect::<Vec<_>>(), "{name}");
    }
}

#[test]
fn an_answer_can_be_used_as_a_start() {
    let db = fixture(Options::default());
    let body = db.find_nodes(&json!({"text": "money printer"})).unwrap();
    let wanted = json!({
        "candidates": [{"node": "2", "type": "Service", "match": "same_words",
                        "property": "old_names", "text": "Money Printer",
                        "keys": {"key": "billing"}}],
        "total": 1,
        "has_more": false,
        "words": null,
        "meta": {"commit_seq": 2, "catalog_epoch": 1, "examined_nodes": 11}
    });
    assert_eq!(body, wanted);
    // Only what is searched counts as examined.
    let teams = db
        .find_nodes(&json!({"text": "pay", "in": {"Team": []}}))
        .unwrap();
    assert_eq!(teams["meta"]["examined_nodes"], 2);
}

#[test]
fn a_long_list_is_cut_and_counted() {
    let db = fixture(Options::default());
    db.write_tx(|tx| {
        for n in 0..1000 {
            let name = manjo_engine::Value::String(format!("worker {:03}", 999 - n));
            let key = manjo_engine::Value::String(format!("w{n}"));
            tx.add_node("Team", [("key", key), ("name", name)])?;
        }
        Ok(())
    })
    .unwrap();
    let body = db
        .find_nodes(&json!({"text": "worker", "limit": 3}))
        .unwrap();
    assert_eq!(
        (&body["total"], &body["has_more"]),
        (&json!(1000), &json!(true))
    );
    let nodes = body["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["node"]);
    assert_eq!(
        nodes.collect::<Vec<_>>(),
        ["12", "13", "14"],
        "equal ones by ID"
    );
    let last = db.find_nodes(&json!({"text": "worker 000"})).unwrap();
    assert_eq!(last["candidates"][0]["node"], "1011");
}

#[test]
fn a_search_has_a_deadline_and_no_partial_answer() {
    let options = Options {
        read_time: Duration::ZERO,
        ..Options::default()
    };
    let late = fixture(options).find_nodes(&json!({"text": "billing"}));
    assert_eq!(late.unwrap_err().code.name(), "deadline_exceeded");
}
