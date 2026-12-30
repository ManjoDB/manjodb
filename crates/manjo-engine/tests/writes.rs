//! Write documents, against the corpus and against `manjo-ref`, which was written
//! apart from the engine.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::*;
use manjo_engine::{Catalog, Database, Options, Parameters, Receipt};
use manjo_ref::Limits;
use serde_json::{Value as Json, json};

#[test]
fn the_corpus_writes_pass() {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../spec/corpus/reference/cases"
    );
    let mut checked = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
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
        let case = std::fs::read_to_string(path.with_extension("json")).unwrap();
        let case: Json = serde_json::from_str(&case).unwrap();
        let (db, mut reference) = fixture(Options::default());
        let mut labels: Vec<String> = Vec::new();
        for (index, run) in case["runs"].as_array().unwrap().iter().enumerate() {
            let mql = run["mql"].as_str().unwrap_or(&document);
            if !mql.trim_start().starts_with("write") {
                // Both hold the same data, which is all that a read could show.
                continue;
            }
            let label = run["request"]
                .as_str()
                .map_or(index.to_string(), str::to_owned);
            let n = labels.iter().position(|known| *known == label);
            let n = n.unwrap_or_else(|| {
                labels.push(label);
                labels.len() - 1
            });
            let given = parameters(&run["params"]);
            let name = path.display().to_string();
            let id = request(n as u64);
            let found = both(&db, &mut reference, &id, mql, &given, &name);
            let expect = &run["expect"];
            match expect.get("error") {
                Some(error) => assert_eq!(found[1], *error, "{name}"),
                None => {
                    if let Some(rows) = expect.get("rows") {
                        assert_eq!(rows[0], found["row"], "{name}");
                    }
                    if let Some(counts) = expect.get("counts") {
                        assert_eq!(*counts, found["counts"], "{name}");
                    }
                }
            }
            checked += 1;
        }
        sound(&db);
    }
    assert!(checked >= 8, "checked {checked}");
}

#[test]
fn a_request_is_answered_from_its_receipt() {
    let (db, _) = fixture(Options::default());
    let mql = "write\n  add d: User\n  set d.name = $name\n  show d._id, d.age\nend";
    let named = |name: &str| parameters(&json!({"name": name}));
    let first = db.write_once(&request(1), mql, &named("D")).unwrap();
    assert_eq!(first.row_json(), Some(json!({"d_id": "5", "d_age": null})));
    let commit = db.snapshot().unwrap().commit_seq().unwrap();
    assert_eq!(first.commit_seq, Some(commit));
    db.write(mql, &named("other")).unwrap();
    // Layout and comments are no part of the request, nor is the case of its ID.
    let spaced = mql.replace("write\n", "write # again\n\n");
    let upper = request(1).to_uppercase();
    assert_eq!(
        db.write_once(&upper, &spaced, &named("D")),
        Ok(first.clone())
    );
    assert_eq!(db.receipt(&request(1)), Ok(Some(first)));
    assert_eq!(db.receipt(&request(2)), Ok(None));
    let conflict = db.write_once(&request(1), mql, &named("E")).unwrap_err();
    assert_eq!(conflict.code.name(), "idempotency_conflict");
    assert_eq!(db.snapshot().unwrap().commit_seq().unwrap(), commit + 1);
    let bad = db.write_once("1", mql, &named("D")).unwrap_err();
    assert_eq!(bad.code.name(), "invalid_request_id");
    sound(&db);
}

#[test]
fn a_write_that_changes_nothing_has_a_receipt_and_no_commit() {
    let (db, _) = fixture(Options::default());
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let same = "write\n  node u: User by _id = $id\n  require u.age = 30\n  set u.age = 30\nend";
    let given = parameters(&json!({"id": "1"}));
    let first = db.write_once(&request(1), same, &given).unwrap();
    assert_eq!(
        (first.commit_seq, first.counts_json()),
        (Some(before), json!({}))
    );
    assert_eq!(
        db.commit_time(before + 1),
        Ok(None),
        "there is no log entry"
    );
    let older = "write\n  node u: User by _id = $id\n  set u.age = 31\nend";
    db.write(older, &given).unwrap();
    // It would be refused now, but it has been answered already.
    assert_eq!(db.write_once(&request(1), same, &given), Ok(first));
    sound(&db);
}

#[test]
fn a_request_sent_many_times_at_once_runs_once() {
    let (db, _) = fixture(Options::default());
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    let mql = "write\n  add d: User\n  set d.name = \"D\"\nend";
    let receipts: Vec<Receipt> = std::thread::scope(|scope| {
        let send = || db.write_once(&request(1), mql, &Parameters::new()).unwrap();
        let threads: Vec<_> = (0..16).map(|_| scope.spawn(send)).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(receipts.iter().all(|receipt| *receipt == receipts[0]));
    assert_eq!(db.snapshot().unwrap().commit_seq().unwrap(), before + 1);
    sound(&db);
}

#[test]
fn a_receipt_keeps_the_names_of_its_time() {
    let (db, _) = fixture(Options::default());
    let mql = "write\n  add d: User\n  set d.name = \"D\"\nend";
    let first = db.write_once(&request(1), mql, &Parameters::new()).unwrap();
    let mut file = json!({
        "format": 1, "number": 1, "name": "m", "expected_epoch": 1,
        "steps": [{"op": "rename_node_type", "from": "User", "to": "Person"}]
    });
    file["checksum"] = json!(manjo_core::migration_checksum(&file));
    db.migrate(&file.to_string()).unwrap();
    // The document would not even bind any more.
    let again = db.write_once(&request(1), mql, &Parameters::new()).unwrap();
    assert_eq!(again, first);
    assert!(again.nodes.contains_key("User"));
}

#[test]
fn a_write_has_a_budget_and_a_deadline() {
    let mql = "write\n  node u: User by _id = \"1\"\n  remove node u with edges\nend";
    let none = Parameters::new();
    for (changed_objects, fits) in [(6, false), (7, true)] {
        let options = Options {
            changed_objects,
            ..Options::default()
        };
        let (db, mut reference) = fixture(options);
        let limits = Limits {
            changes: changed_objects,
            ..Limits::default()
        };
        let expected = seen_ref(reference.write(&request(1), mql, &none, limits));
        let found = seen(db.write_once(&request(1), mql, &none));
        assert_eq!(found, expected);
        assert_eq!(found[1] == "budget_exceeded", !fits);
        assert_eq!(dump(&db.snapshot().unwrap()), dump_ref(&reference));
    }
    let options = Options {
        write_time: Duration::ZERO,
        ..Options::default()
    };
    let (db, reference) = fixture(options);
    let late = db.write(mql, &none).unwrap_err();
    assert_eq!(late.code.name(), "deadline_exceeded");
    assert_eq!(dump(&db.snapshot().unwrap()), dump_ref(&reference));
}

/// A document cannot make the engine do much more than its budget allows.
#[test]
fn a_hub_is_not_removed_in_one_document() {
    let options = Options {
        changed_objects: 50,
        ..Options::default()
    };
    let store = manjo_store_redb::Redb::in_memory().unwrap();
    let db = Database::on(store, options).unwrap();
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    db.push(schema, false).unwrap();
    db.write_tx(|tx| {
        let hub = tx.add_node("T", [])?;
        for _ in 0..1_200 {
            tx.add_edge("R", hub, hub, [])?;
        }
        Ok(())
    })
    .unwrap();
    let mql = "write\n  node t: T by _id = \"1\"\n  remove node t with edges\nend";
    let refused = db.write(mql, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert_eq!(
        refused.span.map(|span| &mql[span.start..span.end]).unwrap(),
        "remove node t with edges"
    );
    sound(&db);
}

/// What came of the documents of one seed: how often each answer was given.
fn history(seed: u64, documents: u64) -> BTreeMap<String, u32> {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let catalog = Catalog::from_schema_document(RANDOM).unwrap();
    let empty = r#"{"next_node_id": 1, "next_edge_id": 1}"#;
    let mut reference = manjo_ref::Database::load(catalog, [7; 16], empty).unwrap();
    let db = Database::open_in_memory().unwrap();
    db.push(RANDOM, false).unwrap();
    let mut answers = BTreeMap::new();
    let mut sent: Vec<(String, String, Parameters)> = Vec::new();
    for n in 0..documents {
        let mut writer = Writer {
            dice: &mut dice,
            aliases: Vec::new(),
            given: BTreeMap::new(),
            there: known(&reference),
        };
        let mql = writer.document();
        let given = parameters(&json!(writer.given));
        let mut now = (request(n), mql, given);
        if !sent.is_empty() && dice.chance(12) {
            // The same request again, or another with its ID.
            let before = dice.pick(&sent);
            now = match dice.chance(4) {
                false => before,
                true => (before.0, now.1, now.2),
            };
        }
        let case = format!("seed {seed}, document {n}");
        let answer = both(&db, &mut reference, &now.0, &now.1, &now.2, &case);
        let name = answer[1].as_str().unwrap_or("committed").to_owned();
        *answers.entry(name).or_default() += 1;
        sent.push(now);
    }
    sound(&db);
    answers
}

#[test]
fn random_documents_agree_with_the_reference() {
    let mut answers: BTreeMap<String, u32> = BTreeMap::new();
    let histories = std::thread::scope(|scope| {
        let threads = (0..4).map(|thread| {
            let seeds = (0..25).map(move |n| 1 + thread + 4 * n);
            scope.spawn(move || seeds.map(|seed| history(seed, 100)).collect::<Vec<_>>())
        });
        let threads: Vec<_> = threads.collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    for (name, times) in histories.into_iter().flatten() {
        *answers.entry(name).or_default() += times;
    }
    println!("{answers:?}");
    // Otherwise the documents do not test what they are for.
    assert!(answers["committed"] > 3_000, "{answers:?}");
    for name in [
        "ambiguous_match",
        "has_incident_edges",
        "idempotency_conflict",
        "not_found",
        "removed_alias",
        "removed_object",
        "required_missing",
        "requirement_failed",
        "unique_violation",
        "value_too_long",
        "wrong_type",
    ] {
        assert!(
            answers.get(name).is_some_and(|times| *times >= 3),
            "{name}: {answers:?}"
        );
    }
}
