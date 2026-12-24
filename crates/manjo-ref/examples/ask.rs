//! Answers requests on one fixture, so that a program in another language can
//! use the reference evaluator without loading the data each time.
//!
//! ```text
//! cargo run -p manjo-ref --example ask -- <fixture-directory> [--records n] [--edges n] [--seconds n]
//! ```
//!
//! Each line of standard input is `{"query": "…", "params": {…}}`,
//! `{"reach": {…}}`, or `{"shortest_path": {…}}`. Each line of standard output
//! is the response, or `{"error": {"name": …, "message": …}}`.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use manjo_core::{Catalog, parse_strict, value_from_json};
use manjo_ref::{Database, Limits};
use serde_json::{Value as Json, json};

fn main() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().ok_or("give a fixture directory")?;
    let mut limits = Limits::default();
    let mut seconds = 10;
    while let Some(name) = arguments.next() {
        let value = arguments.next().and_then(|v| v.parse::<u32>().ok());
        let value = value.ok_or_else(|| format!("`{name}` needs a number"))?;
        match name.as_str() {
            "--records" => limits.records = value as usize,
            "--edges" => limits.examined_edges = value.into(),
            "--seconds" => seconds = value.into(),
            _ => return Err(format!("unknown option `{name}`")),
        }
    }
    let read = |name: &str| {
        let path = Path::new(&folder).join(name);
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let catalog =
        Catalog::from_schema_document(&read("schema.json")?).map_err(|e| e.to_string())?;
    let data = Database::load(catalog, [0; 16], &read("data.jsonl")?);
    let database = data.map_err(|e| e.to_string())?;

    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        limits.deadline = Some(Instant::now() + Duration::from_secs(seconds));
        let response = answer(&database, &line, limits)
            .unwrap_or_else(|(name, message)| json!({"error": {"name": name, "message": message}}));
        writeln!(out, "{response}").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn answer(database: &Database, line: &str, limits: Limits) -> Result<Json, (&'static str, String)> {
    let request = parse_strict(line).map_err(|e| ("invalid_request", e.to_string()))?;
    if let Some(reach) = request.get("reach") {
        let found = database.reach(reach, limits);
        return found.map_err(|e| (e.name, e.message));
    }
    if let Some(shortest) = request.get("shortest_path") {
        let found = database.shortest_path(shortest, limits);
        return found.map_err(|e| (e.name, e.message));
    }
    let query = request["query"].as_str();
    let query = query.ok_or(("invalid_request", "no request".to_owned()))?;
    let mut params = BTreeMap::new();
    for (name, value) in request["params"].as_object().into_iter().flatten() {
        let value = value_from_json(value).map_err(|e| ("invalid_value", e.to_string()))?;
        params.insert(name.clone(), Some(value));
    }
    let page = database.read(query, &params, limits);
    page.map(|page| page.to_json())
        .map_err(|d| (d.code.name(), d.render(query)))
}
