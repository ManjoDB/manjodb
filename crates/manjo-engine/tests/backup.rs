//! Backup, verification, and restore (RFC-0008). Interruptions and a full disk are in
//! `manjo-faults`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use common::*;
use manjo_engine::{Database, Depth, Error, Lookup, Options, Parameters, Value};
use manjo_graph::store::{Read as _, Store as _, Write as _};
use serde_json::Value as Json;

/// The schema and the data of the first application.
const D1: (&str, &str) = (
    include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json"),
    include_str!("../../../spec/corpus/tasks/d1.data.jsonl"),
);

/// An empty place for one test.
fn place(name: &str) -> PathBuf {
    let place = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("backup")
        .join(name);
    let _ = std::fs::remove_dir_all(&place);
    std::fs::create_dir_all(&place).unwrap();
    place
}
/// What is in the files of a folder, but for locks.
fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let all = std::fs::read_dir(folder).unwrap().map(|entry| {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        (name, std::fs::read(entry.path()).unwrap())
    });
    all.collect()
}
fn failed<T: std::fmt::Debug>(done: Result<T, Error>) -> &'static str {
    done.expect_err("it should fail").code.name()
}
fn small() -> Database {
    database(SCHEMA, DATA, Options::default())
}

/// All pages of an answer, without the cursors, which belong to one history.
fn pages(db: &Database, mql: &str, given: &Parameters) -> Vec<Json> {
    let mut answers = Vec::new();
    let mut given = given.clone();
    let mut mql = mql.to_owned();
    loop {
        let page = match db.query(&mql, &given) {
            Ok(page) => page,
            Err(error) => {
                answers.push(Json::from(error.to_string()));
                return answers;
            }
        };
        let mut body = page.to_json();
        body["page"].as_object_mut().unwrap().remove("cursor");
        answers.push(body);
        let Some(cursor) = page.cursor else {
            return answers;
        };
        if given
            .insert("later".to_owned(), Some(Value::String(cursor)))
            .is_none()
        {
            mql += " after $later";
        }
    }
}

/// A document and its parameters.
type Document = (String, Parameters);
/// An operation and its request.
type PathRequest = (String, Json);

/// Everything the corpus asks of one of its databases: MQL, and path requests.
fn questions(fixture: &str) -> (Vec<Document>, Vec<PathRequest>) {
    let (mut mql, mut requests) = (Vec::new(), Vec::new());
    let read = |text: &str| -> Json { serde_json::from_str(text).unwrap() };
    let tasks = read(include_str!("../../../spec/corpus/tasks/tasks.json"));
    for task in tasks["tasks"].as_array().unwrap() {
        let Some(reference) = task["reference"].as_str() else {
            continue;
        };
        if task["fixture"] == fixture && !reference.trim_start().starts_with("write") {
            for check in task["checks"].as_array().unwrap() {
                mql.push((reference.to_owned(), parameters(&check["params"])));
            }
        }
    }
    if fixture == "reference" {
        let folder = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../spec/corpus/reference/cases"
        );
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let document = std::fs::read_to_string(path.with_extension("manjoql")).unwrap();
            let case = read(&std::fs::read_to_string(&path).unwrap());
            for run in case["runs"].as_array().unwrap() {
                let source = run["mql"].as_str().unwrap_or(&document);
                let given = &run["params"];
                if !source.trim_start().starts_with("write")
                    && !given.to_string().contains("$cursor_of_run")
                {
                    mql.push((source.to_owned(), parameters(given)));
                }
            }
        }
    }
    let find = read(include_str!("../../../spec/corpus/find/cases.json"));
    let paths = read(include_str!("../../../spec/corpus/paths/cases.json"));
    for case in find["cases"].as_array().unwrap() {
        if fixture == "find" {
            requests.push(("find_nodes".to_owned(), case["request"].clone()));
        }
    }
    for case in paths["cases"].as_array().unwrap() {
        if case["fixture"] == fixture {
            let operation = case["operation"].as_str().unwrap().to_owned();
            requests.push((operation, case["request"].clone()));
        }
    }
    (mql, requests)
}

fn ask(db: &Database, operation: &str, request: &Json) -> Result<Json, String> {
    let answer = match operation {
        "reach" => db.reach(request),
        "shortest_path" => db.shortest_path(request),
        "find_nodes" => db.find_nodes(request),
        other => panic!("no operation {other}"),
    };
    answer.map_err(|error| error.to_string())
}

macro_rules! corpus {
    ($folder:literal) => {
        (
            include_str!(concat!("../../../spec/corpus/", $folder, "/schema.json")),
            include_str!(concat!("../../../spec/corpus/", $folder, "/data.jsonl")),
        )
    };
}

/// I10: a restored copy gives the same answers to all that the corpus asks.
#[test]
fn a_restored_copy_gives_the_same_answers() {
    let place = place("answers");
    let fixtures = [
        ("reference", (SCHEMA, DATA)),
        ("paths", corpus!("paths")),
        ("conditions", corpus!("conditions")),
        ("find", corpus!("find")),
        ("d1", D1),
        (
            "d2",
            (
                include_str!("../../../spec/corpus/schemas/d2-data-lineage.json"),
                include_str!("../../../spec/corpus/tasks/d2.data.jsonl"),
            ),
        ),
    ];
    let mut asked = 0;
    for (name, (schema, data)) in fixtures {
        let db = database(schema, data, Options::default());
        let (backup, copy) = (place.join(name), place.join(format!("{name}-copy")));
        let manifest = db.backup(&backup).unwrap();
        assert_eq!(
            Database::verify(&backup, Depth::Quick),
            Ok(manifest.clone())
        );
        assert_eq!(Database::verify(&backup, Depth::Full), Ok(manifest.clone()));
        assert_eq!(Database::restore(&backup, &copy), Ok(manifest.clone()));
        let restored = Database::open(&copy).unwrap();
        sound(&restored);
        let (one, other) = (db.snapshot().unwrap(), restored.snapshot().unwrap());
        assert_eq!(dump(&one), dump(&other), "{name}");
        assert_eq!(one.commit_seq().unwrap(), manifest.commit_seq);
        assert_eq!(other.commit_seq().unwrap(), manifest.commit_seq);
        assert_eq!(one.catalog(), other.catalog(), "{name}");
        assert_eq!(other.catalog_epoch(), manifest.catalog_epoch);
        let (mql, requests) = questions(name);
        assert!(!mql.is_empty() || !requests.is_empty(), "{name}");
        for (mql, given) in mql {
            assert_eq!(
                pages(&db, &mql, &given),
                pages(&restored, &mql, &given),
                "{mql}"
            );
            asked += 1;
        }
        for (operation, request) in requests {
            let answers = [&db, &restored].map(|db| ask(db, &operation, &request));
            assert_eq!(answers[0], answers[1], "{operation} {request}");
            asked += 1;
        }
        // The same state gives the same bytes. Only the time in the manifest differs.
        let again = place.join(format!("{name}-again"));
        db.backup(&again).unwrap();
        assert_eq!(files(&backup)["entries.bin"], files(&again)["entries.bin"]);
        let left = std::fs::read_dir(&place).unwrap();
        let mut left = left.map(|entry| entry.unwrap().file_name().display().to_string());
        assert!(!left.any(|name| name.contains("verifying")));
    }
    assert!(asked >= 170, "{asked}");
}

/// The writes of the corpus do the same to a restored copy. Only new objects have other
/// IDs.
#[test]
fn a_restored_copy_can_be_written_like_the_first() {
    let place = place("writes");
    let db = small();
    db.backup(place.join("backup")).unwrap();
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../spec/corpus/reference/cases"
    );
    let seen = |done: Result<manjo_engine::Receipt, Error>| match done {
        Ok(receipt) => {
            let made = receipt.created.iter().map(|made| made.alias.clone());
            let made: Vec<String> = made.collect();
            Ok((receipt.nodes, receipt.edges, made))
        }
        // The text names objects by their IDs.
        Err(error) => Err((error.code.name(), error.span)),
    };
    let copy = place.join("copy");
    Database::restore(place.join("backup"), &copy).unwrap();
    let restored = Database::open(&copy).unwrap();
    let (mut done, mut refused) = (0, 0);
    // In the same order everywhere, because each one changes what the next one finds.
    let paths = std::fs::read_dir(folder).unwrap();
    let mut paths: Vec<PathBuf> = paths.map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    for path in paths {
        if path.extension().is_none_or(|e| e != "manjoql") {
            continue;
        }
        let document = std::fs::read_to_string(&path).unwrap();
        if !document.trim_start().starts_with("write") {
            continue;
        }
        let case = std::fs::read_to_string(path.with_extension("json")).unwrap();
        let case: Json = serde_json::from_str(&case).unwrap();
        for run in case["runs"].as_array().unwrap() {
            let given = parameters(&run["params"]);
            // One after the other: each finds what those before it have left.
            let answers = [&db, &restored].map(|db| seen(db.write(&document, &given)));
            assert_eq!(answers[0], answers[1], "{path:?}");
            match answers[0] {
                Ok(_) => done += 1,
                Err(_) => refused += 1,
            }
        }
    }
    assert!(done >= 3 && refused >= 5, "{done} and {refused}");
    sound(&restored);
}

/// What was committed after the backup is gone. Nothing that a client still holds may
/// come to mean something else.
#[test]
fn a_restore_begins_a_new_history() {
    let place = place("history");
    let (backup, copy) = (place.join("backup"), place.join("copy"));
    let db = small();
    let add = "write\n  add u: User\n  set u.name = $name\n  show u._id\nend";
    let named =
        |name: &str| Parameters::from([("name".to_owned(), Some(Value::String(name.to_owned())))]);
    let before = db.write_once(&request(1), add, &named("before")).unwrap();
    db.backup(&backup).unwrap();
    db.write_once(&request(3), add, &named("lost too")).unwrap();
    let lost = db.write_once(&request(2), add, &named("lost")).unwrap();
    let first = "find u: User\nshow u.name\ntake 1";
    let next = "find u: User\nshow u.name\ntake 1 after $cursor";
    let cursor = |db: &Database| {
        let cursor = db.query(first, &Parameters::new()).unwrap().cursor.unwrap();
        Parameters::from([("cursor".to_owned(), Some(Value::String(cursor)))])
    };
    let old = cursor(&db);
    db.query(next, &old).unwrap();

    Database::restore(&backup, &copy).unwrap();
    let restored = Database::open(&copy).unwrap();
    assert_eq!(failed(restored.query(next, &old)), "invalid_cursor");
    restored.query(next, &cursor(&restored)).unwrap();
    // The receipt from before is still there, and the lost write is not.
    let wait = Duration::ZERO;
    assert!(matches!(
        restored.lookup(&request(1), wait),
        Lookup::Committed(_)
    ));
    assert!(matches!(
        restored.lookup(&request(3), wait),
        Lookup::NotCommitted
    ));
    let again = restored
        .write_once(&request(1), add, &named("before"))
        .unwrap();
    assert_eq!(again, before);
    // Sent again, the lost write makes another node, far from the lost one.
    let id = |receipt: &manjo_engine::Receipt| receipt.created[0].id;
    let new = restored
        .write_once(&request(2), add, &named("lost"))
        .unwrap();
    // The one that was lost before it had the number between.
    assert_eq!(id(&new) + 1, id(&lost) + (1 << 32));
    sound(&restored);

    // A copy of the copy, and so on.
    let third = place.join("third");
    let manifest = restored.backup(place.join("second")).unwrap();
    let first = Database::verify(&backup, Depth::Quick).unwrap();
    assert_eq!(manifest.database_id, first.database_id);
    assert_ne!(manifest.timeline_id, first.timeline_id);
    Database::restore(place.join("second"), &third).unwrap();
    let third = Database::open(&third).unwrap();
    let write = third.write(add, &named("third")).unwrap();
    assert_eq!(id(&write), id(&new) + 1 + (1 << 32));
    sound(&third);
}

#[test]
fn folders_in_use_and_halves_are_refused() {
    let place = place("folders");
    let (backup, copy) = (place.join("backup"), place.join("copy"));
    let db = small();
    // What is left of an interrupted backup is no backup, and makes way for a new one.
    std::fs::create_dir(&backup).unwrap();
    std::fs::write(backup.join("entries.bin"), vec![1; 1 << 20]).unwrap();
    std::fs::write(backup.join("manifest.json.new"), "{").unwrap();
    assert_eq!(failed(Database::verify(&backup, Depth::Quick)), "corrupt");
    assert_eq!(failed(Database::restore(&backup, &copy)), "corrupt");
    assert!(!copy.exists());
    db.backup(&backup).unwrap();
    let whole = files(&backup);
    assert_eq!(whole.len(), 2);
    // A complete one never does.
    assert_eq!(failed(db.backup(&backup)), "storage_failed");
    assert_eq!(files(&backup), whole);
    let other = place.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("letter.txt"), "dear").unwrap();
    assert_eq!(failed(db.backup(&other)), "storage_failed");
    assert_eq!(failed(Database::restore(&backup, &other)), "storage_failed");
    assert_eq!(files(&other)["letter.txt"], b"dear");

    // What is left of an interrupted restore is no database.
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join("restoring.redb"), vec![1; 1 << 20]).unwrap();
    assert_eq!(failed(Database::open(&copy)), "storage_failed");
    Database::restore(&backup, &copy).unwrap();
    let there = files(&copy);
    assert!(
        !there.keys().any(|name| name.contains("restoring")),
        "{:?}",
        there.keys()
    );
    assert_eq!(failed(Database::restore(&backup, &copy)), "storage_failed");
    let open = Database::open(&copy).unwrap();
    assert_eq!(failed(Database::restore(&backup, &copy)), "storage_failed");
    sound(&open);
    // Its folder is no place for a backup.
    assert_eq!(failed(open.backup(&copy)), "storage_failed");
    assert_eq!(
        failed(Database::restore(place.join("none"), place.join("x"))),
        "corrupt"
    );
    assert_eq!(files(&backup), whole);
}

/// Single changed bytes all over both files, over 2,000 in all.
#[test]
fn every_changed_byte_is_noticed() {
    const JOBS: usize = 8;
    let place = place("bytes");
    let (backup, copy) = (place.join("backup"), place.join("copy"));
    let manifest = small().backup(&backup).unwrap();
    let whole = files(&backup);
    let changed = AtomicUsize::new(0);
    let refused = |folder: &Path, name: &str, bytes: &[u8], what: &str| {
        std::fs::write(folder.join(name), bytes).unwrap();
        let found = Database::verify(folder, Depth::Quick);
        assert_eq!(failed(found), "corrupt", "{name}: {what}");
    };
    std::thread::scope(|scope| {
        for job in 0..JOBS {
            let (place, whole, changed) = (&place, &whole, &changed);
            scope.spawn(move || {
                let folder = place.join(format!("job-{job}"));
                std::fs::create_dir(&folder).unwrap();
                for (name, bytes) in whole {
                    std::fs::write(folder.join(name), bytes).unwrap();
                }
                for (name, bytes) in whole {
                    let step = (bytes.len() / 1200).max(1);
                    for at in (0..bytes.len()).step_by(step).skip(job).step_by(JOBS) {
                        let mut other = bytes.clone();
                        other[at] ^= 1 << (at / step / JOBS % 8);
                        refused(&folder, name, &other, &format!("byte {at}"));
                        changed.fetch_add(1, Ordering::SeqCst);
                    }
                    std::fs::write(folder.join(name), bytes).unwrap();
                }
            });
        }
    });
    let changed = changed.into_inner();
    assert!(changed > 2000, "{changed}");
    for (name, bytes) in &whole {
        for length in [0, 1, 11, 12, bytes.len() / 2, bytes.len() - 1] {
            refused(
                &backup,
                name,
                &bytes[..length],
                &format!("only {length} bytes"),
            );
        }
        refused(&backup, name, &[&bytes[..], b"\n"].concat(), "a byte more");
        // A full verification and a restore notice it too, and leave nothing.
        let mut other = bytes.clone();
        other[bytes.len() / 2] ^= 1;
        std::fs::write(backup.join(name), &other).unwrap();
        assert_eq!(failed(Database::verify(&backup, Depth::Full)), "corrupt");
        assert_eq!(failed(Database::restore(&backup, &copy)), "corrupt");
        assert!(!copy.join("data.redb").exists());
        std::fs::write(backup.join(name), bytes).unwrap();
    }
    assert_eq!(Database::verify(&backup, Depth::Full), Ok(manifest));
}

/// Of the first entry of a family.
fn key(db: &Database, family: u8) -> Vec<u8> {
    let read = db.store().read().unwrap();
    let mut all = read.range(&[family], Some(&[family + 1])).unwrap();
    all.next().unwrap().unwrap().0.as_ref().to_vec()
}

#[test]
fn a_damaged_database_gives_no_good_backup() {
    let place = place("damaged");
    for family in 2..=10 {
        if family == 8 {
            continue;
        }
        let db = database(D1.0, D1.1, Options::default());
        let team = "write
  add t: Team
  set t.key = \"x\"
  set t.name = \"x\"
end";
        db.write_once(&request(1), team, &Parameters::new())
            .unwrap();
        let key = key(&db, family);
        let store = db.store();
        let mut value = store
            .read()
            .unwrap()
            .get(&key)
            .unwrap()
            .unwrap()
            .as_ref()
            .to_vec();
        *value.last_mut().unwrap() ^= 1;
        store.write(|write| write.put(&key, &value)).unwrap();
        let backup = place.join(family.to_string());
        assert_eq!(failed(db.backup(&backup)), "corrupt", "family {family}");
        assert_eq!(files(&backup).len(), 0, "family {family}");
    }
    // A mistake with a right checksum: only a full verification can see it.
    let db = small();
    let key = key(&db, 6);
    db.store().write(|write| write.delete(&key)).unwrap();
    let backup = place.join("mistake");
    db.backup(&backup).unwrap();
    Database::verify(&backup, Depth::Quick).unwrap();
    assert_eq!(failed(Database::verify(&backup, Depth::Full)), "corrupt");
    assert_eq!(
        failed(Database::restore(&backup, place.join("copy"))),
        "corrupt"
    );
}

/// Each write adds two nodes and an edge, so any state has a fixed form.
#[test]
fn a_backup_holds_one_state_while_others_write() {
    let place = place("busy");
    let db = Database::open(place.join("db")).unwrap();
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}},
        "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    db.push(schema, false).unwrap();
    let begun = db.snapshot().unwrap().commit_seq().unwrap();
    let add = "write\n  add a: T\n  add b: T\n  connect a through r: R to b\nend";
    let over = AtomicBool::new(false);
    let mut seen = Vec::new();
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                while !over.load(Ordering::SeqCst) {
                    db.write(add, &Parameters::new()).unwrap();
                }
            });
        }
        for n in 0..12 {
            let made = db.backup(place.join(format!("b{n}")));
            seen.push(made);
        }
        over.store(true, Ordering::SeqCst);
    });
    for (n, made) in seen.into_iter().enumerate() {
        let manifest = made.unwrap();
        let commits = manifest.commit_seq - begun;
        let count = |of: &BTreeMap<String, u64>, name| of.get(name).copied().unwrap_or(0);
        assert_eq!(count(&manifest.nodes, "T"), 2 * commits);
        assert_eq!(count(&manifest.edges, "R"), commits);
        let backup = place.join(format!("b{n}"));
        assert_eq!(Database::verify(&backup, Depth::Full), Ok(manifest));
    }
    sound(&db);
}

/// Another version must be able to say that it cannot read this one.
#[test]
fn other_formats_are_refused_by_name() {
    let place = place("formats");
    let backup = place.join("backup");
    small().backup(&backup).unwrap();
    let path = backup.join("manifest.json");
    let text = std::fs::read_to_string(&path).unwrap();
    for (name, other) in [
        ("kind", Json::from("export")),
        ("format", 2.into()),
        ("storage_format", 7.into()),
    ] {
        let mut json: Json = serde_json::from_str(&text).unwrap();
        json[name] = other;
        json["checksum"] = manjo_core::migration_checksum(&json).into();
        std::fs::write(&path, format!("{json:#}\n")).unwrap();
        let error = Database::verify(&backup, Depth::Quick).unwrap_err();
        assert!(error.message.contains(name), "{error}");
    }
}
