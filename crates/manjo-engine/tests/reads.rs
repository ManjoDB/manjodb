//! Read documents, against the corpus and against `manjo-ref`.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::*;
use manjo_engine::{Catalog, Continuation, Database, Error, Options, Outcome, Page, Parameters};
use manjo_mql::position;
use manjo_ref::Limits;
use serde_json::{Value as Json, json};

fn seen_page(done: &Result<Page, Error>) -> Json {
    match done {
        Ok(page) => {
            let body = page.to_json();
            json!([
                body["rows"],
                body["columns"],
                page.has_more,
                body["page"]["continuation"]
            ])
        }
        Err(error) => {
            assert_eq!(error.outcome, Outcome::NotApplicable, "{error}");
            let span = error.span.unwrap_or_default();
            json!([error.code.code(), error.code.name(), span.start, span.end])
        }
    }
}
fn seen_page_ref(done: &Result<manjo_ref::Page, manjo_mql::Diagnostic>) -> Json {
    match done {
        Ok(page) => {
            let body = page.to_json();
            json!([
                body["rows"],
                body["columns"],
                page.has_more,
                body["page"]["continuation"]
            ])
        }
        Err(found) => {
            json!([
                found.code.code(),
                found.code.name(),
                found.span.start,
                found.span.end
            ])
        }
    }
}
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

/// What came of the queries of one seed.
#[derive(Default)]
struct Tally {
    rows: usize,
    pages: usize,
    writes_between: usize,
    distinct: usize,
    errors: BTreeMap<String, u32>,
    queries: usize,
    with_rows: usize,
}

fn queries(seed: u64, tally: &mut Tally) {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let catalog = Catalog::from_schema_document(RANDOM).unwrap();
    let empty = r#"{"next_node_id": 1, "next_edge_id": 1}"#;
    let mut reference = manjo_ref::Database::load(catalog, [7; 16], empty).unwrap();
    let db = Database::open_in_memory().unwrap();
    db.push(RANDOM, false).unwrap();
    let mut sent = 0;
    let mut write = |dice: &mut Dice, reference: &mut manjo_ref::Database| {
        sent += 1;
        let there = known(reference);
        let mut writer = Writer {
            dice,
            aliases: Vec::new(),
            given: BTreeMap::new(),
            there,
        };
        let mql = writer.document();
        let given = parameters(&json!(writer.given));
        both(
            &db,
            reference,
            &request(sent),
            &mql,
            &given,
            &format!("seed {seed}"),
        );
    };
    for _ in 0..80 {
        write(&mut dice, &mut reference);
    }
    for n in 0..100 {
        let mut writer = Writer {
            dice: &mut dice,
            aliases: Vec::new(),
            given: BTreeMap::new(),
            there: known(&reference),
        };
        let (mql, distinct) = writer.read();
        let given = parameters(&json!(writer.given));
        let take = dice.pick(&[1, 2, 3, 7, 1000]);
        let case = format!("seed {seed}, query {n}\n{mql}\ntake {take}\n{given:?}");
        let first = format!("{mql}\ntake {take}");
        let next = format!("{mql}\ntake {take} after $cursor");
        tally.queries += 1;
        let (mut theirs, mut ours) = (None::<String>, None::<String>);
        for page in 0.. {
            let with = |cursor: &Option<String>| {
                let mut given = given.clone();
                if let Some(cursor) = cursor {
                    let cursor = manjo_engine::Value::String(cursor.clone());
                    given.insert("cursor".to_owned(), Some(cursor));
                }
                given
            };
            let mql = if page == 0 { &first } else { &next };
            let expected = reference.read(mql, &with(&theirs), Limits::default());
            let found = db.query(mql, &with(&ours));
            assert_eq!(
                seen_page(&found),
                seen_page_ref(&expected),
                "page {page} of {case}"
            );
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    *tally
                        .errors
                        .entry(error.code.name().to_owned())
                        .or_default() += 1;
                    break;
                }
            };
            tally.pages += 1;
            tally.rows += found.rows.len();
            tally.with_rows += usize::from(page == 0 && !found.rows.is_empty());
            tally.distinct += usize::from(distinct);
            (theirs, ours) = (expected.unwrap().cursor, found.cursor);
            assert_eq!(theirs.is_some(), ours.is_some(), "{case}");
            if ours.is_none() || page > 20 {
                break;
            }
            if dice.chance(2) {
                tally.writes_between += 1;
                write(&mut dice, &mut reference);
            }
        }
    }
}

#[test]
fn random_queries_agree_with_the_reference_page_by_page() {
    let tallies: Vec<Tally> = std::thread::scope(|scope| {
        let threads = (0..4).map(|thread| {
            scope.spawn(move || {
                let mut tally = Tally::default();
                (0..12).for_each(|n| queries(1 + thread + 4 * n, &mut tally));
                tally
            })
        });
        let threads: Vec<_> = threads.collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let sum = |of: fn(&Tally) -> usize| tallies.iter().map(of).sum::<usize>();
    let counts = [
        sum(|t| t.queries),
        sum(|t| t.with_rows),
        sum(|t| t.rows),
        sum(|t| t.pages),
        sum(|t| t.writes_between),
        sum(|t| t.distinct),
    ];
    println!("queries, with rows, rows, pages, writes between, distinct: {counts:?}");
    println!(
        "{:?}",
        tallies.iter().map(|t| &t.errors).collect::<Vec<_>>()
    );
    // Otherwise the queries do not test what they are for.
    let least = [4_800, 1_500, 10_000, 5_000, 1_000, 500];
    assert!(
        counts
            .iter()
            .zip(least)
            .all(|(count, least)| *count >= least),
        "{counts:?}"
    );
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
    let refused = db.query(follow, &none).unwrap_err();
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

    let (db, _) = fixture(small(|options| options.read_time = Duration::ZERO));
    assert_eq!(code(db.query(users, &none)), "deadline_exceeded");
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

#[test]
fn a_hub_is_refused_before_its_edges_are_read() {
    let schema = json!({"format": 1, "nodeTypes": {"T": {}}, "relationshipTypes": {
        "R": {"endpoints": [{"from": "T", "to": "T"}]}}});
    let options = small(|options| options.examined_edges = 700);
    let db = filled(&schema, options, "write\n  add a: T\n  add b: T\nend");
    db.write_tx(|tx| {
        let [hub, other] = ["1", "2"].map(|id| id.parse().unwrap());
        (0..701).try_for_each(|_| tx.add_edge("R", hub, other, []).map(drop))
    })
    .unwrap();
    let mql = "find a: T\nwhere a._id = \"1\"\nfollow a through e: R to b: T\nshow e._id\ntake 5";
    let refused = db.query(mql, &Parameters::new()).unwrap_err();
    assert_eq!(refused.code.name(), "budget_exceeded");
    assert_eq!(position(mql, refused.span.unwrap().start).0, 3);
    assert!(refused.message.contains("701"), "{refused}");
    db.write_tx(|tx| tx.remove_edge("9".parse().unwrap()))
        .unwrap();
    let page = db.query(mql, &Parameters::new()).unwrap();
    assert_eq!((page.rows.len(), page.has_more), (5, true));
    // From the other side it is the same hub.
    let back =
        "find b: T\nwhere b._id = \"2\"\nfollow b through e: R from a: T\nshow e._id\ntake 5";
    assert!(db.query(back, &Parameters::new()).is_ok());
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
