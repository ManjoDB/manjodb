//! Migrations applied to data (RFC-0003 §4), against the corpus.

use std::collections::BTreeMap;

use manjo_core::{Catalog, CatalogCode, migration_checksum};
use manjo_ref::{Database, Limits};
use serde_json::{Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/reference/schema.json");
const DATA: &str = include_str!("../../../spec/corpus/reference/data.jsonl");
const CASES: &str = include_str!("../../../spec/corpus/reference/migrations.json");

fn fixture() -> Database {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    Database::load(catalog, [7; 16], DATA).unwrap()
}

/// A migration file with its checksum.
fn file(number: u64, epoch: u64, steps: &Json) -> String {
    let mut file = json!({
        "format": 1, "number": number, "name": "m", "expected_epoch": epoch, "steps": steps
    });
    file["checksum"] = json!(migration_checksum(&file));
    file.to_string()
}

/// Runs one query or write of a case and compares what it gives.
fn check(db: &mut Database, run: &Json, id: &mut u32, case: &str) {
    let source = run["mql"].as_str().unwrap();
    let none = BTreeMap::new();
    let outcome = if source.starts_with("write") {
        *id += 1;
        let id = format!("0198c2f4-7b1a-7cc3-9d1e-{id:012x}");
        db.write(&id, source, &none, Limits::default())
            .map(|receipt| receipt.row_json().into_iter().collect::<Vec<_>>())
    } else {
        db.read(source, &none, Limits::default())
            .map(|page| page.rows_json())
    };
    match outcome {
        Ok(rows) => assert_eq!(Json::from(rows), run["rows"], "{case}: {source}"),
        Err(d) => assert_eq!(
            Some(d.code.name()),
            run["error"].as_str(),
            "{case}: {}",
            d.render(source)
        ),
    }
}

/// Applies a migration and compares the outcome with `expect`.
fn apply(db: &mut Database, number: u64, epoch: u64, part: &Json, case: &str) -> bool {
    let before = db.dump();
    let outcome = db.migrate(&file(number, epoch, &part["steps"]), Limits::default());
    let expect = &part["expect"];
    match outcome {
        Ok(applied) => {
            assert!(applied, "{case}");
            assert_eq!(expect.get("error"), None, "{case} should fail");
            true
        }
        Err(error) => {
            assert_eq!(
                Some(error.code.name()),
                expect["error"].as_str(),
                "{case}: {error}"
            );
            assert_eq!(
                error.step.map(Json::from),
                expect.get("step").cloned(),
                "{case}: {error}"
            );
            if let Some(count) = expect.get("count") {
                assert_eq!(&Json::from(error.count), count, "{case}: {error}");
            }
            if let Some(ids) = expect.get("ids") {
                assert_eq!(&Json::from(error.ids.clone()), ids, "{case}: {error}");
            }
            assert_eq!(db.dump(), before, "{case}: nothing changes");
            false
        }
    }
}

#[test]
fn the_corpus_migrations_pass() {
    let corpus: Json = serde_json::from_str(CASES).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let mut db = fixture();
        let mut id = 0;
        if let Some(write) = case["before"].as_str() {
            check(&mut db, &json!({"mql": write, "rows": []}), &mut id, name);
        }
        if !apply(&mut db, 1, 1, case, name) {
            continue;
        }
        for run in case["after"].as_array().into_iter().flatten() {
            check(&mut db, run, &mut id, name);
        }
        if let Some(then) = case.get("then") {
            apply(&mut db, 2, 2, then, name);
        }
    }
}

#[test]
fn a_migration_runs_once_and_in_order() {
    let mut db = fixture();
    let add = json!([{"op": "create_node_type", "type": "Team"}]);
    let other = json!([{"op": "create_node_type", "type": "Group"}]);
    let code =
        |db: &mut Database, text: &str| db.migrate(text, Limits::default()).unwrap_err().code;

    assert_eq!(
        code(&mut db, &file(2, 1, &add)),
        CatalogCode::MigrationOutOfOrder
    );
    assert_eq!(code(&mut db, &file(1, 0, &add)), CatalogCode::EpochConflict);
    assert_eq!(db.epoch(), 1);
    assert!(db.migrate(&file(1, 1, &add), Limits::default()).unwrap());
    assert_eq!(db.epoch(), 2);
    // The same file again does nothing.
    let before = db.dump();
    assert!(!db.migrate(&file(1, 1, &add), Limits::default()).unwrap());
    assert_eq!((db.epoch(), db.dump()), (2, before));
    assert_eq!(
        code(&mut db, &file(1, 1, &other)),
        CatalogCode::ChecksumMismatch
    );
}

#[test]
fn a_migration_ends_every_cursor() {
    let mut db = fixture();
    let first = "find p: User\nshow p._id\ntake 1";
    let page = db.read(first, &BTreeMap::new(), Limits::default()).unwrap();
    db.migrate(
        &file(1, 1, &json!([{"op": "create_node_type", "type": "Team"}])),
        Limits::default(),
    )
    .unwrap();
    let cursor = manjo_core::Value::String(page.cursor.unwrap());
    let params = BTreeMap::from([("c".to_owned(), Some(cursor))]);
    let next = format!("{first} after $c");
    let refused = db.read(&next, &params, Limits::default()).unwrap_err();
    assert_eq!(refused.code.name(), "invalid_cursor");
}
