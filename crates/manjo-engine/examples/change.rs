//! Applies one write under a request ID. The test server in `bench/agents/change` uses
//! it, because `manjo mcp` only reads and `manjo run` makes up an ID each time.
//!
//! ```text
//! cargo run -p manjo-engine --example change -- <database-folder>
//! ```
//!
//! Standard input is `{"request_id": "…", "mql": "…", "params": {…}}`. Standard output is
//! the receipt, or `{"error": {"name": …, "message": …, "line": …, "outcome": …}}`.

use manjo_core::{parse_strict, value_from_json};
use manjo_engine::{Database, Parameters};
use serde_json::{Value as Json, json};

fn main() -> Result<(), String> {
    let folder = std::env::args().nth(1).ok_or("give a database folder")?;
    if !std::path::Path::new(&folder).join("data.redb").is_file() {
        return Err(format!("{folder} holds no database"));
    }
    let given = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
    let given = parse_strict(&given).map_err(|e| e.to_string())?;
    let (Some(id), Some(mql)) = (given["request_id"].as_str(), given["mql"].as_str()) else {
        return Err("give `request_id` and `mql`".to_owned());
    };
    let mut params = Parameters::new();
    let mut wrong = None;
    for (name, value) in given["params"].as_object().into_iter().flatten() {
        match value_from_json(value) {
            Ok(value) => drop(params.insert(name.clone(), Some(value))),
            Err(error) => wrong = Some(format!("`{name}`: {error}")),
        }
    }
    let answer: Json = match wrong {
        Some(message) => json!({"error": {"name": "invalid_value", "message": message,
                                          "outcome": "not_committed"}}),
        None => {
            let db = Database::open(&folder).map_err(|e| e.to_string())?;
            match db.write_once(id, mql, &params) {
                Ok(receipt) => receipt.to_json(),
                Err(error) => {
                    let line = error
                        .span
                        .map(|span| manjo_mql::position(mql, span.start).0);
                    json!({"error": {"name": error.code.name(), "message": error.message,
                                     "line": line, "outcome": error.outcome.name()}})
                }
            }
        }
    };
    println!("{answer}");
    Ok(())
}
