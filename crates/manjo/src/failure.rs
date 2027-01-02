//! Why a command did not finish, and the exit code for it (plan §14.4).

use std::fmt;
use std::sync::LazyLock;

use manjo_core::{CatalogError, SchemaError};
use manjo_engine::Error;
use manjo_mql::{Diagnostic, Span, position};
use serde_json::{Value as Json, json};

/// Every error, with its category.
static REGISTRY: LazyLock<Json> = LazyLock::new(|| {
    let registry = include_str!("../../../spec/errors.json");
    serde_json::from_str(registry).expect("the registry is JSON")
});

/// Something is wrong with the command: its arguments, or a file it names.
pub(crate) const USAGE: u8 = 1;
const DOCUMENT: u8 = 2;
const DATA: u8 = 3;
const LOGIN: u8 = 4;
const BUDGET: u8 = 5;
const UNKNOWN: u8 = 6;
/// A database or a copy of one is damaged.
pub(crate) const INTEGRITY: u8 = 7;
const STORAGE: u8 = 8;
pub(crate) const INTERNAL: u8 = 10;

/// Why a command did not finish.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The arguments make no sense.
    Usage(String),
    /// The command ran and failed.
    Failed(Fault),
}

#[derive(Debug)]
pub(crate) struct Fault {
    pub exit: u8,
    /// For people.
    pub message: String,
    /// The body of RFC-0005 §4, for an error that has a code.
    pub body: Option<Json>,
}

/// A failure without a code of its own, such as a file that is not there.
pub(crate) fn failed(message: impl fmt::Display) -> Failure {
    Failure::Failed(Fault {
        exit: USAGE,
        message: message.to_string(),
        body: None,
    })
}

fn exit_code(name: &str, category: &str) -> u8 {
    match (name, category) {
        // Nobody knows any more whether it ran.
        ("request_expired", _) => UNKNOWN,
        (_, "syntax" | "unsupported" | "binding" | "type") => DOCUMENT,
        (_, "constraint" | "requirement_failed" | "not_found" | "conflict") => DATA,
        (_, "idempotency_conflict") => DATA,
        (_, "auth") => LOGIN,
        (_, "budget" | "overloaded" | "writer_busy" | "cancelled") => BUDGET,
        (_, "storage") => STORAGE,
        _ => INTERNAL,
    }
}

/// An error of the registry. `message` is without its code.
fn coded(name: &str, message: &str, outcome: &str, at: Option<(&str, Span)>) -> Fault {
    let all = REGISTRY["errors"].as_array().into_iter().flatten();
    let known = all.into_iter().find(|error| error["name"] == name);
    let known = known.cloned().unwrap_or_default();
    let category = known["category"].as_str().unwrap_or("internal");
    let mut spans = Vec::new();
    let mut place = String::new();
    if let Some((source, span)) = at {
        let [start, end] = [span.start, span.end].map(|offset| {
            let (line, column) = position(source, offset);
            json!({"line": line, "column": column, "offset": offset})
        });
        place = format!(" line {}, col {}", start["line"], start["column"]);
        spans.push(json!({"start": start, "end": end}));
    }
    let code = known["code"].as_str().unwrap_or("P0008");
    Fault {
        exit: exit_code(name, category),
        message: format!("MANJO-{code}{place}: {message}"),
        body: Some(json!({"error": {
            "code": code,
            "name": name,
            "category": category,
            "message": message,
            "retryable": known["retryable"],
            "commit_outcome": outcome,
            "spans": spans,
            "details": {},
        }})),
    }
}

/// An error of the engine, perhaps in this document.
pub(crate) fn refused(source: Option<&str>) -> impl Fn(Error) -> Failure + '_ {
    move |error| {
        let at = source.zip(error.span);
        let name = error.code.name();
        let mut fault = coded(name, &error.message, error.outcome.name(), at);
        if let Some(cursor) = &error.cursor {
            fault.message += &format!(
                "\nTo go on, put `after $cursor` behind the `take` of the query, or `take 100 after $cursor` at its end, and add --param cursor={cursor}"
            );
            if let Some(body) = &mut fault.body {
                body["error"]["details"] = json!({"cursor": cursor});
            }
        }
        Failure::Failed(fault)
    }
}

/// The same, for a command that is about whether something is damaged.
pub(crate) fn damaged(error: Error) -> Failure {
    match refused(None)(error) {
        Failure::Failed(mut fault) => {
            let is_corrupt = fault.body.as_ref();
            let is_corrupt = is_corrupt.is_some_and(|body| body["error"]["name"] == "corrupt");
            if is_corrupt {
                fault.exit = INTEGRITY;
            }
            Failure::Failed(fault)
        }
        other => other,
    }
}

/// An error of the front end or of `manjo-ref`, in this document.
pub(crate) fn diagnosed(source: &str) -> impl Fn(Diagnostic) -> Failure + '_ {
    move |found| {
        let at = Some((source, found.span));
        let name = found.code.name();
        Failure::Failed(coded(name, &found.message, "not_committed", at))
    }
}

/// An error of the engine about this file.
pub(crate) fn refused_file(file: impl fmt::Display) -> impl Fn(Error) -> Failure {
    move |error| {
        let message = format!("{file}: {}", error.message);
        refused(None)(Error { message, ..error })
    }
}

/// An error of a path request to `manjo-ref`.
pub(crate) fn no_path(error: manjo_ref::PathError) -> Failure {
    Failure::Failed(coded(error.name, &error.message, "not_applicable", None))
}

pub(crate) fn no_schema(file: impl fmt::Display) -> impl Fn(SchemaError) -> Failure {
    move |error| {
        let message = format!("{file}: {error}");
        let name = "invalid_schema_document";
        Failure::Failed(coded(name, &message, "not_applicable", None))
    }
}

/// An error of a migration, or of the schema that somebody wants, in this file.
pub(crate) fn no_change(file: impl fmt::Display) -> impl Fn(CatalogError) -> Failure {
    move |error| {
        let message = format!("{file}: {}", error.message);
        let name = error.code.name();
        Failure::Failed(coded(name, &message, "not_applicable", None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Some of them cannot come up yet: there are no logins, and a command never sends
    /// a write twice.
    #[test]
    fn every_error_has_its_exit_code() {
        let exit = |name| coded(name, "", "", None).exit;
        for (name, code) in [
            ("syntax_error", 2),
            ("unsupported_capability", 2),
            ("unknown_type", 2),
            ("missing_parameter", 2),
            ("invalid_schema_document", 2),
            ("not_found", 3),
            ("unique_violation", 3),
            ("requirement_failed", 3),
            ("checksum_mismatch", 3),
            ("idempotency_conflict", 3),
            ("forbidden", 4),
            ("budget_exceeded", 5),
            ("deadline_exceeded", 5),
            ("writer_busy", 5),
            ("overloaded", 5),
            ("request_expired", 6),
            ("storage_full", 8),
            ("corrupt", 8),
            ("internal", 10),
            ("something new", 10),
        ] {
            assert_eq!(exit(name), code, "{name}");
        }
        for error in REGISTRY["errors"].as_array().unwrap() {
            let name = error["name"].as_str().unwrap();
            let internal = exit(name) == INTERNAL;
            assert_eq!(internal, name == "internal", "{name} has no exit code");
        }
    }
}
