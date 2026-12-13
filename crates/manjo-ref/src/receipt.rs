//! What a write returns (RFC-0005 §3.2).

use std::collections::BTreeMap;

use manjo_core::{Value, value_to_json};
use manjo_mql::ast::ElementKind;
use manjo_mql::ir::Constant;
use serde_json::{Map, Value as Json, json};

use crate::page::{Column, row_json};

/// How many objects of one type a write changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// New objects.
    pub created: u32,
    /// Objects whose stored record differs.
    pub updated: u32,
    /// Objects that are gone.
    pub removed: u32,
}

/// One object a write made and kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    /// The alias the document gave it.
    pub alias: String,
    /// A node or an edge.
    pub kind: ElementKind,
    /// Its ID.
    pub id: u64,
}

/// The receipt of a write, committed or dry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// `None` for a dry run.
    pub request_id: Option<String>,
    /// Whether nothing was kept.
    pub dry_run: bool,
    /// The number of the latest commit that changed something. `None` for a dry run.
    pub commit_seq: Option<u64>,
    /// The catalog epoch the write ran against.
    pub catalog_epoch: u64,
    /// Counts for each node type that has any.
    pub nodes: BTreeMap<String, Counts>,
    /// Counts for each relationship type that has any.
    pub edges: BTreeMap<String, Counts>,
    /// New objects, in step order.
    pub created: Vec<Created>,
    /// The columns of `show`.
    pub columns: Vec<Column>,
    /// The row of `show`, if there is one.
    pub row: Option<Vec<Option<Constant>>>,
}

impl Receipt {
    /// The `counts` object: only types with something to report.
    pub fn counts_json(&self) -> Json {
        let mut counts = Map::new();
        for (kind, types) in [("nodes", &self.nodes), ("edges", &self.edges)] {
            if types.is_empty() {
                continue;
            }
            let types: Map<String, Json> = types
                .iter()
                .map(|(name, c)| {
                    let counts = json!({
                        "created": c.created, "updated": c.updated, "removed": c.removed
                    });
                    (name.clone(), counts)
                })
                .collect();
            counts.insert(kind.to_owned(), Json::Object(types));
        }
        Json::Object(counts)
    }

    /// The row of `show`, keyed by column.
    pub fn row_json(&self) -> Option<Json> {
        self.row.as_ref().map(|row| row_json(&self.columns, row))
    }

    /// The response body.
    pub fn to_json(&self) -> Json {
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        let created: Vec<Json> = self
            .created
            .iter()
            .map(|c| {
                let kind = match c.kind {
                    ElementKind::Node => "node",
                    ElementKind::Edge => "edge",
                };
                json!({"alias": c.alias, "kind": kind, "id": c.id.to_string()})
            })
            .collect();
        let mut body = json!({
            "commit_outcome": if self.dry_run { "not_committed" } else { "committed" },
            "dry_run": self.dry_run,
            "ids_provisional": self.dry_run,
            "catalog_epoch": number(self.catalog_epoch),
            "counts": self.counts_json(),
            "created": created,
            "row": self.row_json(),
        });
        if let Some(id) = &self.request_id {
            body["request_id"] = json!(id);
        }
        if let Some(seq) = self.commit_seq {
            body["commit_seq"] = number(seq);
        }
        body
    }
}
