//! I12: nothing changes data but the ways listed here. The list is compared with the
//! source, so a new function has to be put on one side or the other.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use common::*;
use manjo_engine::{Bounds, Database, Depth, Options, Parameters};
use manjo_graph::store::{Read as _, Store as _};
use serde_json::json;

/// All that can change what a database holds. Each goes through the graph layer, which
/// checks the schema and writes the log in the same commit.
const CHANGE: [&str; 9] = [
    "write",
    "write_once",
    "write_tx",
    "profile_and_commit",
    "push",
    "sync",
    "migrate",
    // No data, but the note that a request will never happen.
    "lookup",
    // No data, but the entries that follow from it, in a new file.
    "rebuild",
];
/// These make a database, and never touch one that is there.
const MAKE: [&str; 6] = [
    "open",
    "open_with",
    "open_in_memory",
    "on",
    "restore",
    "import",
];
/// The store below, for tests. It is not part of the API.
const HIDDEN: [&str; 1] = ["store"];
/// `within` gives the same functions for one request.
const READ: [&str; 19] = [
    "within",
    "snapshot",
    "read",
    "query",
    "count",
    "explain",
    "profile",
    "dry_run",
    "dry_run_sync",
    "reach",
    "shortest_path",
    "find_nodes",
    "receipt",
    "commit_time",
    "check",
    "inspect",
    "backup",
    "verify",
    "export",
];

/// The names of the public functions of `Database`, from the source.
fn public() -> Vec<String> {
    let mut names = Vec::new();
    let mut places = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(place) = places.pop() {
        if place.is_dir() {
            let inside = std::fs::read_dir(place).unwrap();
            places.extend(inside.map(|entry| entry.unwrap().path()));
            continue;
        }
        let text = std::fs::read_to_string(place).unwrap();
        let mut inside = false;
        for line in text.lines() {
            match line {
                "impl Database {" => inside = true,
                // What one request can do has to be on the list as well.
                "impl Within<'_> {" => inside = true,
                "}" => inside = false,
                _ => {}
            }
            if let Some(rest) = line.strip_prefix("    pub fn ").filter(|_| inside) {
                let name = rest.split(['(', '<']).next().unwrap();
                names.push(name.to_owned());
            }
        }
    }
    names.sort();
    // Most are there twice: for everybody, and for one request.
    names.dedup();
    names
}

#[test]
fn every_public_function_is_on_the_list() {
    let mut listed: Vec<&str> = [&CHANGE[..], &MAKE, &HIDDEN, &READ].concat();
    listed.sort_unstable();
    assert_eq!(public(), listed);
}

fn entries(db: &Database) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let read = db.store().read().unwrap();
    let all = read.range(&[], None).unwrap().map(|entry| {
        let (key, value) = entry.unwrap();
        (key.as_ref().to_vec(), value.as_ref().to_vec())
    });
    all.collect()
}

#[test]
fn what_only_reads_changes_nothing() {
    let place = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ways-in");
    let _ = std::fs::remove_dir_all(&place);
    let db = database(SCHEMA, DATA, Options::default());
    let nothing = Parameters::new();
    let add = "write\n  add u: User\n  set u.name = \"new\"\nend";
    db.write_once(&request(1), add, &nothing).unwrap();
    let before = entries(&db);
    let find = "find u: User\nshow u.name";
    let path = json!({"start": {"id": "1"}, "max_depth": 3,
        "steps": [{"direction": "out", "types": ["KNOWS"]}]});
    for name in READ {
        match name {
            "within" => drop(db.within(Bounds::default()).query(find, &nothing).unwrap()),
            "snapshot" => drop(db.snapshot().unwrap().commit_seq().unwrap()),
            "read" => drop(db.read(|read| read.commit_seq()).unwrap()),
            "query" => drop(db.query(find, &nothing).unwrap()),
            "count" => drop(db.count(find, &nothing).unwrap()),
            "dry_run_sync" => {
                let from = json!({"type": "User", "key": "name"});
                let edges = json!({"from": from, "to": from, "rows": []});
                let lists = json!({"edges": {"KNOWS": edges}, "remove_others": true});
                // No property is unique here, so it is refused. `sync.rs` has one that is not.
                db.dry_run_sync(&lists).unwrap_err();
            }
            // A write that is only planned, tried out, or measured.
            "explain" => drop(db.explain(add).unwrap()),
            "profile" => drop(db.profile(add, &nothing).unwrap()),
            "dry_run" => drop(db.dry_run(add, &nothing).unwrap()),
            "reach" => drop(db.reach(&path).unwrap()),
            "shortest_path" => {
                let mut path = path.clone();
                path["target"] = json!({"id": "2"});
                db.shortest_path(&path).unwrap();
            }
            "find_nodes" => drop(db.find_nodes(&json!({"text": "a"}))),
            "receipt" => assert!(db.receipt(&request(1)).unwrap().is_some()),
            "commit_time" => assert!(db.commit_time(1).unwrap().is_some()),
            "check" => sound(&db),
            "inspect" => assert!(db.inspect(Depth::Quick).unwrap().is_sound()),
            "backup" => drop(db.backup(place.join("backup")).unwrap()),
            "verify" => drop(Database::verify(place.join("backup"), Depth::Full).unwrap()),
            "export" => drop(db.export(place.join("export")).unwrap()),
            other => panic!("{other} is not tried"),
        }
        assert!(entries(&db) == before, "{name} has changed something");
    }
    // Asking about a request that never came leaves a note, and no data.
    let data = dump(&db.snapshot().unwrap());
    let commits = db.snapshot().unwrap().commit_seq().unwrap();
    db.lookup(&request(2), Duration::ZERO);
    assert!(entries(&db) != before);
    let after = db.snapshot().unwrap();
    assert_eq!(dump(&after), data);
    assert_eq!(after.commit_seq().unwrap(), commits);
}
