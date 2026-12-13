//! The write evaluator, against the corpus and the rules of RFC-0002 §6 and RFC-0004.

use std::collections::BTreeMap;

use manjo_core::{Catalog, Value, value_from_json};
use manjo_mql::{Code, Diagnostic, position};
use manjo_ref::{Database, Limits, Receipt};
use serde_json::{Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/reference/schema.json");
const DATA: &str = include_str!("../../../spec/corpus/reference/data.jsonl");

fn fixture() -> Database {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    Database::load(catalog, [7; 16], DATA).unwrap()
}
fn database(schema: &Json, items: &[Json]) -> Database {
    let catalog = Catalog::from_schema_document(&schema.to_string()).unwrap();
    let lines: Vec<String> = items.iter().map(Json::to_string).collect();
    Database::load(catalog, [7; 16], &lines.join("\n")).unwrap()
}
fn params(object: &Json) -> BTreeMap<String, Option<Value>> {
    let entries = object.as_object().into_iter().flatten();
    entries
        .map(|(name, value)| {
            let value = (!value.is_null()).then(|| value_from_json(value).unwrap());
            (name.clone(), value)
        })
        .collect()
}
/// A request ID for each number.
fn request(n: u32) -> String {
    format!("0198c2f4-7b1a-7cc3-9d1e-{n:012x}")
}
fn write(db: &mut Database, n: u32, source: &str, given: &Json) -> Result<Receipt, Diagnostic> {
    db.write(&request(n), source, &params(given), Limits::default())
}
fn run(db: &mut Database, n: u32, source: &str, given: &Json) -> Receipt {
    write(db, n, source, given).unwrap_or_else(|d| panic!("{}", d.render(source)))
}
/// The write fails, with this code on this line, and changes nothing.
fn fails(db: &mut Database, source: &str, given: &Json, code: Code, line: usize) {
    let before = db.dump();
    let diagnostic = write(db, 999, source, given).expect_err(source);
    assert_eq!(diagnostic.code, code, "{}", diagnostic.render(source));
    assert_eq!(position(source, diagnostic.span.start).0, line, "{source}");
    assert_eq!(db.dump(), before, "a failed write changes nothing");
}

#[test]
fn the_corpus_writes_pass() {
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
        if !document.trim_start().starts_with("write") {
            continue;
        }
        let expected = std::fs::read_to_string(path.with_extension("json")).unwrap();
        let case: Json = serde_json::from_str(&expected).unwrap();
        let mut db = fixture();
        let mut labels: Vec<String> = Vec::new();
        for (index, run) in case["runs"].as_array().unwrap().iter().enumerate() {
            let source = run["mql"].as_str().unwrap_or(&document);
            let expect = &run["expect"];
            let before = db.dump();
            if !source.trim_start().starts_with("write") {
                let page = db
                    .read(source, &params(&run["params"]), Limits::default())
                    .unwrap();
                assert_eq!(Json::from(page.rows_json()), expect["rows"], "{path:?}");
                checked += 1;
                continue;
            }
            // Runs with the same `request` label are sent with the same ID.
            let label = run["request"]
                .as_str()
                .map_or(index.to_string(), str::to_owned);
            let n = labels.iter().position(|l| *l == label).unwrap_or_else(|| {
                labels.push(label);
                labels.len() - 1
            });
            match db.write(
                &request(n as u32),
                source,
                &params(&run["params"]),
                Limits::default(),
            ) {
                Ok(receipt) => {
                    assert_eq!(expect.get("error"), None, "{path:?} should fail");
                    if let Some(rows) = expect.get("rows") {
                        let got: Vec<Json> = receipt.row_json().into_iter().collect();
                        assert_eq!(&Json::from(got), rows, "{path:?}");
                    }
                    if let Some(counts) = expect.get("counts") {
                        assert_eq!(&receipt.counts_json(), counts, "{path:?}");
                    }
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
                }
            }
            if expect["unchanged"] == true {
                assert_eq!(db.dump(), before, "{path:?}");
            }
            checked += 1;
        }
    }
    assert!(checked >= 11, "checked {checked}");
}

#[test]
fn a_receipt_has_the_wire_shape() {
    let mut db = fixture();
    let source = "write\n  add d: User\n  set d.name = \"D\"\n  show d._id, d.age\nend";
    let receipt = run(&mut db, 1, source, &json!({}));
    assert_eq!(
        receipt.to_json(),
        json!({
            "request_id": request(1),
            "commit_outcome": "committed",
            "dry_run": false,
            "ids_provisional": false,
            "commit_seq": 1,
            "catalog_epoch": 1,
            "counts": {"nodes": {"User": {"created": 1, "updated": 0, "removed": 0}}},
            "created": [{"alias": "d", "kind": "node", "id": "5"}],
            "row": {"d_id": "5", "d_age": null}
        })
    );
}

#[test]
fn a_write_that_changes_nothing_does_not_advance_the_commit_number() {
    let mut db = fixture();
    let idle = "write\n  node u: User by _id = \"1\"\n  clear u.age\n  set u.age = 30\nend";
    let receipt = run(&mut db, 1, idle, &json!({}));
    assert_eq!(
        (receipt.commit_seq, receipt.counts_json()),
        (Some(0), json!({}))
    );
    let change = "write\n  node u: User by _id = \"1\"\n  set u.age = 31\nend";
    assert_eq!(run(&mut db, 2, change, &json!({})).commit_seq, Some(1));
    let gone = "write\n  add u: User\n  remove node u\nend";
    let receipt = run(&mut db, 3, gone, &json!({}));
    assert_eq!(
        (receipt.commit_seq, receipt.counts_json()),
        (Some(1), json!({}))
    );
    assert_eq!(receipt.to_json()["created"], json!([]));
}

#[test]
fn a_retry_is_answered_from_the_receipt() {
    let mut db = fixture();
    let source = "write\n  add d: User\n  set d.name = $name\nend";
    let first = run(&mut db, 1, source, &json!({"name": "D"}));
    let after = db.dump();
    // Layout and comments are not part of the request.
    let spaced = "write # again\n\n  add d: User\n  set d.name=$name\nend\n";
    assert_eq!(run(&mut db, 1, spaced, &json!({"name": "D"})), first);
    assert_eq!(db.dump(), after);
    let code = |db: &mut Database, source: &str, given: Json| {
        write(db, 1, source, &given).unwrap_err().code
    };
    assert_eq!(
        code(&mut db, source, json!({"name": "E"})),
        Code::IdempotencyConflict
    );
    let other = source.replace("add d", "add e").replace("d.name", "e.name");
    assert_eq!(
        code(&mut db, &other, json!({"name": "D"})),
        Code::IdempotencyConflict
    );
    // Another ID runs it again.
    assert_eq!(
        run(&mut db, 2, source, &json!({"name": "D"})).created[0].id,
        6
    );
}

#[test]
fn a_failed_write_leaves_no_receipt() {
    let mut db = fixture();
    let source = "write\n  node u: User by _id = $id\n  require u.age = 30\nend";
    assert_eq!(
        write(&mut db, 1, source, &json!({"id": "2"}))
            .unwrap_err()
            .code,
        Code::RequirementFailed
    );
    run(&mut db, 1, source, &json!({"id": "1"}));
}

#[test]
fn a_request_id_is_a_uuid_of_version_7() {
    let mut db = fixture();
    let source = "write\n  add d: User\n  set d.name = \"D\"\nend";
    for bad in [
        "",
        "1",
        "0198c2f4-7b1a-4cc3-9d1e-000000000001",
        "0198c2f4-7b1a-7cc3-1d1e-000000000001",
        "0198c2f47b1a7cc39d1e000000000001x",
    ] {
        let refused = db.write(bad, source, &BTreeMap::new(), Limits::default());
        assert_eq!(refused.unwrap_err().code, Code::InvalidRequestId, "{bad:?}");
    }
    // Upper case names the same request.
    let first = run(&mut db, 0xabc, source, &json!({}));
    let upper = request(0xabc).to_uppercase();
    assert_eq!(
        db.write(&upper, source, &BTreeMap::new(), Limits::default())
            .unwrap(),
        first
    );
}

#[test]
fn a_dry_run_reports_and_changes_nothing() {
    let mut db = fixture();
    let before = db.dump();
    let source = "write\n  add d: User\n  set d.name = \"D\"\n  show d._id\nend";
    let receipt = db
        .dry_run(source, &BTreeMap::new(), Limits::default())
        .unwrap();
    let wire = receipt.to_json();
    assert_eq!(wire["dry_run"], json!(true));
    assert_eq!(wire["commit_outcome"], json!("not_committed"));
    assert_eq!(wire["ids_provisional"], json!(true));
    assert_eq!(wire["row"], json!({"d_id": "5"}));
    assert!(wire.get("commit_seq").is_none() && wire.get("request_id").is_none());
    assert_eq!(db.dump(), before);
    assert_eq!(
        run(&mut db, 1, source, &json!({})).created[0].id,
        5,
        "no ID was used up"
    );
}

#[test]
fn steps_find_what_they_name_or_fail() {
    let mut db = fixture();
    let cases = [
        ("write\n  node u: User by _id = \"99\"\nend", Code::NotFound),
        ("write\n  node u: User by _id = \"4\"\nend", Code::WrongType),
        (
            "write\n  edge e: KNOWS by _id = \"99\"\nend",
            Code::NotFound,
        ),
        (
            "write\n  edge e: KNOWS by _id = \"12\"\nend",
            Code::WrongType,
        ),
    ];
    for (source, code) in cases {
        fails(&mut db, source, &json!({}), code, 2);
    }
}

#[test]
fn a_unique_property_finds_one_node_or_none() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {"properties": {
        "k": {"kind": "string", "unique": true}, "n": {"kind": "int", "optional": true}}}}});
    let mut db = database(
        &schema,
        &[
            json!({"next_node_id": 2, "next_edge_id": 1}),
            json!({"node": "1", "type": "T", "properties": {"k": "a"}}),
        ],
    );
    let find = "write\n  node t: T by k = $k\n  show t._id\nend";
    assert_eq!(
        run(&mut db, 1, find, &json!({"k": "a"})).row_json(),
        Some(json!({"t_id": "1"}))
    );
    fails(&mut db, find, &json!({"k": "b"}), Code::NotFound, 2);
    // Uniqueness is checked at the end, so two nodes can hold a value for a while.
    let two = "write\n  add t: T\n  set t.k = \"a\"\n  node u: T by k = \"a\"\nend";
    fails(&mut db, two, &json!({}), Code::AmbiguousMatch, 4);
    let swap =
        "write\n  add t: T\n  set t.k = \"a\"\n  node u: T by _id = \"1\"\n  set u.k = \"b\"\nend";
    run(&mut db, 2, swap, &json!({}));
}

#[test]
fn deferred_checks_report_the_earliest_step_first() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {"properties": {
        "a": {"kind": "int", "unique": true}, "b": {"kind": "int"}}}}});
    let mut db = database(
        &schema,
        &[
            json!({"next_node_id": 2, "next_edge_id": 1}),
            json!({"node": "1", "type": "T", "properties": {"a": 1, "b": 1}}),
        ],
    );
    let both = "write\n  add x: T\n  add y: T\n  set y.b = 2\n  set x.a = 1\nend";
    // `x` was touched first, so its missing `b` wins over `y`'s missing `a`.
    fails(&mut db, both, &json!({}), Code::RequiredMissing, 5);
    let unique = "write\n  add x: T\n  set x.a = 1\n  set x.b = 1\nend";
    fails(&mut db, unique, &json!({}), Code::UniqueViolation, 4);
}

#[test]
fn set_assigns_from_left_to_right_and_keeps_to_limits() {
    let mut db = fixture();
    let source = "write\n  node u: User by _id = \"1\"\n  set u.age = 1, u.name = $n\n  require u.age = 1 and u.name = $n\n  show u.name, u.age\nend";
    let receipt = run(&mut db, 1, source, &json!({"n": "x"}));
    assert_eq!(receipt.row_json(), Some(json!({"u_name": "x", "u_age": 1})));
    let long = "x".repeat(64 * 1024 + 1);
    fails(&mut db, source, &json!({"n": long}), Code::ValueTooLong, 3);
    let indexed = json!({"format": 1, "nodeTypes": {"T": {"properties": {
        "k": {"kind": "string", "optional": true, "index": true}}}}});
    let mut db = database(&indexed, &[json!({"next_node_id": 1, "next_edge_id": 1})]);
    let add = "write\n  add t: T\n  set t.k = $k\nend";
    fails(
        &mut db,
        add,
        &json!({"k": "x".repeat(500)}),
        Code::ValueTooLong,
        3,
    );
}

#[test]
fn removed_objects_cannot_be_used() {
    let mut db = fixture();
    let through_cascade = "write\n  node u: User by _id = \"1\"\n  edge e: WORKS_AT by _id = \"12\"\n  remove node u with edges\n  set e.role = \"x\"\nend";
    fails(&mut db, through_cascade, &json!({}), Code::RemovedObject, 5);
    let shown = "write\n  node u: User by _id = \"1\"\n  edge e: WORKS_AT by _id = \"12\"\n  remove node u with edges\n  show e._id\nend";
    fails(&mut db, shown, &json!({}), Code::RemovedObject, 5);
    let same_twice = "write\n  node u: User by _id = \"3\"\n  node v: User by _id = \"3\"\n  remove node u with edges\n  remove node v\nend";
    fails(&mut db, same_twice, &json!({}), Code::RemovedObject, 5);
    let connect = "write\n  node u: User by _id = \"3\"\n  node v: User by _id = \"3\"\n  remove node u with edges\n  connect v through k: KNOWS to v\nend";
    fails(&mut db, connect, &json!({}), Code::RemovedObject, 5);
}

#[test]
fn a_restricted_remove_looks_at_the_edges_of_that_moment() {
    let mut db = fixture();
    let source = "write\n  node u: User by _id = \"3\"\n  edge e: KNOWS by _id = \"11\"\n  remove edge e\n  remove node u\nend";
    let receipt = run(&mut db, 1, source, &json!({}));
    assert_eq!(receipt.counts_json()["edges"]["KNOWS"]["removed"], 1);
}

#[test]
fn a_write_has_a_change_budget() {
    let mut db = fixture();
    let source = "write\n  node u: User by _id = \"1\"\n  remove node u with edges\nend";
    let limits = |changes| Limits {
        changes,
        ..Limits::default()
    };
    let over = db.write(&request(1), source, &BTreeMap::new(), limits(6));
    assert_eq!(over.unwrap_err().code, Code::BudgetExceeded);
    db.write(&request(1), source, &BTreeMap::new(), limits(7))
        .unwrap();
}

#[test]
fn a_read_is_not_a_write() {
    let mut db = fixture();
    let refused = write(&mut db, 1, "find u: User\nshow u._id", &json!({}));
    assert_eq!(refused.unwrap_err().code, Code::UnsupportedCapability);
}

#[test]
fn a_dump_loads_back() {
    let db = fixture();
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    let again = Database::load(catalog, [7; 16], &db.dump()).unwrap();
    assert_eq!(again.dump(), db.dump());
    assert_eq!(db.dump().lines().count(), DATA.lines().count());
}
