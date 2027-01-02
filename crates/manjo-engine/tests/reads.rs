//! Read documents, against the corpus and against `manjo-ref`.

mod common;

use std::time::Duration;

use common::*;
use manjo_engine::{
    Continuation, Database, Error, Options, Outcome, Page, Parameters, StoppedBy, Value,
};
use manjo_mql::position;
use serde_json::{Value as Json, json};

fn small(change: impl FnOnce(&mut Options)) -> Options {
    let mut options = Options::default();
    change(&mut options);
    options
}
fn code(done: Result<Page, Error>) -> &'static str {
    done.expect_err("it should fail").code.name()
}
/// A database with this schema, filled by one write.
fn filled(schema: &Json, options: Options, mql: &str) -> Database {
    let store = manjo_store_redb::Redb::in_memory().unwrap();
    let db = Database::on(store, options).unwrap();
    db.push(&schema.to_string(), false).unwrap();
    db.write(mql, &Parameters::new()).unwrap();
    db
}

/// Every read of the corpus, with the writes between its pages.
#[test]
fn the_corpus_reads_pass() {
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
        let case = std::fs::read_to_string(path.with_extension("json")).unwrap();
        let case: Json = serde_json::from_str(&case).unwrap();
        if document.trim_start().starts_with("write") {
            continue;
        }
        let runs = case["runs"].as_array().unwrap();
        let limit = runs
            .iter()
            .find_map(|run| run["limits"]["examined_edges"].as_u64());
        let (db, _) = fixture(small(|options| {
            options.examined_edges = limit.unwrap_or(options.examined_edges);
        }));
        let mut cursors = Vec::new();
        for run in runs {
            if let Some(write) = run["apply"].as_str() {
                db.write(write, &Parameters::new()).unwrap();
                cursors.push(None);
                continue;
            }
            let mql = run["mql"].as_str().unwrap_or(&document);
            let mut given = run["params"].clone();
            for value in given.as_object_mut().unwrap().values_mut() {
                if let Some(n) = value["$cursor_of_run"].as_u64() {
                    let earlier: &Option<String> = &cursors[n as usize - 1];
                    *value = json!(earlier.clone().expect("that run returned a cursor"));
                }
            }
            let expect = &run["expect"];
            match db.query(mql, &parameters(&given)) {
                Ok(page) => {
                    assert_eq!(expect.get("error"), None, "{path:?} should fail");
                    assert_eq!(Json::from(page.rows_json()), expect["rows"], "{path:?}");
                    assert_eq!(page.has_more, expect["has_more"], "{path:?}");
                    cursors.push(page.cursor);
                }
                Err(error) => {
                    assert_eq!(expect["error"], error.code.name(), "{path:?}: {error}");
                    if let Some(line) = expect["line"].as_u64() {
                        let start = error.span.unwrap().start;
                        assert_eq!(position(mql, start).0 as u64, line, "{path:?}");
                    }
                    cursors.push(None);
                }
            }
            checked += 1;
        }
    }
    assert!(checked >= 29, "checked {checked}");
}

/// Rows that exist from the first page to the last come exactly once.
#[test]
fn paging_shows_what_was_there_all_along_exactly_once() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {"properties": {
        "n": {"kind": "int"}}}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}});
    let mut mql = "write\n  add hub: T\n  set hub.n = 0".to_owned();
    for n in 1..=200 {
        mql +=
            &format!("\n  add t{n}: T\n  set t{n}.n = {n}\n  connect hub through r{n}: R to t{n}");
    }
    let db = filled(&schema, Options::default(), &(mql + "\nend"));
    let first = "find a: T\nfollow a through e: R to b: T\nshow e._id, b.n\ntake 7";
    let next = format!("{first} after $cursor");
    let mut given = Parameters::new();
    let mut shown = Vec::new();
    let mut page = db.query(first, &given).unwrap();
    for round in 0_u64.. {
        shown.extend(
            page.rows_json()
                .iter()
                .map(|row| row["b_n"].as_i64().unwrap()),
        );
        let Some(cursor) = page.cursor else { break };
        // One goes behind the cursor, one ahead of it, and a new one comes.
        let (behind, ahead) = (2 + round, 190 - round);
        let write = format!(
            "write\n  node hub: T by _id = \"1\"\n  node b: T by _id = \"{behind}\"\n  node a: T by _id = \"{ahead}\"\n  remove node b with edges\n  remove node a with edges\n  add x: T\n  set x.n = {}\n  connect hub through r: R to x\nend",
            1000 + round
        );
        db.write(&write, &Parameters::new()).unwrap();
        given.insert(
            "cursor".to_owned(),
            Some(manjo_engine::Value::String(cursor)),
        );
        page = db.query(&next, &given).unwrap();
    }
    let mut once = shown.clone();
    once.dedup();
    assert!(shown.is_sorted() && once == shown, "{shown:?}");
    let last_round = shown.iter().filter(|n| **n >= 1000).count() as i64;
    for n in 2 + last_round..190 - last_round {
        assert!(shown.contains(&n), "{n} was there all along");
    }
}

#[test]
fn any_changed_byte_makes_a_cursor_invalid() {
    let (db, _) = fixture(Options::default());
    let first = "find p: User\nwhere p.age > $min\nshow p._id\ntake 1";
    let next = "find p: User\nwhere p.age > $min\nshow p._id\ntake 1 after $c";
    let min = |min: i64| parameters(&json!({"min": min}));
    let cursor = db.query(first, &min(0)).unwrap().cursor.unwrap();
    let with = |cursor: &str| {
        let mut given = min(0);
        given.insert(
            "c".to_owned(),
            Some(manjo_engine::Value::String(cursor.to_owned())),
        );
        given
    };
    assert_eq!(
        db.query(next, &with(&cursor)).unwrap().rows_json(),
        [json!({"p_id": "2"})]
    );
    for at in 0..cursor.len() {
        for to in ["0", "1", "a", "A", "f", " ", "é", ""] {
            let changed = format!("{}{to}{}", &cursor[..at], &cursor[at + 1..]);
            if changed != cursor {
                assert_eq!(
                    code(db.query(next, &with(&changed))),
                    "invalid_cursor",
                    "{at} {to}"
                );
            }
        }
    }
    for bad in [
        "",
        "x",
        "01",
        &cursor[1..],
        &format!("{cursor}0"),
        &cursor.repeat(2),
    ] {
        assert_eq!(code(db.query(next, &with(bad))), "invalid_cursor", "{bad}");
    }
    // Another parameter, another query, another database, and another schema.
    let mut other = with(&cursor);
    other.insert("min".to_owned(), Some(manjo_engine::Value::Int(1)));
    assert_eq!(code(db.query(next, &other)), "invalid_cursor");
    let two = next.replace("take 1", "take 2");
    assert_eq!(code(db.query(&two, &with(&cursor))), "invalid_cursor");
    let (elsewhere, _) = fixture(Options::default());
    assert_eq!(
        code(elsewhere.query(next, &with(&cursor))),
        "invalid_cursor"
    );
    let mut schema: Json = serde_json::from_str(SCHEMA).unwrap();
    schema["nodeTypes"]["New"] = json!({});
    db.push(&schema.to_string(), false).unwrap();
    assert_eq!(code(db.query(next, &with(&cursor))), "invalid_cursor");
}

#[test]
fn each_budget_holds_on_both_sides_of_its_limit() {
    let none = Parameters::new();
    let follow = "find p: User\nfollow p through KNOWS to f: User\nshow f._id";
    // George has four KNOWS edges and Alice one.
    let (db, _) = fixture(small(|options| options.examined_edges = 5));
    assert_eq!(db.query(follow, &none).unwrap().examined_edges, 5);
    let (db, _) = fixture(small(|options| options.examined_edges = 4));
    let page = db.query(follow, &none).unwrap();
    assert_eq!((page.examined_edges, page.has_more), (4, true));
    let refused = db.query(&follow.replace("show", "show distinct"), &none);
    let refused = refused.unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert_eq!(
        position(follow, refused.span.unwrap().start).0,
        2,
        "the clause is named"
    );

    // Three rows of `{"p_id":"1"}`, twelve bytes each.
    let users = "find p: User\nshow p._id";
    let (db, _) = fixture(small(|options| options.output_bytes = 36));
    assert_eq!(db.query(users, &none).unwrap().rows.len(), 3);
    let (db, _) = fixture(small(|options| options.output_bytes = 35));
    assert_eq!(code(db.query(users, &none)), "budget_exceeded");
    let fewer = format!("{users}\ntake 2");
    assert!(db.query(&fewer, &none).is_ok(), "a smaller page fits");

    let (db, _) = fixture(Options::default());
    assert!(db.query(users, &none).is_ok());

    // The most rows, and the most clauses, are limits of the language.
    assert!(db.query(&format!("{users}\ntake 1000"), &none).is_ok());
    assert_eq!(
        code(db.query(&format!("{users}\ntake 1001"), &none)),
        "limit_exceeded"
    );
    let many = |n: usize| {
        let follows = (0..n).map(|n| format!("follow p through KNOWS to f{n}: User\n"));
        format!(
            "find p: User\nwhere p.age = -1\n{}show p._id",
            follows.collect::<String>()
        )
    };
    assert!(db.query(&many(8), &none).is_ok());
    assert_eq!(code(db.query(&many(9), &none)), "limit_exceeded");
}

/// A node with 701 edges, of which only the last ends at node 3.
fn hub(limit: u64) -> Database {
    let schema = json!({"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}});
    let options = small(|options| options.examined_edges = limit);
    let db = filled(
        &schema,
        options,
        "write\n  add a: T\n  add b: T\n  add c: T\nend",
    );
    db.write_tx(|tx| {
        let [hub, other, last] = ["1", "2", "3"].map(|id| id.parse().unwrap());
        (0..700).try_for_each(|_| tx.add_edge("R", hub, other, []).map(drop))?;
        tx.add_edge("R", hub, last, []).map(drop)
    })
    .unwrap();
    db
}
const HUB: &str = "find a: T\nwhere a._id = \"1\"\nfollow a through e: R to b: T\n";

#[test]
fn a_hub_is_read_over_several_pages() {
    let db = hub(300);
    let first = format!("{HUB}show e._id\ntake 1000");
    let mut given = Parameters::new();
    let mut edges = Vec::new();
    for (rows, stopped_by) in [
        (300, Some(StoppedBy::ExaminedEdges)),
        (300, Some(StoppedBy::ExaminedEdges)),
        (101, None),
    ] {
        let mql = if given.is_empty() {
            first.clone()
        } else {
            format!("{first} after $page")
        };
        let page = db.query(&mql, &given).unwrap();
        assert_eq!((page.rows.len(), page.stopped_by), (rows, stopped_by));
        assert_eq!(page.has_more, stopped_by.is_some());
        assert_eq!(page.examined_edges, rows as u64, "no edge is counted twice");
        edges.extend(page.rows_json());
        let next = page
            .cursor
            .map(|cursor| ("page".to_owned(), Some(Value::String(cursor))));
        given = next.into_iter().collect();
    }
    assert!(given.is_empty());
    let all: Vec<Json> = (1..=701)
        .map(|id| json!({"e_id": id.to_string()}))
        .collect();
    assert_eq!(edges, all);

    // A page that is full says so, as before.
    let page = db
        .query(&format!("{HUB}show e._id\ntake 5"), &Parameters::new())
        .unwrap();
    assert_eq!(
        (page.stopped_by, page.has_more),
        (Some(StoppedBy::Take), true)
    );
    // There is no going on with `distinct`, so the hub is refused before it is read.
    let mql = format!("{HUB}show distinct e._id\ntake 5");
    let refused = db.query(&mql, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert_eq!(position(&mql, refused.span.unwrap().start).0, 3);
    assert!(
        refused.message.contains("701") && refused.cursor.is_none(),
        "{refused}"
    );
}

/// Even without any time left, each page gets on a little.
#[test]
fn a_page_whose_time_is_over_can_go_on() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}});
    let options = small(|options| options.read_time = Duration::ZERO);
    let db = filled(&schema, options, "write\n  add a: T\nend");
    db.write_tx(|tx| {
        let first = "1".parse().unwrap();
        for _ in 0..200 {
            let node = tx.add_node("T", [])?;
            tx.add_edge("R", first, node, [])?;
            tx.add_edge("R", node, first, [])?;
        }
        Ok(())
    })
    .unwrap();
    // One goes through nodes, one through a hub, and one through many small lists.
    for (mql, count) in [
        ("find a: T\nshow a._id", 201),
        (
            "find a: T\nwhere a._id = \"1\"\nfollow a through e: R to b: T\nshow e._id",
            200,
        ),
        (
            "find a: T\nfollow a through e: R to b: T\nwhere b._id = \"1\"\nshow a._id",
            200,
        ),
    ] {
        let (mut rows, mut late, mut given) = (Vec::new(), 0, Parameters::new());
        loop {
            let text = match given.is_empty() {
                true => mql.to_owned(),
                false => format!("{mql}\ntake 100 after $page"),
            };
            let cursor = match db.query(&text, &given) {
                Ok(page) => {
                    late += u32::from(page.stopped_by == Some(StoppedBy::Time));
                    rows.extend(page.rows_json());
                    page.cursor
                }
                Err(error) => {
                    assert_eq!(error.code.name(), "deadline_exceeded");
                    Some(error.cursor.expect("a way to go on").into())
                }
            };
            let Some(cursor) = cursor else { break };
            given = Parameters::from([("page".to_owned(), Some(Value::String(cursor)))]);
        }
        assert!(late > 2, "{late} pages ended by the clock: {mql}");
        assert_eq!(rows.len(), count, "{mql}");
        let ids: std::collections::BTreeSet<String> = rows.iter().map(Json::to_string).collect();
        assert_eq!(ids.len(), count, "each row once: {mql}");
    }
    let distinct = "find a: T\nshow distinct a._id";
    let refused = db.query(distinct, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "deadline_exceeded");
    assert!(refused.cursor.is_none());
}

#[test]
fn a_page_that_found_nothing_yet_is_an_error_with_a_cursor() {
    let db = hub(300);
    let first = format!("{HUB}where b._id = \"3\"\nshow e._id");
    let next = format!("{first}\ntake 100 after $page");
    let refused = db.query(&first, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert!(
        refused.message.contains("nothing found") && refused.message.contains("300"),
        "{refused}"
    );
    // `take` belongs to a cursor, and 100 is what it is without one.
    let with = |cursor: Option<Box<str>>| {
        let cursor = cursor.expect("a way to go on").into();
        Parameters::from([("page".to_owned(), Some(Value::String(cursor)))])
    };
    let refused = db.query(&next, &with(refused.cursor)).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    let page = db.query(&next, &with(refused.cursor)).unwrap();
    assert_eq!(page.rows_json(), [json!({"e_id": "701"})]);
    assert_eq!(
        (page.has_more, page.stopped_by, page.cursor),
        (false, None, None)
    );

    // An end without rows is an end, and no error.
    let none = format!("{HUB}where b._id = \"9\"\nshow e._id");
    let mut refused = db.query(&none, &Parameters::new()).unwrap_err();
    let next = format!("{none}\ntake 100 after $page");
    refused = db.query(&next, &with(refused.cursor)).unwrap_err();
    let page = db.query(&next, &with(refused.cursor)).unwrap();
    assert_eq!((page.rows.len(), page.has_more), (0, false));
}

/// Pages that end anywhere have the rows of one page that does not.
#[test]
fn all_pages_together_are_the_whole_answer() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {"undeclared": "allow"}, "U": {}},
        "relationshipTypes": {
            "A": {"endpoints": [{"from": "T", "to": "T"}, {"from": "T", "to": "U"}]},
            "B": {"endpoints": [{"from": "T", "to": "T"}, {"from": "U", "to": "T"}]}}});
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut roll = move |sides: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % sides
    };
    let (mut early, mut empty, mut rows) = (0, 0, 0);
    for round in 0..300 {
        let limit = 1 + roll(20);
        let mut write = "write\n  add n0: T\n  add n1: U".to_owned();
        let count = 3 + roll(8);
        for n in 2..count {
            let of = if roll(3) == 0 { "U" } else { "T" };
            write += &format!("\n  add n{n}: {of}");
            if of == "T" {
                write += &format!("\n  set n{n}.v = {}", roll(3));
            }
        }
        let types: Vec<bool> = (0..count)
            .map(|n| n != 1 && !write.contains(&format!("add n{n}: U")))
            .collect();
        for e in 0..count * 3 {
            let (from, to) = (roll(count) as usize, roll(count) as usize);
            let of = match (types[from], types[to]) {
                (true, true) => ["A", "B"][roll(2) as usize],
                (true, false) => "A",
                (false, true) => "B",
                (false, false) => continue,
            };
            write += &format!("\n  connect n{from} through e{e}: {of} to n{to}");
        }
        write += "\nend";
        let [small, whole] = [limit, 1_000_000].map(|limit| {
            filled(
                &schema,
                self::small(|options| options.examined_edges = limit),
                &write,
            )
        });
        for _ in 0..8 {
            // `follow` can branch off from any name before it.
            let mut mql = "find x0: T\n".to_owned();
            let mut names = vec!["x0"];
            let mut shown = "x0._id".to_owned();
            for n in 1..=1 + roll(3) {
                let from = names[roll(names.len() as u64) as usize];
                let (of, way) = (
                    ["A", "B"][roll(2) as usize],
                    ["to", "from"][roll(2) as usize],
                );
                mql += &format!("follow {from} through e{n}: {of} {way} x{n}: T\n");
                names.push(["x1", "x2", "x3"][n as usize - 1]);
                shown += &format!(", e{n}._id, x{n}._id");
                if roll(3) == 0 {
                    mql += &format!("where x{n}.v = {}\n", roll(3));
                }
            }
            let take = 1 + roll(12);
            let all = whole.query(&format!("{mql}show {shown}\ntake 1000"), &Parameters::new());
            let all = all.unwrap();
            // A few queries have more than one page can show. They are not for this test.
            if all.has_more {
                continue;
            }
            let first = format!("{mql}show {shown}\ntake {take}");
            let (mut found, mut given) = (Vec::new(), Parameters::new());
            for turn in 0.. {
                assert!(turn < 100_000, "it never ends");
                let text = if given.is_empty() {
                    first.clone()
                } else {
                    format!("{first} after $page")
                };
                let cursor = match small.query(&text, &given) {
                    Ok(page) => {
                        early += u32::from(page.stopped_by == Some(StoppedBy::ExaminedEdges));
                        assert!(page.examined_edges <= limit);
                        assert!(!page.has_more || !page.rows.is_empty(), "{mql}");
                        found.extend(page.rows_json());
                        page.cursor
                    }
                    Err(error) => {
                        empty += 1;
                        Some(error.cursor.expect("a way to go on").into())
                    }
                };
                let Some(cursor) = cursor else { break };
                let cursor = Some(Value::String(cursor));
                assert_ne!(given.get("page"), Some(&cursor), "it does not get on");
                given = Parameters::from([("page".to_owned(), cursor)]);
            }
            rows += found.len();
            assert_eq!(
                found,
                all.rows_json(),
                "round {round}, limit {limit}: {mql}"
            );
        }
    }
    assert!(
        early > 1000 && empty > 1000 && rows > 5000,
        "{early}, {empty}, {rows}"
    );
}

#[test]
fn distinct_treats_equal_numbers_and_two_missing_values_as_one() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {"undeclared": "allow"}}});
    let mql = "write\n  add a: T\n  set a.x = 1\n  add b: T\n  set b.x = 1.0\n  add c: T\n  add d: T\n  add e: T\n  set e.x = \"1\"\nend";
    let db = filled(&schema, Options::default(), mql);
    let page = db
        .query("find t: T\nshow distinct t.x", &Parameters::new())
        .unwrap();
    let rows = [json!({"t_x": 1}), json!({"t_x": null}), json!({"t_x": "1"})];
    assert_eq!(page.rows_json(), rows);
    let page = db
        .query("find t: T\nshow distinct t.x\ntake 2", &Parameters::new())
        .unwrap();
    assert_eq!(page.continuation, Continuation::UnsupportedDistinct);
    assert_eq!((page.has_more, page.cursor), (true, None));
}

#[test]
fn a_page_holds_nothing_of_the_database() {
    fn owned<T: Send + 'static>(value: T) -> T {
        value
    }
    let (db, _) = fixture(Options::default());
    let page = owned(
        db.query("find p: User\nshow p.name", &Parameters::new())
            .unwrap(),
    );
    drop(db);
    assert_eq!(page.rows.len(), 3);
}

#[test]
fn a_write_is_not_a_read() {
    let (db, _) = fixture(Options::default());
    let write = "write\n  node u: User by _id = \"1\"\nend";
    let refused = db.query(write, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "unsupported_capability");
    assert_eq!(refused.outcome, Outcome::NotApplicable);
}
