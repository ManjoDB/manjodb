//! Migrations (RFC-0003 §4): the file, and what each step does to the catalog.
//! What a step does to data belongs to whoever holds the data.

use std::fmt;
use std::fmt::Write as _;

use serde_json::{Map, Value as Json, json};
use sha2::{Digest, Sha256};

use crate::catalog::check_name;
use crate::{Kind, parse_strict};

const STEPS: usize = 10_000;

macro_rules! codes {
    ($($variant:ident = $code:literal $name:literal,)*) => {
        /// The errors of `spec/errors.json` that a migration can give.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum CatalogCode {
            $(#[doc = concat!("`", $name, "`")] $variant,)*
        }

        impl CatalogCode {
            /// Every code, in order.
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            /// The stable code.
            pub fn code(self) -> &'static str {
                match self { $(Self::$variant => $code,)* }
            }

            /// The stable name.
            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $name,)* }
            }
        }
    };
}

codes! {
    InvalidMigration = "C0002" "invalid_migration",
    ChecksumMismatch = "C0003" "checksum_mismatch",
    MigrationOutOfOrder = "C0004" "migration_out_of_order",
    EpochConflict = "C0005" "epoch_conflict",
    UnknownObject = "C0006" "unknown_object",
    NameTaken = "C0007" "name_taken",
    DependentObjects = "C0008" "dependent_objects",
    DataLossNotAccepted = "C0009" "data_loss_not_accepted",
    ValidationFailed = "C0010" "validation_failed",
    UnsupportedChange = "C0011" "unsupported_change",
    BudgetExceeded = "Q4001" "budget_exceeded",
    DeadlineExceeded = "Q4003" "deadline_exceeded",
}

/// Why a migration was refused. Nothing was changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogError {
    /// Which rule it broke.
    pub code: CatalogCode,
    /// What is wrong.
    pub message: String,
    /// The step at fault, from 0.
    pub step: Option<usize>,
    /// How many objects are in the way, when data is the reason.
    pub count: usize,
    /// Up to 10 of their IDs.
    pub ids: Vec<String>,
}

impl CatalogError {
    /// An error about no step and no object yet.
    pub fn new(code: CatalogCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            step: None,
            count: 0,
            ids: Vec::new(),
        }
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MANJO-{}", self.code.code())?;
        if let Some(step) = self.step {
            write!(f, " at step {step}")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for CatalogError {}

/// A node type or a relationship type, by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A node type.
    Node(String),
    /// A relationship type.
    Relationship(String),
}

impl Target {
    /// The type's name.
    pub fn name(&self) -> &str {
        match self {
            Self::Node(name) | Self::Relationship(name) => name,
        }
    }
}

/// What one step changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// `create_node_type`
    CreateNodeType {
        /// The new name.
        name: String,
        /// Whether undeclared properties are allowed.
        allows_undeclared: bool,
    },
    /// `create_relationship_type`
    CreateRelationshipType {
        /// The new name.
        name: String,
        /// Whether undeclared properties are allowed.
        allows_undeclared: bool,
        /// The node types it may join, as (from, to).
        endpoints: Vec<(String, String)>,
    },
    /// `add_endpoint`
    AddEndpoint {
        /// The relationship type.
        name: String,
        /// The source node type.
        from: String,
        /// The destination node type.
        to: String,
    },
    /// `remove_endpoint`
    RemoveEndpoint {
        /// The relationship type.
        name: String,
        /// The source node type.
        from: String,
        /// The destination node type.
        to: String,
    },
    /// `add_property`
    AddProperty {
        /// The type.
        on: Target,
        /// The property.
        name: String,
        /// Its kind.
        kind: Kind,
        /// Whether it may be missing.
        optional: bool,
    },
    /// `relax_property`
    RelaxProperty {
        /// The type.
        on: Target,
        /// The property.
        name: String,
    },
    /// `require_property`
    RequireProperty {
        /// The type.
        on: Target,
        /// The property.
        name: String,
    },
    /// `drop_property`
    DropProperty {
        /// The type.
        on: Target,
        /// The property.
        name: String,
    },
    /// `rename_property`
    RenameProperty {
        /// The type.
        on: Target,
        /// The old name.
        from: String,
        /// The new name.
        to: String,
    },
    /// `set_undeclared`
    SetUndeclared {
        /// The type.
        on: Target,
        /// Whether to allow them.
        allow: bool,
    },
    /// `create_index`
    CreateIndex {
        /// The node type.
        on: Target,
        /// The property.
        name: String,
        /// Whether values may not repeat.
        unique: bool,
    },
    /// `drop_index`
    DropIndex {
        /// The node type.
        on: Target,
        /// The property.
        name: String,
    },
    /// `rename_node_type` and `rename_relationship_type`
    RenameType {
        /// The type under its old name.
        from: Target,
        /// The new name.
        to: String,
    },
    /// `drop_node_type` and `drop_relationship_type`
    DropType(Target),
}

/// One step of a migration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// What it changes.
    pub change: Change,
    /// Whether it may remove data.
    pub accept_data_loss: bool,
}

impl Change {
    /// The step as a migration file writes it, without `accept_data_loss`.
    pub fn to_json(&self) -> Json {
        let on = |target: &Target| match target {
            Target::Node(name) => json!({"node": name}),
            Target::Relationship(name) => json!({"relationship": name}),
        };
        let sort = |target: &Target| match target {
            Target::Node(_) => "node_type",
            Target::Relationship(_) => "relationship_type",
        };
        let undeclared = |allow: bool| if allow { "allow" } else { "reject" };
        let mut step = match self {
            Self::CreateNodeType { name, .. } => json!({"op": "create_node_type", "type": name}),
            Self::CreateRelationshipType {
                name, endpoints, ..
            } => {
                let pairs: Vec<Json> = endpoints
                    .iter()
                    .map(|(from, to)| json!({"from": from, "to": to}))
                    .collect();
                json!({"op": "create_relationship_type", "type": name, "endpoints": pairs})
            }
            Self::AddEndpoint { name, from, to } => {
                json!({"op": "add_endpoint", "type": name, "from": from, "to": to})
            }
            Self::RemoveEndpoint { name, from, to } => {
                json!({"op": "remove_endpoint", "type": name, "from": from, "to": to})
            }
            Self::AddProperty {
                on: target,
                name,
                kind,
                ..
            } => {
                let kind = match kind {
                    Kind::Boolean => "boolean",
                    Kind::Int => "int",
                    Kind::Float => "float",
                    Kind::String => "string",
                };
                json!({"op": "add_property", "on": on(target), "name": name, "kind": kind})
            }
            Self::RelaxProperty { on: target, name } => {
                json!({"op": "relax_property", "on": on(target), "name": name})
            }
            Self::RequireProperty { on: target, name } => {
                json!({"op": "require_property", "on": on(target), "name": name})
            }
            Self::DropProperty { on: target, name } => {
                json!({"op": "drop_property", "on": on(target), "name": name})
            }
            Self::RenameProperty {
                on: target,
                from,
                to,
            } => json!({"op": "rename_property", "on": on(target), "from": from, "to": to}),
            Self::SetUndeclared { on: target, allow } => {
                json!({"op": "set_undeclared", "on": on(target), "value": undeclared(*allow)})
            }
            Self::CreateIndex {
                on: target, name, ..
            } => json!({"op": "create_index", "on": on(target), "name": name}),
            Self::DropIndex { on: target, name } => {
                json!({"op": "drop_index", "on": on(target), "name": name})
            }
            Self::RenameType { from, to } => {
                json!({"op": format!("rename_{}", sort(from)), "from": from.name(), "to": to})
            }
            Self::DropType(target) => {
                json!({"op": format!("drop_{}", sort(target)), "type": target.name()})
            }
        };
        // Fields at their default are left out.
        match self {
            Self::CreateNodeType {
                allows_undeclared, ..
            }
            | Self::CreateRelationshipType {
                allows_undeclared, ..
            } if *allows_undeclared => step["undeclared"] = Json::from("allow"),
            Self::AddProperty { optional: true, .. } => step["optional"] = Json::from(true),
            Self::CreateIndex { unique: true, .. } => step["unique"] = Json::from(true),
            _ => {}
        }
        step
    }
}

/// A migration file for these steps, with its checksum.
pub fn migration_file(number: u64, name: &str, expected_epoch: u64, changes: &[Change]) -> Json {
    let steps: Vec<Json> = changes.iter().map(Change::to_json).collect();
    let mut file = json!({
        "format": 1,
        "number": number,
        "name": name,
        "expected_epoch": expected_epoch,
        "steps": steps,
    });
    file["checksum"] = Json::from(migration_checksum(&file));
    file
}

/// A migration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migration {
    /// Its place in the sequence, from 1.
    pub number: u64,
    /// What it is called.
    pub name: String,
    /// The catalog epoch it was written against.
    pub expected_epoch: u64,
    /// `sha256:` and the checksum in hex.
    pub checksum: String,
    /// The steps, in order.
    pub steps: Vec<Step>,
}

impl Migration {
    /// The checksum as bytes.
    pub fn digest(&self) -> [u8; 32] {
        let hex = self.checksum.trim_start_matches("sha256:").as_bytes();
        let digit = |byte: u8| char::from(byte).to_digit(16).unwrap_or(0) as u8;
        let mut bytes = [0; 32];
        for (byte, [high, low]) in bytes.iter_mut().zip(hex.as_chunks().0) {
            *byte = digit(*high) << 4 | digit(*low);
        }
        bytes
    }

    /// Reads a migration file and checks its checksum.
    ///
    /// # Errors
    ///
    /// `invalid_migration` for a file RFC-0003 §4 does not describe, and
    /// `checksum_mismatch` for one that was changed after it was written.
    pub fn parse(text: &str) -> Result<Self, CatalogError> {
        let json = parse_strict(text).map_err(|e| invalid(e.to_string()))?;
        let file = fields(
            &json,
            &[
                "format",
                "number",
                "name",
                "expected_epoch",
                "steps",
                "checksum",
            ],
        )?;
        if integer(file, "format")? != 1 {
            return Err(invalid("the only format is 1"));
        }
        let steps = file
            .get("steps")
            .and_then(Json::as_array)
            .filter(|steps| (1..=STEPS).contains(&steps.len()))
            .ok_or_else(|| invalid("`steps` is 1 to 10,000 steps"))?;
        let checksum = string(file, "checksum")?;
        if checksum != migration_checksum(&json) {
            let message = "the file does not match its checksum";
            return Err(CatalogError::new(CatalogCode::ChecksumMismatch, message));
        }
        let steps = steps
            .iter()
            .enumerate()
            .map(|(index, json)| {
                step(json).map_err(|mut error| {
                    error.step = Some(index);
                    error
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            number: integer(file, "number")?,
            name: string(file, "name")?.to_owned(),
            expected_epoch: integer(file, "expected_epoch")?,
            checksum: checksum.to_owned(),
            steps,
        })
    }
}

/// SHA-256 over the file without `checksum`, in RFC 8785 canonical form, as
/// `sha256:<hex>`. A migration's numbers are all integers, so numbers are
/// written as `serde_json` writes them.
pub fn migration_checksum(file: &Json) -> String {
    let mut body = file.clone();
    if let Some(object) = body.as_object_mut() {
        object.remove("checksum");
    }
    let mut canonical = String::new();
    canonicalize(&body, &mut canonical);
    let mut checksum = "sha256:".to_owned();
    for byte in Sha256::digest(canonical.as_bytes()) {
        let _ = write!(checksum, "{byte:02x}");
    }
    checksum
}

fn canonicalize(json: &Json, out: &mut String) {
    match json {
        Json::Object(object) => {
            let mut entries: Vec<_> = object.iter().collect();
            // RFC 8785 orders names by their UTF-16 units.
            entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push('{');
            for (index, (name, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}:", Json::from(name.as_str()));
                canonicalize(value, out);
            }
            out.push('}');
        }
        Json::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonicalize(item, out);
            }
            out.push(']');
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

fn invalid(message: impl Into<String>) -> CatalogError {
    CatalogError::new(CatalogCode::InvalidMigration, message)
}

/// An object with no keys but these.
fn fields<'a>(json: &'a Json, keys: &[&str]) -> Result<&'a Map<String, Json>, CatalogError> {
    let object = json
        .as_object()
        .ok_or_else(|| invalid("expected an object"))?;
    match object.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(invalid(format!("unknown key `{key}`"))),
        None => Ok(object),
    }
}

fn string<'a>(object: &'a Map<String, Json>, key: &str) -> Result<&'a str, CatalogError> {
    object
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| invalid(format!("`{key}` is a string")))
}

fn integer(object: &Map<String, Json>, key: &str) -> Result<u64, CatalogError> {
    object
        .get(key)
        .and_then(Json::as_u64)
        .ok_or_else(|| invalid(format!("`{key}` is a whole number")))
}

/// A name a type or property may have.
fn name(object: &Map<String, Json>, key: &str) -> Result<String, CatalogError> {
    let name = string(object, key)?;
    check_name(name, "").map_err(|e| invalid(format!("`{key}`: {}", e.message)))?;
    Ok(name.to_owned())
}

fn flag(object: &Map<String, Json>, key: &str) -> Result<bool, CatalogError> {
    match object.get(key) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid(format!("`{key}` is true or false"))),
    }
}

/// `"reject"`, the default, or `"allow"`.
fn allows(object: &Map<String, Json>, key: &str) -> Result<bool, CatalogError> {
    match object.get(key).map(Json::as_str) {
        None | Some(Some("reject")) => Ok(false),
        Some(Some("allow")) => Ok(true),
        Some(_) => Err(invalid(format!(r#"`{key}` is "reject" or "allow""#))),
    }
}

fn kind(object: &Map<String, Json>) -> Result<Kind, CatalogError> {
    match string(object, "kind")? {
        "boolean" => Ok(Kind::Boolean),
        "int" => Ok(Kind::Int),
        "float" => Ok(Kind::Float),
        "string" => Ok(Kind::String),
        _ => Err(invalid(
            r#"`kind` is "boolean", "int", "float", or "string""#,
        )),
    }
}

/// `{"node": "T"}` or `{"relationship": "R"}`.
fn target(object: &Map<String, Json>) -> Result<Target, CatalogError> {
    let on = object.get("on").ok_or_else(|| invalid("`on` is missing"))?;
    let on = fields(on, &["node", "relationship"])?;
    match (on.contains_key("node"), on.contains_key("relationship")) {
        (true, false) => Ok(Target::Node(name(on, "node")?)),
        (false, true) => Ok(Target::Relationship(name(on, "relationship")?)),
        _ => Err(invalid("`on` names one node or relationship type")),
    }
}

fn step(json: &Json) -> Result<Step, CatalogError> {
    let op = json
        .get("op")
        .and_then(Json::as_str)
        .ok_or_else(|| invalid("a step has an `op`"))?;
    let keys: &[&str] = match op {
        "create_node_type" => &["type", "undeclared"],
        "create_relationship_type" => &["type", "endpoints", "undeclared"],
        "add_endpoint" | "remove_endpoint" => &["type", "from", "to"],
        "add_property" => &["on", "name", "kind", "optional"],
        "relax_property" | "require_property" | "drop_property" | "drop_index" => &["on", "name"],
        "set_undeclared" => &["on", "value"],
        "create_index" => &["on", "name", "unique"],
        "rename_node_type" | "rename_relationship_type" => &["from", "to"],
        "rename_property" => &["on", "from", "to"],
        "drop_node_type" | "drop_relationship_type" => &["type"],
        _ => return Err(invalid(format!("unknown step `{op}`"))),
    };
    let mut all = vec!["op", "accept_data_loss"];
    all.extend(keys);
    let object = fields(json, &all)?;
    let node_property = || match target(object)? {
        on @ Target::Node(_) => Ok(on),
        Target::Relationship(_) => Err(invalid("only node properties are indexed")),
    };
    let change = match op {
        "create_node_type" => Change::CreateNodeType {
            name: name(object, "type")?,
            allows_undeclared: allows(object, "undeclared")?,
        },
        "create_relationship_type" => {
            let pairs = object
                .get("endpoints")
                .and_then(Json::as_array)
                .ok_or_else(|| invalid("`endpoints` is a list of pairs"))?;
            let endpoints = pairs
                .iter()
                .map(|pair| {
                    let pair = fields(pair, &["from", "to"])?;
                    Ok((name(pair, "from")?, name(pair, "to")?))
                })
                .collect::<Result<_, CatalogError>>()?;
            Change::CreateRelationshipType {
                name: name(object, "type")?,
                allows_undeclared: allows(object, "undeclared")?,
                endpoints,
            }
        }
        "add_endpoint" => Change::AddEndpoint {
            name: name(object, "type")?,
            from: name(object, "from")?,
            to: name(object, "to")?,
        },
        "remove_endpoint" => Change::RemoveEndpoint {
            name: name(object, "type")?,
            from: name(object, "from")?,
            to: name(object, "to")?,
        },
        "add_property" => Change::AddProperty {
            on: target(object)?,
            name: name(object, "name")?,
            kind: kind(object)?,
            optional: flag(object, "optional")?,
        },
        "relax_property" => Change::RelaxProperty {
            on: target(object)?,
            name: name(object, "name")?,
        },
        "require_property" => Change::RequireProperty {
            on: target(object)?,
            name: name(object, "name")?,
        },
        "drop_property" => Change::DropProperty {
            on: target(object)?,
            name: name(object, "name")?,
        },
        "rename_property" => Change::RenameProperty {
            on: target(object)?,
            from: name(object, "from")?,
            to: name(object, "to")?,
        },
        "set_undeclared" => {
            if !object.contains_key("value") {
                return Err(invalid("`value` is missing"));
            }
            Change::SetUndeclared {
                on: target(object)?,
                allow: allows(object, "value")?,
            }
        }
        "create_index" => Change::CreateIndex {
            on: node_property()?,
            name: name(object, "name")?,
            unique: flag(object, "unique")?,
        },
        "drop_index" => Change::DropIndex {
            on: node_property()?,
            name: name(object, "name")?,
        },
        "rename_node_type" => Change::RenameType {
            from: Target::Node(name(object, "from")?),
            to: name(object, "to")?,
        },
        "rename_relationship_type" => Change::RenameType {
            from: Target::Relationship(name(object, "from")?),
            to: name(object, "to")?,
        },
        "drop_node_type" => Change::DropType(Target::Node(name(object, "type")?)),
        _ => Change::DropType(Target::Relationship(name(object, "type")?)),
    };
    Ok(Step {
        change,
        accept_data_loss: flag(object, "accept_data_loss")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, parse_strict};
    use serde_json::{Value as Json, json};

    fn file(steps: Json) -> Json {
        let mut file = json!({
            "format": 1, "number": 7, "name": "add_tier", "expected_epoch": 6, "steps": steps
        });
        file["checksum"] = json!(migration_checksum(&file));
        file
    }
    fn refused(text: &str) -> CatalogCode {
        Migration::parse(text).expect_err(text).code
    }

    #[test]
    fn the_checksum_is_over_canonical_json_without_itself() {
        // SHA-256 of {"expected_epoch":6,"format":1,"name":"a\n\"é","number":7,"steps":[]}
        // computed apart from this code.
        let text = "{ \"steps\": [], \"number\": 7,\r\n \"name\": \"a\\n\\\"\\u00e9\",
            \"format\": 1, \"expected_epoch\": 6, \"checksum\": \"ignored\" }";
        let parsed = parse_strict(text).unwrap();
        assert_eq!(
            migration_checksum(&parsed),
            "sha256:f57afc67d8a72f2be0aafc446fa7b94c1900b67d46b40666975e9e5d80b09551"
        );
    }

    #[test]
    fn a_file_is_read_whole_or_refused() {
        let step = json!({"op": "create_node_type", "type": "Team"});
        let good = file(json!([step]));
        let parsed = Migration::parse(&good.to_string()).unwrap();
        assert_eq!(
            (parsed.number, parsed.expected_epoch, parsed.steps.len()),
            (7, 6, 1)
        );
        let hex: String = parsed.digest().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(parsed.checksum, format!("sha256:{hex}"));

        let mut changed = good.clone();
        changed["name"] = json!("other");
        assert_eq!(refused(&changed.to_string()), CatalogCode::ChecksumMismatch);

        for steps in [
            json!([]),
            json!([{"op": "change_kind", "type": "T"}]),
            json!([{"op": "create_node_type", "type": "T", "extra": 1}]),
            json!([{"op": "create_node_type", "type": "_T"}]),
            json!([{"op": "create_node_type"}]),
            json!([{"op": "create_index", "on": {"relationship": "R"}, "name": "p"}]),
            json!([{"op": "set_undeclared", "on": {"node": "T"}, "value": "maybe"}]),
            json!([{"op": "add_property", "on": {"node": "T"}, "name": "p", "kind": "date"}]),
        ] {
            assert_eq!(
                refused(&file(steps).to_string()),
                CatalogCode::InvalidMigration
            );
        }
        assert_eq!(refused("{"), CatalogCode::InvalidMigration);
    }

    #[test]
    fn new_objects_get_new_ids() {
        let mut catalog =
            Catalog::from_schema_document(r#"{"format": 1, "nodeTypes": {"A": {}, "B": {}}}"#)
                .unwrap();
        let steps = json!([
            {"op": "drop_node_type", "type": "B"},
            {"op": "create_node_type", "type": "C"}
        ]);
        let b = catalog.node_type("B").unwrap().id;
        for step in Migration::parse(&file(steps).to_string()).unwrap().steps {
            catalog.apply(&step.change).unwrap();
        }
        assert!(
            catalog.node_type("C").unwrap().id > b,
            "an ID is never used twice"
        );
    }

    #[test]
    fn every_code_is_in_the_error_registry() {
        let registry: Json =
            serde_json::from_str(include_str!("../../../spec/errors.json")).unwrap();
        let errors = registry["errors"].as_array().unwrap();
        for code in CatalogCode::ALL {
            let found = errors
                .iter()
                .any(|e| e["name"] == code.name() && e["code"] == code.code());
            assert!(found, "{} {}", code.code(), code.name());
        }
    }
}
