//! Request expiry and fences (RFC-0004 §3, §6, §7), and time and work limits.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use manjo_core::{Catalog, CatalogCode, migration_checksum};
use manjo_mql::{Code, Diagnostic};
use manjo_ref::{Database, Limits, Lookup, Receipt};
use serde_json::{Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/reference/schema.json");
const DATA: &str = include_str!("../../../spec/corpus/reference/data.jsonl");

const HOUR: u64 = 60 * 60 * 1000;
const MINUTE: u64 = 60 * 1000;
/// Some time in 2026, in milliseconds.
const NOW: u64 = 1_790_000_000_000;
const ADD: &str = "write\n  add d: User\n  set d.name = \"D\"\nend";

fn fixture() -> Database {
    let catalog = Catalog::from_schema_document(SCHEMA).unwrap();
    Database::load(catalog, [7; 16], DATA).unwrap()
}
/// A UUIDv7 made at this time.
fn id(millis: u64, n: u16) -> String {
    format!(
        "{:08x}-{:04x}-7000-8000-{n:012x}",
        millis >> 16,
        millis & 0xffff
    )
}
fn write(db: &mut Database, request: &str) -> Result<Receipt, Diagnostic> {
    db.write(request, ADD, &BTreeMap::new(), Limits::default())
}
fn refused(db: &mut Database, request: &str) -> Code {
    write(db, request).unwrap_err().code
}

#[test]
fn a_request_id_is_dated_by_the_clock_given() {
    let mut db = fixture();
    // Without a clock nothing expires.
    write(&mut db, &id(1, 1)).unwrap();
    db.set_time(NOW);
    assert_eq!(
        refused(&mut db, &id(NOW + 5 * MINUTE + 1, 2)),
        Code::InvalidRequestId
    );
    write(&mut db, &id(NOW + 5 * MINUTE, 3)).unwrap();
    assert_eq!(
        refused(&mut db, &id(NOW - 24 * HOUR - 1, 4)),
        Code::RequestExpired
    );
    write(&mut db, &id(NOW - 24 * HOUR, 5)).unwrap();
}

#[test]
fn an_expired_request_is_never_run_again() {
    let mut db = fixture();
    db.set_time(NOW);
    let request = id(NOW, 1);
    write(&mut db, &request).unwrap();
    db.set_time(NOW + 25 * HOUR);
    let before = db.dump();
    assert_eq!(refused(&mut db, &request), Code::RequestExpired);
    assert_eq!(db.dump(), before);
}

#[test]
fn pruning_raises_a_floor_that_a_clock_cannot_lower() {
    let mut db = fixture();
    db.set_time(NOW);
    write(&mut db, &id(NOW, 1)).unwrap();
    db.set_time(NOW + 25 * HOUR);
    write(&mut db, &id(NOW + 25 * HOUR, 2)).unwrap();
    assert_eq!(db.prune(10), 1, "the first receipt is over a day old");
    db.set_time(NOW);
    assert_eq!(refused(&mut db, &id(NOW, 1)), Code::RequestExpired);
}

#[test]
fn a_clock_that_jumps_ahead_prunes_nothing_real() {
    let mut db = fixture();
    db.set_time(NOW);
    write(&mut db, &id(NOW, 1)).unwrap();
    // The cutoff follows the newest receipt, not this clock.
    db.set_time(NOW + 1000 * HOUR);
    assert_eq!(db.prune(10), 0);
    db.set_time(NOW);
    write(&mut db, &id(NOW, 1)).unwrap();
}

#[test]
fn pruning_works_in_batches_from_the_oldest() {
    let mut db = fixture();
    db.set_time(NOW);
    for n in 0..3 {
        write(&mut db, &id(NOW + u64::from(n), n)).unwrap();
    }
    db.set_time(NOW + 25 * HOUR);
    write(&mut db, &id(NOW + 25 * HOUR, 9)).unwrap();
    assert_eq!(db.prune(2), 2);
    assert_eq!(db.prune(2), 1);
    assert_eq!(db.prune(2), 0);
}

#[test]
fn asking_about_a_write_fences_one_that_did_not_happen() {
    let mut db = fixture();
    db.set_time(NOW);
    let done = id(NOW, 1);
    let receipt = write(&mut db, &done).unwrap();
    assert_eq!(db.lookup(&done), Lookup::Committed(Box::new(receipt)));

    let lost = id(NOW, 2);
    assert_eq!(db.lookup(&lost), Lookup::NotCommitted);
    assert_eq!(db.lookup(&lost), Lookup::NotCommitted);
    // The delayed request arrives after all.
    let diagnostic = write(&mut db, &lost).unwrap_err();
    assert_eq!(diagnostic.code, Code::IdempotencyConflict);
    assert!(
        diagnostic.message.contains("fenced"),
        "{}",
        diagnostic.message
    );

    assert_eq!(db.lookup("nonsense"), Lookup::Unknown);
    assert_eq!(db.lookup(&id(NOW - 25 * HOUR, 3)), Lookup::Unknown);
}

#[test]
fn a_deadline_that_has_passed_stops_a_request() {
    let mut db = fixture();
    let past = Limits {
        deadline: Some(Instant::now()),
        ..Limits::default()
    };
    let source = "find p: User\nshow p._id";
    let read = db.read(source, &BTreeMap::new(), past).unwrap_err();
    assert_eq!(read.code, Code::DeadlineExceeded);
    let before = db.dump();
    let written = db.write(&id(NOW, 1), ADD, &BTreeMap::new(), past);
    assert_eq!(written.unwrap_err().code, Code::DeadlineExceeded);
    assert_eq!(db.dump(), before);

    let later = Limits {
        deadline: Some(Instant::now() + Duration::from_secs(60)),
        ..Limits::default()
    };
    db.read(source, &BTreeMap::new(), later).unwrap();
}

#[test]
fn a_migration_has_a_budget_and_a_deadline() {
    let mut file = json!({
        "format": 1, "number": 1, "name": "m", "expected_epoch": 1,
        "steps": [{"op": "require_property", "on": {"node": "User"}, "name": "age"},
                  {"op": "relax_property", "on": {"node": "User"}, "name": "age"},
                  {"op": "create_index", "on": {"node": "User"}, "name": "name"}]
    });
    file["checksum"] = Json::from(migration_checksum(&file));
    let file = file.to_string();
    let mut db = fixture();
    let limits = |examined_objects| Limits {
        examined_objects,
        ..Limits::default()
    };
    // Only the index is checked, over three users.
    let over = db.migrate(&file, limits(2)).unwrap_err();
    assert_eq!((over.code, db.epoch()), (CatalogCode::BudgetExceeded, 1));
    let late = Limits {
        deadline: Some(Instant::now()),
        ..Limits::default()
    };
    let late = db.migrate(&file, late).unwrap_err();
    assert_eq!(late.code, CatalogCode::DeadlineExceeded);
    db.migrate(&file, limits(3)).unwrap();
}
