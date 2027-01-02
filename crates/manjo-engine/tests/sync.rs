//! `sync` and `count` (RFC-0013). The comparison with `manjo-ref` is in `manjo-faults`.

mod common;

use std::time::Duration;

use common::{database, parameters, request};
use manjo_engine::{Bounds, Database, Lookup, Options, Outcome, Parameters, Stop};
use serde_json::{Value as Json, json};

const CASES: &str = include_str!("../../../spec/corpus/sync/cases.json");
const SCHEMA: &str = include_str!("../../../spec/corpus/sync/schema.json");

fn fixture(options: Options) -> Database {
    let data = include_str!("../../../spec/corpus/sync/data.jsonl");
    database(SCHEMA, data, options)
}

fn rows(db: &Database, mql: &str) -> Json {
    db.query(mql, &Parameters::new()).unwrap().to_json()["rows"].clone()
}

fn commits(db: &Database) -> u64 {
    db.snapshot().unwrap().commit_seq().unwrap()
}

#[test]
fn the_corpus_cases_hold() {
    let file: Json = serde_json::from_str(CASES).unwrap();
    for (n, case) in file["cases"].as_array().unwrap().iter().enumerate() {
        let (name, asked, expect) = (&case["name"], &case["request"], &case["expect"]);
        let db = fixture(Options::default());
        let before = commits(&db);
        let dry = db.dry_run_sync(asked);
        assert_eq!(commits(&db), before, "{name}");
        let receipt = match db.sync(&request(n as u64), asked) {
            Ok(receipt) => receipt,
            Err(error) => {
                assert_eq!(expect["error"], error.code.name(), "{name}: {error}");
                assert_eq!(error.outcome, Outcome::NotCommitted, "{name}");
                assert_eq!(dry.unwrap_err(), error, "{name}");
                assert_eq!(commits(&db), before, "{name}");
                continue;
            }
        };
        assert_eq!(expect["counts"], receipt.counts_json(), "{name}");
        assert_eq!(dry.unwrap().counts_json(), receipt.counts_json(), "{name}");
        for after in expect["after"].as_array().unwrap() {
            assert_eq!(
                rows(&db, after["mql"].as_str().unwrap()),
                after["rows"],
                "{name}"
            );
        }
        assert_eq!(db.check().unwrap(), Vec::<String>::new(), "{name}");
        // Another request with the same lists finds nothing to do.
        let now = commits(&db);
        let again = db.sync(&request(1000 + n as u64), asked).unwrap();
        assert_eq!(again.counts_json(), json!({}), "{name}");
        assert_eq!(commits(&db), now, "{name}");
    }
}

fn one(key: &str) -> Json {
    json!({"nodes": {"Service": {"key": "key", "rows": [{"key": key}]}}})
}

#[test]
fn it_happens_once_for_a_request() {
    let db = fixture(Options::default());
    let first = db.sync(&request(1), &one("d")).unwrap();
    assert_eq!(db.sync(&request(1), &one("d")).unwrap(), first);
    let other = db.sync(&request(1), &one("e")).unwrap_err();
    assert_eq!(other.code.name(), "idempotency_conflict");
    let other = db.write_once(&request(1), "write\n  add t: Team\nend", &Parameters::new());
    assert_eq!(other.unwrap_err().code.name(), "idempotency_conflict");
    let found = db.lookup(&request(1), Duration::ZERO);
    assert_eq!(found, Lookup::Committed(Box::new(first)));
}

#[test]
fn a_message_names_the_row_and_no_value() {
    let db = fixture(Options::default());
    let lists = |rows: Json| json!({"nodes": {"Service": {"key": "key", "rows": rows}}});
    let long = "k".repeat(481);
    for (rows, wanted) in [
        (
            json!([{"key": "ok"}, {"key": "secret", "tier": "secret"}]),
            "parameter_kind",
        ),
        (
            json!([{"key": "ok"}, {"key": "secret", "slug": "x"}]),
            "unique_violation",
        ),
        (
            json!([{"key": "secret"}, {"key": "secret"}]),
            "invalid_request",
        ),
        (json!([{"key": "ok"}, {"key": long}]), "value_too_long"),
    ] {
        let error = db.sync(&request(1), &lists(rows)).unwrap_err();
        assert_eq!(error.code.name(), wanted);
        assert!(error.message.contains("`nodes.Service.rows[1]`"), "{error}");
        assert!(!error.message.contains("secret"), "{error}");
    }
}

#[test]
fn it_keeps_to_its_limits() {
    let rows = |count: usize| -> Json {
        let rows = (0..count).map(|n| json!({"key": format!("k{n}")}));
        json!({"nodes": {"Service": {"key": "key", "rows": rows.collect::<Vec<_>>()}}})
    };
    let options = Options {
        changed_objects: 50,
        ..Options::default()
    };
    let db = fixture(options);
    let error = db.sync(&request(1), &rows(51)).unwrap_err();
    assert_eq!(error.code.name(), "budget_exceeded");
    db.sync(&request(1), &rows(50)).unwrap();
    // What is there already does not count.
    db.sync(&request(2), &rows(100)).unwrap();
    assert_eq!(
        db.count("find s: Service\nshow s._id", &Parameters::new())
            .unwrap()["count"],
        103
    );

    let stop = Stop::default();
    stop.stop();
    let bounds = Bounds {
        stop: Some(stop),
        ..Bounds::default()
    };
    let error = db.within(bounds).sync(&request(3), &rows(10)).unwrap_err();
    assert_eq!(
        (error.code.name(), error.outcome),
        ("cancelled", Outcome::NotCommitted)
    );
}

#[test]
fn a_count_is_the_number_of_all_rows() {
    let options = Options {
        examined_edges: 1,
        ..Options::default()
    };
    let db = fixture(options);
    let count = |mql: &str| {
        db.count(mql, &Parameters::new())
            .map(|body| body["count"].clone())
    };
    let edges = "find a: Service\nfollow a through DEPENDS_ON to b: Service\n";
    assert_eq!(count("find s: Service\nshow s._id\ntake 1"), Ok(json!(3)));
    // A page may look at one edge here, and a count at more.
    assert_eq!(count(&format!("{edges}show a._id")), Ok(json!(3)));
    assert_eq!(
        count(&format!("{edges}show distinct a.key, b.key")),
        Ok(json!(2))
    );
    assert_eq!(
        count(&format!("{edges}where b.key = \"gone\"\nshow a._id")),
        Ok(json!(0))
    );
    let mql = "find s: Service\nwhere s.tier = $tier\nshow s._id";
    let body = db.count(mql, &parameters(&json!({"tier": 2}))).unwrap();
    assert_eq!(body["count"], 1);
    assert_eq!(body["meta"]["examined_edges"], 0);

    let refused = |mql: &str, given: Json| {
        let error = db.count(mql, &parameters(&given)).unwrap_err();
        assert_eq!(error.outcome, Outcome::NotApplicable);
        assert_eq!(error.cursor, None);
        error.code.name()
    };
    let after = "find s: Service\nshow s._id\ntake 1 after $c";
    assert_eq!(refused(after, json!({"c": "x"})), "unsupported_capability");
    assert_eq!(
        refused("write\n  add t: Team\nend", json!({})),
        "unsupported_capability"
    );
    assert_eq!(
        refused("find s: Gone\nshow s._id", json!({})),
        "unknown_type"
    );
}

#[test]
fn a_count_is_never_a_part() {
    let db = fixture(Options {
        counted_edges: 2,
        output_bytes: 5,
        ..Options::default()
    });
    let mql = "find a: Service\nfollow a through DEPENDS_ON to b: Service\nshow a._id";
    let error = db.count(mql, &Parameters::new()).unwrap_err();
    assert_eq!((error.code.name(), error.cursor), ("budget_exceeded", None));
    let mql = "find s: Service\nshow distinct s._id";
    let error = db.count(mql, &Parameters::new()).unwrap_err();
    assert_eq!(error.code.name(), "budget_exceeded");
}
