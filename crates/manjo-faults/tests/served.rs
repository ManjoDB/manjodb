//! The random histories once more, through a server (T4 of the M5 plan). Two copies of
//! one database get the same steps: one from the engine, and one over HTTP. Each answer
//! has to be the same JSON, and so has all that is stored at the end.

#[path = "../../manjo-server/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;

use common::{Place, request};
use manjo_core::value_from_json;
use manjo_engine::{Database, Error, Lookup, Parameters};
use manjo_faults::compare::explore;
use manjo_server::Limits;
use serde_json::{Value as Json, json};

/// 120 were tried on 2027-01-02, which took two minutes.
const HISTORIES: u64 = 30;
const STEPS: usize = 80;

fn parameters(step: &Json) -> Parameters {
    let given = step["params"].as_object().into_iter().flatten();
    let given = given.map(|(name, value)| (name.clone(), value_from_json(value).ok()));
    given.collect()
}

/// What a client sees of an error.
fn seen(error: &Error) -> Json {
    json!([
        error.code.code(),
        error.code.name(),
        error.message,
        error.outcome.name()
    ])
}
fn seen_over_http(body: &Json) -> Json {
    let error = &body["error"];
    json!([
        error["code"],
        error["name"],
        error["message"],
        error["commit_outcome"]
    ])
}

fn objects(folder: &std::path::Path) -> Vec<String> {
    let db = Database::open(folder).unwrap();
    assert_eq!(db.check().unwrap(), Vec::<String>::new());
    let to = folder.join("export");
    db.export(&to).unwrap();
    let all = std::fs::read_to_string(to.join("data.jsonl")).unwrap();
    all.lines().map(str::to_owned).collect()
}

#[test]
fn a_server_answers_as_the_engine_does() {
    let mut tally: BTreeMap<String, u64> = BTreeMap::new();
    for seed in 0..HISTORIES {
        let (history, done) = explore(seed, STEPS);
        assert!(done.is_ok(), "the other test is for that");
        let mut place = Place::with(Limits::default(), |db| {
            db.push(&history["schema"].to_string(), false).unwrap();
        });
        // The copy is made while nobody has the database open.
        place.stop();
        let folder = place.folder.join("copy");
        std::fs::create_dir(&folder).unwrap();
        std::fs::copy(place.folder.join("data.redb"), folder.join("data.redb")).unwrap();
        place.start(Limits::default());
        let db = Database::open(&folder).unwrap();

        let mut ids: BTreeMap<u64, String> = BTreeMap::new();
        for (n, step) in history["steps"].as_array().unwrap().iter().enumerate() {
            let kind = step["do"].as_str().unwrap();
            // The times in a history are long past, so each request gets an ID of today.
            let mut id = || {
                let number = step["id"].as_u64().unwrap_or(0);
                let id = ids
                    .entry(number)
                    .or_insert_with(|| request(seed * 10_000 + number));
                id.clone()
            };
            let mql = step["mql"].as_str().unwrap_or_default();
            let (own, asked) = match kind {
                "write" | "cut" if step["lists"].is_object() => {
                    let id = id();
                    let mut body = step["lists"].clone();
                    body["request_id"] = json!(id);
                    let own = db.sync(&id, &step["lists"]);
                    (
                        own.map(|receipt| receipt.to_json()),
                        place.post("/v1/sync", &body),
                    )
                }
                "dry" if step["lists"].is_object() => {
                    let mut body = step["lists"].clone();
                    body["dry_run"] = json!(true);
                    let own = db.dry_run_sync(&step["lists"]);
                    (
                        own.map(|receipt| receipt.to_json()),
                        place.post("/v1/sync", &body),
                    )
                }
                "write" | "cut" => {
                    let id = id();
                    let body = json!({"request_id": id, "mql": mql, "params": step["params"]});
                    let own = db.write_once(&id, mql, &parameters(step));
                    (
                        own.map(|receipt| receipt.to_json()),
                        place.post("/v1/write", &body),
                    )
                }
                "dry" => {
                    let body = json!({"dry_run": true, "mql": mql, "params": step["params"]});
                    let own = db.dry_run(mql, &parameters(step));
                    (
                        own.map(|receipt| receipt.to_json()),
                        place.post("/v1/write", &body),
                    )
                }
                "read" => {
                    let body = json!({"mql": mql, "params": step["params"]});
                    if let Ok(counted) = db.count(mql, &parameters(step)) {
                        assert_eq!(place.post("/v1/count", &body), (200, counted));
                    }
                    let own = db.query(mql, &parameters(step));
                    (
                        own.map(|page| page.to_json()),
                        place.post("/v1/query", &body),
                    )
                }
                "path" if step["op"] == "reach" => (
                    db.reach(&step["request"]),
                    place.post("/v1/paths/reach", &step["request"]),
                ),
                "path" => {
                    let asked = place.post("/v1/paths/shortest", &step["request"]);
                    (db.shortest_path(&step["request"]), asked)
                }
                "find" => (
                    db.find_nodes(&step["request"]),
                    place.post("/v1/nodes/find", &step["request"]),
                ),
                "lookup" => {
                    let id = id();
                    let own = match db.lookup(&id, std::time::Duration::ZERO) {
                        Lookup::Committed(receipt) => {
                            json!({"state": "committed", "receipt": receipt.to_json()})
                        }
                        Lookup::NotCommitted => json!({"state": "not_committed", "receipt": null}),
                        Lookup::Pending => json!({"state": "pending", "receipt": null}),
                        Lookup::Unknown(_) => json!({"state": "unknown", "receipt": null}),
                    };
                    (Ok(own), place.get(&format!("/v1/writes/{id}")))
                }
                // These are not for a server, or not about one.
                _ => continue,
            };
            let (status, body) = asked;
            let why = || format!("history {seed}, step {n}: {step}");
            let name = match own {
                Ok(own) => {
                    assert_eq!((status, &body), (200, &own), "{}", why());
                    "done".to_owned()
                }
                Err(error) => {
                    assert!(status >= 400, "{}: {error}", why());
                    assert_eq!(seen_over_http(&body), seen(&error), "{}", why());
                    error.code.name().to_owned()
                }
            };
            let kind = match step["lists"].is_object() {
                true => "sync",
                false => kind,
            };
            *tally.entry(format!("{kind} {name}")).or_default() += 1;
        }
        place.stop();
        drop(db);
        assert_eq!(objects(&place.folder), objects(&folder), "history {seed}");
    }
    println!("{tally:#?}");
    let times = |name: &str| tally.get(name).copied().unwrap_or(0);
    for (name, least) in [
        ("write done", 200),
        ("sync done", 30),
        ("read done", 200),
        ("path done", 80),
        ("find done", 20),
        ("lookup done", 8),
        ("write unique_violation", 5),
    ] {
        assert!(times(name) > least, "{name}: {tally:?}");
    }
}
