//! Export and import (RFC-0008 §6, §7). Random data is in `crash compare`, and
//! interruptions are in `crash copies`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use manjo_core::migration_checksum;
use manjo_engine::{Database, Depth, Error, Options, Parameters, Value};
use serde_json::{Value as Json, json};

/// An empty place for one test.
fn place(name: &str) -> PathBuf {
    let place = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("export")
        .join(name);
    let _ = std::fs::remove_dir_all(&place);
    std::fs::create_dir_all(&place).unwrap();
    place
}
/// What an export holds, but for its manifest, which has the time in it.
fn content(folder: &Path) -> BTreeMap<&'static str, String> {
    let names = ["schema.json", "migrations.json", "data.jsonl"];
    let all = names.map(|name| (name, std::fs::read_to_string(folder.join(name)).unwrap()));
    all.into()
}
fn failed<T: std::fmt::Debug>(done: Result<T, Error>) -> (&'static str, String) {
    let error = done.expect_err("it should fail");
    (error.code.name(), error.message)
}
fn small() -> Database {
    database(SCHEMA, DATA, Options::default())
}

/// Exports, imports, and exports again. Returns the import.
fn round(db: &Database, place: &Path) -> Database {
    let [first, copy, second] = ["first", "copy", "second"].map(|name| place.join(name));
    let manifest = db.export(&first).unwrap();
    assert_eq!(Database::import(&first, &copy), Ok(manifest.clone()));
    let names = std::fs::read_dir(&copy).unwrap();
    let mut names = names.map(|entry| entry.unwrap().file_name().display().to_string());
    assert!(!names.any(|name| name.contains("importing")));
    let imported = Database::open(&copy).unwrap();
    let report = imported.inspect(Depth::Full).unwrap();
    assert!(report.is_sound(), "{report:?}");
    let again = imported.export(&second).unwrap();
    assert_eq!(content(&first), content(&second));
    assert_eq!(again.files, manifest.files);
    assert_eq!(again.database_id, manifest.database_id);
    assert_ne!(again.timeline_id, manifest.timeline_id);
    imported
}

#[test]
fn the_corpus_goes_out_and_in_unchanged() {
    macro_rules! corpus {
        ($schema:literal, $data:literal) => {
            (
                include_str!(concat!("../../../spec/corpus/", $schema)),
                include_str!(concat!("../../../spec/corpus/", $data)),
            )
        };
    }
    let fixtures = [
        (SCHEMA, DATA),
        corpus!("paths/schema.json", "paths/data.jsonl"),
        corpus!("conditions/schema.json", "conditions/data.jsonl"),
        corpus!("find/schema.json", "find/data.jsonl"),
        corpus!("schemas/d1-dependency-impact.json", "tasks/d1.data.jsonl"),
        corpus!("schemas/d2-data-lineage.json", "tasks/d2.data.jsonl"),
    ];
    for (n, (schema, data)) in fixtures.into_iter().enumerate() {
        let place = place(&format!("corpus-{n}"));
        let db = database(schema, data, Options::default());
        let imported = round(&db, &place);
        let (one, other) = (db.snapshot().unwrap(), imported.snapshot().unwrap());
        assert_eq!(dump(&one), dump(&other));
        // The reference reads the same file, and writes the same bytes.
        let content = content(&place.join("first"));
        let catalog = manjo_engine::Catalog::from_schema_document(&content["schema.json"]);
        let data = &content["data.jsonl"];
        let reference = manjo_ref::Database::load(catalog.unwrap(), [7; 16], data).unwrap();
        assert_eq!(reference.dump(), *data);
    }
}

/// IDs that are gone stay gone, and a program's next migration still fits.
#[test]
fn an_import_continues_where_the_first_one_stopped() {
    let migration = |number: u32, epoch: u64, property: &str| {
        let mut file = json!({"format": 1, "number": number, "name": format!("m{number}"),
            "expected_epoch": epoch, "steps": [{"op": "add_property", "on": {"node": "T"},
                "name": property, "kind": "int", "optional": true}]});
        file["checksum"] = migration_checksum(&file).into();
        file.to_string()
    };
    let place = place("continues");
    let db = Database::open(place.join("db")).unwrap();
    db.push(r#"{"format": 1, "nodeTypes": {"T": {}}}"#, false)
        .unwrap();
    let add = "write\n  add t: T\nend";
    let nothing = Parameters::new();
    for n in 1..=3 {
        db.write_once(&request(n), add, &nothing).unwrap();
    }
    let remove = "write\n  node t: T by _id = \"3\"\n  remove node t\nend";
    db.write(remove, &nothing).unwrap();
    let first = [migration(1, 1, "a"), migration(2, 2, "b")];
    for file in &first {
        let applied = db.migrate(file);
        assert_eq!(applied, Ok(true), "{file}");
    }
    let imported = round(&db, &place);
    // Applied before, and known to be.
    assert_eq!(imported.migrate(&first[0]), Ok(false));
    assert_eq!(imported.migrate(&migration(3, 3, "c")), Ok(true));
    let made = imported.write_once(&request(1), add, &nothing).unwrap();
    // It has no receipts, so this runs again. The ID follows the highest ever given.
    assert_eq!(made.created[0].id, 4);
    sound(&imported);

    // Without anything in it.
    let empty = Database::open_in_memory().unwrap();
    let place = place.join("empty");
    sound(&round(&empty, &place));
}

/// Values that JSON or a line could mix up.
#[test]
fn every_value_survives() {
    let place = place("values");
    let schema = r#"{"format": 1, "nodeTypes": {"T é\"": {"undeclared": "allow",
        "properties": {"f": {"kind": "float", "optional": true}}}}}"#;
    let db = Database::open_in_memory().unwrap();
    db.push(schema, false).unwrap();
    let float = |f: f64| Value::Float(manjo_engine::Float::new(f).unwrap());
    let text = |text: &str| Value::String(text.to_owned());
    let values = [
        Value::Bool(true),
        Value::Int(i64::MIN),
        Value::Int(i64::MAX),
        Value::Int((1 << 53) + 1),
        float(1.0),
        float(-0.1),
        float(f64::MIN_POSITIVE / 8.0),
        float(f64::MAX),
        float(1e21),
        text(""),
        text("a\nb\r\n\u{2028}\u{0}\u{7f}\\\"/"),
        text("e\u{301} é 🦀 \u{10ffff}"),
        text(&"long ".repeat(13_000)),
    ];
    db.write_tx(|tx| {
        for value in &values {
            tx.add_node("T é\"", vec![("a key\"", value.clone())])?;
        }
        tx.add_node("T é\"", vec![("f", float(3.0))])?;
        Ok(())
    })
    .unwrap();
    let imported = round(&db, &place);
    let read = imported.snapshot().unwrap();
    for (n, value) in values.iter().enumerate() {
        let node = read.node((n + 1).to_string().parse().unwrap()).unwrap();
        assert_eq!(node.unwrap().properties["a key\""], *value);
    }
}

/// Puts another text into a file of an export, and makes the manifest fit it.
fn rewrite(export: &Path, name: &str, text: &str) {
    use sha2::{Digest as _, Sha256};
    std::fs::write(export.join(name), text).unwrap();
    let path = export.join("manifest.json");
    let manifest = std::fs::read_to_string(&path).unwrap();
    let mut manifest: Json = serde_json::from_str(&manifest).unwrap();
    let hash = Sha256::digest(text.as_bytes());
    let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    manifest["files"][name] = json!({"bytes": text.len(), "sha256": hash});
    manifest["checksum"] = migration_checksum(&manifest).into();
    std::fs::write(&path, format!("{manifest:#}\n")).unwrap();
}

#[test]
fn a_wrong_line_is_refused_with_its_number() {
    let place = place("lines");
    let (export, copy) = (place.join("export"), place.join("copy"));
    let schema = r#"{"format": 1,
      "nodeTypes": {"T": {"properties": {"k": {"kind": "int", "unique": true}}}, "U": {}},
      "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    let node =
        |id: u32, k: i32| format!(r#"{{"node":"{id}","properties":{{"k":{k}}},"type":"T"}}"#);
    let edge = |id: u32, from: u32, to: u32| {
        format!(r#"{{"edge":"{id}","from":"{from}","properties":{{}},"to":"{to}","type":"R"}}"#)
    };
    let good = vec![
        r#"{"next_edge_id":9,"next_node_id":9}"#.to_owned(),
        node(1, 10),
        node(2, 20),
        node(5, 50),
        edge(1, 1, 2),
        edge(4, 5, 5),
    ];
    let whole = |lines: &[String]| {
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    };
    let db = Database::open_in_memory().unwrap();
    db.push(schema, false).unwrap();
    db.export(&export).unwrap();
    // Which line to replace, by what, and what is said about which line.
    let cases = [
        (1, "{}".to_owned(), 1, "next IDs"),
        (
            1,
            r#"{"next_edge_id":9,"next_node_id":4}"#.to_owned(),
            4,
            "not below",
        ),
        (2, "not JSON".to_owned(), 2, "line 2"),
        (2, "[]".to_owned(), 2, "no object"),
        (3, node(1, 20), 3, "not above"),
        // Of two lines with one value, it names the first.
        (3, node(2, 10), 2, "repeats"),
        (3, node(0, 20), 3, "no ID"),
        (3, node(2, 20).replace("\"T\"", "\"X\""), 3, "no type `X`"),
        (3, node(2, 20).replace("20", "\"20\""), 3, "kind"),
        (3, node(2, 20).replace("\"k\":20", ""), 3, "lacks"),
        (
            3,
            node(2, 20).replace("\"k\":20", "\"k\":20,\"x\":1"),
            3,
            "not allow",
        ),
        (
            3,
            node(2, 20).replace("\"type\"", "\"more\":1,\"type\""),
            3,
            "not belong",
        ),
        (3, node(2, 20).replace("20", "null"), 3, "no value"),
        (
            4,
            node(5, 50).replace(
                "\"properties\":{\"k\":50},\"type\":\"T\"",
                "\"properties\":{},\"type\":\"U\"",
            ),
            6,
            "not allow",
        ),
        (5, edge(1, 1, 3), 5, "no node 3"),
        (5, node(6, 60), 0, ""),
        (6, edge(1, 1, 2), 6, "not above"),
        (6, node(6, 60), 6, "not above"),
        (6, edge(9, 1, 2), 6, "not below"),
    ];
    for (at, line, wrong, said) in cases {
        let mut lines = good.clone();
        lines[at - 1] = line.clone();
        rewrite(&export, "data.jsonl", &whole(&lines));
        let (code, message) = failed(Database::import(&export, &copy));
        assert_eq!(code, "corrupt", "{line}: {message}");
        if wrong > 0 {
            assert!(
                message.contains(&format!("line {wrong}: ")),
                "{line}: {message}"
            );
            assert!(message.contains(said), "{line}: {message}");
        } else {
            // All lines are good, and the counts in the manifest are not theirs.
            assert!(message.contains("manifest"), "{message}");
        }
        let left = std::fs::read_dir(&copy).unwrap();
        let mut left = left.map(|entry| entry.unwrap().file_name().display().to_string());
        assert!(!left.any(|name| name.contains("redb")), "{line}");
    }
    // Other ways to write the same data are not what an export writes.
    for text in [
        whole(&good).replace(":{}", ": {}"),
        whole(&good) + "\n",
        whole(&good),
    ] {
        rewrite(&export, "data.jsonl", &text);
        assert_eq!(failed(Database::import(&export, &copy)).0, "corrupt");
    }
    rewrite(&export, "data.jsonl", whole(&good).trim_end());
    assert!(
        failed(Database::import(&export, &copy))
            .1
            .contains("line 6: it has no end")
    );
}

#[test]
fn changed_bytes_are_noticed() {
    const JOBS: usize = 8;
    let place = place("bytes");
    let whole = place.join("whole");
    small().export(&whole).unwrap();
    let mut files: BTreeMap<&str, String> = content(&whole);
    let manifest = std::fs::read_to_string(whole.join("manifest.json")).unwrap();
    files.insert("manifest.json", manifest);
    // More with `CHANGED_BYTES=2500`.
    let count = std::env::var("CHANGED_BYTES").map_or(300, |count| count.parse().unwrap());
    let all: usize = files.values().map(String::len).sum();
    let step = (all / count).max(1);
    let changed = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for job in 0..JOBS {
            let (place, files, changed) = (&place, &files, &changed);
            scope.spawn(move || {
                let folder = place.join(format!("job-{job}"));
                std::fs::create_dir(&folder).unwrap();
                for (name, text) in files {
                    std::fs::write(folder.join(name), text).unwrap();
                }
                for (name, text) in files {
                    for at in (0..text.len()).step_by(step).skip(job).step_by(JOBS) {
                        let mut other = text.clone().into_bytes();
                        other[at] ^= 1 << (at / step / JOBS % 8);
                        std::fs::write(folder.join(name), other).unwrap();
                        let done = Database::import(&folder, folder.join("copy"));
                        assert_eq!(failed(done).0, "corrupt", "{name}, byte {at}");
                        assert!(!folder.join("copy/data.redb").exists());
                        changed.fetch_add(1, Ordering::SeqCst);
                    }
                    std::fs::write(folder.join(name), text).unwrap();
                }
            });
        }
    });
    assert!(changed.into_inner() >= count.min(all));
    Database::import(&whole, place.join("copy")).unwrap();
}

#[test]
fn an_import_goes_only_where_it_may() {
    let place = place("folders");
    let [export, other, copy] = ["export", "other", "copy"].map(|name| place.join(name));
    small().export(&export).unwrap();
    assert_eq!(failed(small().export(&export)).0, "storage_failed");
    Database::open_in_memory().unwrap().export(&other).unwrap();
    // One kind of copy is not the other.
    let backup = place.join("backup");
    small().backup(&backup).unwrap();
    assert_eq!(failed(Database::import(&backup, &copy)).0, "corrupt");
    assert_eq!(failed(Database::restore(&export, &copy)).0, "corrupt");
    assert!(!copy.exists());
    // A part of another import is left alone.
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join("importing.txt"), "sha256:00").unwrap();
    std::fs::write(copy.join("importing.redb"), "part").unwrap();
    let (code, message) = failed(Database::import(&export, &copy));
    assert_eq!(code, "storage_failed");
    assert!(message.contains("another export"), "{message}");
    assert_eq!(failed(Database::open(&copy)).0, "storage_failed");
    assert_eq!(std::fs::read(copy.join("importing.redb")).unwrap(), b"part");
    // Without its name, it is of no use to anybody.
    std::fs::remove_file(copy.join("importing.txt")).unwrap();
    Database::import(&export, &copy).unwrap();
    assert_eq!(failed(Database::import(&export, &copy)).0, "storage_failed");
    sound(&Database::open(&copy).unwrap());
}
