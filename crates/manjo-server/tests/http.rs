//! The server as a program meets it (RFC-0012).

mod common;

use std::time::{Duration, Instant};

use common::*;
use manjo_engine::{Database, Parameters, Value};
use manjo_server::{Limits, Role};
use serde_json::{Value as Json, json};

fn name(answer: &(u16, Json)) -> (u16, &str) {
    (
        answer.0,
        answer.1["error"]["name"].as_str().unwrap_or("none"),
    )
}

#[test]
fn every_address_answers_as_the_engine_does() {
    let mut place = Place::new(Limits::default());
    let query =
        "find s: Service\nwhere s.name = $name\nfollow s through CALLS to t: Service\nshow t.name";
    let reach = json!({"start": {"type": "Service", "key": "name", "value": "hub"}, "max_depth": 3,
        "steps": [{"direction": "in", "types": ["CALLS"]}], "nearest": 5});
    let mut shortest = reach.clone();
    shortest.as_object_mut().unwrap().remove("nearest");
    shortest["target"] = json!({"type": "Service", "key": "name", "value": "s7"});
    let find = json!({"text": "hub"});

    assert_eq!(place.get("/v1/health"), (200, json!({"status": "ok"})));
    let asked = [
        place.post(
            "/v1/query",
            &json!({"mql": query, "params": {"name": "s3"}}),
        ),
        place.post("/v1/paths/reach", &reach),
        place.post("/v1/paths/shortest", &shortest),
        place.post("/v1/nodes/find", &find),
        place.post("/v1/explain", &json!({"mql": query})),
    ];
    let (status, schema) = place.get("/v1/schema");
    assert_eq!((status, &schema["catalog_epoch"]), (200, &json!(1)));
    let (status, signature) = place.post("/v1/validate", &json!({"mql": query}));
    assert_eq!(status, 200);
    assert_eq!(
        signature["signature"]["columns"][0]["name"], "t_name",
        "{signature}"
    );
    let (_, capabilities) = place.get("/v1/capabilities");
    assert_eq!(capabilities["protocol"], "v1");
    assert!(
        capabilities["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("query.v1"))
    );
    place.stop();

    let db = Database::open(&place.folder).unwrap();
    let given = Parameters::from([("name".to_owned(), Some(Value::String("s3".into())))]);
    let own = [
        db.query(query, &given).unwrap().to_json(),
        db.reach(&reach).unwrap(),
        db.shortest_path(&shortest).unwrap(),
        db.find_nodes(&find).unwrap(),
        db.explain(query).unwrap().to_json(),
    ];
    for (asked, mut own) in asked.into_iter().zip(own) {
        // A server allows more time for a request that asks for it.
        let mut asked = asked;
        for body in [&mut asked.1, &mut own] {
            if let Some(budgets) = body.get_mut("budgets") {
                budgets.as_object_mut().unwrap().remove("time_ms");
            }
        }
        assert_eq!(asked, (200, own));
    }
}

#[test]
fn nobody_gets_in_without_a_token() {
    let place = Place::new(Limits::default());
    let host = format!("Host: 127.0.0.1:{}", place.port);
    let ask = |more: &[&str]| {
        let head: Vec<String> = [host.as_str()]
            .iter()
            .chain(more)
            .map(|line| (*line).to_owned())
            .collect();
        place.raw("GET", "/v1/schema", &head, "")
    };
    let right = format!("Authorization: Bearer {}", place.reader);
    assert_eq!(ask(&[&right]).0, 200);
    let short = &right[..right.len() - 1];
    let basic = right.replace("Bearer", "Basic");
    let twice = [right.as_str(), right.as_str()];
    for wrong in [
        &[][..],
        &["Authorization: Bearer "],
        &["Authorization: Bearer manjo_x"],
        &[short],
        &[&basic],
        &twice,
    ] {
        let answer = ask(wrong);
        assert_eq!(name(&answer), (401, "unauthenticated"), "{wrong:?}");
        // Nobody learns which part was wrong, or what there is.
        assert_eq!(answer.1, ask(&[]).1);
    }
    // An address that does not exist is no secret, but only for those who may ask.
    let head = [host.clone()];
    assert_eq!(
        name(&place.raw("GET", "/v1/nothing", &head, "")),
        (401, "unauthenticated")
    );
    // `health` says that it runs, and nothing more.
    assert_eq!(
        place.raw("GET", "/v1/health", &head, ""),
        (200, json!({"status": "ok"}))
    );

    let write = add(&request(1), "new").to_string();
    let refused = place.send("POST", "/v1/write", &place.reader, Some(&write));
    assert_eq!(name(&refused), (403, "forbidden"));
    let refused = place.send(
        "GET",
        &format!("/v1/writes/{}", request(1)),
        &place.reader,
        None,
    );
    assert_eq!(name(&refused), (403, "forbidden"));

    // One that ends, and one that begins, while the server runs.
    let later = manjo_server::create(&place.folder, "later", Role::Reader).unwrap();
    manjo_server::revoke(&place.folder, "reader").unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(place.send("GET", "/v1/schema", &later, None).0, 200);
    assert_eq!(place.send("GET", "/v1/schema", &place.reader, None).0, 401);
}

#[test]
fn web_pages_are_refused() {
    let place = Place::new(Limits::default());
    let port = place.port;
    let token = format!("Authorization: Bearer {}", place.writer);
    let json = "Content-Type: application/json";
    let body = json!({"mql": "find s: Service\nshow s.name"}).to_string();
    let ask = |lines: &[&str]| {
        let head: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        place.raw("POST", "/v1/query", &head, &body)
    };
    for host in ["127.0.0.1", "localhost", "LOCALHOST", "[::1]"] {
        assert_eq!(
            ask(&[&format!("Host: {host}:{port}"), &token, json]).0,
            200,
            "{host}"
        );
    }
    // A website that gives its own name the address of this computer.
    let other = port.wrapping_add(1);
    for host in [
        format!("evil.example:{port}"),
        "127.0.0.1".into(),
        format!("127.0.0.1:{other}"),
        format!("localhost.evil.example:{port}"),
        String::new(),
    ] {
        assert_eq!(
            name(&ask(&[&format!("Host: {host}"), &token, json])),
            (403, "forbidden"),
            "{host}"
        );
    }
    let host = format!("Host: 127.0.0.1:{port}");
    for origin in [
        "https://evil.example",
        "null",
        &format!("http://127.0.0.1:{port}"),
        "",
    ] {
        let origin = format!("Origin: {origin}");
        assert_eq!(
            name(&ask(&[&host, &token, json, &origin])),
            (403, "forbidden"),
            "{origin}"
        );
    }
    // What a form or a simple request of a page can send.
    for kind in [
        "text/plain",
        "application/x-www-form-urlencoded",
        "multipart/form-data",
    ] {
        let kind = format!("Content-Type: {kind}");
        assert_eq!(
            name(&ask(&[&host, &token, &kind])),
            (400, "invalid_request")
        );
    }
    assert_eq!(name(&ask(&[&host, &token])), (400, "invalid_request"));
    // The question that a browser asks before others.
    let head = [
        host.clone(),
        "Origin: https://evil.example".into(),
        "Access-Control-Request-Method: POST".into(),
    ];
    assert_eq!(place.raw("OPTIONS", "/v1/query", &head, "").0, 403);
}

#[test]
fn a_mistake_in_a_request_is_named() {
    let place = Place::new(Limits {
        body_bytes: 2000,
        ..Limits::default()
    });
    let all = "find s: Service\nshow s.name";
    let query = |body: Json| place.post("/v1/query", &body);
    for (answer, wanted) in [
        (place.get("/v1/nothing"), (404, "invalid_request")),
        (place.get("/v1/writes/"), (404, "invalid_request")),
        (place.get("/v1/query"), (405, "invalid_request")),
        (
            place.post("/v1/health", &json!({})),
            (405, "invalid_request"),
        ),
        (
            query(json!({"mql": all, "query": 1})),
            (400, "invalid_request"),
        ),
        (query(json!({"params": {}})), (400, "invalid_request")),
        (query(json!([1])), (400, "invalid_request")),
        (
            query(json!({"mql": all, "timeout_ms": 0})),
            (400, "invalid_request"),
        ),
        (
            query(json!({"mql": all, "max_examined_edges": -1})),
            (400, "invalid_request"),
        ),
        (
            query(json!({"mql": all, "params": {"x": 1.5}})),
            (400, "invalid_value"),
        ),
        (
            query(json!({"mql": "find s: Nothing\nshow s.name"})),
            (400, "unknown_type"),
        ),
        (
            query(json!({"mql": "x".repeat(3000)})),
            (413, "payload_too_large"),
        ),
        (
            place.post(
                "/v1/nodes/find",
                &json!({"text": "a", "max_examined_edges": 5}),
            ),
            (400, "invalid_request"),
        ),
        (
            place.send(
                "POST",
                "/v1/query",
                &place.writer,
                Some("{\"mql\": 1, \"mql\": 2}"),
            ),
            (400, "invalid_request"),
        ),
        (
            place.post("/v1/write", &json!({"mql": "write\n  add s: Service\nend"})),
            (400, "invalid_request"),
        ),
        (
            place.get(&format!("/v1/writes/{}?wait=1", request(1))),
            (400, "invalid_request"),
        ),
    ] {
        assert_eq!(name(&answer), wanted, "{}", answer.1);
    }
    // Where the mistake is, and what has happened.
    let error = query(json!({"mql": "find s: Service\nshow s.nam"})).1;
    assert_eq!(
        error["error"]["spans"][0]["start"],
        json!({"line": 2, "column": 8, "offset": 23})
    );
    assert_eq!(error["error"]["commit_outcome"], "not_applicable");
    let again = add(&request(5), "hub");
    let error = place.post("/v1/write", &again).1;
    assert_eq!(error["error"]["name"], "unique_violation");
    assert_eq!(error["error"]["commit_outcome"], "not_committed");
    assert_eq!(error["error"]["request_id"], again["request_id"]);
}

/// `not_committed` is about a write, also if it is refused at the door. A read has no outcome.
#[test]
fn an_error_says_whether_it_is_about_a_write() {
    let place = Place::new(Limits::default());
    let wrong = json!({"mql": "find s: Service\nshow s.nam"});
    let write = add(&request(1), "new").to_string();
    let outcome = |answer: (u16, Json)| {
        assert!(answer.0 >= 400, "{}", answer.1);
        answer.1["error"]["commit_outcome"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for path in ["/v1/query", "/v1/validate", "/v1/explain"] {
        assert_eq!(
            outcome(place.post(path, &wrong)),
            "not_applicable",
            "{path}"
        );
    }
    let asked = place.get(&format!("/v1/writes/{}?wait=1", request(1)));
    assert_eq!(outcome(asked), "not_applicable");
    for (token, body) in [
        (place.reader.as_str(), write.as_str()),
        ("manjo_wrong", write.as_str()),
        (place.writer.as_str(), "{"),
        (place.writer.as_str(), "{}"),
    ] {
        let refused = place.send("POST", "/v1/write", token, Some(body));
        assert_eq!(outcome(refused), "not_committed", "{body}");
    }
}

#[test]
fn a_write_happens_once() {
    let place = Place::new(Limits::default());
    let (id, other) = (request(1), request(2));
    let first = place.post("/v1/write", &add(&id, "new"));
    assert_eq!(
        (first.0, &first.1["commit_outcome"]),
        (200, &json!("committed"))
    );
    assert_eq!(place.post("/v1/write", &add(&id, "new")), first);
    let conflict = place.post("/v1/write", &add(&id, "newer"));
    assert_eq!(name(&conflict), (409, "idempotency_conflict"));
    let asked = place.get(&format!("/v1/writes/{id}"));
    assert_eq!(
        asked,
        (200, json!({"state": "committed", "receipt": first.1}))
    );
    // After `not_committed`, a copy that comes late is refused.
    let asked = place.get(&format!("/v1/writes/{other}?wait_ms=50"));
    assert_eq!(
        asked,
        (200, json!({"state": "not_committed", "receipt": null}))
    );
    assert_eq!(
        name(&place.post("/v1/write", &add(&other, "late"))),
        (409, "idempotency_conflict")
    );
    // A dry run needs no ID, and changes nothing.
    let mut dry = add(&id, "dry");
    dry["dry_run"] = json!(true);
    dry.as_object_mut().unwrap().remove("request_id");
    assert_eq!(
        place.post("/v1/write", &dry).1["commit_outcome"],
        "not_committed"
    );
    // A receipt belongs to the login that wrote.
    let stranger = manjo_server::create(&place.folder, "stranger", Role::Writer).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let asked = place.send("GET", &format!("/v1/writes/{id}"), &stranger, None);
    assert_eq!(asked.1["state"], "unknown");
    let count = place.post("/v1/query", &json!({"mql": "find s: Service\nshow s.name"}));
    assert_eq!(count.1["rows"].as_array().unwrap().len(), 52);
}

#[test]
fn no_secret_gets_out() {
    let mut place = Place::new(Limits::default());
    let secret = "XyzzySecretValue";
    place.post("/v1/write", &add(&request(1), secret));
    place.post(
        "/v1/query",
        &json!({"mql": format!("find s: Service\nwhere s.name = \"{secret}\"\nshow s._id")}),
    );
    let wrong = place.post("/v1/query", &json!({"mql": "find s: Service\nwhere s.name = $n\nshow s._id", "params": {"n": {"$int": secret}}}));
    assert!(!wrong.1.to_string().contains(secret), "{}", wrong.1);
    let start = json!({"type": "Service", "key": "name", "value": format!("{secret}2")});
    let missing = place.post("/v1/paths/reach", &json!({"start": start, "max_depth": 1, "steps": [{"direction": "in", "types": ["CALLS"]}]}));
    assert_eq!(name(&missing), (422, "not_found"));
    assert!(!missing.1.to_string().contains(secret), "{}", missing.1);
    place.get(&format!("/v1/{secret}"));
    place.get(&format!("/v1/writes/{secret}"));
    place.stop();
    let log = place.log();
    assert!(!log.contains(secret) && !log.contains("find s"), "{log}");
    for token in [&place.reader, &place.writer] {
        assert!(!log.contains(&token[6..]));
        for entry in std::fs::read_dir(&place.folder).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            let token = &token.as_bytes()[6..];
            assert!(!bytes.windows(token.len()).any(|part| part == token));
        }
    }
    // What the log is for.
    assert!(log.contains(" committed writer "), "{log}");
    assert!(log.contains(" /v1/write writer 200 "), "{log}");
    assert!(
        log.contains(" /v1/paths/reach writer 422 not_found "),
        "{log}"
    );
    assert!(
        log.contains(" unknown-address writer 404 invalid_request "),
        "{log}"
    );
}

/// Looks at far more than it can in the time of a test, and finds nothing.
fn endless(timeout: u64) -> Json {
    let steps = (0..8).map(|n| {
        let way = if n % 2 == 0 { "from" } else { "to" };
        format!("follow s{n} through CALLS {way} s{}: Service\n", n + 1)
    });
    let steps = steps.collect::<String>();
    let mql = format!(
        "find s0: Service\nwhere s0.name = \"hub\"\n{steps}where s8.name = \"nobody\"\nshow s0.name"
    );
    json!({"mql": mql, "timeout_ms": timeout})
}

fn until(what: &str, holds: impl Fn() -> bool) {
    let began = Instant::now();
    while !holds() {
        assert!(began.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn time_and_places_are_limited() {
    let limits = Limits {
        reads: 1,
        waiting_reads: 1,
        most_time: Duration::from_secs(2),
        examined_edges: u64::MAX,
        ..Limits::default()
    };
    let place = Place::new(limits);
    // A request may ask for less. Without a row that is an error, with a way to go on.
    let mut few = endless(1000);
    few["max_examined_edges"] = json!(20);
    let refused = place.post("/v1/query", &few);
    assert_eq!(name(&refused), (422, "budget_exceeded"));
    assert!(refused.1["error"]["details"]["cursor"].is_string());
    let began = Instant::now();
    let late = place.post("/v1/query", &endless(300));
    assert_eq!(name(&late), (422, "deadline_exceeded"));
    assert!(
        (300..1500).contains(&began.elapsed().as_millis()),
        "{:?}",
        began.elapsed()
    );
    // And never for more.
    let began = Instant::now();
    place.post("/v1/query", &endless(3_600_000));
    assert!(
        (2000..4000).contains(&began.elapsed().as_millis()),
        "{:?}",
        began.elapsed()
    );

    // One runs, one waits, and the third is told so at once.
    let (runs, waits) = (place.begin("/v1/query", &endless(1500)), {
        std::thread::sleep(Duration::from_millis(200));
        place.begin("/v1/query", &endless(1900))
    });
    std::thread::sleep(Duration::from_millis(200));
    let began = Instant::now();
    let third = place.post("/v1/query", &endless(1500));
    assert_eq!(name(&third), (429, "overloaded"));
    assert!(third.1["error"]["details"]["retry_after_ms"].is_number());
    assert!(began.elapsed() < Duration::from_millis(500));
    // Nobody has to wait to hear that it runs.
    assert_eq!(place.get("/v1/health").0, 200);
    for stream in [runs, waits] {
        assert_eq!(
            name(&common::read(stream).unwrap()),
            (422, "deadline_exceeded")
        );
    }
    // Waiting counts: the second has had less time to run, and ends in time.
    assert_eq!(place.get("/v1/schema").0, 200);
}

/// Room for one read at a time, so that another one shows whether it runs.
fn narrow() -> Limits {
    Limits {
        reads: 1,
        examined_edges: u64::MAX,
        ..Limits::default()
    }
}
fn is_busy(place: &Place) -> bool {
    let quick = json!({"mql": "find s: Service\nshow s.name", "timeout_ms": 100});
    place.post("/v1/validate", &quick).0 == 429
}

#[test]
fn whoever_leaves_makes_room() {
    let place = Place::new(narrow());
    for _ in 0..5 {
        let stream = place.begin("/v1/query", &endless(60_000));
        until("it runs", || is_busy(&place));
        let left = Instant::now();
        drop(stream);
        // It would have run for a minute.
        until("there is room again", || !is_busy(&place));
        assert!(
            left.elapsed() < Duration::from_secs(10),
            "{:?}",
            left.elapsed()
        );
    }
    until("the log names those who left", || {
        place.log().matches(" gone ").count() == 5
    });
}

#[test]
fn searches_share_their_memory() {
    // Not enough for one search to begin.
    let place = Place::new(Limits {
        memory: 1000,
        ..Limits::default()
    });
    let reach = json!({"start": {"type": "Service", "key": "name", "value": "hub"}, "max_depth": 9,
        "steps": [{"direction": "in", "types": ["CALLS"]}], "nearest": 0});
    let refused = place.post("/v1/paths/reach", &reach);
    assert_eq!(name(&refused), (429, "overloaded"));
    assert_eq!(
        place
            .post("/v1/query", &json!({"mql": "find s: Service\nshow s.name"}))
            .0,
        200
    );
    // Enough for one or two at a time. What was taken comes back.
    let place = Place::new(Limits {
        memory: 2 << 20,
        ..Limits::default()
    });
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..20 {
                    let answer = place.post("/v1/paths/reach", &reach);
                    let fine = [(200, "none"), (429, "overloaded")].contains(&name(&answer));
                    assert!(fine, "{}", answer.1);
                }
            });
        }
    });
    assert_eq!(place.post("/v1/paths/reach", &reach).1["total"], 50);
}

/// A count can take seconds. Whoever asks for something small must not wait for it.
#[test]
fn large_counts_do_not_hold_up_others() {
    let limits = Limits {
        counts: 1,
        waiting_counts: 1,
        reads: 1,
        waiting_reads: 0,
        ..Limits::default()
    };
    let place = Place::with(limits, |db| {
        let schema = r#"{"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
            "R": {"endpoints": [{"from": "T", "to": "T"}], "properties": {"v": {"kind": "int"}}}}}"#;
        db.push(schema, false).unwrap();
        db.write_tx(|tx| {
            let nodes = (0..1000).map(|_| tx.add_node("T", []));
            let nodes = nodes.collect::<Result<Vec<_>, _>>()?;
            for (n, from) in nodes.iter().enumerate() {
                for m in 0..30 {
                    let to = nodes[(n * 31 + m * 97 + 1) % 1000];
                    tx.add_edge("R", *from, to, [("v", Value::Int(1))])?;
                }
            }
            Ok(())
        })
        .unwrap();
    });
    let count = json!({"start": {"id": "1"}, "max_depth": 32, "nearest": 0,
        "steps": [{"direction": "out", "types": ["R"], "where": "e.v = 1"}]});
    let counts: Vec<_> = (0..3)
        .map(|_| place.begin("/v1/paths/reach", &count))
        .collect();
    let small = json!({"mql": "find t: T\nwhere t._id = \"5\"\nshow t._id"});
    for _ in 0..20 {
        // There is one place for reads, and nobody may wait for it.
        assert_eq!(place.post("/v1/query", &small).0, 200);
    }
    // Of the three, one runs, one waits, and one is refused.
    let mut answers: Vec<u16> = counts
        .into_iter()
        .map(|one| common::read(one).unwrap().0)
        .collect();
    answers.sort_unstable();
    assert_eq!(answers, [200, 200, 429]);
}

/// The connection breaks at any moment, and the client sends the same again.
#[test]
fn a_write_whose_answer_is_lost_happens_once() {
    let place = Place::new(Limits::default());
    let ids: Vec<(String, String)> = (0..200)
        .map(|n| (request(1000 + n), format!("lost-{n}")))
        .collect();
    let mut fenced = Vec::new();
    for (n, (id, name)) in ids.iter().enumerate() {
        for turn in 0..3_u64 {
            let stream = place.begin("/v1/write", &add(id, name));
            std::thread::sleep(Duration::from_micros((n as u64 * 37 + turn * 211) % 3000));
            drop(stream);
        }
        // Most ask again until there is an answer, and some ask what has become of it.
        if n % 4 == 0 {
            let asked = place.get(&format!("/v1/writes/{id}?wait_ms=5000"));
            match asked.1["state"].as_str().unwrap() {
                "committed" => {}
                "not_committed" => fenced.push(name.clone()),
                other => panic!("{other}"),
            }
        } else {
            let sent = place.post("/v1/write", &add(id, name));
            assert_eq!(
                (sent.0, &sent.1["commit_outcome"]),
                (200, &json!("committed")),
                "{}",
                sent.1
            );
        }
    }
    let all = place.post(
        "/v1/query",
        &json!({"mql": "find s: Service\nshow s.name\ntake 1000"}),
    );
    let all: Vec<&str> = all.1["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["s_name"].as_str().unwrap())
        .collect();
    for (_, name) in &ids {
        let times = all.iter().filter(|other| *other == name).count();
        assert_eq!(times, usize::from(!fenced.contains(name)), "{name}");
    }
}

#[test]
fn a_hundred_at_once_get_an_answer() {
    let place = Place::new(Limits {
        reads: 4,
        waiting_reads: 8,
        writes: 8,
        ..Limits::default()
    });
    let counts = std::sync::Mutex::new(std::collections::BTreeMap::new());
    std::thread::scope(|scope| {
        for n in 0..100_u64 {
            let (place, counts) = (&place, &counts);
            scope.spawn(move || {
                for turn in 0..10 {
                    let answer = match (n + turn) % 3 {
                        0 => place.post("/v1/write", &add(&request(n * 100 + turn), &format!("many-{n}-{turn}"))),
                        1 => place.post("/v1/query", &json!({"mql": "find s: Service\nfollow s through CALLS to t: Service\nshow s.name, t.name"})),
                        _ => place.get("/v1/schema"),
                    };
                    *counts.lock().unwrap().entry((answer.0, name(&answer).1.to_owned())).or_insert(0) += 1;
                }
            });
        }
    });
    let counts = counts.into_inner().unwrap();
    println!("{counts:?}");
    let fine = [(200, "none"), (429, "overloaded"), (503, "writer_busy")];
    assert!(
        counts
            .keys()
            .all(|(status, name)| fine.contains(&(*status, name.as_str()))),
        "{counts:?}"
    );
    assert!(counts[&(200, "none".to_owned())] > 50, "{counts:?}");
}

#[test]
fn stopping_ends_what_runs_and_closes_the_database() {
    let mut place = Place::new(Limits {
        last_call: Duration::from_millis(300),
        ..narrow()
    });
    let long = place.begin("/v1/query", &endless(60_000));
    until("it runs", || is_busy(&place));
    let began = Instant::now();
    place.stop();
    assert!(
        began.elapsed() < Duration::from_secs(10),
        "{:?}",
        began.elapsed()
    );
    // Whoever still waited is told that it was stopped.
    assert_eq!(name(&common::read(long).unwrap()), (409, "cancelled"));
    let db = Database::open(&place.folder).unwrap();
    assert_eq!(db.check().unwrap(), Vec::<String>::new());
}
