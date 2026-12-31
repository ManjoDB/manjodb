//! The catalog: what the engine enforces, built from a schema document (RFC-0003).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::{Map, Value as Json};

use crate::parse_strict;

mod apply;
mod diff;
mod parts;

pub use diff::rename_hints;
pub use parts::{Part, Parts};

const DOCUMENT_BYTES: usize = 1 << 20;
const NAME_BYTES: usize = 256;
const TYPES: usize = 1000;
const PROPERTIES: usize = 256;
const ENDPOINTS: usize = 256;

/// Identifies a type or property. One counter serves every kind of catalog object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CatalogId(u32);

impl CatalogId {
    /// `None` for 0, which is never given out.
    pub fn new(raw: u32) -> Option<Self> {
        (raw > 0).then_some(Self(raw))
    }

    /// The number behind the ID.
    pub fn get(self) -> u32 {
        self.0
    }
}

/// The declared kind of a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `boolean`
    Boolean,
    /// `int`
    Int,
    /// `float`
    Float,
    /// `string`
    String,
}

impl Kind {
    /// The name in schema documents.
    pub fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Int => "int",
            Self::Float => "float",
            Self::String => "string",
        }
    }
}

/// A declared property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    /// Stored records name the property by this.
    pub id: CatalogId,
    /// The kind every value has.
    pub kind: Kind,
    /// Whether it may be missing.
    pub optional: bool,
    /// Whether two nodes of the type may not share a value.
    pub unique: bool,
    /// Its index, if it has one. A unique property always does. An index that is
    /// made again gets a new ID.
    pub index: Option<CatalogId>,
}

/// A node type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeType {
    /// Stored records name the type by this.
    pub id: CatalogId,
    /// Whether nodes may hold properties the type does not declare.
    pub allows_undeclared: bool,
    /// The declared properties, by name.
    pub properties: BTreeMap<String, Property>,
}

/// A relationship type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipType {
    /// Stored records name the type by this.
    pub id: CatalogId,
    /// Whether edges may hold properties the type does not declare.
    pub allows_undeclared: bool,
    /// The declared properties, by name.
    pub properties: BTreeMap<String, Property>,
    /// Each pair with its own ID.
    endpoints: BTreeMap<(CatalogId, CatalogId), CatalogId>,
}

impl RelationshipType {
    /// Whether an edge of this type may go from one node type to another.
    pub fn allows(&self, from: CatalogId, to: CatalogId) -> bool {
        self.endpoints.contains_key(&(from, to))
    }

    /// The pairs of node types an edge of this type may join, as (from, to).
    pub fn endpoints(&self) -> impl Iterator<Item = (CatalogId, CatalogId)> + '_ {
        self.endpoints.keys().copied()
    }
}

/// Why a schema document was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaError {
    /// A JSON Pointer to the part at fault. Empty for the document as a whole.
    pub at: String,
    /// What is wrong with it.
    pub message: String,
}

impl SchemaError {
    /// `invalid_schema_document` in `spec/errors.json`.
    pub const CODE: &str = "C0001";
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid schema document at {}: {}",
            self.at, self.message
        )
    }
}

impl std::error::Error for SchemaError {}

/// The node types and relationship types of a database. Names are matched byte for byte.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    node_types: BTreeMap<String, NodeType>,
    relationship_types: BTreeMap<String, RelationshipType>,
    /// The last ID given out. An ID is never used twice.
    last_id: u32,
}

impl Catalog {
    /// The node type of this name.
    pub fn node_type(&self, name: &str) -> Option<&NodeType> {
        self.node_types.get(name)
    }

    /// Every node type, by name.
    pub fn node_types(&self) -> impl Iterator<Item = (&str, &NodeType)> {
        self.node_types.iter().map(|(name, t)| (name.as_str(), t))
    }

    /// Every relationship type, by name.
    pub fn relationship_types(&self) -> impl Iterator<Item = (&str, &RelationshipType)> {
        let types = self.relationship_types.iter();
        types.map(|(name, t)| (name.as_str(), t))
    }

    /// The name of the node type with this ID.
    pub fn node_type_name(&self, id: CatalogId) -> Option<&str> {
        let found = self
            .node_types
            .iter()
            .find(|(_, node_type)| node_type.id == id);
        found.map(|(name, _)| name.as_str())
    }

    /// The name of the relationship type with this ID.
    pub fn relationship_type_name(&self, id: CatalogId) -> Option<&str> {
        let found = self.relationship_types.iter().find(|(_, t)| t.id == id);
        found.map(|(name, _)| name.as_str())
    }

    /// The relationship type of this name.
    pub fn relationship_type(&self, name: &str) -> Option<&RelationshipType> {
        self.relationship_types.get(name)
    }

    /// Builds the catalog a schema document describes.
    ///
    /// IDs depend only on the names, not on the order the document lists them.
    ///
    /// # Errors
    ///
    /// For a document that the published JSON Schema or RFC-0003 §2 refuses.
    pub fn from_schema_document(text: &str) -> Result<Self, SchemaError> {
        if text.len() > DOCUMENT_BYTES {
            return Err(error("", "a document is at most 1 MiB"));
        }
        let document = parse_strict(text).map_err(|e| error("", e.to_string()))?;
        let document = object(
            &document,
            "",
            &["$schema", "format", "nodeTypes", "relationshipTypes"],
        )?;
        if document.get("$schema").is_some_and(|v| !v.is_string()) {
            return Err(error("/$schema", "expected a string"));
        }
        if document.get("format").and_then(Json::as_f64) != Some(1.0) {
            return Err(error("/format", "the only format is 1"));
        }

        let mut ids = Ids::default();
        let mut catalog = Self::default();
        // Every type gets its ID before any property, so endpoints can name them.
        let mut node_bodies = Vec::new();
        for (name, body, at) in named(document.get("nodeTypes"), "/nodeTypes", TYPES)? {
            let body = object(body, &at, &["undeclared", "properties"])?;
            let node_type = NodeType {
                id: ids.next(),
                allows_undeclared: allows_undeclared(body, &at)?,
                properties: BTreeMap::new(),
            };
            catalog.node_types.insert(name.clone(), node_type);
            node_bodies.push((name, body, at));
        }
        let mut relationship_bodies = Vec::new();
        for (name, body, at) in named(
            document.get("relationshipTypes"),
            "/relationshipTypes",
            TYPES,
        )? {
            let body = object(body, &at, &["undeclared", "endpoints", "properties"])?;
            let relationship_type = RelationshipType {
                id: ids.next(),
                allows_undeclared: allows_undeclared(body, &at)?,
                properties: BTreeMap::new(),
                endpoints: endpoints(body, &at, &catalog.node_types)?,
            };
            catalog
                .relationship_types
                .insert(name.clone(), relationship_type);
            relationship_bodies.push((name, body, at));
        }

        for (name, body, at) in node_bodies {
            let properties = properties(body, &at, true, &mut ids)?;
            if let Some(node_type) = catalog.node_types.get_mut(name) {
                node_type.properties = properties;
            }
        }
        for (name, body, at) in relationship_bodies {
            let properties = properties(body, &at, false, &mut ids)?;
            if let Some(relationship_type) = catalog.relationship_types.get_mut(name) {
                relationship_type.properties = properties;
            }
        }
        // Indexes and pairs last, so that adding one to a document leaves the IDs of
        // types and properties as they are.
        for node_type in catalog.node_types.values_mut() {
            for property in node_type.properties.values_mut() {
                property.index = property.index.map(|_| ids.next());
            }
        }
        for relationship in catalog.relationship_types.values_mut() {
            for id in relationship.endpoints.values_mut() {
                *id = ids.next();
            }
        }
        catalog.last_id = ids.0;
        Ok(catalog)
    }

    /// The schema document that describes this catalog. Equivalent catalogs give equal
    /// documents, whatever their IDs.
    pub fn to_schema_document(&self) -> Json {
        let properties = |all: &BTreeMap<String, Property>| -> Json {
            let all = all.iter().map(|(name, property)| {
                let mut body = Map::from_iter([("kind".to_owned(), property.kind.name().into())]);
                let mut flag = |name: &str, is_set: bool| {
                    if is_set {
                        body.insert(name.to_owned(), true.into());
                    }
                };
                flag("optional", property.optional);
                flag("unique", property.unique);
                // A unique property always has an index.
                flag("index", property.index.is_some() && !property.unique);
                (name.clone(), Json::Object(body))
            });
            Json::Object(all.collect())
        };
        let body = |allows_undeclared: bool, all: &BTreeMap<String, Property>| {
            let mut body = Map::new();
            if allows_undeclared {
                body.insert("undeclared".to_owned(), "allow".into());
            }
            if !all.is_empty() {
                body.insert("properties".to_owned(), properties(all));
            }
            body
        };
        let node_types = self.node_types.iter().map(|(name, of)| {
            let body = body(of.allows_undeclared, &of.properties);
            (name.clone(), Json::Object(body))
        });
        let relationship_types = self.relationship_types.iter().map(|(name, of)| {
            let mut body = body(of.allows_undeclared, &of.properties);
            let name_of = |id| self.node_type_name(id).unwrap_or_default();
            let ends = of
                .endpoints()
                .map(|(from, to)| (name_of(from), name_of(to)));
            let ends: BTreeSet<(&str, &str)> = ends.collect();
            let ends = ends.into_iter().map(|(from, to)| {
                let ends = [("from", from), ("to", to)];
                let ends = ends.map(|(key, name)| (key.to_owned(), Json::from(name)));
                Json::Object(ends.into_iter().collect())
            });
            body.insert("endpoints".to_owned(), Json::Array(ends.collect()));
            (name.clone(), Json::Object(body))
        });
        let mut document = Map::from_iter([("format".to_owned(), Json::from(1))]);
        for (key, types) in [
            ("nodeTypes", node_types.collect::<Map<_, _>>()),
            ("relationshipTypes", relationship_types.collect()),
        ] {
            if !types.is_empty() {
                document.insert(key.to_owned(), Json::Object(types));
            }
        }
        Json::Object(document)
    }
}

#[derive(Default)]
struct Ids(u32);

impl Ids {
    fn next(&mut self) -> CatalogId {
        // The limits above keep a document far below `u32::MAX` objects.
        self.0 += 1;
        CatalogId(self.0)
    }
}

fn error(at: &str, message: impl Into<String>) -> SchemaError {
    SchemaError {
        at: at.to_owned(),
        message: message.into(),
    }
}

/// Extends a JSON Pointer by one token.
fn pointer(at: &str, token: &str) -> String {
    format!("{at}/{}", token.replace('~', "~0").replace('/', "~1"))
}

/// An object with no keys but these.
fn object<'a>(
    value: &'a Json,
    at: &str,
    keys: &[&str],
) -> Result<&'a Map<String, Json>, SchemaError> {
    let map = value
        .as_object()
        .ok_or_else(|| error(at, "expected an object"))?;
    match map.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(error(&pointer(at, key), "unknown key")),
        None => Ok(map),
    }
}

/// The entries of an optional object whose keys are names, in name order.
fn named<'a>(
    value: Option<&'a Json>,
    at: &str,
    limit: usize,
) -> Result<Vec<(&'a String, &'a Json, String)>, SchemaError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let map = value
        .as_object()
        .ok_or_else(|| error(at, "expected an object"))?;
    if map.len() > limit {
        return Err(error(at, format!("at most {limit} entries")));
    }
    let mut entries = Vec::with_capacity(map.len());
    for (name, body) in map {
        let at = pointer(at, name);
        check_name(name, &at)?;
        entries.push((name, body, at));
    }
    // Sorted here because `serde_json` can be built to keep document order.
    entries.sort_unstable_by_key(|(name, ..)| *name);
    Ok(entries)
}

pub(crate) fn check_name(name: &str, at: &str) -> Result<(), SchemaError> {
    if name.is_empty() || name.len() > NAME_BYTES {
        return Err(error(at, "a name is 1 to 256 bytes"));
    }
    if name.starts_with(['_', '$']) {
        return Err(error(at, "a name cannot start with `_` or `$`"));
    }
    if name.chars().any(|c| c.is_ascii_control()) {
        return Err(error(at, "a name cannot hold control characters"));
    }
    Ok(())
}

fn flag(map: &Map<String, Json>, key: &str, at: &str) -> Result<Option<bool>, SchemaError> {
    map.get(key)
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| error(&pointer(at, key), "expected true or false"))
        })
        .transpose()
}

fn allows_undeclared(body: &Map<String, Json>, at: &str) -> Result<bool, SchemaError> {
    match body.get("undeclared").map(Json::as_str) {
        None | Some(Some("reject")) => Ok(false),
        Some(Some("allow")) => Ok(true),
        Some(_) => Err(error(
            &pointer(at, "undeclared"),
            r#"expected "reject" or "allow""#,
        )),
    }
}

type Pairs = BTreeMap<(CatalogId, CatalogId), CatalogId>;

/// The pairs, with IDs that are made up later.
fn endpoints(
    body: &Map<String, Json>,
    at: &str,
    node_types: &BTreeMap<String, NodeType>,
) -> Result<Pairs, SchemaError> {
    let at = pointer(at, "endpoints");
    let pairs = body
        .get("endpoints")
        .and_then(Json::as_array)
        .filter(|pairs| (1..=ENDPOINTS).contains(&pairs.len()))
        .ok_or_else(|| error(&at, "expected 1 to 256 endpoint pairs"))?;
    let mut found = Pairs::new();
    for (index, pair) in pairs.iter().enumerate() {
        let at = pointer(&at, &index.to_string());
        let pair = object(pair, &at, &["from", "to"])?;
        let end = |key: &str| {
            pair.get(key)
                .and_then(Json::as_str)
                .and_then(|name| node_types.get(name))
                .map(|node_type| node_type.id)
                .ok_or_else(|| error(&pointer(&at, key), "expected a node type of this document"))
        };
        if found
            .insert((end("from")?, end("to")?), CatalogId(0))
            .is_some()
        {
            return Err(error(&at, "repeated endpoint pair"));
        }
    }
    Ok(found)
}

fn properties(
    body: &Map<String, Json>,
    at: &str,
    of_node: bool,
    ids: &mut Ids,
) -> Result<BTreeMap<String, Property>, SchemaError> {
    // Only node properties can be unique or indexed.
    let keys: &[&str] = if of_node {
        &["kind", "optional", "unique", "index"]
    } else {
        &["kind", "optional"]
    };
    let mut found = BTreeMap::new();
    for (name, body, at) in named(
        body.get("properties"),
        &pointer(at, "properties"),
        PROPERTIES,
    )? {
        let body = object(body, &at, keys)?;
        let kind = match body.get("kind").and_then(Json::as_str) {
            Some("boolean") => Kind::Boolean,
            Some("int") => Kind::Int,
            Some("float") => Kind::Float,
            Some("string") => Kind::String,
            _ => {
                return Err(error(
                    &pointer(&at, "kind"),
                    r#"expected "boolean", "int", "float", or "string""#,
                ));
            }
        };
        let unique = flag(body, "unique", &at)?.unwrap_or(false);
        let index = flag(body, "index", &at)?;
        if unique && index == Some(false) {
            return Err(error(
                &pointer(&at, "index"),
                "a unique property is indexed",
            ));
        }
        let property = Property {
            id: ids.next(),
            kind,
            optional: flag(body, "optional", &at)?.unwrap_or(false),
            unique,
            index: (unique || index.unwrap_or(false)).then_some(CatalogId(0)),
        };
        found.insert(name.clone(), property);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};

    fn load(document: &Json) -> Result<Catalog, SchemaError> {
        Catalog::from_schema_document(&document.to_string())
    }
    fn refused(document: &Json) -> SchemaError {
        load(document).expect_err("the document should be refused")
    }
    /// One node type `T` with one property `k`.
    fn with_property(property: Json) -> Json {
        json!({"format": 1, "nodeTypes": {"T": {"properties": {"k": property}}}})
    }

    #[test]
    fn every_corpus_document_is_accepted_or_refused_as_it_says() {
        let corpus = include_str!("../../../spec/corpus/schema-documents.json");
        let corpus: Json = serde_json::from_str(corpus).unwrap();
        let cases = corpus["cases"].as_array().unwrap();
        assert!(cases.len() >= 15);
        for case in cases {
            let loaded = load(&case["document"]);
            assert_eq!(
                loaded.is_ok(),
                case["valid"] == true,
                "{}: {loaded:?}",
                case["name"]
            );
        }
    }

    #[test]
    fn the_reference_schemas_load() {
        for text in [
            include_str!("../../../spec/corpus/reference/schema.json"),
            include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json"),
            include_str!("../../../spec/corpus/schemas/d2-data-lineage.json"),
        ] {
            Catalog::from_schema_document(text).unwrap();
        }
    }

    #[test]
    fn a_catalog_can_be_written_as_a_document() {
        let corpus = include_str!("../../../spec/corpus/schema-documents.json");
        let corpus: Json = serde_json::from_str(corpus).unwrap();
        let mut documents: Vec<Json> = Vec::new();
        for group in corpus.as_object().unwrap().values() {
            let cases = group.as_array().into_iter().flatten();
            documents.extend(cases.map(|case| case["document"].clone()));
        }
        for file in ["d1-dependency-impact", "d2-data-lineage"] {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/corpus/schemas/");
            let text = std::fs::read_to_string(format!("{path}{file}.json")).unwrap();
            documents.push(serde_json::from_str(&text).unwrap());
        }
        let mut written = 0;
        for catalog in documents.iter().filter_map(|document| load(document).ok()) {
            let document = catalog.to_schema_document();
            // The IDs follow from the names, so they are the same too.
            assert_eq!(load(&document).as_ref(), Ok(&catalog), "{document}");
            assert_eq!(load(&document).unwrap().to_schema_document(), document);
            written += 1;
        }
        assert!(written >= 5, "{written}");
    }

    #[test]
    fn the_catalog_holds_what_the_document_declares() {
        let catalog = load(&json!({
            "$schema": "https://manjodb.dev/schema-document/v1.json",
            "format": 1,
            "nodeTypes": {
                "User": {"properties": {
                    "name": {"kind": "string", "unique": true},
                    "age": {"kind": "int", "optional": true, "index": true},
                }},
                "Company": {"undeclared": "allow"},
            },
            "relationshipTypes": {
                "WORKS_AT": {
                    "endpoints": [{"from": "User", "to": "Company"}],
                    "properties": {"since": {"kind": "float"}},
                },
            },
        }))
        .unwrap();

        let user = catalog.node_type("User").unwrap();
        let company = catalog.node_type("Company").unwrap();
        assert!(!user.allows_undeclared);
        assert!(company.allows_undeclared);
        assert!(
            catalog.node_type("user").is_none(),
            "names are compared byte for byte"
        );

        let name = &user.properties["name"];
        assert_eq!(
            (name.kind, name.optional, name.unique, name.index.is_some()),
            (Kind::String, false, true, true)
        );
        let age = &user.properties["age"];
        assert_eq!(
            (age.kind, age.optional, age.unique, age.index.is_some()),
            (Kind::Int, true, false, true)
        );

        let works_at = catalog.relationship_type("WORKS_AT").unwrap();
        assert!(!works_at.allows_undeclared);
        assert_eq!(works_at.properties["since"].kind, Kind::Float);
        assert!(works_at.allows(user.id, company.id));
        assert!(
            !works_at.allows(company.id, user.id),
            "a pair has a direction"
        );
        assert_eq!(
            works_at.endpoints().collect::<Vec<_>>(),
            [(user.id, company.id)]
        );
        assert_eq!(catalog.node_type_name(company.id), Some("Company"));
        assert_eq!(catalog.node_type_name(works_at.id), None);
        assert_eq!(
            catalog.relationship_type_name(works_at.id),
            Some("WORKS_AT")
        );
        assert_eq!(catalog.relationship_type_name(company.id), None);
    }

    #[test]
    fn catalog_ids_come_from_one_counter_and_ignore_document_order() {
        let one = r#"{"format":1,"nodeTypes":{"B":{"properties":{"y":{"kind":"int"}}},"A":{}},
                      "relationshipTypes":{"R":{"endpoints":[{"from":"A","to":"B"}]}}}"#;
        let other = r#"{"relationshipTypes":{"R":{"endpoints":[{"to":"B","from":"A"}]}},
                        "nodeTypes":{"A":{},"B":{"properties":{"y":{"kind":"int"}}}},"format":1}"#;
        let catalog = Catalog::from_schema_document(one).unwrap();
        assert_eq!(catalog, Catalog::from_schema_document(other).unwrap());

        let mut ids: Vec<u32> = [
            catalog.node_type("A").unwrap().id,
            catalog.node_type("B").unwrap().id,
            catalog.node_type("B").unwrap().properties["y"].id,
            catalog.relationship_type("R").unwrap().id,
        ]
        .map(CatalogId::get)
        .to_vec();
        ids.sort_unstable();
        assert_eq!(ids, [1, 2, 3, 4]);
    }

    /// Rules of RFC-0003 §2 that the JSON Schema cannot express.
    #[test]
    fn refuses_what_the_json_schema_cannot() {
        let unknown_end = json!({"format": 1, "nodeTypes": {"A": {}},
            "relationshipTypes": {"R": {"endpoints": [{"from": "A", "to": "Nope"}]}}});
        let error = refused(&unknown_end);
        assert_eq!(error.at, "/relationshipTypes/R/endpoints/0/to");

        // 129 two-byte characters are within 256 characters but over 256 bytes.
        let long = "é".repeat(129);
        refused(&json!({"format": 1, "nodeTypes": {long: {}}}));
        load(&json!({"format": 1, "nodeTypes": {"é".repeat(128): {}}})).unwrap();

        let repeated = r#"{"format":1,"nodeTypes":{"T":{},"T":{}}}"#;
        assert!(Catalog::from_schema_document(repeated).is_err());

        let padding = " ".repeat(1 << 20);
        let oversized = format!(r#"{{"format":1}}{padding}"#);
        assert!(Catalog::from_schema_document(&oversized).is_err());
    }

    #[test]
    fn refuses_a_wrong_shape_instead_of_guessing() {
        for document in [
            json!([1]),
            json!({}),
            json!({"format": "1"}),
            json!({"format": 1, "$schema": 1}),
            json!({"format": 1, "nodeTypes": null}),
            json!({"format": 1, "nodeTypes": []}),
            json!({"format": 1, "nodeTypes": {"": {}}}),
            json!({"format": 1, "nodeTypes": {"T": []}}),
            json!({"format": 1, "nodeTypes": {"T": {"propertys": {}}}}),
            with_property(json!(["int"])),
            with_property(json!({"kind": "int", "optional": null})),
            with_property(json!({"kind": "int", "optional": "yes"})),
            with_property(json!({"kind": "int", "default": 1})),
        ] {
            refused(&document);
        }
    }

    #[test]
    fn enforces_the_size_limits() {
        let types = |n| {
            let types: serde_json::Map<String, Json> =
                (0..n).map(|i| (format!("T{i}"), json!({}))).collect();
            json!({"format": 1, "nodeTypes": types})
        };
        load(&types(1000)).unwrap();
        refused(&types(1001));

        let properties = |n| {
            let properties: serde_json::Map<String, Json> = (0..n)
                .map(|i| (format!("p{i}"), json!({"kind": "int"})))
                .collect();
            json!({"format": 1, "nodeTypes": {"T": {"properties": properties}}})
        };
        load(&properties(256)).unwrap();
        refused(&properties(257));
    }

    #[test]
    fn an_error_says_where_and_carries_its_code() {
        let error = refused(&with_property(json!({"kind": "date"})));
        assert_eq!(error.at, "/nodeTypes/T/properties/k/kind");
        assert_eq!(SchemaError::CODE, "C0001");
        assert!(
            error
                .to_string()
                .starts_with("invalid schema document at /nodeTypes/T/properties/k/kind: ")
        );
    }
}
