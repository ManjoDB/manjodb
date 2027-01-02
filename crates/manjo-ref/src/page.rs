//! What a read returns, and the limits it runs under.

use std::time::Instant;

use manjo_core::{Value, value_to_json};
use manjo_mql::ir::Constant;
use manjo_mql::{Code, Diagnostic, Span};
use serde_json::{Map, Value as Json, json};

use crate::read::error;

/// The budgets of a request (plan §9.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// When the request must have finished. `None` sets no time limit.
    pub deadline: Option<Instant>,
    /// Objects a migration reads while it checks and changes data. The default
    /// is a placeholder until RFC-0003's open question is measured.
    pub examined_objects: u64,
    /// Adjacency entries read, whether or not they match.
    pub examined_edges: u64,
    /// The same for a `reach` with `nearest` (RFC-0011 §3).
    pub counted_edges: u64,
    /// Binding records held at once.
    pub records: usize,
    /// The size of the rows, as compact JSON.
    pub output_bytes: usize,
    /// Objects one write creates, changes, or removes.
    pub changes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            deadline: None,
            examined_objects: 10_000_000,
            examined_edges: 100_000,
            counted_edges: 10_000_000,
            records: 10_000,
            output_bytes: 10 << 20,
            changes: 10_000,
        }
    }
}

impl Limits {
    pub(crate) fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// `deadline_exceeded` once the deadline has passed.
    pub(crate) fn in_time(&self, span: Span) -> Result<(), Diagnostic> {
        if self.expired() {
            let message = "the request ran past its deadline";
            return Err(error(Code::DeadlineExceeded, span, message));
        }
        Ok(())
    }
}

/// How the rest of a result can be fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Continuation {
    /// With the cursor.
    Cursor,
    /// There is no more.
    None,
    /// There is more, and `distinct` has no cursor in this profile.
    UnsupportedDistinct,
}

/// One column of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// The output key.
    pub name: String,
    /// The kind name of RFC-0005.
    pub kind: &'static str,
    /// Whether a row may hold no value here.
    pub may_be_missing: bool,
}

impl Column {
    pub(crate) fn of(column: &manjo_mql::ir::Column) -> Self {
        Self {
            name: column.key.clone(),
            kind: column.property.ty.name(),
            may_be_missing: column.property.nullable,
        }
    }
}

/// One page of a read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The columns, in `show` order.
    pub columns: Vec<Column>,
    /// The rows, each with one cell per column. `None` is a missing property.
    pub rows: Vec<Vec<Option<Constant>>>,
    /// Whether there are more rows.
    pub has_more: bool,
    /// Where the next page starts.
    pub cursor: Option<String>,
    /// How to go on.
    pub continuation: Continuation,
    /// Adjacency entries read.
    pub examined_edges: u64,
    /// The most rows the page could hold.
    pub limit: u32,
    /// The number of the latest commit the read saw.
    pub commit_seq: u64,
    /// The catalog epoch it ran against.
    pub catalog_epoch: u64,
}

impl Page {
    /// The rows as the wire writes them (RFC-0005): IDs as strings, and `null`
    /// for a missing property.
    pub fn rows_json(&self) -> Vec<Json> {
        self.rows
            .iter()
            .map(|row| row_json(&self.columns, row))
            .collect()
    }

    /// The response body (RFC-0005 §3.1). The oracle has no snapshot to name.
    pub fn to_json(&self) -> Json {
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        let columns: Vec<Json> = self
            .columns
            .iter()
            .map(|c| json!({"name": c.name, "kind": c.kind, "may_be_missing": c.may_be_missing}))
            .collect();
        let continuation = match self.continuation {
            Continuation::Cursor => "cursor",
            Continuation::None => "none",
            Continuation::UnsupportedDistinct => "unsupported_distinct",
        };
        json!({
            "rows": self.rows_json(),
            "columns": columns,
            "page": {
                "limit": self.limit,
                "has_more": self.has_more,
                "cursor": self.cursor,
                "continuation": continuation,
                // It reads all or fails, so it stops nowhere else (RFC-0011 §4).
                "stopped_by": self.has_more.then_some("take"),
            },
            "meta": {
                "commit_seq": number(self.commit_seq),
                "catalog_epoch": number(self.catalog_epoch),
                "examined_edges": number(self.examined_edges),
            },
        })
    }
}

/// One row as the wire writes it.
pub(crate) fn row_json(columns: &[Column], row: &[Option<Constant>]) -> Json {
    let cell = |cell: &Option<Constant>| match cell {
        None => Json::Null,
        Some(Constant::Value(value)) => value_to_json(value),
        Some(Constant::Node(id)) => Json::from(id.to_string()),
        Some(Constant::Edge(id)) => Json::from(id.to_string()),
    };
    let object: Map<String, Json> = columns
        .iter()
        .zip(row)
        .map(|(column, value)| (column.name.clone(), cell(value)))
        .collect();
    Json::Object(object)
}
