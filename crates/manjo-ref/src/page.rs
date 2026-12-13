//! What a read returns, and the limits it runs under.

use manjo_core::value_to_json;
use manjo_mql::ir::Constant;
use serde_json::{Map, Value as Json};

/// The budgets of a request (plan §9.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Adjacency entries read, whether or not they match.
    pub examined_edges: u64,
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
            examined_edges: 100_000,
            records: 10_000,
            output_bytes: 10 << 20,
            changes: 10_000,
        }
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
