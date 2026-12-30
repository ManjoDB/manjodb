//! Migrations (RFC-0003 §4.3). All steps run in one write transaction, in order,
//! and what they make stricter is checked once, against the final catalog.
//!
//! Objects are read a page at a time, so that a type need not fit in memory. What
//! a migration changes has to: it goes into one log entry.

use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Instant;

use manjo_core::{
    Catalog, CatalogCode, CatalogError, CatalogId, Change, EdgeId, Kind, Migration, NodeId, Step,
    Target, Value, encode_ordered,
};

use super::{
    Element, Error, Graph, INDEXED_BYTES, Receipt, Request, Result, Transaction, edge, node,
    scan_from,
};
use crate::layout::{
    self, CatalogRecord, EMPTY, EdgeRecord, Key, MigrationRecord, NodeRecord, Properties,
    PropertyKey, Sort,
};
use crate::schema::{Rules, Schema, kind_of};
use crate::store::{Store, Write};
use crate::sum;

/// How many objects are read at once.
const PAGE: usize = 1000;
/// How many IDs an error lists.
const IDS: usize = 10;

/// How much a migration may do.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Objects and index entries it reads.
    pub examined: u64,
    /// Objects it creates, changes, or removes.
    pub changed: usize,
    /// When it must have finished. `None` sets no time limit.
    pub deadline: Option<Instant>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            examined: 10_000_000,
            changed: 1_000_000,
            deadline: None,
        }
    }
}

impl<S: Store> Graph<S> {
    /// Applies a migration file. `None` means that this file was applied before,
    /// and nothing happened.
    ///
    /// # Errors
    ///
    /// [`Error::Schema`] with the first rule the file breaks, or any error of a
    /// write. Nothing is changed.
    pub fn migrate(
        &self,
        file: &str,
        request: &Request,
        limits: Limits,
    ) -> Result<Option<Receipt>> {
        let migration = Migration::parse(file)?;
        self.unless_done(request, |tx| {
            if tx.is_applied(&migration)? {
                return Ok(ControlFlow::Break(()));
            }
            tx.change(&migration.steps, limits, Some(&migration))?;
            Ok(ControlFlow::Continue(()))
        })
    }

    /// Makes the schema equivalent to this one, without a migration file. That is
    /// for development databases: files written before no longer apply. `None`
    /// means that it was equivalent already, and nothing happened.
    ///
    /// # Errors
    ///
    /// As for [`Graph::migrate`]. A change that would lose data needs
    /// `accept_data_loss`.
    pub fn push(
        &self,
        desired: &Catalog,
        accept_data_loss: bool,
        request: &Request,
        limits: Limits,
    ) -> Result<Option<Receipt>> {
        self.unless_done(request, |tx| {
            let changes = tx.catalog().diff(desired)?;
            if changes.is_empty() {
                return Ok(ControlFlow::Break(()));
            }
            let steps = changes.into_iter().map(|change| Step {
                change,
                accept_data_loss,
            });
            tx.change(&steps.collect::<Vec<_>>(), limits, None)?;
            Ok(ControlFlow::Continue(()))
        })
    }

    /// A write that can find out that there is nothing to do. Then it leaves
    /// nothing behind, not even a receipt.
    fn unless_done(
        &self,
        request: &Request,
        work: impl FnOnce(&mut Transaction<'_, S::Writer<'_>>) -> Result<ControlFlow<()>>,
    ) -> Result<Option<Receipt>> {
        let mut nothing = false;
        let done = self.write(request, |tx| match work(tx)? {
            ControlFlow::Continue(()) => Ok(Vec::new()),
            ControlFlow::Break(()) => {
                nothing = true;
                Err(Error::Conflict)
            }
        });
        match nothing {
            true => Ok(None),
            false => done.map(Some),
        }
    }
}

/// The work a migration has done against its limits.
struct Meter {
    examined: u64,
    limits: Limits,
}

impl Meter {
    /// Counts objects about to be read.
    fn charge(&mut self, objects: usize) -> Result {
        self.examined = self.examined.saturating_add(objects as u64);
        let refuse = |code, message: String| Err(CatalogError::new(code, message).into());
        if self.examined > self.limits.examined {
            let limit = self.limits.examined;
            let message = format!("more than {limit} objects examined");
            return refuse(CatalogCode::BudgetExceeded, message);
        }
        if self
            .limits
            .deadline
            .is_some_and(|end| Instant::now() >= end)
        {
            let message = "the migration ran past its deadline".to_owned();
            return refuse(CatalogCode::DeadlineExceeded, message);
        }
        Ok(())
    }
}

/// A type, and whether its objects are nodes or edges.
#[derive(Clone, Copy, Debug)]
enum Of {
    Nodes(CatalogId),
    Edges(CatalogId),
}

impl Of {
    fn new(catalog: &Catalog, on: &Target) -> Option<Self> {
        match on {
            Target::Node(name) => catalog.node_type(name).map(|t| Self::Nodes(t.id)),
            Target::Relationship(name) => {
                catalog.relationship_type(name).map(|t| Self::Edges(t.id))
            }
        }
    }

    fn id(self) -> CatalogId {
        match self {
            Self::Nodes(id) | Self::Edges(id) => id,
        }
    }
}

/// A record of either sort.
enum Record {
    Node(NodeRecord),
    Edge(EdgeRecord),
}

impl Record {
    fn properties(&mut self) -> &mut Properties {
        match self {
            Self::Node(record) => &mut record.properties,
            Self::Edge(record) => &mut record.properties,
        }
    }

    fn encode(&self) -> Vec<u8> {
        match self {
            Self::Node(record) => record.encode(),
            Self::Edge(record) => record.encode(),
        }
    }
}

fn key(element: Element) -> Key {
    match element {
        Element::Node(id) => Key::Node(id),
        Element::Edge(id) => Key::Edge(id),
    }
}

/// A constraint that a step made stricter.
struct Tightening {
    step: usize,
    of: Of,
    rule: Rule,
}

#[derive(Clone, Copy)]
enum Rule {
    Required(CatalogId),
    /// The index is built while this is checked.
    Indexed(CatalogId),
    Unique(CatalogId),
    NoUndeclared,
}

/// A migration on its way.
struct Progress {
    /// The schema before it.
    start: Arc<Schema>,
    catalog: Catalog,
    tightened: Vec<Tightening>,
    meter: Meter,
}

impl Progress {
    fn tighten(&mut self, step: usize, of: Of, rule: Rule) {
        self.tightened.push(Tightening { step, of, rule });
    }

    /// Whether objects of this type may hold properties that are not declared. The
    /// data is as it was, whatever the steps have said about it since.
    fn is_loose(&self, of: Of) -> bool {
        let before = self.start.rules.types.get(&of.id());
        before.is_some_and(|demands| demands.allows_undeclared)
    }

    fn property(&self, on: &Target, name: &str) -> Option<CatalogId> {
        let properties = match on {
            Target::Node(on) => &self.catalog.node_type(on)?.properties,
            Target::Relationship(on) => &self.catalog.relationship_type(on)?.properties,
        };
        properties.get(name).map(|property| property.id)
    }
}

/// An error about objects, with their count and the first of their IDs.
fn about(code: CatalogCode, elements: &[Element], what: &str) -> Error {
    let mut error = CatalogError::new(code, format!("{} objects {what}", elements.len()));
    error.count = elements.len();
    let ids = elements.iter().take(IDS).map(|element| match element {
        Element::Node(id) => id.to_string(),
        Element::Edge(id) => id.to_string(),
    });
    error.ids = ids.collect();
    error.into()
}

/// Whether the step may remove these objects or their values.
fn accept(step: &Step, losing: &[Element]) -> Result {
    if losing.is_empty() || step.accept_data_loss {
        return Ok(());
    }
    let what = "would lose data; set `accept_data_loss` to allow it";
    Err(about(CatalogCode::DataLossNotAccepted, losing, what))
}

/// Says which step an error is about.
fn at(step: usize) -> impl Fn(Error) -> Error {
    move |error| match error {
        Error::Schema(mut error) => {
            error.step = Some(step);
            Error::Schema(error)
        }
        other => other,
    }
}

impl<W: Write> Transaction<'_, W> {
    /// Changes the schema, and the data as far as the steps say. What the steps make
    /// stricter must then hold for all data.
    ///
    /// # Errors
    ///
    /// [`Error::Schema`] with the first rule that is broken, and any error of the
    /// store. The write must then be given up.
    pub fn change_schema(&mut self, steps: &[Step], limits: Limits) -> Result {
        self.change(steps, limits, None)
    }

    /// Whether this file was applied before, or else is the next one.
    fn is_applied(&self, migration: &Migration) -> Result<bool> {
        let refuse = |code, message: String| Err(CatalogError::new(code, message).into());
        let applied = &self.schema.migrations;
        let next = applied.len() as u64 + 1;
        let found = u32::try_from(migration.number).ok();
        if let Some(checksum) = found.and_then(|number| applied.get(&number)) {
            return match *checksum == migration.digest() {
                true => Ok(true),
                false => {
                    let message = "another file was applied with this number".to_owned();
                    refuse(CatalogCode::ChecksumMismatch, message)
                }
            };
        }
        if migration.number != next {
            let message = format!("the next migration is number {next}");
            return refuse(CatalogCode::MigrationOutOfOrder, message);
        }
        if migration.expected_epoch != self.schema.epoch {
            let message = format!("the catalog is at epoch {}", self.schema.epoch);
            return refuse(CatalogCode::EpochConflict, message);
        }
        Ok(false)
    }

    fn change(&mut self, steps: &[Step], limits: Limits, file: Option<&Migration>) -> Result {
        let mut progress = Progress {
            start: Arc::clone(&self.schema),
            catalog: self.schema.catalog.clone(),
            tightened: Vec::new(),
            meter: Meter {
                examined: 0,
                limits,
            },
        };
        for (index, step) in steps.iter().enumerate() {
            self.run(&mut progress, step, index).map_err(at(index))?;
        }
        progress.catalog.check_complete()?;
        let rules = Rules::new(&progress.catalog);
        for tightening in std::mem::take(&mut progress.tightened) {
            let checked = self.enforce(&rules, &tightening, &mut progress);
            checked.map_err(at(tightening.step))?;
        }
        let mut migrations = self.schema.migrations.clone();
        if let Some(migration) = file {
            let id = progress.catalog.take_id();
            let record = MigrationRecord {
                number: migrations.len() as u32 + 1,
                checksum: migration.digest(),
                epoch: self.epoch + 1,
            };
            migrations.insert(record.number, record.checksum);
            let sort = Sort::Migration;
            let record = CatalogRecord::Migration(record);
            self.save(Key::Catalog { sort, id }, Some(&record.encode()))?;
        }
        self.set_catalog(progress.catalog, migrations)
    }

    /// Runs one step: on the catalog, and on the data it is about.
    fn run(&mut self, progress: &mut Progress, step: &Step, index: usize) -> Result {
        progress.meter.charge(0)?;
        // What a step drops is still there under its name.
        let on = |catalog: &Catalog, on: &Target| Of::new(catalog, on);
        let before = match &step.change {
            Change::DropType(target)
            | Change::DropProperty { on: target, .. }
            | Change::DropIndex { on: target, .. } => on(&progress.catalog, target),
            _ => None,
        };
        let property = match &step.change {
            Change::DropProperty { on, name } | Change::DropIndex { on, name } => {
                progress.property(on, name)
            }
            _ => None,
        };
        let pair = match &step.change {
            Change::RemoveEndpoint { name, from, to } => {
                let relationship = progress.catalog.relationship_type(name).map(|t| t.id);
                let end = |name: &str| progress.catalog.node_type(name).map(|t| t.id);
                relationship.zip(end(from).zip(end(to)))
            }
            _ => None,
        };
        // Also refuses names that are unknown or taken, so the lookups succeed.
        progress.catalog.apply(&step.change)?;
        match &step.change {
            Change::DropType(_) => {
                let Some(of) = before else { return Ok(()) };
                let mut losing = Vec::new();
                self.each(of, &mut progress.meter, |element, _| losing.push(element))?;
                accept(step, &losing)?;
                if let Of::Nodes(id) = of {
                    let indexes = progress.start.rules.nodes.get(&id);
                    for on in indexes.into_iter().flatten() {
                        self.drop_index(on.index, &mut progress.meter)?;
                    }
                }
                self.remove(of, &losing, &progress.meter)
            }
            Change::RemoveEndpoint { .. } => {
                let Some((relationship, ends)) = pair else {
                    return Ok(());
                };
                let of = Of::Edges(relationship);
                let mut edges = Vec::new();
                self.each(of, &mut progress.meter, |element, record| {
                    if let Record::Edge(record) = record {
                        edges.push((element, record.from, record.to));
                    }
                })?;
                let mut losing = Vec::new();
                for (element, from, to) in edges {
                    if (self.type_of(from)?, self.type_of(to)?) == ends {
                        losing.push(element);
                    }
                }
                accept(step, &losing)?;
                self.remove(of, &losing, &progress.meter)
            }
            Change::DropProperty { .. } => {
                let (Some(of), Some(property)) = (before, property) else {
                    return Ok(());
                };
                let dropped = PropertyKey::Declared(property);
                let losing = self.holders(of, &dropped, &mut progress.meter)?;
                accept(step, &losing)?;
                self.rewrite(&losing, &progress.meter, |properties| {
                    properties.remove(&dropped);
                })
            }
            Change::DropIndex { .. } => {
                let indexes = &progress.start.rules.on;
                let index = property.and_then(|property| indexes.get(&property).copied());
                match index {
                    Some(index) => self.drop_index(index, &mut progress.meter),
                    // This migration made it, so nothing is stored yet.
                    None => Ok(()),
                }
            }
            Change::RenameProperty { on, to, .. } => {
                let Some(of) = Of::new(&progress.catalog, on) else {
                    return Ok(());
                };
                if !progress.is_loose(of) {
                    return Ok(());
                }
                let undeclared = PropertyKey::Undeclared(to.clone());
                let holders = self.holders(of, &undeclared, &mut progress.meter)?;
                match holders.is_empty() {
                    true => Ok(()),
                    false => {
                        let what = "hold an undeclared property of the new name";
                        Err(about(CatalogCode::NameTaken, &holders, what))
                    }
                }
            }
            Change::AddProperty {
                on,
                name,
                kind,
                optional,
            } => {
                let of = Of::new(&progress.catalog, on);
                let (Some(of), Some(property)) = (of, progress.property(on, name)) else {
                    return Ok(());
                };
                self.declare(progress, of, name, property, *kind)?;
                if !optional {
                    progress.tighten(index, of, Rule::Required(property));
                }
                Ok(())
            }
            Change::RequireProperty { on, name } => {
                let of = Of::new(&progress.catalog, on);
                if let (Some(of), Some(property)) = (of, progress.property(on, name)) {
                    progress.tighten(index, of, Rule::Required(property));
                }
                Ok(())
            }
            Change::SetUndeclared { on, allow: false } => {
                if let Some(of) = Of::new(&progress.catalog, on) {
                    progress.tighten(index, of, Rule::NoUndeclared);
                }
                Ok(())
            }
            Change::CreateIndex { on, name, unique } => {
                let of = Of::new(&progress.catalog, on);
                if let (Some(of), Some(property)) = (of, progress.property(on, name)) {
                    progress.tighten(index, of, Rule::Indexed(property));
                    if *unique {
                        progress.tighten(index, of, Rule::Unique(property));
                    }
                }
                Ok(())
            }
            // These change no data and can break nothing.
            Change::CreateNodeType { .. }
            | Change::CreateRelationshipType { .. }
            | Change::AddEndpoint { .. }
            | Change::RelaxProperty { .. }
            | Change::SetUndeclared { allow: true, .. }
            | Change::RenameType { .. } => Ok(()),
        }
    }

    /// Gives a new property the values that objects hold under its name.
    fn declare(
        &mut self,
        progress: &mut Progress,
        of: Of,
        name: &str,
        property: CatalogId,
        kind: Kind,
    ) -> Result {
        if !progress.is_loose(of) {
            return Ok(());
        }
        let undeclared = PropertyKey::Undeclared(name.to_owned());
        let (mut holders, mut others) = (Vec::new(), Vec::new());
        self.each(of, &mut progress.meter, |element, record| {
            if let Some(value) = record.properties().get(&undeclared) {
                holders.push(element);
                if kind_of(value) != kind {
                    others.push(element);
                }
            }
        })?;
        if !others.is_empty() {
            let what = "hold this property with another kind";
            return Err(about(CatalogCode::ValidationFailed, &others, what));
        }
        self.rewrite(&holders, &progress.meter, |properties| {
            if let Some(value) = properties.remove(&undeclared) {
                properties.insert(PropertyKey::Declared(property), value);
            }
        })
    }

    /// Checks a tightening, if the final catalog still has it, and builds an index.
    fn enforce(
        &mut self,
        rules: &Rules,
        tightening: &Tightening,
        progress: &mut Progress,
    ) -> Result {
        let of = tightening.of;
        let Some(demands) = rules.types.get(&of.id()) else {
            return Ok(());
        };
        let declared = |property: &CatalogId| demands.declared.get(property);
        let meter = &mut progress.meter;
        let mut failing = Vec::new();
        let what = match tightening.rule {
            Rule::Required(property) => {
                if !declared(&property).is_some_and(|on| on.required) {
                    return Ok(());
                }
                let required = PropertyKey::Declared(property);
                self.each(of, meter, |element, record| {
                    if !record.properties().contains_key(&required) {
                        failing.push(element);
                    }
                })?;
                "lack a required property"
            }
            Rule::Indexed(property) => {
                let index = declared(&property).and_then(|_| rules.on.get(&property));
                let Some(&index) = index else { return Ok(()) };
                let indexed = PropertyKey::Declared(property);
                let mut entries: Vec<(Vec<u8>, NodeId)> = Vec::new();
                let mut after = Some(0);
                while let Some(from) = after {
                    after = self.page(of, from, meter, &mut |element, record| {
                        let value: Option<&Value> = record.properties().get(&indexed);
                        if let (Some(value), Element::Node(id)) = (value, element) {
                            let mut ordered = Vec::new();
                            encode_ordered(value, &mut ordered);
                            match ordered.len() > INDEXED_BYTES {
                                true => failing.push(element),
                                false => entries.push((ordered, id)),
                            }
                        }
                    })?;
                    for (value, node) in entries.drain(..) {
                        let entry = Key::Index { index, value, node };
                        sum::put(self.write, &entry.encode(), EMPTY)?;
                    }
                }
                "hold a value too long to index"
            }
            Rule::Unique(property) => {
                let index = declared(&property).and_then(|on| on.unique);
                let Some(index) = index else { return Ok(()) };
                failing = self.repeated(index, meter)?;
                "share a unique value"
            }
            Rule::NoUndeclared => {
                if demands.allows_undeclared {
                    return Ok(());
                }
                self.each(of, meter, |element, record| {
                    let mut keys = record.properties().keys();
                    if keys.any(|key| matches!(key, PropertyKey::Undeclared(_))) {
                        failing.push(element);
                    }
                })?;
                "hold an undeclared property"
            }
        };
        match failing.is_empty() {
            true => Ok(()),
            false => Err(about(CatalogCode::ValidationFailed, &failing, what)),
        }
    }

    /// The nodes that share a value in an index, by ID.
    fn repeated(&self, index: CatalogId, meter: &mut Meter) -> Result<Vec<Element>> {
        let mut found = BTreeSet::new();
        let mut last: Option<(Vec<u8>, NodeId)> = None;
        let prefix = layout::indexed(index, &[]);
        for (read, entry) in scan_from(self.write, &prefix, &prefix)?.enumerate() {
            if read % PAGE == 0 {
                meter.charge(PAGE)?;
            }
            let Key::Index { value, node, .. } = entry?.0 else {
                return Err(Error::Corrupt("an index entry".to_owned()));
            };
            if let Some((_, before)) = last.as_ref().filter(|(same, _)| *same == value) {
                found.extend([Element::Node(*before), Element::Node(node)]);
            }
            last = Some((value, node));
        }
        Ok(found.into_iter().collect())
    }

    fn type_of(&self, id: NodeId) -> Result<CatalogId> {
        let found = node(self.write, id)?;
        let missing = || Error::Corrupt(format!("an edge names node {id}, which is gone"));
        found.map(|record| record.type_id).ok_or_else(missing)
    }

    /// The objects of a type that have this property, by ID.
    fn holders(&self, of: Of, held: &PropertyKey, meter: &mut Meter) -> Result<Vec<Element>> {
        let mut found = Vec::new();
        self.each(of, meter, |element, record| {
            if record.properties().contains_key(held) {
                found.push(element);
            }
        })?;
        Ok(found)
    }

    /// Changes the properties of these objects. None of the properties may have an
    /// index.
    fn rewrite(
        &mut self,
        elements: &[Element],
        meter: &Meter,
        mut change: impl FnMut(&mut Properties),
    ) -> Result {
        for &element in elements {
            let gone = || Error::NotFound(element);
            let mut record = match element {
                Element::Node(id) => Record::Node(node(self.write, id)?.ok_or_else(gone)?),
                Element::Edge(id) => Record::Edge(edge(self.write, id)?.ok_or_else(gone)?),
            };
            change(record.properties());
            self.save(key(element), Some(&record.encode()))?;
            self.few_enough(meter)?;
        }
        Ok(())
    }

    /// Removes objects of a type. Its indexes are gone, and nodes have no edges.
    fn remove(&mut self, of: Of, elements: &[Element], meter: &Meter) -> Result {
        for &element in elements {
            match element {
                Element::Edge(id) => self.remove_edge(id)?,
                Element::Node(id) => {
                    let member = Key::Member {
                        type_id: of.id(),
                        node: id,
                    };
                    self.write.delete(&member.encode())?;
                    self.save(Key::Node(id), None)?;
                }
            }
            self.few_enough(meter)?;
        }
        Ok(())
    }

    fn few_enough(&self, meter: &Meter) -> Result {
        let limit = meter.limits.changed;
        if self.changed.len() > limit {
            let message = format!("more than {limit} objects changed");
            return Err(CatalogError::new(CatalogCode::BudgetExceeded, message).into());
        }
        Ok(())
    }

    /// Removes every entry of an index.
    fn drop_index(&mut self, index: CatalogId, meter: &mut Meter) -> Result {
        let prefix = layout::indexed(index, &[]);
        loop {
            let entries = self
                .write
                .range(&prefix, layout::after(&prefix).as_deref())?;
            let keys = entries
                .take(PAGE)
                .map(|entry| Ok(entry?.0.as_ref().to_vec()));
            let keys = keys.collect::<Result<Vec<_>>>()?;
            if keys.is_empty() {
                return Ok(());
            }
            meter.charge(keys.len())?;
            for key in keys {
                self.write.delete(&key)?;
            }
        }
    }

    /// Reads every object of a type, by ID.
    fn each(&self, of: Of, meter: &mut Meter, mut see: impl FnMut(Element, &mut Record)) -> Result {
        let mut after = Some(0);
        while let Some(from) = after {
            after = self.page(of, from, meter, &mut see)?;
        }
        Ok(())
    }

    /// Reads some objects of a type after an ID. Returns the ID to go on after, or
    /// `None` at the end. There is no list of the edges of a type, so all edges are
    /// read.
    fn page(
        &self,
        of: Of,
        after: u64,
        meter: &mut Meter,
        see: &mut dyn FnMut(Element, &mut Record),
    ) -> Result<Option<u64>> {
        meter.charge(0)?;
        let (mut last, mut read) = (after, 0);
        match of {
            Of::Nodes(type_id) => {
                let Some(first) = NodeId::new(after + 1) else {
                    return Ok(None);
                };
                let from = Key::Member {
                    type_id,
                    node: first,
                };
                let prefix = layout::members(type_id);
                for entry in scan_from(self.write, &prefix, &from.encode())?.take(PAGE) {
                    let Key::Member { node: id, .. } = entry?.0 else {
                        return Err(Error::Corrupt("a membership entry".to_owned()));
                    };
                    let gone = || Error::Corrupt(format!("node {id} is listed, and gone"));
                    let record = node(self.write, id)?.ok_or_else(gone)?;
                    see(Element::Node(id), &mut Record::Node(record));
                    (last, read) = (id.get(), read + 1);
                }
            }
            Of::Edges(type_id) => {
                let Some(first) = EdgeId::new(after + 1) else {
                    return Ok(None);
                };
                let from = Key::Edge(first).encode();
                for entry in scan_from(self.write, layout::EDGES, &from)?.take(PAGE) {
                    let (Key::Edge(id), bytes) = entry? else {
                        return Err(Error::Corrupt("an edge".to_owned()));
                    };
                    let damaged = |_| Error::Corrupt(Element::Edge(id).to_string());
                    let record = EdgeRecord::decode(bytes.as_ref()).map_err(damaged)?;
                    if record.type_id == type_id {
                        see(Element::Edge(id), &mut Record::Edge(record));
                    }
                    (last, read) = (id.get(), read + 1);
                }
            }
        }
        meter.charge(read)?;
        Ok((read == PAGE).then_some(last))
    }
}
