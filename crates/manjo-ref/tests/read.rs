//! The read evaluator, against the corpus and the rules of RFC-0002 §5.

use std::collections::BTreeMap;

use manjo_core::{Catalog, EdgeId, Value, value_from_json};
use manjo_mql::{Code, position};
use manjo_ref::{Continuation, Database, Limits, Page};
use serde_json::{Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/reference/schema.json");
const DATA: &str = include_str!("../../../spec/corpus/reference/data.jsonl");
const UUID: [u8; 16] = [7; 16];

fn fixture() -> Database {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    Database::load(catalog, UUID, DATA).unwrap()
}
fn params(object: &Json) -> BTreeMap<String, Option<Value>> {
    object
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let value = (!value.is_null()).then(|| value_from_json(value).unwrap());
            (name.clone(), value)
        })
        .collect()
}
fn run(db: &Database, source: &str, given: &Json) -> Page {
    db.read(source, &params(given), Limits::default())
        .unwrap_or_else(|d| panic!("{}", d.render(source)))
}
fn refused(db: &Database, source: &str, given: &Json, limits: Limits) -> Code {
    db.read(source, &params(given), limits)
        .expect_err(source)
        .code
}
/// A database of its own: the schema, then one JSON line for each item.
fn database(schema: &Json, items: &[Json]) -> Database {
    let catalog = Catalog::from_schema_document(&schema.to_string()).unwrap();
    let lines: Vec<String> = items.iter().map(Json::to_string).collect();
    Database::load(catalog, UUID, &lines.join("\n")).unwrap()
}

/// Every read in the corpus. Writes wait for M1.6.
#[test]
fn the_corpus_reads_pass() {
    let cases =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/corpus/reference/cases");
    let mut checked = 0;
    for entry in std::fs::read_dir(&cases).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_none_or(|extension| extension != "manjoql")
        {
            continue;
        }
        let document = std::fs::read_to_string(&path).unwrap();
        if document.trim_start().starts_with("write") {
            continue;
        }
        let case: Json =
            serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).unwrap())
                .unwrap();
        let mut db = fixture();
        let mut cursors = Vec::new();
        for run in case["runs"].as_array().unwrap() {
            if let Some(write) = run["apply"].as_str() {
                // The one write a read case makes, until writes are evaluated.
                assert_eq!(
                    write,
                    "write\n  edge e: KNOWS by _id = \"7\"\n  remove edge e\nend"
                );
                assert!(db.remove_edge(EdgeId::new(7).unwrap()));
                cursors.push(None);
                continue;
            }
            let source = run["mql"].as_str().unwrap_or(&document);
            let mut given = run["params"].clone();
            for value in given.as_object_mut().unwrap().values_mut() {
                if let Some(n) = value["$cursor_of_run"].as_u64() {
                    let earlier: &Option<String> = &cursors[usize::try_from(n).unwrap() - 1];
                    *value = json!(earlier.clone().expect("that run returned a cursor"));
                }
            }
            let mut limits = Limits::default();
            if let Some(examined) = run["limits"]["examined_edges"].as_u64() {
                limits.examined_edges = examined;
            }
            let expect = &run["expect"];
            match db.read(source, &params(&given), limits) {
                Ok(page) => {
                    assert_eq!(expect.get("error"), None, "{path:?} should fail");
                    assert_eq!(Json::from(page.rows_json()), expect["rows"], "{path:?}");
                    assert_eq!(Json::from(page.has_more), expect["has_more"], "{path:?}");
                    cursors.push(page.cursor);
                }
                Err(diagnostic) => {
                    let name = Some(diagnostic.code.name());
                    assert_eq!(
                        name,
                        expect["error"].as_str(),
                        "{path:?}: {}",
                        diagnostic.render(source)
                    );
                    if let Some(line) = expect["line"].as_u64() {
                        assert_eq!(
                            position(source, diagnostic.span.start).0 as u64,
                            line,
                            "{path:?}"
                        );
                    }
                    cursors.push(None);
                }
            }
            checked += 1;
        }
    }
    assert!(checked >= 29, "checked {checked}");
}

#[test]
fn a_page_describes_its_columns_and_how_to_go_on() {
    let db = fixture();
    let page = run(&db, "find p: User\nshow p._id, p.age\ntake 2", &json!({}));
    let columns: Vec<_> = page
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.kind, c.may_be_missing))
        .collect();
    assert_eq!(
        columns,
        [("p_id", "node_id", false), ("p_age", "int", true)]
    );
    assert_eq!(page.continuation, Continuation::Cursor);
    assert!(page.has_more && page.cursor.is_some());

    let last = run(&db, "find p: User\nshow p._id\ntake 3", &json!({}));
    assert_eq!(
        (last.has_more, last.cursor, last.continuation),
        (false, None, Continuation::None)
    );

    let distinct = run(
        &db,
        "find p: User\nshow distinct p._type\ntake 1",
        &json!({}),
    );
    assert!(!distinct.has_more, "three users, one type");
    let distinct = run(&db, "find p: User\nshow distinct p._id\ntake 1", &json!({}));
    assert_eq!(
        (distinct.has_more, distinct.cursor, distinct.continuation),
        (true, None, Continuation::UnsupportedDistinct)
    );
}

#[test]
fn a_cursor_fits_only_the_query_it_came_from() {
    let db = fixture();
    let first = "find p: User\nwhere p.age > $min\nshow p._id\ntake 1";
    let next = "find p: User\nwhere p.age > $min\nshow p._id\ntake 1 after $c";
    let cursor = run(&db, first, &json!({"min": 0})).cursor.unwrap();
    let page = run(&db, next, &json!({"min": 0, "c": cursor}));
    assert_eq!(page.rows_json(), [json!({"p_id": "2"})]);

    let code =
        |db: &Database, source: &str, given: Json| refused(db, source, &given, Limits::default());
    let other_parameters = code(&db, next, json!({"min": 1, "c": cursor}));
    assert_eq!(other_parameters, Code::InvalidCursor);
    let other_query = next.replace("take 1", "take 2");
    assert_eq!(
        code(&db, &other_query, json!({"min": 0, "c": cursor})),
        Code::InvalidCursor
    );
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let other_database = Database::load(catalog, [8; 16], DATA).unwrap();
    assert_eq!(
        code(&other_database, next, json!({"min": 0, "c": cursor})),
        Code::InvalidCursor
    );

    let mut tampered = cursor.clone().into_bytes();
    let middle = tampered.len() / 2;
    tampered[middle] = if tampered[middle] == b'0' { b'1' } else { b'0' };
    for bad in [
        String::from_utf8(tampered).unwrap(),
        "x".into(),
        "é".into(),
        String::new(),
        "ab".into(),
    ] {
        assert_eq!(
            code(&db, next, json!({"min": 0, "c": bad})),
            Code::InvalidCursor,
            "{bad:?}"
        );
    }
}

#[test]
fn a_budget_stops_the_request_without_rows() {
    let db = fixture();
    let follow = "find p: User\nfollow p through KNOWS to f: User\nshow f._id";
    let edges = |examined_edges| Limits {
        examined_edges,
        ..Limits::default()
    };
    // George has four KNOWS edges and Alice one.
    assert_eq!(
        db.read(follow, &BTreeMap::new(), edges(5))
            .unwrap()
            .examined_edges,
        5
    );
    assert_eq!(
        refused(&db, follow, &json!({}), edges(4)),
        Code::BudgetExceeded
    );

    let records = |records| Limits {
        records,
        ..Limits::default()
    };
    assert_eq!(
        refused(&db, "find p: User\nshow p._id", &json!({}), records(2)),
        Code::BudgetExceeded
    );
    assert_eq!(
        refused(&db, follow, &json!({}), records(4)),
        Code::BudgetExceeded
    );
    assert!(db.read(follow, &BTreeMap::new(), records(5)).is_ok());
}

#[test]
fn a_response_has_a_size_budget() {
    let db = fixture();
    let source = "find p: User\nshow p._id";
    // Three rows of `{"p_id":"1"}`, twelve bytes each.
    let bytes = |output_bytes| Limits {
        output_bytes,
        ..Limits::default()
    };
    assert!(db.read(source, &BTreeMap::new(), bytes(36)).is_ok());
    assert_eq!(
        refused(&db, source, &json!({}), bytes(35)),
        Code::BudgetExceeded
    );
}

#[test]
fn distinct_treats_equal_numbers_and_two_missing_values_as_one() {
    let db = database(
        &json!({"format": 1, "nodeTypes": {"T": {"undeclared": "allow"}}}),
        &[
            json!({"next_node_id": 6, "next_edge_id": 1}),
            json!({"node": "1", "type": "T", "properties": {"x": 1}}),
            json!({"node": "2", "type": "T", "properties": {"x": {"$float": "1.0"}}}),
            json!({"node": "3", "type": "T"}),
            json!({"node": "4", "type": "T"}),
            json!({"node": "5", "type": "T", "properties": {"x": "1"}}),
        ],
    );
    let page = run(&db, "find t: T\nshow distinct t.x", &json!({}));
    assert_eq!(
        page.rows_json(),
        [json!({"t_x": 1}), json!({"t_x": null}), json!({"t_x": "1"})]
    );
}

#[test]
fn follow_keeps_only_targets_of_the_named_type() {
    let db = database(
        &json!({"format": 1,
            "nodeTypes": {"A": {}, "B": {}},
            "relationshipTypes": {"R": {"endpoints": [{"from": "A", "to": "A"}, {"from": "A", "to": "B"}]}}}),
        &[
            json!({"next_node_id": 4, "next_edge_id": 3}),
            json!({"node": "1", "type": "A"}),
            json!({"node": "2", "type": "A"}),
            json!({"node": "3", "type": "B"}),
            json!({"edge": "1", "type": "R", "from": "1", "to": "3"}),
            json!({"edge": "2", "type": "R", "from": "1", "to": "2"}),
        ],
    );
    let page = run(
        &db,
        "find a: A\nfollow a through e: R to b: B\nshow e._id, e._from, e._to",
        &json!({}),
    );
    assert_eq!(
        page.rows_json(),
        [json!({"e_id": "1", "e_from": "1", "e_to": "3"})]
    );
    assert_eq!(page.examined_edges, 2, "the other edge was read");
}

#[test]
fn the_loader_refuses_data_the_schema_does_not_allow() {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let header = r#"{"next_node_id": 9, "next_edge_id": 9}"#;
    let user = r#"{"node": "1", "type": "User", "properties": {"name": "a"}}"#;
    let company = r#"{"node": "2", "type": "Company", "properties": {"name": "c"}}"#;
    let load = |lines: &[&str]| Database::load(catalog.clone(), UUID, &lines.join("\n"));
    load(&[header, user, company]).unwrap();
    for bad in [
        r#"{"node": "1", "type": "User", "properties": {"name": "b"}}"#,
        r#"{"node": "3", "type": "Nope"}"#,
        r#"{"node": "3", "type": "User"}"#,
        r#"{"node": "3", "type": "User", "properties": {"name": 1}}"#,
        r#"{"node": "3", "type": "User", "properties": {"name": "b", "x": 1}}"#,
        r#"{"node": "3", "type": "User", "properties": {"name": null}}"#,
        r#"{"node": "9", "type": "User", "properties": {"name": "b"}}"#,
        r#"{"node": "3", "type": "User", "properties": {"name": "b"}, "extra": 1}"#,
        r#"{"edge": "1", "type": "KNOWS", "from": "1", "to": "2"}"#,
        r#"{"edge": "1", "type": "KNOWS", "from": "1", "to": "7"}"#,
        "not json",
    ] {
        let error = load(&[header, user, company, bad]).expect_err(bad);
        assert_eq!(error.line, 4, "{bad}: {error}");
    }
    assert_eq!(
        load(&[user]).unwrap_err().line,
        1,
        "the counters come first"
    );

    let unique = json!({"format": 1, "nodeTypes": {"T": {"properties": {"k": {"kind": "int", "unique": true}}}}});
    let catalog = Catalog::from_schema_document(&unique.to_string()).unwrap();
    let twice = [
        r#"{"next_node_id": 3, "next_edge_id": 1}"#,
        r#"{"node": "1", "type": "T", "properties": {"k": 1}}"#,
        r#"{"node": "2", "type": "T", "properties": {"k": 1}}"#,
    ];
    assert_eq!(
        Database::load(catalog, UUID, &twice.join("\n"))
            .unwrap_err()
            .line,
        3
    );
}
