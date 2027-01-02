//! `sync` and `count` (RFC-0013), against the corpus.

use manjo_core::Catalog;
use manjo_ref::{Database, Limits};
use serde_json::{Value as Json, json};

fn fixture() -> Database {
    let schema = include_str!("../../../spec/corpus/sync/schema.json");
    let catalog = Catalog::from_schema_document(schema).unwrap();
    let data = include_str!("../../../spec/corpus/sync/data.jsonl");
    Database::load(catalog, [7; 16], data).unwrap()
}

const ID: &str = "0198c2f4-7b1a-7cc3-9d1e-000000000001";
const OTHER: &str = "0198c2f4-7b1a-7cc3-9d1e-000000000002";

#[test]
fn the_corpus_cases_hold() {
    let file = include_str!("../../../spec/corpus/sync/cases.json");
    let file: Json = serde_json::from_str(file).unwrap();
    let limits = Limits::default();
    for case in file["cases"].as_array().unwrap() {
        let (name, asked, expect) = (&case["name"], &case["request"], &case["expect"]);
        let mut db = fixture();
        let before = db.dump();
        let receipt = match db.sync(ID, asked, limits) {
            Ok(receipt) => receipt,
            Err(error) => {
                assert_eq!(expect["error"], error.name, "{name}: {error}");
                assert_eq!(db.dump(), before, "{name}");
                continue;
            }
        };
        assert_eq!(expect["counts"], receipt.counts_json(), "{name}");
        for after in expect["after"].as_array().unwrap() {
            let mql = after["mql"].as_str().unwrap();
            let page = db.read(mql, &[].into(), limits).unwrap().to_json();
            assert_eq!(page["rows"], after["rows"], "{name}");
            let rows = after["rows"].as_array().unwrap().len() as u64;
            assert_eq!(db.count(mql, &[].into(), limits), Ok(rows), "{name}");
        }
        assert_eq!(db.sync(ID, asked, limits).unwrap(), receipt, "{name}");
        let again = db.sync(OTHER, asked, limits).unwrap();
        assert_eq!(again.counts_json(), json!({}), "{name}");
    }
}
