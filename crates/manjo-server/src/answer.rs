//! Answers and errors as RFC-0005 has them.

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::{HeaderValue, Response, StatusCode, header};
use manjo_engine::{Error, Outcome};
use manjo_mql::{Span, position};
use serde_json::{Value as Json, json};

/// Every error, with its category and whether it is worth trying again.
static REGISTRY: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../spec/errors.json")).expect("a test reads the file")
});

/// What is sent back.
#[derive(Debug)]
pub(crate) struct Answer {
    pub status: StatusCode,
    pub body: Json,
    /// The name of the error, for the log.
    pub error: Option<&'static str>,
}

/// An error that the server itself finds, or passes on from the engine.
#[derive(Debug)]
pub(crate) struct Fault {
    name: &'static str,
    message: String,
    outcome: Outcome,
    spans: Json,
    details: Json,
    status: Option<StatusCode>,
}

impl Fault {
    /// An error before anything was done.
    pub fn new(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            name,
            message: message.into(),
            outcome: Outcome::NotApplicable,
            spans: json!([]),
            details: json!({}),
            status: None,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }

    /// Too many others. Nothing was done.
    pub fn overloaded(message: &str) -> Self {
        Self {
            details: json!({"retry_after_ms": 100}),
            ..Self::new("overloaded", message)
        }
    }

    /// A mistake in ManjoDB itself.
    pub fn internal(writes: bool) -> Self {
        Self {
            outcome: match writes {
                true => Outcome::Unknown,
                false => Outcome::NotApplicable,
            },
            ..Self::new("internal", "a mistake in ManjoDB")
        }
    }

    pub fn with_status(self, status: StatusCode) -> Self {
        Self {
            status: Some(status),
            ..self
        }
    }

    /// For an error before a write: the client can rely on it that nothing has changed.
    pub fn of_write(self) -> Self {
        Self {
            outcome: match self.outcome {
                Outcome::NotApplicable if self.name != "corrupt" => Outcome::NotCommitted,
                outcome => outcome,
            },
            ..self
        }
    }

    /// An error of the engine, perhaps in this document.
    pub fn of(error: Error, mql: Option<&str>) -> Self {
        let place = |(source, span): (&str, Span)| {
            let [start, end] = [span.start, span.end].map(|offset| {
                let (line, column) = position(source, offset);
                json!({"line": line, "column": column, "offset": offset})
            });
            json!([{"start": start, "end": end}])
        };
        let name = error.code.name();
        let details = match (&error.cursor, name) {
            (Some(cursor), _) => json!({"cursor": cursor}),
            (None, "writer_busy" | "overloaded") => json!({"retry_after_ms": 100}),
            (None, _) => json!({}),
        };
        Self {
            name,
            message: error.message,
            outcome: error.outcome,
            spans: mql.zip(error.span).map_or_else(|| json!([]), place),
            details,
            status: None,
        }
    }

    pub fn answer(self, request_id: Option<&str>) -> Answer {
        let all = REGISTRY["errors"].as_array().into_iter().flatten();
        let known = all.into_iter().find(|error| error["name"] == self.name);
        let known = known.cloned().unwrap_or_default();
        let category = known["category"].as_str().unwrap_or("internal");
        let status = self.status.unwrap_or_else(|| status(self.name, category));
        let body = json!({"error": {
            "code": known["code"],
            "name": self.name,
            "category": category,
            "message": self.message,
            "retryable": known["retryable"],
            "commit_outcome": self.outcome.name(),
            "request_id": request_id,
            "spans": self.spans,
            "details": self.details,
        }});
        Answer {
            status,
            body,
            error: Some(self.name),
        }
    }
}

/// RFC-0005 §4.1.
fn status(name: &str, category: &str) -> StatusCode {
    match (name, category) {
        ("unauthenticated", _) => StatusCode::UNAUTHORIZED,
        ("forbidden", _) => StatusCode::FORBIDDEN,
        ("payload_too_large", _) => StatusCode::PAYLOAD_TOO_LARGE,
        ("storage_full", _) => StatusCode::INSUFFICIENT_STORAGE,
        (_, "syntax" | "binding" | "type" | "unsupported") => StatusCode::BAD_REQUEST,
        (_, "conflict" | "idempotency_conflict" | "cancelled") => StatusCode::CONFLICT,
        (_, "constraint" | "requirement_failed" | "not_found" | "budget") => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        (_, "overloaded") => StatusCode::TOO_MANY_REQUESTS,
        (_, "writer_busy") => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

impl Answer {
    pub fn ok(body: Json) -> Self {
        Self {
            status: StatusCode::OK,
            body,
            error: None,
        }
    }

    pub fn send(self) -> Response<Body> {
        let mut response = Response::new(Body::from(self.body.to_string()));
        *response.status_mut() = self.status;
        let headers = response.headers_mut();
        let json = HeaderValue::from_static("application/json");
        headers.insert(header::CONTENT_TYPE, json);
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_of_the_registry_has_a_status() {
        let all = REGISTRY["errors"].as_array().unwrap();
        assert!(all.len() > 40);
        for error in all {
            let (name, category) = (
                error["name"].as_str().unwrap(),
                error["category"].as_str().unwrap(),
            );
            let status = status(name, category);
            let own = ["storage_failed", "corrupt", "internal"].contains(&name);
            assert_eq!(
                status == StatusCode::INTERNAL_SERVER_ERROR,
                own,
                "{name}, {category}"
            );
        }
    }
}
