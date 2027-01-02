//! `find_nodes` (RFC-0009), against the corpus.

use std::time::Instant;

use manjo_core::Catalog;
use manjo_ref::{Database, Limits};
use serde_json::{Value as Json, json};

fn fixture() -> Database {
    let schema = include_str!("../../../spec/corpus/find/schema.json");
    let catalog = Catalog::from_schema_document(schema).unwrap();
    let data = include_str!("../../../spec/corpus/find/data.jsonl");
    Database::load(catalog, [7; 16], data).unwrap()
}

#[test]
fn the_corpus_cases_hold() {
    let db = fixture();
    let file = include_str!("../../../spec/corpus/find/cases.json");
    let file: Json = serde_json::from_str(file).unwrap();
    for case in file["cases"].as_array().unwrap() {
        let (name, expect) = (&case["name"], &case["expect"]);
        let body = match db.find_nodes(&case["request"], Limits::default()) {
            Ok(body) => body,
            Err(error) => {
                assert_eq!(expect["error"], error.name, "{name}: {error}");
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
fn a_search_has_a_deadline() {
    let late = Limits {
        deadline: Some(Instant::now()),
        ..Limits::default()
    };
    let refused = fixture().find_nodes(&json!({"text": "billing"}), late);
    assert_eq!(refused.unwrap_err().name, "deadline_exceeded");
}
