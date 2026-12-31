//! Requests over time (RFC-0004 §3, §6, §7): when an ID may be used, what became of
//! a write, and how long the database knows.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use manjo_engine::{Clock, Database, Depth, Error, Lookup, Options, Parameters, Receipt, Value};

const SCHEMA: &str =
    r#"{"format": 1, "nodeTypes": {"User": {"properties": {"name": {"kind": "string"}}}}}"#;
const ADD: &str = "write\n  add u: User\n  set u.name = $name\n  show u._id\nend";
const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
/// Some time in 2026, in milliseconds.
const NOW: i64 = 1_790_000_000_000;

/// A UUIDv7 made at this time.
fn id(millis: i64, n: u16) -> String {
    let (high, low) = (millis >> 16, millis & 0xffff);
    format!("{high:08x}-{low:04x}-7000-8000-{n:012x}")
}

/// A database in a folder, with a clock that the test sets.
struct Scene {
    folder: PathBuf,
    clock: Arc<AtomicI64>,
    options: Options,
    db: Option<Database>,
}
impl Scene {
    fn new(name: &str, change: impl FnOnce(&mut Options)) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("requests")
            .join(name);
        let _ = std::fs::remove_dir_all(&folder);
        let clock = Arc::new(AtomicI64::new(NOW));
        let now = Arc::clone(&clock);
        let mut options = Options {
            clock: Clock::new(move || now.load(Ordering::SeqCst)),
            ..Options::default()
        };
        change(&mut options);
        let mut scene = Self {
            folder,
            clock,
            options,
            db: None,
        };
        scene.restart();
        scene.db().push(SCHEMA, false).unwrap();
        scene
    }
    fn db(&self) -> &Database {
        self.db.as_ref().unwrap()
    }
    fn restart(&mut self) {
        self.db = None;
        self.db = Some(Database::open_with(&self.folder, self.options.clone()).unwrap());
    }
    fn at(&self, time: i64) {
        self.clock.store(time, Ordering::SeqCst);
    }
    fn send(&self, id: &str, name: &str) -> Result<Receipt, Error> {
        self.db().write_once(id, ADD, &named(name))
    }
    /// The name of the error of a write.
    fn refused(&self, id: &str, name: &str) -> &'static str {
        self.send(id, name).unwrap_err().code.name()
    }
    fn ask(&self, id: &str) -> Lookup {
        self.db().lookup(id, Duration::from_secs(10))
    }
    fn users(&self) -> usize {
        self.db().snapshot().unwrap().nodes("User").unwrap().count()
    }
}
fn named(name: &str) -> Parameters {
    [("name".to_owned(), Some(Value::String(name.to_owned())))].into()
}
fn unknown(lookup: &Lookup) -> &'static str {
    match lookup {
        Lookup::Unknown(why) => why.code.name(),
        other => panic!("{other:?}"),
    }
}

/// The retries of RFC-0004 §13, with a restart before every step, before one, or
/// never.
#[test]
fn an_answer_survives_a_restart_between_any_two_steps() {
    type Step = fn(&Scene, &mut Option<Receipt>);
    let steps: [Step; 11] = [
        |on, kept| *kept = Some(on.send(&id(NOW, 1), "a").unwrap()),
        // The answer was lost, and the client sends it again.
        |on, kept| assert_eq!(Some(on.send(&id(NOW, 1), "a").unwrap()), *kept),
        |on, _| assert_eq!(on.refused(&id(NOW, 1), "b"), "idempotency_conflict"),
        |on, kept| {
            let first = kept.clone().unwrap();
            assert_eq!(on.ask(&id(NOW, 1)), Lookup::Committed(Box::new(first)));
        },
        |on, _| assert_eq!(on.ask(&id(NOW, 2)), Lookup::NotCommitted),
        // It was only slow, and arrives after all.
        |on, _| {
            let error = on.send(&id(NOW, 2), "late").unwrap_err();
            assert_eq!(error.code.name(), "idempotency_conflict");
            assert!(error.message.contains("fenced"), "{error}");
        },
        |on, _| assert_eq!(on.ask(&id(NOW, 2)), Lookup::NotCommitted),
        |on, _| {
            on.at(NOW + 25 * HOUR);
            assert_eq!(on.refused(&id(NOW, 1), "a"), "request_expired");
            assert_eq!(unknown(&on.ask(&id(NOW, 1))), "request_expired");
        },
        // This one also removes the old receipts.
        |on, _| {
            on.send(&id(NOW + 25 * HOUR, 3), "c").unwrap();
            assert_eq!(on.db().receipt(&id(NOW, 1)), Ok(None));
        },
        // A clock set back revives nothing.
        |on, _| {
            on.at(NOW);
            assert_eq!(on.refused(&id(NOW, 1), "a"), "request_expired");
            assert_eq!(unknown(&on.ask(&id(NOW, 2))), "request_expired");
        },
        // And writes with an ID of the database's own go on.
        |on, _| drop(on.db().write(ADD, &named("d")).unwrap()),
    ];
    for restarts in 0..=steps.len() + 1 {
        let mut scene = Scene::new("restarts", |_| {});
        let mut kept = None;
        for (n, step) in steps.iter().enumerate() {
            if restarts == n || restarts > steps.len() {
                scene.restart();
            }
            step(&scene, &mut kept);
        }
        assert_eq!(scene.users(), 3, "restarts {restarts}");
        assert_eq!(scene.db().check().unwrap(), Vec::<String>::new());
    }
}

#[test]
fn an_id_is_dated_to_the_millisecond() {
    let scene = Scene::new("dates", |_| {});
    let ahead = NOW + 5 * MINUTE;
    let error = scene.send(&id(ahead + 1, 1), "a").unwrap_err();
    assert_eq!(error.code.name(), "invalid_request_id");
    assert_eq!(error.outcome.name(), "not_committed");
    scene.send(&id(ahead, 2), "a").unwrap();
    let old = NOW - 24 * HOUR;
    let error = scene.send(&id(old - 1, 3), "a").unwrap_err();
    assert_eq!(error.code.name(), "request_expired");
    // It may have happened long ago.
    assert_eq!(error.outcome.name(), "unknown");
    scene.send(&id(old, 4), "a").unwrap();
    assert_eq!(unknown(&scene.ask("nonsense")), "invalid_request_id");
    assert_eq!(unknown(&scene.ask(&id(ahead + 1, 1))), "invalid_request_id");
}

#[test]
fn a_clock_that_jumps_ahead_removes_nothing_real() {
    let scene = Scene::new("jump", |_| {});
    let first = scene.send(&id(NOW, 1), "a").unwrap();
    scene.at(NOW + 1000 * HOUR);
    // Requests are still dated by clients whose clocks are right.
    assert_eq!(scene.refused(&id(NOW + HOUR, 2), "b"), "request_expired");
    scene.db().write_tx(|_| Ok(())).unwrap();
    scene.at(NOW + HOUR);
    assert_eq!(scene.send(&id(NOW, 1), "a").unwrap(), first);
}

/// The window can be set, and what has gone from the log is gone on purpose.
#[test]
fn receipts_and_the_log_have_windows_of_their_own() {
    let mut scene = Scene::new("windows", |options| {
        options.receipts_kept = Duration::from_secs(60);
        options.log_kept = Duration::from_secs(600);
    });
    let count = 30;
    for n in 0..count {
        scene.at(NOW + i64::from(n) * MINUTE);
        scene
            .send(&id(NOW + i64::from(n) * MINUTE, n), "a")
            .unwrap();
    }
    let there = |scene: &Scene, n: u16| {
        let found = scene.db().receipt(&id(NOW + i64::from(n) * MINUTE, n));
        found.unwrap().is_some()
    };
    assert!(there(&scene, count - 1) && !there(&scene, count - 4));
    // The first commit made the schema.
    let time = |scene: &Scene, n: u16| scene.db().commit_time(u64::from(n) + 2).unwrap();
    assert_eq!(time(&scene, 0), None);
    assert!(time(&scene, count - 9).is_some());
    let report = scene.db().inspect(Depth::Full).unwrap();
    assert!(report.is_sound(), "{report:?}");
    assert!(report.unchecked[0].contains("log"), "{report:?}");
    scene.restart();
    assert_eq!(scene.db().check().unwrap(), Vec::<String>::new());
    assert_eq!(scene.users(), usize::from(count));

    // Then only the receipts have to be believed.
    let whole = Scene::new("whole", |_| {});
    let unchecked = whole.db().inspect(Depth::Full).unwrap().unchecked;
    assert_eq!(unchecked.len(), 1);
    assert!(unchecked[0].contains("receipts"), "{unchecked:?}");
}

/// Holds the turn to write until the sender is dropped.
fn hold<'s>(scope: &'s std::thread::Scope<'s, '_>, db: &'s Database) -> mpsc::Sender<()> {
    let (release, wait) = mpsc::channel::<()>();
    let (holding, held) = mpsc::channel();
    scope.spawn(move || {
        db.write_tx(|_| {
            holding.send(()).unwrap();
            let _ = wait.recv();
            Ok(())
        })
    });
    held.recv().unwrap();
    release
}

#[test]
fn a_duplicate_waits_for_the_first_one_and_gets_its_receipt() {
    let scene = Scene::new("duplicates", |options| {
        options.writer_wait = Duration::from_secs(60);
    });
    let request = id(NOW, 1);
    std::thread::scope(|scope| {
        let release = hold(scope, scene.db());
        let sent: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| scene.send(&request, "a").unwrap()))
            .collect();
        // It has not run, and is known all the same. Nobody waits to hear this.
        let began = Instant::now();
        let short = Duration::from_millis(50);
        while scene.db().lookup(&request, short) != Lookup::Pending {}
        assert_eq!(scene.refused(&request, "b"), "idempotency_conflict");
        assert_eq!(scene.db().lookup(&request, short), Lookup::Pending);
        // About another one nothing can be said: no fence can be written now.
        let other = scene.db().lookup(&id(NOW, 2), short);
        assert_eq!(unknown(&other), "writer_busy");
        assert!(began.elapsed() < Duration::from_secs(30));
        drop(release);
        let receipts: Vec<Receipt> = sent.into_iter().map(|t| t.join().unwrap()).collect();
        assert!(receipts.iter().all(|receipt| *receipt == receipts[0]));
        let lookup = scene.ask(&request);
        assert_eq!(lookup, Lookup::Committed(Box::new(receipts[0].clone())));
    });
    assert_eq!(scene.users(), 1);
}

/// A write that fails leaves no receipt, so the one that waited runs itself.
#[test]
fn a_duplicate_of_a_write_that_fails_runs_itself() {
    let scene = Scene::new("failing", |_| {});
    let request = id(NOW, 1);
    let mql = "write\n  add u: User\nend";
    let send = || scene.db().write_once(&request, mql, &Parameters::new());
    std::thread::scope(|scope| {
        let sent: Vec<_> = (0..4).map(|_| scope.spawn(send)).collect();
        for thread in sent {
            let error = thread.join().unwrap().unwrap_err();
            assert_eq!(error.code.name(), "required_missing");
        }
    });
    let ever = scene.db().lookup(&request, Duration::MAX);
    assert_eq!(ever, Lookup::NotCommitted);
}
