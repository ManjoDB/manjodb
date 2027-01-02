//! What a read returns (RFC-0005 §3.1), and the cursor for the next page.

use manjo_core::{Value, encode_value, value_to_json};
use manjo_mql::fingerprint;
use manjo_mql::ir::{Bound, Constant};
use serde_json::{Map, Value as Json, json};
use sha2::{Digest, Sha256};

/// The version byte of a cursor.
const VERSION: u8 = 1;

/// How to get the rest of a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Continuation {
    /// With the cursor.
    Cursor,
    /// There is no more.
    None,
    /// There is more, and `distinct` has no cursor in this profile.
    UnsupportedDistinct,
}

/// Why a page has no more rows, although there are more, or may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoppedBy {
    /// It has as many as `take` allows. There is at least one more.
    Take,
    /// It has looked at as many edges as it may. Perhaps there are no more rows.
    ExaminedEdges,
    /// Its time is over. Perhaps there are no more rows.
    Time,
}

/// One column of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// The key in each row.
    pub name: String,
    /// The name of its kind, such as `node_id`.
    pub kind: &'static str,
    /// Whether a row can lack it.
    pub may_be_missing: bool,
}

/// One page of a read. It holds nothing of the database.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// The columns of `show`.
    pub columns: Vec<Column>,
    /// The rows, with one value for each column. An ID is a string, and `None` is
    /// missing.
    pub rows: Vec<Vec<Option<Value>>>,
    /// Whether there are more rows, or may be.
    pub has_more: bool,
    /// Why it ends before the last row. `None` on the last page.
    pub stopped_by: Option<StoppedBy>,
    /// Where the next page starts.
    pub cursor: Option<String>,
    /// How to get it.
    pub continuation: Continuation,
    /// How many edges were looked at.
    pub examined_edges: u64,
    /// The most rows that the page can have.
    pub limit: u32,
    /// The number of the latest commit that the read saw.
    pub commit_seq: u64,
    /// The epoch of the schema that it ran against.
    pub catalog_epoch: u64,
}

impl Page {
    /// The rows, each keyed by column.
    pub fn rows_json(&self) -> Vec<Json> {
        let rows = self.rows.iter();
        rows.map(|row| row_json(&self.columns, row)).collect()
    }

    /// The response body.
    pub fn to_json(&self) -> Json {
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        let columns = self.columns.iter().map(|column| {
            json!({
                "name": column.name,
                "kind": column.kind,
                "may_be_missing": column.may_be_missing,
            })
        });
        let continuation = match self.continuation {
            Continuation::Cursor => "cursor",
            Continuation::None => "none",
            Continuation::UnsupportedDistinct => "unsupported_distinct",
        };
        let stopped_by = self.stopped_by.map(|why| match why {
            StoppedBy::Take => "take",
            StoppedBy::ExaminedEdges => "examined_edges",
            StoppedBy::Time => "time",
        });
        json!({
            "rows": self.rows_json(),
            "columns": columns.collect::<Vec<_>>(),
            "page": {
                "limit": self.limit,
                "has_more": self.has_more,
                "cursor": self.cursor,
                "continuation": continuation,
                "stopped_by": stopped_by,
            },
            "meta": {
                "commit_seq": number(self.commit_seq),
                "catalog_epoch": number(self.catalog_epoch),
                "examined_edges": number(self.examined_edges),
            },
        })
    }
}

/// One row as the wire has it.
pub(crate) fn row_json(columns: &[Column], row: &[Option<Value>]) -> Json {
    let cells = columns.iter().zip(row).map(|(column, value)| {
        let value = value.as_ref().map_or(Json::Null, value_to_json);
        (column.name.clone(), value)
    });
    Json::Object(cells.collect::<Map<_, _>>())
}

/// What a cursor belongs to. It holds a hash of this and of its position, so any
/// other query, parameter, schema, or database refuses it, and so does damage.
pub(crate) struct Origin(Vec<u8>);

impl Origin {
    pub fn new(
        [database, timeline]: [[u8; 16]; 2],
        epoch: u64,
        mql: &str,
        bound: &Bound,
        arguments: &[Constant],
        after: Option<usize>,
    ) -> Self {
        let mut bytes = vec![VERSION];
        bytes.extend(database);
        bytes.extend(timeline);
        bytes.extend(epoch.to_be_bytes());
        bytes.extend(b"mql.v0_1");
        bytes.extend(fingerprint(mql));
        let given = bound.parameters.iter().zip(arguments).enumerate();
        for (_, (parameter, argument)) in given.filter(|(index, _)| Some(*index) != after) {
            bytes.extend((parameter.name.len() as u64).to_be_bytes());
            bytes.extend(parameter.name.bytes());
            match argument {
                Constant::Value(value) => encode_value(value, &mut bytes),
                // Tags that no value uses.
                Constant::Node(id) => {
                    bytes.push(0x10);
                    bytes.extend(id.get().to_be_bytes());
                }
                Constant::Edge(id) => {
                    bytes.push(0x11);
                    bytes.extend(id.get().to_be_bytes());
                }
            }
        }
        Self(bytes)
    }

    /// The cursor after a record: the IDs of its starting node and of its edges. With 0
    /// it is before all that begins with the IDs before it, and with the largest ID it is
    /// after all of that.
    pub fn seal(&self, position: &[u64]) -> String {
        let ids: Vec<u8> = position.iter().flat_map(|id| id.to_be_bytes()).collect();
        let hash = Sha256::new().chain_update(&self.0).chain_update(&ids);
        let bytes = [&[VERSION], &ids[..], &hash.finalize()].concat();
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The position in a cursor that [`Origin::seal`] made, with this many IDs.
    pub fn open(&self, cursor: &str, ids: usize) -> Option<Vec<u64>> {
        let digits = cursor.as_bytes().get(2..2 + 16 * ids)?;
        let ids = digits.as_chunks::<16>().0.iter().map(|digits| {
            let digits = std::str::from_utf8(digits).ok()?;
            u64::from_str_radix(digits, 16).ok()
        });
        let position = ids.collect::<Option<Vec<u64>>>()?;
        (self.seal(&position) == cursor).then_some(position)
    }
}
