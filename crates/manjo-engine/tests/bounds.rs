//! What one request may use, and stopping it (RFC-0012 §5 and §6).

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::*;
use manjo_engine::{Bounds, Database, Lookup, Options, Parameters, Stop, StoppedBy, Value};
use serde_json::json;

/// 1,000 nodes, each with 50 edges to others. Following them four times never ends.
fn dense() -> Database {
    let options = Options {
        examined_edges: u64::MAX,
        counted_edges: u64::MAX,
        read_time: Duration::from_secs(600),
        ..Options::default()
    };
    let schema = r#"{"format": 1,
        "nodeTypes": {"T": {"properties": {"name": {"kind": "string"}}}},
        "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}],
                                    "properties": {"v": {"kind": "int"}}}}}"#;
    let db = database(schema, "", options);
    db.write_tx(|tx| {
        let name = || [("name", Value::String("somebody".into()))];
        let nodes = (0..1000).map(|_| tx.add_node("T", name()));
        let nodes = nodes.collect::<Result<Vec<_>, _>>()?;
        for (n, from) in nodes.iter().enumerate() {
            for m in 0..50 {
                let to = nodes[(n * 31 + m * 97 + 1) % 1000];
                tx.add_edge("R", *from, to, [("v", Value::Int(1))])?;
            }
        }
        Ok(())
    })
    .unwrap();
    db
}
const ENDLESS: &str = "find a: T\nfollow a through R to b: T\nfollow b through R to c: T\n\
    follow c through R to d: T\nfollow d through R to e: T\nwhere e.name = \"nobody\"\nshow a._id";

fn stoppable() -> (Stop, Bounds) {
    let stop = Stop::default();
    let bounds = Bounds {
        stop: Some(stop.clone()),
        ..Bounds::default()
    };
    (stop, bounds)
}

#[test]
fn a_read_that_is_stopped_ends_soon() {
    let db = dense();
    for mql in [ENDLESS.to_owned(), ENDLESS.replace("show", "show distinct")] {
        let (stop, bounds) = stoppable();
        let took = std::thread::scope(|scope| {
            let read = scope.spawn(|| db.within(bounds).query(&mql, &Parameters::new()));
            std::thread::sleep(Duration::from_millis(100));
            assert!(!read.is_finished(), "it ends by itself");
            let stopped = Instant::now();
            stop.stop();
            let error = read.join().unwrap().unwrap_err();
            assert_eq!(error.code.name(), "cancelled");
            assert_eq!(error.outcome.name(), "not_applicable");
            assert!(error.cursor.is_none(), "nobody is there to go on");
            stopped.elapsed()
        });
        // It takes well under a millisecond. Test machines can be busy.
        assert!(took < Duration::from_secs(2), "{took:?}");
    }
    // Stopped at any moment, a search gives its whole answer or none.
    let request = json!({"start": {"id": "1"}, "max_depth": 32, "nearest": 10_000,
        "steps": [{"direction": "out", "types": ["R"], "where": "e.v = 1"}]});
    let whole = db.reach(&request).unwrap();
    let mut stopped = 0;
    for n in 0..30 {
        let (stop, bounds) = stoppable();
        let found = std::thread::scope(|scope| {
            let read = scope.spawn(|| db.within(bounds).reach(&request));
            std::thread::sleep(Duration::from_millis(6 * n));
            stop.stop();
            read.join().unwrap()
        });
        match found {
            Ok(found) => assert_eq!(found, whole),
            Err(error) => {
                stopped += 1;
                assert_eq!(error.code.name(), "cancelled");
            }
        }
    }
    assert!(stopped > 3, "{stopped}");
}

#[test]
fn a_request_can_ask_for_less_and_not_for_more() {
    let db = dense();
    let one = "find a: T\nfollow a through R to b: T\nshow a._id, b._id\ntake 1000";
    let few = |edges| Bounds {
        examined_edges: Some(edges),
        ..Bounds::default()
    };
    let page = db.within(few(70)).query(one, &Parameters::new()).unwrap();
    assert_eq!((page.rows.len(), page.examined_edges), (70, 70));
    assert_eq!(page.stopped_by, Some(StoppedBy::ExaminedEdges));
    let path = json!({"start": {"id": "1"}, "max_depth": 2,
        "steps": [{"direction": "out", "types": ["R"]}]});
    assert!(db.within(few(51 * 50)).reach(&path).is_ok());
    let refused = db.within(few(51 * 50 - 1)).reach(&path).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");

    let small = database(
        SCHEMA,
        DATA,
        Options {
            examined_edges: 4,
            ..Options::default()
        },
    );
    let follow = "find p: User\nfollow p through KNOWS to f: User\nshow f._id";
    let page = small.within(few(1000)).query(follow, &Parameters::new());
    assert_eq!(page.unwrap().examined_edges, 4);

    // The time of a request, which began before the work did.
    let late = || Bounds {
        until: Some(Instant::now()),
        ..Bounds::default()
    };
    let page = db.within(late()).query(one, &Parameters::new()).unwrap();
    assert_eq!(page.stopped_by, Some(StoppedBy::Time));
    for error in [
        db.within(late()).reach(&path).unwrap_err(),
        db.within(late())
            .find_nodes(&json!({"text": "body"}))
            .unwrap_err(),
        db.within(late())
            .dry_run(
                "write\n  add t: T\n  set t.name = \"x\"\nend",
                &Parameters::new(),
            )
            .unwrap_err(),
    ] {
        // A write gives up its place in the line, if it has not got a turn.
        let name = error.code.name();
        assert!(
            ["deadline_exceeded", "writer_busy"].contains(&name),
            "{name}"
        );
    }
}

#[test]
fn a_receipt_belongs_to_whoever_wrote() {
    let db = database(SCHEMA, DATA, Options::default());
    let by = |name: &str| Bounds {
        principal: Some(name.to_owned()),
        ..Bounds::default()
    };
    let add = "write\n  add u: User\n  set u.name = \"new\"\nend";
    let nothing = Parameters::new();
    let first = db
        .within(by("web"))
        .write_once(&request(1), add, &nothing)
        .unwrap();
    let again = db
        .within(by("web"))
        .write_once(&request(1), add, &nothing)
        .unwrap();
    assert_eq!(first, again);
    for other in [by("import"), Bounds::default()] {
        let refused = db
            .within(other.clone())
            .write_once(&request(1), add, &nothing)
            .unwrap_err();
        assert_eq!(refused.code.name(), "idempotency_conflict");
        assert!(!refused.message.contains("web"), "{refused}");
        let asked = db.within(other).lookup(&request(1), Duration::ZERO);
        assert!(matches!(asked, Lookup::Unknown(_)), "{asked:?}");
    }
    let asked = db.within(by("web")).lookup(&request(1), Duration::ZERO);
    assert!(matches!(asked, Lookup::Committed(_)), "{asked:?}");
}

#[test]
fn a_write_that_waits_can_be_stopped() {
    let db = database(
        SCHEMA,
        DATA,
        Options {
            writer_wait: Duration::from_secs(60),
            ..Options::default()
        },
    );
    let add = "write\n  add u: User\n  set u.name = \"new\"\nend";
    let before = dump(&db.snapshot().unwrap());
    let (stop, bounds) = stoppable();
    std::thread::scope(|scope| {
        let (mut waiting, began) = (None, Instant::now());
        db.write_tx(|_| {
            waiting = Some(scope.spawn(|| {
                db.within(bounds)
                    .write_once(&request(2), add, &Parameters::new())
            }));
            std::thread::sleep(Duration::from_millis(50));
            stop.stop();
            let error = waiting.take().unwrap().join().unwrap().unwrap_err();
            assert_eq!(
                (error.code.name(), error.outcome.name()),
                ("cancelled", "not_committed")
            );
            Ok(())
        })
        .unwrap();
        assert!(began.elapsed() < Duration::from_secs(10));
    });
    assert_eq!(dump(&db.snapshot().unwrap()), before);
    // The same request can be sent again, and then it runs.
    assert!(db.write_once(&request(2), add, &Parameters::new()).is_ok());
}

/// Whatever the moment, a write is there with its receipt, or not at all.
#[test]
fn a_write_that_is_stopped_is_whole_or_not_there() {
    let db = dense();
    let steps = (0..60).map(|n| format!("  add t{n}: T\n  set t{n}.name = $name\n"));
    let mql = format!("write\n{}end", steps.collect::<String>());
    let count = |name: &str| {
        let mql = "find t: T\nwhere t.name = $name\nshow t._id\ntake 1000";
        db.query(mql, &named(name)).unwrap().rows.len()
    };
    fn named(name: &str) -> Parameters {
        Parameters::from([("name".to_owned(), Some(Value::String(name.to_owned())))])
    }
    // How long one takes here, so that the stops come while it runs.
    let began = Instant::now();
    db.write(&mql, &named("first")).unwrap();
    let whole = u64::try_from(began.elapsed().as_micros()).unwrap().max(200);
    let (made, cancelled) = (AtomicU64::new(0), AtomicU64::new(0));
    for n in 0..150_u64 {
        let (stop, bounds) = stoppable();
        let (id, name) = (request(1000 + n), format!("write {n}"));
        let done = std::thread::scope(|scope| {
            let write = scope.spawn(|| db.within(bounds).write_once(&id, &mql, &named(&name)));
            std::thread::sleep(Duration::from_micros(whole * (n % 30) / 15));
            stop.stop();
            write.join().unwrap()
        });
        let receipt = db.receipt(&id).unwrap();
        match done {
            Ok(done) => {
                made.fetch_add(1, Ordering::Relaxed);
                assert_eq!((count(&name), receipt), (60, Some(done)));
            }
            Err(error) => {
                cancelled.fetch_add(1, Ordering::Relaxed);
                assert_eq!(
                    (error.code.name(), error.outcome.name()),
                    ("cancelled", "not_committed")
                );
                assert_eq!((count(&name), receipt), (0, None));
            }
        }
    }
    let (made, cancelled) = (made.into_inner(), cancelled.into_inner());
    assert!(
        made > 5 && cancelled > 5,
        "{made} made, {cancelled} cancelled"
    );
    sound(&db);
}
