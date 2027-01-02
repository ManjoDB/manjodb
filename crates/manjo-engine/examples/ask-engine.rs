//! Answers requests on one database, so that a program in another language can use the
//! engine without a server. The example `ask` of `manjo-ref` does the same.
//!
//! ```text
//! cargo run -p manjo-engine --example ask-engine -- <database-folder> [--edges n] [--seconds n] [--megabytes n]
//! ```
//!
//! Each line of standard input is `{"query": "…", "params": {…}}`,
//! `{"reach": {…}}`, or `{"shortest_path": {…}}`. Each line of standard output
//! is the response, or `{"error": {"name": …, "message": …, "cursor": …}}`.

use std::io::{BufRead, Write};
use std::time::Duration;

use manjo_core::{parse_strict, value_from_json};
use manjo_engine::{Database, Options, Parameters};
use serde_json::{Value as Json, json};

fn main() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().ok_or("give a database folder")?;
    let mut options = Options::default();
    while let Some(name) = arguments.next() {
        let value = arguments.next().and_then(|v| v.parse::<u32>().ok());
        let value = value.ok_or_else(|| format!("`{name}` needs a number"))?;
        match name.as_str() {
            "--edges" => {
                options.examined_edges = value.into();
                options.counted_edges = options.counted_edges.max(value.into());
            }
            "--seconds" => options.read_time = Duration::from_secs(value.into()),
            "--megabytes" => options.output_bytes = (value as usize) << 20,
            _ => return Err(format!("unknown option `{name}`")),
        }
    }
    if !std::path::Path::new(&folder).join("data.redb").is_file() {
        return Err(format!("{folder} holds no database"));
    }
    let database = Database::open_with(&folder, options).map_err(|e| e.to_string())?;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let response = answer(&database, &line).unwrap_or_else(|refused| refused);
        writeln!(out, "{response}").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn answer(database: &Database, line: &str) -> Result<Json, Json> {
    let invalid =
        |name: &str, message: String| json!({"error": {"name": name, "message": message}});
    let request = parse_strict(line).map_err(|e| invalid("invalid_request", e.to_string()))?;
    let refused = |error: manjo_engine::Error| json!({"error": {"name": error.code.name(), "message": error.to_string(), "cursor": error.cursor}});
    if let Some(reach) = request.get("reach") {
        return database.reach(reach).map_err(refused);
    }
    if let Some(shortest) = request.get("shortest_path") {
        return database.shortest_path(shortest).map_err(refused);
    }
    let query = request["query"].as_str();
    let query = query.ok_or_else(|| invalid("invalid_request", "no request".to_owned()))?;
    let mut params = Parameters::new();
    for (name, value) in request["params"].as_object().into_iter().flatten() {
        let value = value_from_json(value).map_err(|e| invalid("invalid_value", e.to_string()))?;
        params.insert(name.clone(), Some(value));
    }
    let page = database.query(query, &params).map_err(refused)?;
    Ok(page.to_json())
}
