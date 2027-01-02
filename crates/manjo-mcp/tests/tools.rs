//! The five tools on the data of the reference tasks.

use std::collections::BTreeMap;

use manjo_core::value_from_json;
use manjo_engine::{Database, NodeId, Value};
use manjo_graph::store::{Read as _, Store as _};
use manjo_mcp::{Reader, Tools};
use serde_json::{Value as Json, json};

const SCHEMA: &str = include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json");
const DATA: &str = include_str!("../../../spec/corpus/tasks/d1.data.jsonl");
const DESCRIPTIONS: &str = include_str!("../../../spec/mcp/read-tools.json");

/// `web` depends on `billing` and `identity`, and so on: see the data.
fn database() -> Database {
    let db = Database::open_in_memory().unwrap();
    db.push(SCHEMA, false).unwrap();
    db.write_tx(|tx| {
        let mut nodes: BTreeMap<String, NodeId> = BTreeMap::new();
        for line in DATA.lines().skip(1) {
            let line: Json = serde_json::from_str(line).unwrap();
            let of = line["type"].as_str().unwrap();
            let given = line["properties"].as_object().into_iter().flatten();
            let given: Vec<(&str, Value)> = given
                .map(|(name, value)| (name.as_str(), value_from_json(value).unwrap()))
                .collect();
            let id = |key: &str| line[key].as_str().map(str::to_owned);
            match id("node") {
                Some(id) => drop(nodes.insert(id, tx.add_node(of, given)?)),
                None => {
                    let [from, to] = ["from", "to"].map(|end| nodes[&id(end).unwrap()]);
                    tx.add_edge(of, from, to, given)?;
                }
            }
        }
        Ok(())
    })
    .unwrap();
    db
}
fn tools() -> Tools {
    Tools::new(
        Reader::of(database()),
        Some("Edges point from the consumer.".to_owned()),
    )
}
fn ok(tools: &Tools, name: &str, given: Json) -> Json {
    tools
        .call(name, &given)
        .unwrap()
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}
fn refused(tools: &Tools, name: &str, given: Json) -> Json {
    tools.call(name, &given).unwrap().expect_err(name)
}
fn by_key(key: &str) -> Json {
    json!({"type": "Service", "key": "key", "value": key})
}
/// The services of the data, by key, as rows of a query give them.
fn keys(rows: &Json, column: &str) -> Vec<String> {
    let rows = rows.as_array().unwrap().iter();
    let mut keys: Vec<String> = rows
        .map(|row| row[column].as_str().unwrap().to_owned())
        .collect();
    keys.sort();
    keys
}

#[test]
fn the_schema_is_described_with_counts_and_the_guide() {
    let body = ok(&tools(), "describe_schema", json!({}));
    let service = &body["node_types"]["Service"];
    assert_eq!(service["nodes"], 4);
    assert_eq!(
        service["properties"],
        json!({"key": "string, unique", "name": "string", "tier": "int, can be missing"})
    );
    let depends = &body["relationship_types"]["DEPENDS_ON"];
    assert_eq!(depends["joins"], json!(["Service -> Service"]));
    assert_eq!(body["guide"], "Edges point from the consumer.");
}

#[test]
fn a_node_is_found_by_a_part_of_its_name() {
    let tools = tools();
    let body = ok(&tools, "find_nodes", json!({"text": "IDENT"}));
    assert_eq!(body["candidates"][0]["keys"], json!({"key": "identity"}));
    assert_eq!(body.get("words"), None);
    let body = ok(&tools, "find_nodes", json!({"text": "identity service"}));
    assert_eq!(body["words"], json!({"identity": 1, "service": 0}));
    assert!(body["hint"].as_str().unwrap().contains("leave out"));
}

#[test]
fn a_query_returns_rows_or_says_why_there_are_none() {
    let tools = tools();
    let query = |mql: &str, params: Json| {
        ok(
            &tools,
            "run_read_query",
            json!({"mql": mql, "params": params}),
        )
    };
    let mql = "find s: Service\nwhere s.key = $key\nfollow s through DEPENDS_ON from c: Service\nshow distinct c.key";
    let body = query(mql, json!({"key": "identity"}));
    let consumers = keys(&body["rows"], "c_key");
    assert!(!consumers.is_empty());
    assert_eq!(body.get("why_empty"), None);
    // With the sign, as in the query, it is the same parameter.
    assert_eq!(
        query(mql, json!({"$key": "identity"}))["rows"],
        body["rows"]
    );

    let body = query(mql, json!({"key": "nobody"}));
    assert_eq!(body["rows"], json!([]));
    let why = body["why_empty"].as_str().unwrap();
    assert!(why.starts_with("Line 2: there is no node"), "{why}");

    let wrong_way = mql.replace(" from c", " to c");
    let body = query(&wrong_way, json!({"key": "identity"}));
    let why = body["why_empty"].as_str().unwrap();
    assert!(
        why.starts_with("Line 3:") && why.contains("In the other direction"),
        "{why}"
    );

    let filtered = "find s: Service\nwhere s.name = \"identity\"\nshow s.key";
    let why = query(filtered, json!({}))["why_empty"].clone();
    assert!(
        why.as_str().unwrap().contains("none of the 4 rows"),
        "{why}"
    );
}

#[test]
fn pages_follow_each_other() {
    let tools = tools();
    let first = "find s: Service\nshow s.key\ntake 3";
    let body = ok(&tools, "run_read_query", json!({"mql": first}));
    assert_eq!(
        (body["rows"].as_array().unwrap().len(), &body["has_more"]),
        (3, &json!(true))
    );
    let next = format!("{first} after $cursor");
    let given = json!({"mql": next, "params": {"cursor": body["cursor"]}});
    let body = ok(&tools, "run_read_query", given);
    assert_eq!(
        (body["rows"].as_array().unwrap().len(), &body["has_more"]),
        (1, &json!(false))
    );
    let distinct = "find s: Service\nshow distinct s.key\ntake 2";
    let body = ok(&tools, "run_read_query", json!({"mql": distinct}));
    assert!(body["hint"].as_str().unwrap().contains("no next page"));
}

/// An agent must not take a page that ended early for all there is.
#[test]
fn a_page_that_ends_early_says_so() {
    let options = manjo_engine::Options {
        examined_edges: 4,
        ..Default::default()
    };
    let folder = std::env::temp_dir().join(format!("manjo-early-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let db = Database::open_with(&folder, options).unwrap();
    let schema = r#"{"format": 1, "nodeTypes": {"T": {}},
        "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    db.push(schema, false).unwrap();
    db.write_tx(|tx| {
        let hub = tx.add_node("T", [])?;
        for _ in 0..6 {
            let near = tx.add_node("T", [])?;
            tx.add_edge("R", hub, near, [])?;
        }
        Ok(())
    })
    .unwrap();
    let tools = Tools::new(Reader::of(db), None);
    let on = |mql: &str, cursor: &Json| json!({"mql": format!("{mql}\ntake 100 after $cursor"), "params": {"cursor": cursor}});
    // Without `take`, as most queries of agents are.
    let all = "find t: T\nfollow t through R to u: T\nshow u._id";
    let body = ok(&tools, "run_read_query", json!({"mql": all}));
    assert_eq!(body["rows"].as_array().unwrap().len(), 4);
    assert!(
        body["hint"].as_str().unwrap().contains("not all rows"),
        "{body}"
    );
    let body = ok(&tools, "run_read_query", on(all, &body["cursor"]));
    assert_eq!(body["rows"].as_array().unwrap().len(), 2);
    assert_eq!((&body["has_more"], body.get("hint")), (&json!(false), None));

    let last = "find t: T\nfollow t through R to u: T\nwhere u._id = \"9\"\nshow u._id";
    let error = refused(&tools, "run_read_query", json!({"mql": last}));
    assert_eq!(error["name"], "budget_exceeded");
    assert!(
        error["hint"].as_str().unwrap().contains("does not say"),
        "{error}"
    );
    let body = ok(&tools, "run_read_query", on(last, &error["cursor"]));
    assert_eq!(
        (&body["rows"], &body["has_more"]),
        (&json!([]), &json!(false))
    );
    assert!(body.get("why_empty").is_none(), "{body}");
    drop(tools);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_error_in_a_query_shows_its_place() {
    let tools = tools();
    let query = |mql: &str| refused(&tools, "run_read_query", json!({"mql": mql}));
    let error = query("find s: Service\nwhere s.kee = \"x\"\nshow s.key");
    assert_eq!(
        (&error["name"], &error["line"]),
        (&json!("unknown_property"), &json!(2))
    );
    assert_eq!(error["text"], "where s.kee = \"x\"");
    let error = query("MATCH (s:Service) RETURN s");
    assert_eq!(error["name"], "cypher_syntax");
    let error = query("write\n  add s: Service\n  set s.key = \"x\", s.name = \"x\"\nend");
    assert_eq!(error["name"], "unsupported_capability");
    let error = refused(&tools, "run_read_query", json!({"query": "x"}));
    assert!(
        error["message"].as_str().unwrap().contains("`mql`"),
        "{error}"
    );
}

#[test]
fn everything_that_is_affected_is_found_and_counted() {
    let tools = tools();
    let request = json!({"start": by_key("identity"), "max_depth": 6,
                         "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}]});
    let body = ok(&tools, "reach", request.clone());
    let results = body["results"].as_array().unwrap();
    assert_eq!(body["total"], results.len());
    assert_eq!(
        (&body["truncated"], &body["complete"]),
        (&json!(false), &json!(true))
    );
    // Without being asked, it says which services they are.
    assert!(
        results
            .iter()
            .all(|found| found["properties"]["key"].is_string())
    );
    assert!(results.iter().all(|found| found.get("path").is_none()));

    let mut one = request.clone();
    one["limit"] = json!(1);
    let body = ok(&tools, "reach", one);
    assert_eq!(
        (&body["total"], &body["truncated"]),
        (&json!(results.len()), &json!(true))
    );
    assert!(body["hint"].as_str().unwrap().contains("Raise `limit`"));
    assert_eq!(body["total_by_type"], json!({"Service": results.len()}));

    let mut paths = request.clone();
    paths["with_paths"] = json!(true);
    let body = ok(&tools, "reach", paths);
    let parts = body["results"][0]["path"]["parts"].as_array().unwrap();
    assert_eq!(parts[0]["properties"]["key"], "identity");
    assert_eq!(parts[1]["type"], "DEPENDS_ON");

    let mut wrong_way = request;
    wrong_way["steps"][0]["direction"] = json!("out");
    let body = ok(&tools, "reach", wrong_way);
    assert_eq!(body["total"], 0);
    assert!(body["hint"].as_str().unwrap().contains("direction"));
}

/// More than 10,000 results were refused before RFC-0011, and nobody learned how many.
#[test]
fn a_very_large_answer_is_counted() {
    let db = Database::open_in_memory().unwrap();
    let schema = r#"{"format": 1,
        "nodeTypes": {"T": {"properties": {"key": {"kind": "string", "unique": true}}}},
        "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}]}}}"#;
    db.push(schema, false).unwrap();
    db.write_tx(|tx| {
        let key = |n: usize| [("key", Value::String(n.to_string()))];
        let hub = tx.add_node("T", key(0))?;
        for n in 1..=10_500 {
            let near = tx.add_node("T", key(n))?;
            tx.add_edge("R", near, hub, [])?;
        }
        Ok(())
    })
    .unwrap();
    let tools = Tools::new(Reader::of(db), None);
    let request = json!({"start": {"type": "T", "key": "key", "value": "0"}, "max_depth": 3,
                         "limit": 5, "steps": [{"direction": "in", "types": ["R"]}]});
    let body = ok(&tools, "reach", request);
    assert_eq!(body["results"].as_array().unwrap().len(), 5);
    assert_eq!(body["total"], 10_500);
    assert_eq!(body["total_by_depth"], json!([0, 10_500]));
    assert!(body.get("total_by_type").is_none());
    assert!(
        body["hint"]
            .as_str()
            .unwrap()
            .contains("5 nearest of 10500")
    );
}

#[test]
fn a_path_reads_from_node_to_edge_to_node() {
    let tools = tools();
    let body = ok(
        &tools,
        "reach",
        json!({"start": by_key("identity"), "max_depth": 6,
        "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}]}),
    );
    let far = body["results"].as_array().unwrap().last().unwrap().clone();
    let request = |start: Json, target: Json| {
        json!({"start": start, "target": target, "max_depth": 6,
               "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}]})
    };
    let target = json!({"id": far["node"]});
    let body = ok(
        &tools,
        "shortest_path",
        request(by_key("identity"), target.clone()),
    );
    assert_eq!(
        (&body["outcome"], &body["path"]["hops"]),
        (&json!("found"), &far["depth"])
    );
    let body = ok(&tools, "shortest_path", request(target, by_key("identity")));
    assert_eq!(
        (&body["outcome"], &body["path"]),
        (&json!("no_path_within_depth"), &Json::Null)
    );
    let error = refused(
        &tools,
        "shortest_path",
        request(by_key("identity"), by_key("nobody")),
    );
    assert_eq!(error["name"], "not_found");
}

#[test]
fn an_edge_on_the_way_can_be_tested() {
    let tools = tools();
    let ask = |name: &str, condition: &str, params: Json| {
        let step = json!({"direction": "in", "types": ["DEPENDS_ON"], "where": condition});
        let mut request = json!({"start": by_key("identity"), "max_depth": 6,
                                 "steps": [step], "params": params});
        if name == "shortest_path" {
            request["target"] = by_key("portal");
        }
        request
    };
    let equal = "e.source = $source";
    let all = json!({"start": by_key("identity"), "max_depth": 6,
                     "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}]});
    let all = ok(&tools, "reach", all)["total"].as_u64().unwrap();
    let right = json!({"source": "manifest"});
    let found = ok(&tools, "reach", ask("reach", equal, right.clone()));
    assert_eq!((&found["total"], all), (&json!(2), 3));
    // With the sign, as in the condition, it is the same parameter.
    let signed = ok(
        &tools,
        "reach",
        ask("reach", equal, json!({"$source": "manifest"})),
    );
    assert_eq!(signed, found);

    // A misspelled value must not look like "nothing is affected".
    let none = ok(
        &tools,
        "reach",
        ask("reach", equal, json!({"source": "manifests"})),
    );
    assert_eq!(none["total"], 0);
    let hint = none["hint"].as_str().unwrap();
    assert!(hint.contains("Without them there are 3"), "{hint}");
    let none = ok(&tools, "shortest_path", ask("shortest_path", equal, right));
    assert_eq!(none["path"], Json::Null);
    let hint = none["hint"].as_str().unwrap();
    assert!(
        hint.contains("Without them there is one of 2 hops"),
        "{hint}"
    );
    let error = refused(&tools, "reach", ask("reach", "e.env = 1", json!({})));
    assert_eq!(error["name"], "unknown_property");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("the condition of step 1"), "{message}");
}

/// The texts that agents read hold two queries and a request. They must be right.
#[test]
fn the_examples_in_the_descriptions_work() {
    let tools = tools();
    let file: Json = serde_json::from_str(DESCRIPTIONS).unwrap();
    let text = |name: &str| {
        let mut all = file["tools"].as_array().unwrap().iter();
        let tool = all.find(|tool| tool["name"] == name).unwrap();
        tool["description"].as_str().unwrap().to_owned()
    };
    let query = text("run_read_query");
    let query = query
        .split("\n\n")
        .find(|part| part.starts_with("find "))
        .unwrap();
    ok(
        &tools,
        "run_read_query",
        json!({"mql": query, "params": {"key": "identity"}}),
    );
    let request = text("reach");
    let request = request.lines().find(|line| line.starts_with('{')).unwrap();
    let request: Json = serde_json::from_str(&request.replace("billing", "identity")).unwrap();
    assert!(ok(&tools, "reach", request)["total"].as_u64() > Some(0));
}

/// An agent reads all of this again with every request, so it must not grow unnoticed.
#[test]
fn the_descriptions_are_short_and_name_every_argument() {
    let tools = tools();
    let file: Json = serde_json::from_str(DESCRIPTIONS).unwrap();
    let text = |json: &Json| json.as_str().unwrap().chars().count();
    let mut size = text(&file["instructions"]);
    for tool in file["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let schema = &tool["inputSchema"];
        size += text(&tool["description"]) + schema.to_string().chars().count();
        assert!(
            !schema.to_string().contains("$ref"),
            "{name} has to stand alone"
        );
        assert!(refused_as_unknown(&tools, name, "other"), "{name}");
        for argument in schema["properties"].as_object().unwrap().keys() {
            let unknown = refused_as_unknown(&tools, name, argument);
            assert!(!unknown, "{name} does not know `{argument}`");
        }
    }
    assert!(size <= 5_800, "{size} characters");
}

/// Whether a tool says that it has no such argument.
fn refused_as_unknown(tools: &Tools, name: &str, argument: &str) -> bool {
    let answer = tools.call(name, &json!({argument: null})).unwrap();
    answer.is_err_and(|error| {
        let message = error["message"].as_str().unwrap();
        message.contains("no argument") || message.contains("has no field")
    })
}

/// What is too long to read is cut by size, and the advice fits that.
#[test]
fn a_long_answer_is_cut_and_says_what_helps() {
    let db = database();
    let identity = Value::String("identity".into());
    let hub = db.snapshot().unwrap().find("Service", "key", &identity);
    let hub = hub.unwrap().unwrap();
    db.write_tx(|tx| {
        for n in 0..1500 {
            let key = Value::String(format!("{n:04}{}", "x".repeat(100)));
            let node = tx.add_node("Service", [("key", key.clone()), ("name", key)])?;
            let given = [
                ("environment", Value::String("prod".into())),
                ("source", Value::String("test".into())),
                ("observed_at_ms", Value::Int(1)),
            ];
            tx.add_edge("DEPENDS_ON", node, hub, given)?;
        }
        Ok(())
    })
    .unwrap();
    let tools = Tools::new(Reader::of(db), None);
    let mut request = json!({"start": by_key("identity"), "max_depth": 6, "limit": 1000,
                             "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}]});
    let body = ok(&tools, "reach", request.clone());
    let shown = body["results"].as_array().unwrap().len();
    assert!(
        body.to_string().len() < 70_000 && (100..1000).contains(&shown),
        "{shown}"
    );
    assert!(body["total"].as_u64() > Some(1500) && body["truncated"] == true);
    assert!(
        body["hint"].as_str().unwrap().contains("too long"),
        "{}",
        body["hint"]
    );
    request["with_paths"] = json!(true);
    let body = ok(&tools, "reach", request);
    assert!(
        body["hint"]
            .as_str()
            .unwrap()
            .contains("Leave out the paths")
    );
    let mql = "find s: Service\nshow s.key, s.name\ntake 1000";
    let error = refused(&tools, "run_read_query", json!({"mql": mql}));
    assert_eq!(error["name"], "budget_exceeded");
}

/// A small generator, so that a failure can be repeated.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
    fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
        from[self.roll(from.len() as u64) as usize]
    }
}

fn junk(dice: &mut Dice, depth: u64) -> Json {
    match dice.roll(if depth == 0 { 6 } else { 8 }) {
        0 => json!(null),
        1 => json!(dice.roll(3) == 0),
        2 => json!(dice.roll(40) as i64 - 3),
        3 => json!(0.5),
        4 | 5 => json!(dice.pick(&[
            "Service",
            "key",
            "identity",
            "in",
            "DEPENDS_ON",
            "",
            "é\"\n",
            "1"
        ])),
        6 => (0..dice.roll(4)).map(|_| junk(dice, depth - 1)).collect(),
        _ => {
            let names = [
                "id",
                "type",
                "key",
                "value",
                "direction",
                "types",
                "nodes",
                "Service",
            ];
            let all = (0..dice.roll(4)).map(|_| {
                let name = dice.pick(&names).to_owned();
                (name, junk(dice, depth - 1))
            });
            Json::Object(all.collect())
        }
    }
}

/// Whatever an agent sends: no panic, and not one stored byte changes.
#[test]
fn ten_thousand_random_calls_change_nothing() {
    let database = database();
    let bytes = |database: &Database| -> Vec<(Vec<u8>, Vec<u8>)> {
        let read = database.store().read().unwrap();
        let all = read.range(&[], None).unwrap().map(|entry| {
            let (key, value) = entry.unwrap();
            (key.as_ref().to_vec(), value.as_ref().to_vec())
        });
        all.collect()
    };
    let before = bytes(&database);
    let database = std::sync::Arc::new(database);
    let tools = Tools::new(Reader::shared(database.clone()), None);
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let names = [
        "describe_schema",
        "find_nodes",
        "run_read_query",
        "reach",
        "shortest_path",
    ];
    let fields = [
        "mql",
        "params",
        "text",
        "in",
        "limit",
        "start",
        "target",
        "steps",
        "finish",
        "ends_at",
        "max_depth",
        "min_depth",
        "with_paths",
        "show",
    ];
    let conditions = [
        "e.environment = \"prod\"",
        "e._id != $x",
        "e.environment is missing",
        "e.x = 1",
        "",
    ];
    let documents = [
        "find s: Service\nshow s.key",
        "find s: Service\nfollow s through DEPENDS_ON to t: Service\nshow t.key\ntake 2",
        "write\n  add s: Service\n  set s.key = \"new\", s.name = \"new\"\nend",
        "write\n  node s: Service by key = \"identity\"\n  remove node s with edges\nend",
        "find",
    ];
    let start = json!({"type": "Service", "key": "key", "value": "identity"});
    let steps = json!([{"direction": "in", "types": ["DEPENDS_ON"]}]);
    let (mut answered, mut refused) = (0, 0);
    for _ in 0..10_000 {
        let name = dice.pick(&names);
        // Most calls make some sense, and then one or two things in some of them change.
        let mut given = match (dice.roll(4).min(1), name) {
            (1, "run_read_query") => json!({"mql": dice.pick(&documents)}),
            (1, "find_nodes") => json!({"text": dice.pick(&["identity", "a", "web x"])}),
            (1, "reach") => {
                let mut request = json!({"start": start, "steps": steps, "max_depth": 3});
                if dice.roll(2) == 0 {
                    request["steps"][0]["where"] = json!(dice.pick(&conditions));
                }
                request
            }
            (1, "shortest_path") => {
                json!({"start": start, "target": start, "steps": steps, "max_depth": 3})
            }
            _ => json!({}),
        };
        for _ in 0..dice.roll(4).saturating_sub(1) {
            given[dice.pick(&fields)] = junk(&mut dice, 2);
        }
        match tools.call(name, &given).unwrap() {
            Ok(_) => answered += 1,
            Err(error) => {
                assert_ne!(error["name"], "internal", "{name} {given}");
                assert!(
                    error["message"]
                        .as_str()
                        .is_some_and(|text| !text.is_empty())
                );
                refused += 1;
            }
        }
    }
    assert!(
        answered > 3_000 && refused > 3_000,
        "{answered} answered, {refused} refused"
    );
    assert_eq!(bytes(&database), before);
}
