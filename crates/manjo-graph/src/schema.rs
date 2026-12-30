//! The schema of one epoch, as the graph layer uses it, and where to get it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use manjo_core::{Catalog, CatalogId, Kind, Parts, Property, Value, encode_ordered};

use crate::graph::{Error, Result, number, scan};
use crate::layout::{self, CatalogRecord, Key, NodeRecord, PropertyKey};
use crate::store::Read;
use crate::sum;

/// The catalog of one epoch.
#[derive(Debug)]
pub(crate) struct Schema {
    pub epoch: u64,
    pub catalog: Catalog,
    pub rules: Rules,
    /// The checksums of the migrations that were applied, by number, from 1.
    pub migrations: Migrations,
}

pub(crate) type Migrations = BTreeMap<u32, [u8; 32]>;

/// An index of a node type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Indexed {
    pub index: CatalogId,
    pub property: CatalogId,
    pub unique: bool,
}

/// The longest text, in bytes (RFC-0001 §4).
const STRING_BYTES: usize = 64 << 10;
/// The longest name (RFC-0002 §7).
const NAME_BYTES: usize = 256;

/// A declared property.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Declared {
    kind: Kind,
    pub required: bool,
    /// Its index, if two nodes may not share a value.
    pub unique: Option<CatalogId>,
}

pub(crate) fn kind_of(value: &Value) -> Kind {
    match value {
        Value::Bool(_) => Kind::Boolean,
        Value::Int(_) => Kind::Int,
        Value::Float(_) => Kind::Float,
        Value::String(_) => Kind::String,
    }
}

/// What a node type or a relationship type demands of its properties.
#[derive(Debug, Default)]
pub(crate) struct TypeRules {
    pub allows_undeclared: bool,
    /// By ID, which is the order in which failures are reported.
    pub declared: BTreeMap<CatalogId, Declared>,
    names: HashSet<String>,
    /// Whether anything can only be checked at the end of a write.
    pub deferred: bool,
}

impl TypeRules {
    fn new(allows_undeclared: bool, properties: &BTreeMap<String, Property>) -> Self {
        let declared = properties.values().map(|property| {
            let declared = Declared {
                kind: property.kind,
                required: !property.optional,
                unique: property.index.filter(|_| property.unique),
            };
            (property.id, declared)
        });
        let declared: BTreeMap<_, _> = declared.collect();
        let mut all = declared.values();
        Self {
            allows_undeclared,
            deferred: all.any(|on| on.required || on.unique.is_some()),
            declared,
            names: properties.keys().cloned().collect(),
        }
    }

    /// Whether an object of the type may have this property at all.
    pub fn has(&self, key: &PropertyKey) -> bool {
        match key {
            PropertyKey::Declared(id) => self.declared.contains_key(id),
            // A declared name has an ID. Under its name, no rule would see it.
            PropertyKey::Undeclared(name) => {
                self.allows_undeclared
                    && !self.names.contains(name)
                    && (1..=NAME_BYTES).contains(&name.len())
                    && !name.starts_with(['_', '$'])
            }
        }
    }

    /// Whether an object of the type may have this property with this value. How
    /// long an indexed value may be is checked with its index entry.
    pub fn allows(&self, key: &PropertyKey, value: &Value) -> Result {
        if !self.has(key) {
            return Err(Error::NotAllowed);
        }
        if let PropertyKey::Declared(property) = *key
            && self.declared[&property].kind != kind_of(value)
        {
            return Err(Error::WrongKind { property });
        }
        match value {
            Value::String(text) if text.len() > STRING_BYTES => Err(Error::TooLong),
            _ => Ok(()),
        }
    }
}

/// What the schema says, by ID.
#[derive(Debug, Default)]
pub(crate) struct Rules {
    /// The indexes of each node type.
    pub nodes: HashMap<CatalogId, Vec<Indexed>>,
    /// The node types each relationship type may join, as (from, to).
    pub edges: HashMap<CatalogId, HashSet<(CatalogId, CatalogId)>>,
    /// What each type demands of its properties, for both sorts of types.
    pub types: HashMap<CatalogId, TypeRules>,
    /// Every index, by its ID.
    pub indexes: HashMap<CatalogId, Indexed>,
    /// The index on each property that has one.
    pub on: HashMap<CatalogId, CatalogId>,
}

impl Rules {
    pub fn new(catalog: &Catalog) -> Self {
        let mut rules = Self::default();
        for (_, node_type) in catalog.node_types() {
            let mut indexes = Vec::new();
            for property in node_type.properties.values() {
                if let Some(index) = property.index {
                    let indexed = Indexed {
                        index,
                        property: property.id,
                        unique: property.unique,
                    };
                    rules.indexes.insert(index, indexed);
                    rules.on.insert(property.id, index);
                    indexes.push(indexed);
                }
            }
            rules.nodes.insert(node_type.id, indexes);
            let demands = TypeRules::new(node_type.allows_undeclared, &node_type.properties);
            rules.types.insert(node_type.id, demands);
        }
        for (_, relationship) in catalog.relationship_types() {
            let demands = TypeRules::new(relationship.allows_undeclared, &relationship.properties);
            rules.types.insert(relationship.id, demands);
            let endpoints = relationship.endpoints().collect();
            rules.edges.insert(relationship.id, endpoints);
        }
        rules
    }

    pub fn allows(&self, type_id: CatalogId, from: CatalogId, to: CatalogId) -> bool {
        let pairs = self.edges.get(&type_id);
        pairs.is_some_and(|pairs| pairs.contains(&(from, to)))
    }

    /// The index entries a node must have, in their ordered form.
    pub fn entries(&self, record: &NodeRecord) -> Vec<(CatalogId, Vec<u8>, bool)> {
        let indexed = self.nodes.get(&record.type_id).into_iter().flatten();
        let entries = indexed.filter_map(|on| {
            let value = record.properties.get(&PropertyKey::Declared(on.property))?;
            let mut ordered = Vec::new();
            encode_ordered(value, &mut ordered);
            Some((on.index, ordered, on.unique))
        });
        entries.collect()
    }

    /// The index on a property.
    pub fn index_on(&self, property: CatalogId) -> Option<CatalogId> {
        self.on.get(&property).copied()
    }
}

impl Schema {
    pub fn new(epoch: u64, catalog: Catalog, migrations: Migrations) -> Self {
        let rules = Rules::new(&catalog);
        Self {
            epoch,
            catalog,
            rules,
            migrations,
        }
    }

    /// Reads the catalog from the store.
    fn load(read: &impl Read, epoch: u64) -> Result<Self> {
        let mut objects = Vec::new();
        for entry in scan(read, layout::CATALOGS)? {
            let (key, value) = entry?;
            let Key::Catalog { sort, id } = key else {
                return Err(Error::Corrupt("an object of the catalog".to_owned()));
            };
            let object = CatalogRecord::decode(sort, value.as_ref());
            let damaged = |_| Error::Corrupt(format!("catalog object {}", id.get()));
            objects.push((id, object.map_err(damaged)?));
        }
        let catalog = put_together(epoch, objects, next_id(read)?);
        let (catalog, migrations) = catalog.map_err(|problems| {
            let first = problems.into_iter().next().unwrap_or_default();
            Error::Corrupt(first)
        })?;
        Ok(Self::new(epoch, catalog, migrations))
    }
}

/// The ID that the next new object of the catalog gets.
pub(crate) fn next_id(read: &impl Read) -> Result<u32> {
    let name = "next_catalog_id";
    let bytes = sum::get(read, &Key::Meta(name.to_owned()).encode())?;
    let bytes = bytes.ok_or_else(|| Error::Corrupt(format!("`{name}` is missing")))?;
    layout::decode_next_catalog_id(bytes.as_ref()).map_err(|_| Error::Corrupt(name.to_owned()))
}

/// The catalog that these objects are, or everything that is wrong with them.
pub(crate) fn put_together(
    epoch: u64,
    objects: Vec<(CatalogId, CatalogRecord)>,
    next_id: u32,
) -> std::result::Result<(Catalog, Migrations), Vec<String>> {
    let mut problems = Vec::new();
    if epoch == 0 && !objects.is_empty() {
        problems.push("there is a schema, and no change ever made one".to_owned());
    }
    let (mut parts, mut ids) = (Parts::new(), HashSet::new());
    let mut migrations = Migrations::new();
    for (id, object) in objects {
        // The same ID can be there once for each sort of object.
        if !ids.insert(id) {
            problems.push(format!("there are two catalog objects {}", id.get()));
        }
        match object {
            CatalogRecord::Part(part) => drop(parts.insert(id, part)),
            CatalogRecord::Migration(migration) => {
                let (number, made) = (migration.number, migration.epoch);
                if migrations.insert(number, migration.checksum).is_some() {
                    problems.push(format!("there are two migrations {number}"));
                }
                if made == 0 || made > epoch {
                    problems.push(format!(
                        "migration {number} made epoch {made}, and the last is {epoch}"
                    ));
                }
                if id.get() >= next_id {
                    problems.push(format!("migration {number} is past the counter {next_id}"));
                }
            }
        }
    }
    if let Some((number, _)) = (1..).zip(migrations.keys()).find(|(n, found)| n != *found) {
        problems.push(format!("migration {number} is missing"));
    }
    match Catalog::from_parts(&parts, next_id) {
        Ok(catalog) if problems.is_empty() => Ok((catalog, migrations)),
        Ok(_) => Err(problems),
        Err(more) => {
            problems.extend(more);
            Err(problems)
        }
    }
}

/// The catalogs in use. A read normally finds its own here, and decodes nothing.
#[derive(Debug, Default)]
pub(crate) struct Schemas(Mutex<Known>);

#[derive(Debug, Default)]
struct Known {
    /// The one of the latest commit that anyone has read.
    latest: Option<Arc<Schema>>,
    /// Those that a snapshot still holds.
    older: Vec<Weak<Schema>>,
}

impl Schemas {
    /// The catalog that this snapshot has, or that this write starts from.
    pub fn of(&self, read: &impl Read) -> Result<Arc<Schema>> {
        let epoch = number(read, "catalog_epoch")?;
        if let Some(found) = self.find(epoch) {
            return Ok(found);
        }
        // Not under the lock, so that others do not wait. Two may do this at once.
        let schema = Arc::new(Schema::load(read, epoch)?);
        self.add(&schema);
        Ok(schema)
    }

    fn find(&self, epoch: u64) -> Option<Arc<Schema>> {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let older = known.older.iter().filter_map(Weak::upgrade);
        let mut all = known.latest.iter().cloned().chain(older);
        all.find(|schema| schema.epoch == epoch)
    }

    /// Adds the catalog of a commit. It must be committed.
    pub fn add(&self, schema: &Arc<Schema>) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.older.retain(|older| older.strong_count() > 0);
        let latest = known.latest.as_ref().map(|latest| latest.epoch);
        if latest.is_none_or(|latest| latest < schema.epoch) {
            let before = known.latest.replace(Arc::clone(schema));
            known.older.extend(before.as_ref().map(Arc::downgrade));
        } else if latest != Some(schema.epoch) {
            known.older.push(Arc::downgrade(schema));
        }
    }
}
