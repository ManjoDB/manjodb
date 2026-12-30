//! What a write returns, and how it is stored (RFC-0004 §5.2, RFC-0005 §3.2).

use std::collections::BTreeMap;

use manjo_core::{Corrupt, Value, decode_value, encode_value, value_to_json};
use serde_json::{Map, Value as Json, json};

/// How many objects of one type a write changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// New objects.
    pub created: u32,
    /// Objects whose record differs. Gaining or losing an edge does not change a
    /// node.
    pub updated: u32,
    /// Objects that are gone.
    pub removed: u32,
}

/// One object that a write made and kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    /// The alias in the document.
    pub alias: String,
    /// Whether it is an edge, and not a node.
    pub is_edge: bool,
    /// Its ID.
    pub id: u64,
}

/// What a write did. Asking again with the same request ID gives the same receipt.
#[derive(Clone, Debug, PartialEq)]
pub struct Receipt {
    /// The ID of the request. `None` for a dry run, which nobody can ask for again.
    pub request_id: Option<String>,
    /// The number of the latest commit that changed something: this one, unless it
    /// changed nothing. `None` for a dry run.
    pub commit_seq: Option<u64>,
    /// The epoch of the schema that the write ran against.
    pub catalog_epoch: u64,
    /// The node types that have something to report.
    pub nodes: BTreeMap<String, Counts>,
    /// The relationship types that have something to report.
    pub edges: BTreeMap<String, Counts>,
    /// New objects, in the order of the steps.
    pub created: Vec<Created>,
    /// The row of `show`, with an ID as a string, and `None` for what is missing.
    pub row: Option<Row>,
}

/// The columns of `show` and their values, in order.
pub type Row = Vec<(String, Option<Value>)>;

const NODE: u8 = 0;
const EDGE: u8 = 1;

impl Receipt {
    /// Whether nothing was kept. The IDs in it may later belong to other objects.
    pub fn is_dry_run(&self) -> bool {
        self.request_id.is_none()
    }

    /// The `counts` object: only types with something to report.
    pub fn counts_json(&self) -> Json {
        let mut counts = Map::new();
        for (kind, types) in [("nodes", &self.nodes), ("edges", &self.edges)] {
            if types.is_empty() {
                continue;
            }
            let types = types.iter().map(|(name, of)| {
                let of = json!({
                    "created": of.created, "updated": of.updated, "removed": of.removed
                });
                (name.clone(), of)
            });
            counts.insert(kind.to_owned(), Json::Object(types.collect()));
        }
        Json::Object(counts)
    }

    /// The row of `show`.
    pub fn row_json(&self) -> Option<Json> {
        let row = self.row.as_ref()?.iter().map(|(key, value)| {
            let value = value.as_ref().map_or(Json::Null, value_to_json);
            (key.clone(), value)
        });
        Some(Json::Object(row.collect()))
    }

    /// The response body.
    pub fn to_json(&self) -> Json {
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        let created = self.created.iter().map(|made| {
            let kind = if made.is_edge { "edge" } else { "node" };
            json!({"alias": made.alias, "kind": kind, "id": made.id.to_string()})
        });
        let dry = self.is_dry_run();
        let mut body = json!({
            "commit_outcome": if dry { "not_committed" } else { "committed" },
            "dry_run": dry,
            "ids_provisional": dry,
            "catalog_epoch": number(self.catalog_epoch),
            "counts": self.counts_json(),
            "created": created.collect::<Vec<_>>(),
            "row": self.row_json(),
        });
        if let Some(id) = &self.request_id {
            body["request_id"] = json!(id);
        }
        if let Some(commit_seq) = self.commit_seq {
            body["commit_seq"] = number(commit_seq);
        }
        body
    }

    /// The stored body: all but the request ID and the commit.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = self.catalog_epoch.to_be_bytes().to_vec();
        let types = self.nodes.iter().map(|(name, of)| (NODE, name, of));
        let types = types.chain(self.edges.iter().map(|(name, of)| (EDGE, name, of)));
        let types: Vec<_> = types.collect();
        // A document has at most 1,000 steps, and a type name 256 bytes.
        out.extend((types.len() as u16).to_be_bytes());
        for (kind, name, of) in types {
            out.push(kind);
            put_name(name, &mut out);
            for count in [of.created, of.updated, of.removed] {
                out.extend(count.to_be_bytes());
            }
        }
        out.extend((self.created.len() as u32).to_be_bytes());
        for made in &self.created {
            put_name(&made.alias, &mut out);
            out.push(if made.is_edge { EDGE } else { NODE });
            out.extend(made.id.to_be_bytes());
        }
        out.push(u8::from(self.row.is_some()));
        if let Some(row) = &self.row {
            out.extend((row.len() as u16).to_be_bytes());
            for (key, value) in row {
                put_name(key, &mut out);
                out.push(u8::from(value.is_some()));
                if let Some(value) = value {
                    encode_value(value, &mut out);
                }
            }
        }
        out
    }

    /// Reads a stored body. The request ID and the commit are not in it.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, Corrupt> {
        let mut input = Input(bytes);
        let catalog_epoch = u64::from_be_bytes(input.array()?);
        let (mut nodes, mut edges) = (BTreeMap::new(), BTreeMap::new());
        let mut before = None;
        for _ in 0..u16::from_be_bytes(input.array()?) {
            // Nodes come first, each kind in the order of its names, none twice.
            let type_key = Some((input.flag()?, input.name()?));
            if type_key <= before {
                return Err(Corrupt);
            }
            before.clone_from(&type_key);
            let (types, name) = match type_key {
                Some((true, name)) => (&mut edges, name),
                Some((false, name)) => (&mut nodes, name),
                None => return Err(Corrupt),
            };
            let of = Counts {
                created: u32::from_be_bytes(input.array()?),
                updated: u32::from_be_bytes(input.array()?),
                removed: u32::from_be_bytes(input.array()?),
            };
            types.insert(name, of);
        }
        let mut created = Vec::new();
        for _ in 0..u32::from_be_bytes(input.array()?) {
            created.push(Created {
                alias: input.name()?,
                is_edge: input.flag()?,
                id: u64::from_be_bytes(input.array()?),
            });
        }
        let mut row = None;
        if input.flag()? {
            let mut cells = Vec::new();
            for _ in 0..u16::from_be_bytes(input.array()?) {
                let key = input.name()?;
                let value = match input.flag()? {
                    true => Some(decode_value(&mut input.0)?),
                    false => None,
                };
                cells.push((key, value));
            }
            row = Some(cells);
        }
        match input.0 {
            [] => Ok(Self {
                request_id: None,
                commit_seq: None,
                catalog_epoch,
                nodes,
                edges,
                created,
                row,
            }),
            _ => Err(Corrupt),
        }
    }
}

fn put_name(name: &str, out: &mut Vec<u8>) {
    let length = u16::try_from(name.len()).expect("a name is short");
    out.extend(length.to_be_bytes());
    out.extend(name.as_bytes());
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Corrupt> {
        let (head, rest) = self.0.split_first_chunk().ok_or(Corrupt)?;
        self.0 = rest;
        Ok(*head)
    }

    fn flag(&mut self) -> Result<bool, Corrupt> {
        match self.array()? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(Corrupt),
        }
    }

    fn name(&mut self) -> Result<String, Corrupt> {
        let length = u16::from_be_bytes(self.array()?);
        let (head, rest) = self.0.split_at_checked(length.into()).ok_or(Corrupt)?;
        self.0 = rest;
        String::from_utf8(head.to_vec()).map_err(|_| Corrupt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt() -> Receipt {
        let counts = |created, updated, removed| Counts {
            created,
            updated,
            removed,
        };
        Receipt {
            request_id: None,
            commit_seq: None,
            catalog_epoch: 3,
            nodes: [("T".to_owned(), counts(1, 0, 0))].into(),
            edges: [("R".to_owned(), counts(0, 2, 5))].into(),
            created: vec![Created {
                alias: "x".to_owned(),
                is_edge: false,
                id: 9,
            }],
            row: Some(vec![
                ("x_id".to_owned(), Some(Value::String("9".to_owned()))),
                ("x_n".to_owned(), None),
            ]),
        }
    }

    /// The example of RFC-0004 §5.2.
    #[test]
    fn the_body_has_the_bytes_of_the_contract() {
        let bytes = "00 00 00 00 00 00 00 03
            00 02
            00 00 01 54 00 00 00 01 00 00 00 00 00 00 00 00
            01 00 01 52 00 00 00 00 00 00 00 02 00 00 00 05
            00 00 00 01 00 01 78 00 00 00 00 00 00 00 00 09
            01 00 02
            00 04 78 5f 69 64 01 04 00 00 00 01 39
            00 03 78 5f 6e 00";
        let bytes = bytes.split_whitespace();
        let bytes: Vec<u8> = bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        assert_eq!(receipt().encode(), bytes);
        assert_eq!(Receipt::decode(&bytes), Ok(receipt()));
    }

    #[test]
    fn other_bytes_are_refused_and_never_crash() {
        let bytes = receipt().encode();
        for end in 0..bytes.len() {
            assert!(Receipt::decode(&bytes[..end]).is_err(), "cut at {end}");
        }
        assert!(Receipt::decode(&[&bytes[..], &[0]].concat()).is_err());
        for at in 0..bytes.len() {
            for to in [0, 1, 2, 0x7f, 0xff] {
                let mut changed = bytes.clone();
                changed[at] = to;
                if let Ok(receipt) = Receipt::decode(&changed) {
                    assert_eq!(receipt.encode(), changed, "byte {at} to {to}");
                }
            }
        }
    }
}
