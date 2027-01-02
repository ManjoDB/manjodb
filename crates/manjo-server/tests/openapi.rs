//! What the server takes and gives, against `spec/protocol/openapi.json`.

mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use common::*;
use manjo_server::{Limits, Role};
use serde_json::{Value as Json, json};

/// A file of the contract, and what its schemas refer to. It knows as much of JSON
/// Schema as these files use, and refuses the rest.
struct File {
    json: Json,
    name: String,
}

fn open(name: &str) -> File {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../spec")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    File {
        json: serde_json::from_str(&text).unwrap(),
        name: name.to_owned(),
    }
}

impl File {
    /// What is wrong with a value, if anything is.
    fn check(&self, schema: &Json, value: &Json, at: &str) -> Result<(), String> {
        let wrong = |what: String| Err(format!("{at}: {what}, and it is {value}"));
        for (key, rule) in schema.as_object().unwrap() {
            match key.as_str() {
                "$ref" => {
                    let (file, place) = rule
                        .as_str()
                        .unwrap()
                        .split_once('#')
                        .unwrap_or((rule.as_str().unwrap(), ""));
                    let other = match file {
                        "" => None,
                        file => Some(open(file.trim_start_matches("../"))),
                    };
                    let file = other.as_ref().unwrap_or(self);
                    let found = file.json.pointer(place);
                    let found = found.unwrap_or_else(|| panic!("{}: nothing at {rule}", self.name));
                    file.check(found, value, at)?;
                }
                "type" => {
                    let names = rule
                        .as_array()
                        .cloned()
                        .unwrap_or_else(|| vec![rule.clone()]);
                    let fits = names.iter().any(|name| match name.as_str().unwrap() {
                        "object" => value.is_object(),
                        "array" => value.is_array(),
                        "string" => value.is_string(),
                        "boolean" => value.is_boolean(),
                        "integer" => value.is_i64() || value.is_u64(),
                        "null" => value.is_null(),
                        other => panic!("type {other}"),
                    });
                    if !fits {
                        return wrong(format!("it should be {rule}"));
                    }
                }
                "required" => {
                    for name in rule.as_array().unwrap() {
                        if value.is_object() && value.get(name.as_str().unwrap()).is_none() {
                            return wrong(format!("{name} is missing"));
                        }
                    }
                }
                "properties" => {
                    for (name, rule) in rule.as_object().unwrap() {
                        if let Some(value) = value.get(name) {
                            self.check(rule, value, &format!("{at}.{name}"))?;
                        }
                    }
                }
                "additionalProperties" => {
                    let known = schema["properties"].as_object();
                    for (name, value) in value.as_object().into_iter().flatten() {
                        if known.is_some_and(|known| known.contains_key(name)) {
                            continue;
                        }
                        match rule {
                            Json::Bool(false) => return wrong(format!("nobody knows `{name}`")),
                            Json::Bool(true) => {}
                            rule => self.check(rule, value, &format!("{at}.{name}"))?,
                        }
                    }
                }
                "items" => {
                    for (n, value) in value.as_array().into_iter().flatten().enumerate() {
                        self.check(rule, value, &format!("{at}[{n}]"))?;
                    }
                }
                "enum" if !rule.as_array().unwrap().contains(value) => {
                    return wrong(format!("it should be one of {rule}"));
                }
                "const" if rule != value => return wrong(format!("it should be {rule}")),
                "anyOf" | "oneOf" => {
                    let all = rule.as_array().unwrap().iter();
                    let fits = all
                        .filter(|rule| self.check(rule, value, at).is_ok())
                        .count();
                    if fits == 0 || key == "oneOf" && fits > 1 {
                        return wrong(format!("it fits {fits} of {rule}"));
                    }
                }
                "maxItems"
                    if value
                        .as_array()
                        .is_some_and(|v| v.len() as u64 > rule.as_u64().unwrap()) =>
                {
                    return wrong("it is too long".to_owned());
                }
                "minItems"
                    if value
                        .as_array()
                        .is_some_and(|v| (v.len() as u64) < rule.as_u64().unwrap()) =>
                {
                    return wrong("it is too short".to_owned());
                }
                "minimum" if value.as_i64().is_some_and(|v| v < rule.as_i64().unwrap()) => {
                    return wrong("it is too small".to_owned());
                }
                "maximum" if value.as_i64().is_some_and(|v| v > rule.as_i64().unwrap()) => {
                    return wrong("it is too large".to_owned());
                }
                // For people, or not worth a parser here.
                "enum" | "const" | "maxItems" | "minItems" | "minimum" | "maximum"
                | "description" | "default" | "title" | "$schema" | "$comment" | "$defs"
                | "pattern" | "minLength" | "maxLength" | "uniqueItems" => {}
                other => panic!("{}: this test does not know `{other}`", self.name),
            }
        }
        Ok(())
    }
}

#[test]
fn the_server_does_what_the_description_says() {
    let file = open("protocol/openapi.json");
    let place = Place::new(Limits::default());
    let node = |name: &str| json!({"type": "Service", "key": "name", "value": name});
    let calls = json!([{"direction": "in", "types": ["CALLS"]}]);
    let all = "find s: Service\nfollow s through CALLS to t: Service\nshow s._id, t.name";
    let id = request(1);
    let asked = format!("/v1/writes/{id}");
    // A request to each address, with every field that there is, and the answers.
    let every = [
        ("/v1/health", Json::Null),
        ("/v1/capabilities", Json::Null),
        ("/v1/schema", Json::Null),
        (
            "/v1/query",
            json!({"mql": format!("{all}\ntake 5"), "params": {}, "timeout_ms": 5000, "max_examined_edges": 50}),
        ),
        (
            "/v1/count",
            json!({"mql": all, "params": {}, "timeout_ms": 5000, "max_examined_edges": 5000}),
        ),
        ("/v1/validate", json!({"mql": all, "timeout_ms": 5000})),
        ("/v1/explain", json!({"mql": all, "timeout_ms": 5000})),
        (
            "/v1/paths/reach",
            json!({"start": node("hub"), "steps": calls, "finish": calls[0], "ends_at": [1, "finish"],
            "max_depth": 4, "show": {"nodes": {"Service": ["name"]}}, "include_start": true, "nearest": 9, "params": {},
            "timeout_ms": 5000, "max_examined_edges": 90000}),
        ),
        (
            "/v1/paths/shortest",
            json!({"start": node("hub"), "target": node("s3"), "steps": calls, "max_depth": 4,
            "min_depth": 1, "timeout_ms": 5000, "max_examined_edges": 90000}),
        ),
        (
            "/v1/nodes/find",
            json!({"text": "hu", "in": {"Service": ["name"]}, "limit": 3, "show": {"Service": ["name"]}, "timeout_ms": 5000}),
        ),
        (
            "/v1/write",
            json!({"request_id": id, "params": {"name": "new"}, "dry_run": false, "timeout_ms": 5000,
            "mql": "write\n  add s: Service\n  set s.name = $name\n  show s._id\nend"}),
        ),
        (
            "/v1/sync",
            json!({"request_id": request(2), "dry_run": false, "timeout_ms": 5000, "remove_others": false,
                "nodes": {"Service": {"key": "name", "rows": [{"name": "listed"}]}},
                "edges": {"CALLS": {"from": {"type": "Service", "key": "name"},
                    "to": {"type": "Service", "key": "name"},
                    "rows": [{"from": "listed", "to": "hub", "properties": {}}]}}}),
        ),
        ("/v1/writes/{request_id}", Json::Null),
    ];
    let paths = file.json["paths"].as_object().unwrap();
    let described: BTreeSet<&str> = paths.keys().map(String::as_str).collect();
    assert_eq!(described, every.iter().map(|(path, _)| *path).collect());
    let reader = manjo_server::create(&place.folder, "described", Role::Reader).unwrap();
    std::thread::sleep(Duration::from_secs(1));

    for (path, body) in &every {
        let real = if path.contains('{') { &asked } else { *path };
        let methods = paths[*path].as_object().unwrap();
        let (method, operation) = methods.iter().next().unwrap();
        assert_eq!(methods.len(), 1);
        let method = method.to_uppercase();
        let text = (!body.is_null()).then(|| body.to_string());
        let answer = |token: &str, text: Option<&str>| {
            let (status, answer) = place.send(&method, real, token, text);
            let response = &operation["responses"][status.to_string()];
            assert!(!response.is_null(), "{path} may give {status}: {answer}");
            let response = match response["$ref"].as_str() {
                Some(at) => file.json.pointer(at.trim_start_matches('#')).unwrap(),
                None => response,
            };
            let schema = &response["content"]["application/json"]["schema"];
            file.check(schema, &answer, path).unwrap();
            (status, answer)
        };
        if let Some(schema) = operation.pointer("/requestBody/content/application~1json/schema") {
            file.check(schema, body, path).unwrap();
        }
        let (status, given) = answer(&place.writer, text.as_deref());
        assert_eq!(status, 200, "{path}: {given}");

        // The other method, no token, and a role that is too low.
        let other = if method == "GET" { "POST" } else { "GET" };
        assert_eq!(
            place.send(other, real, &place.writer, text.as_deref()).0,
            405,
            "{path}"
        );
        let role = operation["x-role"].as_str().unwrap();
        assert_eq!(
            answer("manjo_wrong", text.as_deref()).0,
            if role == "none" { 200 } else { 401 }
        );
        assert_eq!(
            answer(&reader, text.as_deref()).0,
            if role == "writer" { 403 } else { 200 }
        );

        // A field that nobody knows, one that is missing, and one that is no such thing.
        if let Some(fields) = body.as_object() {
            let mut fresh = body.clone();
            // The ID was used above, and that would be another mistake.
            if fields.contains_key("request_id") {
                fresh["request_id"] = json!(request(50));
            }
            let mut more = fresh.clone();
            more["surprise"] = json!(1);
            assert_eq!(
                answer(&place.writer, Some(&more.to_string())).0,
                400,
                "{path}"
            );
            for name in fields.keys() {
                let mut wrong = fresh.clone();
                wrong[name] = json!([[]]);
                let (status, _) = answer(&place.writer, Some(&wrong.to_string()));
                assert!(
                    status == 400,
                    "{path} takes anything for `{name}`: {status}"
                );
            }
        }
    }

    // Answers that do not come by themselves.
    let unused = format!("/v1/writes/{}", request(9));
    for (path, real, body, wanted, holds) in [
        (
            "/v1/query",
            "",
            json!({"mql": format!("{all}\ntake 1000"), "max_examined_edges": 7}),
            200,
            ("/page/stopped_by", json!("examined_edges")),
        ),
        (
            "/v1/query",
            "",
            json!({"mql": "find s: Service\nshow s.name\ntake 1000"}),
            200,
            ("/page/stopped_by", Json::Null),
        ),
        (
            "/v1/query",
            "",
            json!({"mql": "find s: Service\nshow distinct s.name\ntake 3"}),
            200,
            ("/page/continuation", json!("unsupported_distinct")),
        ),
        (
            "/v1/query",
            "",
            json!({"mql": all.replace("show", "where t.name = \"s49\"\nshow"), "max_examined_edges": 2}),
            422,
            ("/error/name", json!("budget_exceeded")),
        ),
        (
            "/v1/validate",
            "",
            json!({"mql": "find s: Nobody\nshow s._id"}),
            400,
            ("/error/spans/0/start/line", json!(1)),
        ),
        (
            "/v1/paths/shortest",
            "",
            json!({"start": node("s3"), "target": node("s9"), "steps": calls, "max_depth": 2}),
            200,
            ("/outcome", json!("no_path_within_depth")),
        ),
        (
            "/v1/paths/reach",
            "",
            json!({"start": node("nobody"), "steps": calls, "max_depth": 2}),
            422,
            ("/error/name", json!("not_found")),
        ),
        (
            "/v1/nodes/find",
            "",
            json!({"text": "nothing like this"}),
            200,
            ("/total", json!(0)),
        ),
        (
            "/v1/write",
            "",
            json!({"mql": "write\n  add s: Service\n  set s.name = \"dry\"\nend", "dry_run": true}),
            200,
            ("/ids_provisional", json!(true)),
        ),
        (
            "/v1/write",
            "",
            json!({"request_id": id, "mql": "write\n  add s: Service\n  set s.name = \"other\"\nend"}),
            409,
            ("/error/name", json!("idempotency_conflict")),
        ),
        (
            "/v1/writes/{request_id}",
            unused.as_str(),
            Json::Null,
            200,
            ("/state", json!("not_committed")),
        ),
        (
            "/v1/writes/{request_id}",
            "/v1/writes/no-id",
            Json::Null,
            200,
            ("/state", json!("unknown")),
        ),
    ] {
        let real = if real.is_empty() { path } else { real };
        let (method, operation) = paths[path].as_object().unwrap().iter().next().unwrap();
        let text = (!body.is_null()).then(|| body.to_string());
        let (status, given) =
            place.send(&method.to_uppercase(), real, &place.writer, text.as_deref());
        assert_eq!(status, wanted, "{path}: {given}");
        assert_eq!(given.pointer(holds.0), Some(&holds.1), "{path}: {given}");
        let response = &operation["responses"][status.to_string()];
        let response = match response["$ref"].as_str() {
            Some(at) => file.json.pointer(at.trim_start_matches('#')).unwrap(),
            None => response,
        };
        let schema = &response["content"]["application/json"]["schema"];
        file.check(schema, &given, path).unwrap();
    }
}
