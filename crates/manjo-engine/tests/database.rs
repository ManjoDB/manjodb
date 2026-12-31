//! Opening, taking turns, and writing from Rust.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use manjo_engine::{
    Clock, Code, Database, Depth, Direction, Error, NodeId, Options, Outcome, Value,
};
use manjo_graph::store::{Read as _, Store as _, Write as _};
use manjo_store_redb::Redb;
use serde_json::json;

const SCHEMA: &str = r#"{"format": 1,
  "nodeTypes": {
    "Service": {"properties": {
      "name": {"kind": "string", "unique": true},
      "tier": {"kind": "int", "optional": true, "index": true}}},
    "Team": {"undeclared": "allow"}},
  "relationshipTypes": {
    "CALLS": {"endpoints": [{"from": "Service", "to": "Service"}],
      "properties": {"since": {"kind": "int"}}}}}"#;

fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let folder = folder.join(env!("CARGO_PKG_NAME")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    folder
}
fn memory() -> Database {
    let db = Database::open_in_memory().unwrap();
    assert!(db.push(SCHEMA, false).unwrap());
    db
}
fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}
fn sound(db: &Database) {
    assert_eq!(db.check().unwrap(), Vec::<String>::new());
}
fn failed<T: std::fmt::Debug>(done: Result<T, Error>) -> (&'static str, Outcome) {
    let error = done.expect_err("it should fail");
    (error.code.name(), error.outcome)
}
fn add(db: &Database, name: &str) -> Result<NodeId, Error> {
    db.write_tx(|tx| tx.add_node("Service", [("name", text(name))]))
}

#[test]
fn a_database_is_found_as_it_was_left() {
    let folder = folder("reopened");
    let db = Database::open(&folder).unwrap();
    assert_eq!(db.snapshot().unwrap().catalog_epoch(), 0);
    db.push(SCHEMA, false).unwrap();
    let billing = add(&db, "billing").unwrap();
    drop(db);
    let db = Database::open(&folder).unwrap();
    let snapshot = db.snapshot().unwrap();
    assert_eq!(snapshot.commit_seq().unwrap(), 2);
    let node = snapshot.node(billing).unwrap().unwrap();
    assert_eq!(
        (node.node_type.as_str(), &node.properties["name"]),
        ("Service", &text("billing"))
    );
    assert_eq!(
        snapshot.find("Service", "name", &text("billing")).unwrap(),
        Some(billing)
    );
    sound(&db);
}

#[test]
fn a_database_is_open_only_once() {
    let folder = folder("twice");
    let db = Database::open(&folder).unwrap();
    let second = Database::open(&folder);
    assert_eq!(failed(second), ("storage_failed", Outcome::NotApplicable));
    drop(db);
    Database::open(&folder).unwrap();
}

#[test]
fn a_folder_with_other_files_is_left_alone() {
    let folder = folder("foreign");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("thesis.txt"), "years of work").unwrap();
    let refused = Database::open(&folder).unwrap_err();
    assert!(refused.message.contains("thesis.txt"), "{refused}");
    let left = std::fs::read_dir(&folder).unwrap().count();
    assert_eq!(left, 1, "nothing was put beside it");
}

#[test]
fn a_program_that_died_while_making_it_is_no_obstacle() {
    let folder = folder("interrupted");
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["manjo.lock", "data.redb.lock", "data.redb.new"] {
        std::fs::write(folder.join(name), "").unwrap();
    }
    sound(&Database::open(&folder).unwrap());
}

#[test]
fn writes_from_rust_use_names() {
    let db = memory();
    let (a, b, call) = db
        .write_tx(|tx| {
            let a = tx.add_node("Service", [("name", text("a")), ("tier", Value::Int(1))])?;
            let b = tx.add_node("Service", [("name", text("b"))])?;
            let call = tx.add_edge("CALLS", a, b, [("since", Value::Int(2025))])?;
            tx.set(b, "tier", Value::Int(2))?;
            tx.clear(a, "tier")?;
            tx.set(call, "since", Value::Int(2026))?;
            // It sees its own changes.
            assert_eq!(tx.node(b)?.unwrap().properties["tier"], Value::Int(2));
            assert_eq!(
                tx.edge(call)?.unwrap().properties["since"],
                Value::Int(2026)
            );
            let team = tx.add_node("Team", [("motto", text("ship it"))])?;
            tx.remove_node(team, false)?;
            Ok((a, b, call))
        })
        .unwrap();
    db.read(|read| {
        assert!(!read.node(a)?.unwrap().properties.contains_key("tier"));
        let edge = read.edge(call)?.unwrap();
        assert_eq!(
            (edge.from, edge.to, edge.relationship_type.as_str()),
            (a, b, "CALLS")
        );
        let into: Vec<_> = read
            .neighbors(b, Direction::In, "CALLS")?
            .collect::<Result<_, _>>()?;
        assert_eq!(into, [(call, a)]);
        assert_eq!(read.nodes("Service")?.count(), 2);
        assert_eq!(read.find("Service", "tier", &Value::Int(2))?, Some(b));
        Ok(())
    })
    .unwrap();
    db.write_tx(|tx| {
        tx.remove_edge(call)?;
        tx.remove_node(a, false)
    })
    .unwrap();
    sound(&db);
}

#[test]
fn mistakes_have_names_and_change_nothing() {
    let db = memory();
    let a = add(&db, "a").unwrap();
    let gone = NodeId::new(99).unwrap();
    let before = db.snapshot().unwrap().commit_seq().unwrap();
    type Work = fn(&mut manjo_engine::Transaction<'_, '_, '_>, NodeId, NodeId) -> Result<(), Error>;
    let cases: [(&str, Work); 12] = [
        ("unknown_type", |tx, _, _| tx.add_node("Nope", []).map(drop)),
        ("unknown_type", |tx, a, _| {
            tx.add_edge("NOPE", a, a, []).map(drop)
        }),
        ("unknown_property", |tx, a, _| {
            tx.set(a, "nope", Value::Int(1))
        }),
        ("unknown_property", |tx, a, _| tx.clear(a, "nope")),
        ("type_mismatch", |tx, a, _| tx.set(a, "tier", text("one"))),
        ("value_too_long", |tx, a, _| {
            tx.set(a, "name", text(&"x".repeat(500)))
        }),
        ("not_found", |tx, _, gone| {
            tx.set(gone, "tier", Value::Int(1))
        }),
        ("not_found", |tx, a, gone| {
            tx.add_edge("CALLS", a, gone, []).map(drop)
        }),
        ("endpoint_not_allowed", |tx, a, _| {
            let team = tx.add_node("Team", [])?;
            tx.add_edge("CALLS", a, team, [("since", Value::Int(1))])
                .map(drop)
        }),
        ("has_incident_edges", |tx, a, _| {
            tx.add_edge("CALLS", a, a, [("since", Value::Int(1))])?;
            tx.remove_node(a, false)
        }),
        ("required_missing", |tx, a, _| {
            tx.add_edge("CALLS", a, a, []).map(drop)
        }),
        ("unique_violation", |tx, _, _| {
            tx.add_node("Service", [("name", text("a"))]).map(drop)
        }),
    ];
    for (name, work) in cases {
        let done = db.write_tx(|tx| work(tx, a, gone));
        assert_eq!(failed(done), (name, Outcome::NotCommitted));
        assert_eq!(
            db.snapshot().unwrap().commit_seq().unwrap(),
            before,
            "{name}"
        );
    }
    // People read names, and not IDs of the catalog.
    let error = add(&db, "a").unwrap_err();
    assert!(error.message.contains("`Service.name`"), "{error}");
    sound(&db);
}

#[test]
fn sixteen_threads_write_at_once() {
    let db = memory();
    let start = Barrier::new(16);
    std::thread::scope(|scope| {
        for thread in 0..16 {
            let (db, start) = (&db, &start);
            scope.spawn(move || {
                start.wait();
                for n in 0..20 {
                    add(db, &format!("{thread}-{n}")).unwrap();
                }
            });
        }
    });
    let read = db.snapshot().unwrap();
    assert_eq!(read.nodes("Service").unwrap().count(), 320);
    assert_eq!(read.commit_seq().unwrap(), 321);
    sound(&db);
}

#[test]
fn a_slow_writer_makes_the_next_one_give_up_on_time() {
    let options = Options {
        writer_wait: Duration::from_millis(300),
        ..Options::default()
    };
    let folder = folder("slow");
    let db = Database::open_with(&folder, options).unwrap();
    db.push(SCHEMA, false).unwrap();
    let inside = Barrier::new(2);
    let order = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| {
            db.write_tx(|tx| {
                inside.wait();
                std::thread::sleep(Duration::from_millis(900));
                order.lock().unwrap().push("slow");
                tx.add_node("Team", [])
            })
        });
        inside.wait();
        let began = Instant::now();
        let done = add(&db, "late");
        let waited = began.elapsed();
        order.lock().unwrap().push("gave up");
        assert_eq!(failed(done), ("writer_busy", Outcome::NotCommitted));
        assert!(waited >= Duration::from_millis(300), "{waited:?}");
        // Readers never wait for a writer.
        assert_eq!(db.snapshot().unwrap().nodes("Team").unwrap().count(), 0);
        slow.join().unwrap().unwrap();
    });
    assert_eq!(*order.lock().unwrap(), ["gave up", "slow"]);
    add(&db, "late").unwrap();
    assert!(Code::WriterBusy.is_worth_retrying());
}

#[test]
fn a_write_inside_a_write_gives_up_and_does_not_hang() {
    let options = Options {
        writer_wait: Duration::from_millis(100),
        ..Options::default()
    };
    let db = Database::open_with(folder("inside"), options).unwrap();
    db.push(SCHEMA, false).unwrap();
    let done = db.write_tx(|tx| {
        assert_eq!(failed(add(&db, "inner")).0, "writer_busy");
        tx.add_node("Team", [])
    });
    assert!(done.is_ok());
}

#[test]
fn a_panic_in_a_write_changes_nothing_and_stops_nobody() {
    let db = memory();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.write_tx(|tx| -> Result<(), Error> {
            tx.add_node("Team", [])?;
            panic!("in the middle");
        })
    }));
    assert!(panicked.is_err());
    assert_eq!(db.snapshot().unwrap().nodes("Team").unwrap().count(), 0);
    add(&db, "after").unwrap();
    sound(&db);
}

#[test]
fn the_time_of_a_commit_comes_from_the_clock() {
    let time = Arc::new(AtomicI64::new(1_000));
    let now = Arc::clone(&time);
    let options = Options {
        clock: Clock::new(move || now.load(Ordering::SeqCst)),
        ..Options::default()
    };
    let db = Database::open_with(folder("clock"), options).unwrap();
    db.push(SCHEMA, false).unwrap();
    time.store(2_000, Ordering::SeqCst);
    add(&db, "a").unwrap();
    let times = [1, 2].map(|n| db.commit_time(n).unwrap());
    assert_eq!(times, [Some(1_000), Some(2_000)]);
}

#[test]
fn a_schema_is_migrated_and_pushed() {
    let db = memory();
    add(&db, "a").unwrap();
    let mut file = json!({
        "format": 1, "number": 1, "name": "teams", "expected_epoch": 1,
        "steps": [{"op": "drop_property", "on": {"node": "Service"}, "name": "name"}]
    });
    let sign = |file: &mut serde_json::Value| {
        file["checksum"] = json!(manjo_core::migration_checksum(file));
        file.to_string()
    };
    let error = db.migrate(&sign(&mut file)).unwrap_err();
    assert_eq!(
        (error.code.name(), error.step),
        ("dependent_objects", Some(0))
    );
    file["steps"] = json!([{"op": "create_node_type", "type": "Owner"}]);
    let file = sign(&mut file);
    assert_eq!(db.migrate(&file), Ok(true));
    assert_eq!(db.migrate(&file), Ok(false));
    assert_eq!(
        failed(db.migrate("{")),
        ("invalid_migration", Outcome::NotCommitted)
    );
    // Back to the document, which takes the new type away.
    assert_eq!(db.push(SCHEMA, false), Ok(true));
    assert_eq!(db.push(SCHEMA, false), Ok(false));
    assert_eq!(
        failed(db.push(r#"{"format": 2}"#, false)).0,
        "invalid_schema_document"
    );
    let lost = failed(db.push(r#"{"format": 1}"#, false));
    assert_eq!(lost, ("data_loss_not_accepted", Outcome::NotCommitted));
    sound(&db);
}

/// On Linux a new process has a copy of every open file for a moment, locks
/// included. A program that starts others must still be able to open a database
/// again right after it has closed it.
#[cfg(target_os = "linux")]
#[test]
fn a_closed_database_does_not_look_open_while_programs_start() {
    use std::sync::atomic::AtomicBool;
    let folder = folder("programs");
    let stop = AtomicBool::new(false);
    let opened = std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    std::process::Command::new("/bin/true").status().unwrap();
                }
            });
        }
        let until = Instant::now() + Duration::from_secs(2);
        let mut opened = Ok(());
        let mut openings = 0;
        while opened.is_ok() && (openings < 20 || Instant::now() < until) {
            openings += 1;
            opened = Database::open(&folder).map(drop);
        }
        stop.store(true, Ordering::SeqCst);
        opened
    });
    opened.unwrap();
}

/// The names in a folder, in order.
fn files(folder: &Path) -> Vec<String> {
    let all = std::fs::read_dir(folder).unwrap();
    let mut all: Vec<String> = all
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    all.sort();
    all
}

#[test]
fn derived_entries_are_made_again_and_the_old_file_stays() {
    let folder = folder("rebuild");
    let damage = |family: u8| {
        let db = Database::open(&folder).unwrap();
        let key = {
            let read = db.store().read().unwrap();
            let mut all = read.range(&[family], Some(&[family + 1])).unwrap();
            all.next().unwrap().unwrap().0.as_ref().to_vec()
        };
        db.store().write(|write| write.delete(&key)).unwrap();
        assert!(!db.inspect(Depth::Full).unwrap().is_sound());
    };
    {
        let db = Database::open(&folder).unwrap();
        db.push(SCHEMA, false).unwrap();
        for name in ["a", "b", "c"] {
            add(&db, name).unwrap();
        }
    }
    assert_eq!(Database::rebuild(&folder), Ok(None));
    // An attempt that was interrupted has left something.
    std::fs::write(folder.join("rebuilding.redb"), b"half of it").unwrap();
    damage(6);
    let kept = Database::rebuild(&folder).unwrap().unwrap();
    let old = Database::on(Redb::open(&kept).unwrap(), Options::default()).unwrap();
    assert!(!old.inspect(Depth::Full).unwrap().is_sound(), "the old one");
    drop(old);
    let there = files(&folder);
    assert!(there.contains(&"data.damaged-1.redb".to_owned()));
    assert!(!there.iter().any(|name| name.starts_with("rebuilding")));
    let db = Database::open(&folder).unwrap();
    sound(&db);
    assert_eq!(db.snapshot().unwrap().nodes("Service").unwrap().count(), 3);
    // Nobody rebuilds a database that is in use.
    assert_eq!(failed(Database::rebuild(&folder)).0, "storage_failed");
    add(&db, "d").unwrap();
    drop(db);
    assert_eq!(Database::rebuild(&folder), Ok(None));

    // The records themselves come only from a backup.
    damage(3);
    let before = files(&folder);
    let error = Database::rebuild(&folder).unwrap_err();
    assert_eq!(error.code.name(), "corrupt");
    assert!(error.message.contains("backup"), "{error}");
    assert_eq!(files(&folder), before);
    let nothing = folder.join("nothing");
    assert_eq!(failed(Database::rebuild(&nothing)).0, "storage_failed");
    assert!(!nothing.exists());
}
