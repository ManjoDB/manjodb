//! Migrations applied to data (RFC-0003 §4.3). The whole file runs on a copy,
//! and data constraints are checked once, against the final catalog.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{
    Catalog, CatalogCode, CatalogError, CatalogId, Change, Migration, Property, Step, Target,
    encode_ordered,
};

use crate::database::{Data, Database, Element, Properties};
use crate::load::{INDEXED_BYTES, fits};
use crate::page::Limits;

type Result<T = ()> = std::result::Result<T, CatalogError>;

/// How many IDs an error lists.
const IDS: usize = 10;

/// The work a migration has done against its limits.
struct Meter {
    examined: u64,
    limits: Limits,
}

impl Meter {
    /// Counts objects about to be read.
    fn charge(&mut self, objects: usize) -> Result {
        self.examined = self.examined.saturating_add(objects as u64);
        if self.examined > self.limits.examined_objects {
            let message = format!(
                "more than {} objects examined",
                self.limits.examined_objects
            );
            return Err(CatalogError::new(CatalogCode::BudgetExceeded, message));
        }
        if self.limits.expired() {
            let message = "the migration ran past its deadline";
            return Err(CatalogError::new(CatalogCode::DeadlineExceeded, message));
        }
        Ok(())
    }
}

/// A constraint a step made stricter, to be checked against the final catalog.
struct Tightening {
    step: usize,
    type_id: CatalogId,
    rule: Rule,
}

#[derive(Clone, Copy)]
enum Rule {
    Required(CatalogId),
    Unique(CatalogId),
    Indexed(CatalogId),
    NoUndeclared,
}

impl Database {
    /// The catalog.
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// The catalog epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Applies a migration file. `false` means that it was applied before, and
    /// nothing happened.
    ///
    /// `limits` gives the budget of objects examined and the deadline.
    ///
    /// # Errors
    ///
    /// The first rule the file breaks. Nothing is changed.
    pub fn migrate(&mut self, file: &str, limits: Limits) -> Result<bool> {
        let migration = Migration::parse(file)?;
        let next = self.migrations.len() as u64 + 1;
        if migration.number >= 1 && migration.number < next {
            let applied = &self.migrations[(migration.number - 1) as usize];
            return if *applied == migration.checksum {
                Ok(false)
            } else {
                let message = "another file was applied with this number";
                Err(CatalogError::new(CatalogCode::ChecksumMismatch, message))
            };
        }
        if migration.number != next {
            let message = format!("the next migration is number {next}");
            return Err(CatalogError::new(CatalogCode::MigrationOutOfOrder, message));
        }
        if migration.expected_epoch != self.epoch {
            let message = format!("the catalog is at epoch {}", self.epoch);
            return Err(CatalogError::new(CatalogCode::EpochConflict, message));
        }

        let mut catalog = self.catalog.clone();
        let mut data = self.data.clone();
        let mut tightened = Vec::new();
        let mut meter = Meter {
            examined: 0,
            limits,
        };
        for (index, step) in migration.steps.iter().enumerate() {
            apply(
                &mut catalog,
                &mut data,
                step,
                index,
                &mut tightened,
                &mut meter,
            )
            .map_err(at(index))?;
        }
        catalog.check_complete()?;
        for tightening in &tightened {
            check(&catalog, &data, tightening, &mut meter).map_err(at(tightening.step))?;
        }

        self.catalog = catalog;
        self.data = data;
        self.epoch += 1;
        self.commit_seq += 1;
        self.migrations.push(migration.checksum);
        Ok(true)
    }
}

fn at(step: usize) -> impl Fn(CatalogError) -> CatalogError {
    move |mut error| {
        error.step = Some(step);
        error
    }
}

fn type_id(catalog: &Catalog, on: &Target) -> Option<CatalogId> {
    match on {
        Target::Node(name) => catalog.node_type(name).map(|t| t.id),
        Target::Relationship(name) => catalog.relationship_type(name).map(|t| t.id),
    }
}

/// The declared properties of the type with this ID, and whether it allows others.
fn parts(catalog: &Catalog, id: CatalogId) -> Option<(&BTreeMap<String, Property>, bool)> {
    let node = catalog
        .node_type_name(id)
        .and_then(|n| catalog.node_type(n));
    if let Some(found) = node {
        return Some((&found.properties, found.allows_undeclared));
    }
    let relationship = catalog
        .relationship_type_name(id)
        .and_then(|n| catalog.relationship_type(n));
    relationship.map(|found| (&found.properties, found.allows_undeclared))
}

/// The nodes or edges of one type. One counter numbers every kind of type.
fn objects(data: &Data, type_id: CatalogId) -> impl Iterator<Item = (Element, &Properties)> {
    let nodes = data
        .nodes
        .iter()
        .filter(move |(_, node)| node.type_id == type_id)
        .map(|(id, node)| (Element::Node(*id), &node.properties));
    let edges = data
        .edges
        .iter()
        .filter(move |(_, edge)| edge.type_id == type_id)
        .map(|(id, edge)| (Element::Edge(*id), &edge.properties));
    nodes.chain(edges)
}

fn holding(data: &Data, type_id: CatalogId, name: &str) -> Vec<Element> {
    objects(data, type_id)
        .filter(|(_, properties)| properties.contains_key(name))
        .map(|(element, _)| element)
        .collect()
}

/// An error about objects, with their count and the first of their IDs.
fn about(code: CatalogCode, elements: &[Element], what: &str) -> CatalogError {
    let mut error = CatalogError::new(code, format!("{} objects {what}", elements.len()));
    error.count = elements.len();
    error.ids = elements
        .iter()
        .take(IDS)
        .map(|element| match element {
            Element::Node(id) => id.to_string(),
            Element::Edge(id) => id.to_string(),
        })
        .collect();
    error
}

/// Whether the step may remove these objects or their values.
fn accept(step: &Step, losing: &[Element]) -> Result {
    if losing.is_empty() || step.accept_data_loss {
        return Ok(());
    }
    let what = "would lose data; set `accept_data_loss` to allow it";
    Err(about(CatalogCode::DataLossNotAccepted, losing, what))
}

fn remove(data: &mut Data, elements: &[Element]) {
    for element in elements {
        match element {
            // A node type is dropped only after its pairs, so no edge is left.
            Element::Node(id) => {
                data.nodes.remove(id);
            }
            Element::Edge(id) => data.remove_edge(*id),
        }
    }
}

/// Applies one step to the catalog and the data.
fn apply(
    catalog: &mut Catalog,
    data: &mut Data,
    step: &Step,
    index: usize,
    tightened: &mut Vec<Tightening>,
    meter: &mut Meter,
) -> Result {
    meter.charge(0)?;
    let before = catalog.clone();
    // Also refuses names that are unknown or taken, so the lookups below succeed.
    catalog.apply(&step.change)?;
    let mut tighten = |type_id, rule| {
        tightened.push(Tightening {
            step: index,
            type_id,
            rule,
        });
    };
    match &step.change {
        Change::DropType(on) => {
            if let Some(id) = type_id(&before, on) {
                meter.charge(objects(data, id).count())?;
                let losing: Vec<Element> = objects(data, id).map(|(e, _)| e).collect();
                accept(step, &losing)?;
                remove(data, &losing);
            }
        }
        Change::RemoveEndpoint { name, from, to } => {
            let ids = (
                before.relationship_type(name).map(|t| t.id),
                before.node_type(from).map(|t| t.id),
                before.node_type(to).map(|t| t.id),
            );
            let (Some(relationship), Some(from), Some(to)) = ids else {
                return Ok(());
            };
            meter.charge(data.edges.len())?;
            let end = |id| data.nodes.get(id).map(|n| n.type_id);
            let losing: Vec<Element> = data
                .edges
                .iter()
                .filter(|(_, e)| {
                    e.type_id == relationship
                        && end(&e.from) == Some(from)
                        && end(&e.to) == Some(to)
                })
                .map(|(id, _)| Element::Edge(*id))
                .collect();
            accept(step, &losing)?;
            remove(data, &losing);
        }
        Change::DropProperty { on, name } => {
            if let Some(id) = type_id(&before, on) {
                meter.charge(objects(data, id).count())?;
                let losing = holding(data, id, name);
                accept(step, &losing)?;
                for element in losing {
                    if let Some(properties) = data.properties_mut(element) {
                        properties.remove(name);
                    }
                }
            }
        }
        Change::RenameProperty { on, from, to } => {
            if let Some(id) = type_id(&before, on) {
                meter.charge(objects(data, id).count())?;
                // Only a type that allows undeclared properties can hold `to`.
                let holders = holding(data, id, to);
                if !holders.is_empty() {
                    let what = "hold an undeclared property of the new name";
                    return Err(about(CatalogCode::NameTaken, &holders, what));
                }
                for element in holding(data, id, from) {
                    if let Some(properties) = data.properties_mut(element)
                        && let Some(value) = properties.remove(from)
                    {
                        properties.insert(to.clone(), value);
                    }
                }
            }
        }
        Change::AddProperty {
            on,
            name,
            kind,
            optional,
        } => {
            let Some(id) = type_id(catalog, on) else {
                return Ok(());
            };
            meter.charge(objects(data, id).count())?;
            let other_kind: Vec<Element> = objects(data, id)
                .filter(|(_, p)| p.get(name).is_some_and(|value| !fits(*kind, value)))
                .map(|(element, _)| element)
                .collect();
            if !other_kind.is_empty() {
                let what = "hold this property with another kind";
                return Err(about(CatalogCode::ValidationFailed, &other_kind, what));
            }
            if let Some(found) = property(catalog, on, name)
                && !optional
            {
                tighten(id, Rule::Required(found));
            }
        }
        Change::RequireProperty { on, name } => {
            if let (Some(id), Some(found)) = (type_id(catalog, on), property(catalog, on, name)) {
                tighten(id, Rule::Required(found));
            }
        }
        Change::SetUndeclared { on, allow: false } => {
            if let Some(id) = type_id(catalog, on) {
                tighten(id, Rule::NoUndeclared);
            }
        }
        Change::CreateIndex { on, name, unique } => {
            if let (Some(id), Some(found)) = (type_id(catalog, on), property(catalog, on, name)) {
                tighten(id, Rule::Indexed(found));
                if *unique {
                    tighten(id, Rule::Unique(found));
                }
            }
        }
        // These change no data and can break nothing.
        Change::CreateNodeType { .. }
        | Change::CreateRelationshipType { .. }
        | Change::AddEndpoint { .. }
        | Change::RelaxProperty { .. }
        | Change::SetUndeclared { allow: true, .. }
        | Change::DropIndex { .. }
        | Change::RenameType { .. } => {}
    }
    Ok(())
}

fn property(catalog: &Catalog, on: &Target, name: &str) -> Option<CatalogId> {
    let id = type_id(catalog, on)?;
    parts(catalog, id)?.0.get(name).map(|p| p.id)
}

/// Checks a tightening, if the final catalog still has it.
fn check(catalog: &Catalog, data: &Data, tightening: &Tightening, meter: &mut Meter) -> Result {
    let Some((declared, allows_undeclared)) = parts(catalog, tightening.type_id) else {
        return Ok(());
    };
    let find = |id| declared.iter().find(|(_, p)| p.id == id);
    let ordered = |properties: &Properties, name: &str| {
        properties.get(name).map(|value| {
            let mut key = Vec::new();
            encode_ordered(value, &mut key);
            key
        })
    };
    let all = || objects(data, tightening.type_id);
    let still_applies = match tightening.rule {
        Rule::Required(id) => find(id).is_some_and(|(_, p)| !p.optional),
        Rule::Indexed(id) => find(id).is_some_and(|(_, p)| p.index.is_some()),
        Rule::Unique(id) => find(id).is_some_and(|(_, p)| p.unique),
        Rule::NoUndeclared => !allows_undeclared,
    };
    if !still_applies {
        return Ok(());
    }
    meter.charge(all().count())?;
    let (failing, what): (Vec<Element>, &str) = match tightening.rule {
        Rule::Required(id) => {
            let Some((name, _)) = find(id) else {
                return Ok(());
            };
            let lacking = all().filter(|(_, p)| !p.contains_key(name));
            (
                lacking.map(|(e, _)| e).collect(),
                "lack a required property",
            )
        }
        Rule::Indexed(id) => {
            let Some((name, _)) = find(id) else {
                return Ok(());
            };
            let long = all()
                .filter(|(_, p)| ordered(p, name).is_some_and(|key| key.len() > INDEXED_BYTES));
            (
                long.map(|(e, _)| e).collect(),
                "hold a value too long to index",
            )
        }
        Rule::Unique(id) => {
            let Some((name, _)) = find(id) else {
                return Ok(());
            };
            let mut holders: BTreeMap<Vec<u8>, Vec<Element>> = BTreeMap::new();
            for (element, properties) in all() {
                if let Some(key) = ordered(properties, name) {
                    holders.entry(key).or_default().push(element);
                }
            }
            let repeated: BTreeSet<Element> = holders
                .into_values()
                .filter(|holders| holders.len() > 1)
                .flatten()
                .collect();
            (repeated.into_iter().collect(), "share a unique value")
        }
        Rule::NoUndeclared => {
            let extra = all().filter(|(_, p)| p.keys().any(|name| !declared.contains_key(name)));
            (
                extra.map(|(e, _)| e).collect(),
                "hold an undeclared property",
            )
        }
    };
    if failing.is_empty() {
        Ok(())
    } else {
        Err(about(CatalogCode::ValidationFailed, &failing, what))
    }
}
