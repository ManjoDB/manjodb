//! The schema of one epoch, as the graph layer uses it, and where to get it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use manjo_core::{Catalog, CatalogId, Parts, encode_ordered};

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
}

/// An index of a node type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Indexed {
    pub index: CatalogId,
    pub property: CatalogId,
    pub unique: bool,
}

/// What the schema says, by ID.
#[derive(Debug, Default)]
pub(crate) struct Rules {
    /// The indexes of each node type.
    pub nodes: HashMap<CatalogId, Vec<Indexed>>,
    /// The node types each relationship type may join, as (from, to).
    pub edges: HashMap<CatalogId, HashSet<(CatalogId, CatalogId)>>,
    /// The type that declares each property.
    pub properties: HashMap<CatalogId, CatalogId>,
    /// Every index, by its ID.
    pub indexes: HashMap<CatalogId, Indexed>,
}

impl Rules {
    fn new(catalog: &Catalog) -> Self {
        let mut rules = Self::default();
        for (_, node_type) in catalog.node_types() {
            let mut indexes = Vec::new();
            for property in node_type.properties.values() {
                rules.properties.insert(property.id, node_type.id);
                if let Some(index) = property.index {
                    let indexed = Indexed {
                        index,
                        property: property.id,
                        unique: property.unique,
                    };
                    rules.indexes.insert(index, indexed);
                    indexes.push(indexed);
                }
            }
            rules.nodes.insert(node_type.id, indexes);
        }
        for (_, relationship) in catalog.relationship_types() {
            for property in relationship.properties.values() {
                rules.properties.insert(property.id, relationship.id);
            }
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
        let owner = self.properties.get(&property)?;
        let mut indexes = self.nodes.get(owner)?.iter();
        let found = indexes.find(|on| on.property == property);
        found.map(|on| on.index)
    }
}

impl Schema {
    pub fn new(epoch: u64, catalog: Catalog) -> Self {
        let rules = Rules::new(&catalog);
        Self {
            epoch,
            catalog,
            rules,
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
        let catalog = catalog.map_err(|problems| {
            let first = problems.into_iter().next().unwrap_or_default();
            Error::Corrupt(first)
        })?;
        Ok(Self::new(epoch, catalog))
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
) -> std::result::Result<Catalog, Vec<String>> {
    let mut problems = Vec::new();
    if epoch == 0 && !objects.is_empty() {
        problems.push("there is a schema, and no change ever made one".to_owned());
    }
    let (mut parts, mut ids, mut numbers) = (Parts::new(), HashSet::new(), HashSet::new());
    for (id, object) in objects {
        // The same ID can be there once for each sort of object.
        if !ids.insert(id) {
            problems.push(format!("there are two catalog objects {}", id.get()));
        }
        match object {
            CatalogRecord::Part(part) => drop(parts.insert(id, part)),
            CatalogRecord::Migration(migration) => {
                let (number, made) = (migration.number, migration.epoch);
                if number == 0 || !numbers.insert(number) {
                    problems.push(format!("there cannot be another migration {number}"));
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
    match Catalog::from_parts(&parts, next_id) {
        Ok(catalog) if problems.is_empty() => Ok(catalog),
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
