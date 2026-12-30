//! Plans, measurements, and dry runs.
//!
//! `plans.txt` holds the plan of every document in the corpus. After a change that is
//! meant to change them, write it again and look at the difference:
//!
//! ```sh
//! MANJO_WRITE_PLANS=1 cargo test -p manjo-engine --test explain
//! ```

mod common;

use common::*;
use manjo_engine::{Counted, Database, Options, Parameters, Profiled, Value};
use manjo_graph::store::{Read as _, Store as _};
use serde_json::{Value as Json, json};

const INDEXED: &str = r#"{"format": 1,
  "nodeTypes": {"T": {"properties": {
    "id": {"kind": "string", "unique": true},
    "n": {"kind": "int", "optional": true, "index": true},
    "f": {"kind": "float", "optional": true, "index": true},
    "note": {"kind": "string", "optional": true}}}},
  "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;

/// 100 nodes: `id` is `t-1` to `t-100`, `n` goes from 0 to 9, and `f` is `n` / 2.
fn indexed() -> Database {
    let db = Database::open_in_memory().unwrap();
    db.push(INDEXED, false).unwrap();
    db.write_tx(|tx| {
        for i in 1..=100 {
            let n = i % 10;
            let half = manjo_engine::Float::new(n as f64 / 2.0).unwrap();
            let id = Value::String(format!("t-{i}"));
            let node = [("id", id), ("n", Value::Int(n)), ("f", Value::Float(half))];
            tx.add_node("T", node)?;
        }
        Ok(())
    })
    .unwrap();
    db
}
fn entries(db: &Database) -> Vec<(Vec<u8>, Vec<u8>)> {
    let read = db.store().read().unwrap();
    let all = read.range(&[], None).unwrap();
    let pair = |entry: Result<_, _>| {
        let (key, value) = entry.unwrap();
        let bytes = |bytes: &dyn AsRef<[u8]>| bytes.as_ref().to_vec();
        (bytes(&key), bytes(&value))
    };
    all.map(pair).collect()
}

#[test]
fn the_plans_of_the_corpus_are_as_stored() {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../spec/corpus/reference/cases"
    );
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/plans.txt");
    let (db, _) = fixture(Options::default());
    let paths = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let mut paths: Vec<_> = paths.collect();
    paths.retain(|path| path.extension().is_some_and(|ending| ending == "manjoql"));
    paths.sort();
    let mut plans = String::new();
    for path in paths {
        let document = std::fs::read_to_string(&path).unwrap();
        let name = path.file_stem().unwrap().display().to_string();
        let plan = match db.explain(&document) {
            Ok(explained) => explained.to_string(),
            Err(error) => format!("{} {}\n", error.code.code(), error.code.name()),
        };
        plans += &format!("{name}: {plan}\n");
    }
    if std::env::var_os("MANJO_WRITE_PLANS").is_some() {
        std::fs::write(file, &plans).unwrap();
    }
    let stored = std::fs::read_to_string(file).unwrap().replace('\r', "");
    for (found, wanted) in plans.split("\n\n").zip(stored.split("\n\n")) {
        assert_eq!(found, wanted, "see the top of this file");
    }
    assert_eq!(plans, stored);
}

/// The plan names a path, and the measurement shows that it was taken: all of them
/// give the same rows.
#[test]
fn each_access_path_is_the_one_that_is_used() {
    let db = indexed();
    let cases = [
        // The condition, the path, how many nodes it gives, and how many rows remain.
        ("t._id = \"7\"", "IdSeek", 1, 1),
        ("t._id = \"999\"", "IdSeek", 0, 0),
        ("t.id = \"t-7\"", "UniqueSeek", 1, 1),
        ("t.id = \"none\"", "UniqueSeek", 0, 0),
        ("t.n = 7", "IndexSeek", 10, 10),
        ("t.f = 1.5", "IndexSeek", 10, 10),
        // An ID beats a value, and one node beats many, wherever they stand.
        ("t.n = 7 and t.id = \"t-7\"", "UniqueSeek", 1, 1),
        (
            "t.n = 7 and t.id = \"t-7\" and t._id = \"7\"",
            "IdSeek",
            1,
            1,
        ),
        ("t.n = 7 and t.f = 3.5", "IndexSeek", 10, 10),
        ("t.n = 7 and t.f = 1.0", "IndexSeek", 10, 0),
        // Nothing else can use an index.
        ("t.n > 7", "TypeScan", 100, 20),
        ("t.n != 7", "TypeScan", 100, 90),
        ("t.n = 7 or t.id = \"t-1\"", "TypeScan", 100, 11),
        ("not t.n = 7", "TypeScan", 100, 90),
        ("t.note is missing", "TypeScan", 100, 100),
        ("t.id = t.note", "TypeScan", 100, 0),
    ];
    for (condition, path, given, rows) in cases {
        let mql = format!("find t: T\nwhere {condition}\nshow t._id\ntake 1000");
        let profile = db.profile(&mql, &Parameters::new()).unwrap();
        let access = &profile.explanation.operators[0];
        assert_eq!(access.name, path, "{condition}");
        assert_eq!(access.counted.unwrap().rows_out, Some(given), "{condition}");
        assert_eq!(db.explain(&mql).unwrap().operators[0].name, path);
        let Profiled::Page(page) = profile.result else {
            panic!("it is a read")
        };
        assert_eq!(page.rows.len(), rows, "{condition}");
        // Without the index the same rows come in the same order.
        let scanned = format!("find t: T\nwhere not (not ({condition}))\nshow t._id\ntake 1000");
        assert_eq!(db.explain(&scanned).unwrap().operators[0].name, "TypeScan");
        let scanned = db.query(&scanned, &Parameters::new()).unwrap();
        assert_eq!(scanned.rows, page.rows, "{condition}");
    }
}

#[test]
fn a_parameter_seeks_like_a_literal() {
    let db = indexed();
    let mql = "find t: T\nwhere t.id = $id\nshow t.n";
    let explained = db.explain(mql).unwrap();
    assert_eq!(explained.operators[0].name, "UniqueSeek");
    assert_eq!(explained.operators[0].detail, "t: T by id = $id");
    let given = parameters(&json!({"id": "t-42"}));
    assert_eq!(
        db.query(mql, &given).unwrap().rows_json(),
        [json!({"t_n": 2})]
    );
    // One that is too long for any index finds nothing, and is no error.
    let given = parameters(&json!({"id": "x".repeat(5000)}));
    assert_eq!(db.query(mql, &given).unwrap().rows.len(), 0);
}

#[test]
fn a_condition_is_tested_as_early_as_it_can_be() {
    let db = indexed();
    let mql = "find a: T\nfollow a through e: R to b: T\nwhere a.n > 3 and b.n > a.n and (a.f > 1.0 or a.note is present)\nshow b._id";
    let explained = db.explain(mql).unwrap();
    let plan: Vec<_> = explained
        .operators
        .iter()
        .map(|o| (o.name, o.detail.as_str()))
        .collect();
    let wanted = [
        ("TypeScan", "a: T"),
        ("Filter", "a.n > 3 and (a.f > 1.0 or a.note is present)"),
        ("Expand", "a -> e: R -> b: T"),
        ("Filter", "b.n > a.n"),
        ("Project", "b._id as b_id"),
        ("Limit", "100"),
    ];
    assert_eq!(plan, wanted);
    assert_eq!(
        explained.operators[1].line, 3,
        "it comes from the third line"
    );
}

#[test]
fn a_profile_counts_what_each_part_did() {
    let (db, _) = fixture(Options::default());
    let mql =
        "find p: User\nwhere p.age > 0\nfollow p through k: KNOWS to f: User\nshow distinct f.name";
    let profile = db.profile(mql, &Parameters::new()).unwrap();
    let Profiled::Page(page) = &profile.result else {
        panic!("it is a read")
    };
    assert_eq!(*page, db.query(mql, &Parameters::new()).unwrap());
    let counted: Vec<Counted> = profile
        .explanation
        .operators
        .iter()
        .map(|operator| operator.counted.unwrap())
        .collect();
    let flow: Vec<_> = counted.iter().map(|c| (c.rows_in, c.rows_out)).collect();
    // Bob has no age. George knows four times, and Alice once.
    let some = |rows_in, rows_out| (Some(rows_in), Some(rows_out));
    let wanted = [
        (None, Some(3)),
        some(3, 2),
        some(2, 5),
        some(5, 5),
        some(5, 3),
        some(3, 3),
    ];
    assert_eq!(flow, wanted);
    assert_eq!(counted[2].examined_edges, Some(page.examined_edges));
    // What was not measured is absent, and not zero.
    assert!(
        counted
            .iter()
            .enumerate()
            .all(|(n, c)| c.examined_edges.is_some() == (n == 2))
    );
    let body = profile.explanation.to_json();
    assert_eq!(body["operators"][0]["counted"].get("rows_in"), None);
    assert_eq!(body["operators"][0]["counted"]["rows_out"], json!(3));
    assert!(profile.explanation.to_string().contains("in 5, out 3"));
    // No plan has counts before it has run.
    let explained = db.explain(mql).unwrap();
    assert!(
        explained
            .operators
            .iter()
            .all(|operator| operator.counted.is_none())
    );
}

#[test]
fn a_dry_run_leaves_every_byte_as_it_was() {
    let (db, reference) = fixture(Options::default());
    let before = entries(&db);
    let documents = [
        (
            "write\n  add d: User\n  set d.name = \"D\"\n  show d._id, d.name\nend",
            None,
        ),
        (
            "write\n  node u: User by _id = \"1\"\n  remove node u with edges\nend",
            None,
        ),
        (
            "write\n  node u: User by _id = \"1\"\n  set u.age = 77\n  show u.age\nend",
            None,
        ),
        ("write\n  node u: User by _id = \"1\"\nend", None),
        ("write\n  add d: User\nend", Some("required_missing")),
        (
            "write\n  node u: User by _id = \"1\"\n  remove node u\nend",
            Some("has_incident_edges"),
        ),
    ];
    let none = Parameters::new();
    for (mql, error) in documents {
        let theirs = reference.dry_run(mql, &none, manjo_ref::Limits::default());
        let ours = db.dry_run(mql, &none);
        assert_eq!(entries(&db), before, "{mql}");
        match error {
            None => {
                let ours = ours.unwrap();
                assert!(ours.is_dry_run());
                assert_eq!(ours.to_json(), theirs.unwrap().to_json(), "{mql}");
            }
            Some(error) => {
                assert_eq!(theirs.unwrap_err().code.name(), error);
                assert_eq!(ours.unwrap_err().code.name(), error);
            }
        }
        // To profile a write is a dry run too.
        if let Ok(profile) = db.profile(mql, &none) {
            assert!(matches!(profile.result, Profiled::Receipt(receipt) if receipt.is_dry_run()));
        }
        assert_eq!(entries(&db), before, "{mql}");
    }
    // The IDs it named were not used up.
    let dry = db.dry_run(documents[0].0, &none).unwrap();
    let real = db.write(documents[0].0, &none).unwrap();
    assert_eq!((dry.created, dry.row), (real.created, real.row));
}

#[test]
fn a_profiled_write_commits_only_when_asked() {
    let (db, _) = fixture(Options::default());
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let mql = "write\n  add d: User\n  set d.name = \"D\"\n  show d.name\nend";
    let profile = db.profile_and_commit(mql, &Parameters::new()).unwrap();
    let Profiled::Receipt(receipt) = profile.result else {
        panic!("it is a write")
    };
    assert_eq!(receipt.commit_seq, Some(before + 1));
    let id = receipt.request_id.clone().unwrap();
    assert_eq!(db.receipt(&id), Ok(Some(receipt)));
    let names: Vec<_> = profile
        .explanation
        .operators
        .iter()
        .map(|o| o.name)
        .collect();
    assert_eq!(names, ["AddNode", "Set", "Check", "Project"]);
    // Rows mean nothing here.
    let counted = profile.explanation.operators[0].counted.unwrap();
    assert_eq!((counted.rows_out, counted.records_read), (None, None));
    let body: Json = profile.explanation.to_json();
    assert_eq!(body["budgets"]["changed_objects"], json!(10_000));
}
