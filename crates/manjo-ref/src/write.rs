//! Writes (RFC-0002 §6, RFC-0004). The steps run on a copy of the data, so a
//! failure at any point leaves nothing behind.

use std::collections::{BTreeMap, BTreeSet};

use manjo_core::{Catalog, EdgeId, NodeId, Value, encode_ordered};
use manjo_mql::ast::ElementKind;
use manjo_mql::ir::{
    Bound, Constant, Expr, Property, PropertyUse, Statement, Term, WriteOp, WritePlan,
};
use manjo_mql::{Code, Diagnostic, Span, compile, request_fingerprint};

use crate::database::{Data, Database, Edge, Element, Node, Properties};
use crate::load::{INDEXED_BYTES, STRING_BYTES};
use crate::page::{Column, Limits};
use crate::read::{Query, error};
use crate::receipt::{Counts, Created, Receipt};
use crate::requests::millis;

type Result<T, E = Diagnostic> = std::result::Result<T, E>;

/// What an object was last changed by, for the checks after the last step.
struct Touch {
    first: usize,
    last: Span,
}

impl Database {
    /// Runs a write document once for each request ID. A retry with the same ID,
    /// document, and parameters returns the first receipt and runs nothing.
    ///
    /// An ID that was fenced, or that has expired on the clock of
    /// [`Database::set_time`], is refused.
    ///
    /// # Errors
    ///
    /// Any diagnostic. Nothing is changed, and no receipt is kept.
    pub fn write(
        &mut self,
        request_id: &str,
        source: &str,
        params: &BTreeMap<String, Option<Value>>,
        limits: Limits,
    ) -> Result<Receipt> {
        let request_id = self.admit(request_id)?;
        let fingerprint = request_fingerprint(source, params);
        if let Some(receipt) = self.replay(&request_id, &fingerprint)? {
            return Ok(receipt);
        }
        let (data, receipt) = self.execute(source, params, limits)?;
        Ok(self.commit(request_id, fingerprint, data, receipt))
    }

    /// The receipt of a request that was there before.
    pub(crate) fn replay(
        &self,
        request_id: &String,
        fingerprint: &[u8; 32],
    ) -> Result<Option<Receipt>> {
        let message = match self.receipts.get(request_id) {
            _ if self.fences.contains(request_id) => "this request ID was fenced; use a new one",
            None => return Ok(None),
            Some((found, receipt)) if found == fingerprint => return Ok(Some(receipt.clone())),
            Some(_) => "this request ID was used for another request",
        };
        Err(error(Code::IdempotencyConflict, Span::default(), message))
    }

    /// Replaces the data, and keeps the receipt.
    pub(crate) fn commit(
        &mut self,
        request_id: String,
        fingerprint: [u8; 32],
        data: Data,
        mut receipt: Receipt,
    ) -> Receipt {
        if !receipt.nodes.is_empty() || !receipt.edges.is_empty() {
            self.commit_seq += 1;
        }
        self.data = data;
        receipt.commit_seq = Some(self.commit_seq);
        receipt.request_id = Some(request_id.clone());
        self.newest = self.newest.max(Some(millis(&request_id)));
        let kept = (fingerprint, receipt.clone());
        self.receipts.insert(request_id, kept);
        receipt
    }

    /// Runs the steps and the checks, and keeps nothing. IDs in the receipt were
    /// never allocated.
    ///
    /// # Errors
    ///
    /// Any diagnostic a write can give.
    pub fn dry_run(
        &self,
        source: &str,
        params: &BTreeMap<String, Option<Value>>,
        limits: Limits,
    ) -> Result<Receipt> {
        let (_, mut receipt) = self.execute(source, params, limits)?;
        receipt.dry_run = true;
        Ok(receipt)
    }

    fn execute(
        &self,
        source: &str,
        params: &BTreeMap<String, Option<Value>>,
        limits: Limits,
    ) -> Result<(Data, Receipt)> {
        let bound = compile(source, &self.catalog)?;
        let arguments = bound.arguments(params)?;
        let Statement::Write(plan) = &bound.statement else {
            let message = "a read document is not a write";
            return Err(error(Code::UnsupportedCapability, Span::default(), message));
        };
        let mut transaction = Transaction {
            database: self,
            bound: &bound,
            arguments: &arguments,
            data: self.data.clone(),
            slots: vec![None; bound.variables.len()],
            touched: BTreeMap::new(),
            affected: BTreeSet::new(),
            created: Vec::new(),
        };
        for (index, step) in plan.steps.iter().enumerate() {
            limits.in_time(step.span)?;
            transaction.step(index, &step.op, step.span)?;
        }
        transaction.check()?;
        let receipt = transaction.receipt(plan, limits)?;
        // The last moment a write can be stopped (RFC-0004 §4).
        limits.in_time(Span::default())?;
        Ok((transaction.data, receipt))
    }
}

struct Transaction<'a> {
    database: &'a Database,
    bound: &'a Bound,
    arguments: &'a [Constant],
    data: Data,
    slots: Vec<Option<Element>>,
    /// Objects whose properties a step set or cleared, or that a step created.
    touched: BTreeMap<Element, Touch>,
    /// Every object that may differ from before.
    affected: BTreeSet<Element>,
    /// The slots of new objects, in step order.
    created: Vec<usize>,
}

impl Transaction<'_> {
    fn query<'q>(&'q self) -> Query<'q> {
        Query {
            data: &self.data,
            variables: &self.bound.variables,
            parameters: &self.bound.parameters,
            arguments: self.arguments,
        }
    }

    fn name(&self, slot: usize) -> &str {
        self.bound.variables[slot].name.as_deref().unwrap_or("edge")
    }

    /// What a slot holds, if it is still there.
    fn alive(&self, slot: usize, span: Span) -> Result<Element> {
        match self.slots[slot].filter(|element| self.data.contains(*element)) {
            Some(element) => Ok(element),
            None => {
                let message = format!("`{}` was removed by an earlier step", self.name(slot));
                Err(error(Code::RemovedObject, span, message))
            }
        }
    }

    fn node(&self, slot: usize, span: Span) -> Result<NodeId> {
        match self.alive(slot, span)? {
            Element::Node(id) => Ok(id),
            Element::Edge(_) => unreachable!("the binder checks what each alias is"),
        }
    }

    fn touch(&mut self, element: Element, index: usize, span: Span) {
        self.affected.insert(element);
        let touch = self.touched.entry(element).or_insert(Touch {
            first: index,
            last: span,
        });
        touch.last = span;
    }

    fn add(&mut self, slot: usize, element: Element, index: usize, span: Span) {
        self.slots[slot] = Some(element);
        self.created.push(slot);
        self.touch(element, index, span);
    }

    fn term(&self, term: &Term) -> Constant {
        match term {
            Term::Constant(constant) => constant.clone(),
            Term::Parameter(index) => self.arguments[*index].clone(),
            Term::Property(_) => unreachable!("`by` and `set` take a literal or a parameter"),
        }
    }

    fn step(&mut self, index: usize, op: &WriteOp, span: Span) -> Result<()> {
        match op {
            WriteOp::Add { slot } => {
                let id = NodeId::new(self.data.next_node).expect("counters start above zero");
                self.data.next_node += 1;
                let node = Node {
                    type_id: self.bound.variables[*slot].type_id,
                    properties: Properties::new(),
                };
                self.data.nodes.insert(id, node);
                self.add(*slot, Element::Node(id), index, span);
            }
            WriteOp::Connect { from, edge, to } => {
                let (from, to_node) = (self.node(*from, span)?, self.node(*to, span)?);
                let id = EdgeId::new(self.data.next_edge).expect("counters start above zero");
                self.data.next_edge += 1;
                let record = Edge {
                    type_id: self.bound.variables[*edge].type_id,
                    from,
                    to: to_node,
                    properties: Properties::new(),
                };
                self.data.insert_edge(id, record);
                self.add(*edge, Element::Edge(id), index, span);
            }
            WriteOp::Match { slot, by, value } => {
                self.slots[*slot] = Some(self.find(*slot, by, &self.term(value), span)?);
            }
            WriteOp::Set(assignments) => {
                for (target, value) in assignments {
                    self.set(target, &self.term(value), index, span)?;
                }
            }
            WriteOp::Clear(targets) => {
                for target in targets {
                    let element = self.alive(target.slot, span)?;
                    let Property::Stored { name, .. } = &target.property else {
                        unreachable!("the binder refuses to clear metadata")
                    };
                    if let Some(properties) = self.data.properties_mut(element) {
                        properties.remove(name);
                    }
                    self.touch(element, index, span);
                }
            }
            WriteOp::Require(expr) => {
                for slot in slots_of(expr) {
                    self.alive(slot, span)?;
                }
                if !self.query().truth(&self.slots, expr).is_true() {
                    let message = "this requirement is not true";
                    return Err(error(Code::RequirementFailed, span, message));
                }
            }
            WriteOp::RemoveEdge { slot } => {
                let element = self.alive(*slot, span)?;
                if let Element::Edge(id) = element {
                    self.data.remove_edge(id);
                }
                self.affected.insert(element);
            }
            WriteOp::RemoveNode { slot, with_edges } => {
                let id = self.node(*slot, span)?;
                let incident = self.data.incident(id);
                if !with_edges && !incident.is_empty() {
                    let message = format!(
                        "`{}` has {} edges; remove them, or write `with edges`",
                        self.name(*slot),
                        incident.len()
                    );
                    return Err(error(Code::HasIncidentEdges, span, message));
                }
                for edge in incident {
                    self.data.remove_edge(edge);
                    self.affected.insert(Element::Edge(edge));
                }
                self.data.nodes.remove(&id);
                self.affected.insert(Element::Node(id));
            }
        }
        Ok(())
    }

    /// The node or edge a `by` step names.
    fn find(&self, slot: usize, by: &Property, value: &Constant, span: Span) -> Result<Element> {
        let variable = &self.bound.variables[slot];
        let not_found = || {
            let message = format!("there is no such `{}`", variable.type_name);
            error(Code::NotFound, span, message)
        };
        let (element, type_id) = match (by, value) {
            (Property::Id, Constant::Node(id)) => {
                let node = self.data.nodes.get(id).ok_or_else(not_found)?;
                (Element::Node(*id), node.type_id)
            }
            (Property::Id, Constant::Edge(id)) => {
                let edge = self.data.edges.get(id).ok_or_else(not_found)?;
                (Element::Edge(*id), edge.type_id)
            }
            (Property::Stored { name, .. }, Constant::Value(value)) => {
                let mut found = self.data.nodes.iter().filter(|(_, node)| {
                    node.type_id == variable.type_id && node.properties.get(name) == Some(value)
                });
                let (id, node) = found.next().ok_or_else(not_found)?;
                if found.next().is_some() {
                    let message = format!("two nodes hold this `{name}` at this step");
                    return Err(error(Code::AmbiguousMatch, span, message));
                }
                (Element::Node(*id), node.type_id)
            }
            _ => unreachable!("the binder checks what `by` takes"),
        };
        if type_id != variable.type_id {
            let message = format!("this ID is not of type `{}`", variable.type_name);
            return Err(error(Code::WrongType, span, message));
        }
        Ok(element)
    }

    fn set(
        &mut self,
        target: &PropertyUse,
        value: &Constant,
        index: usize,
        span: Span,
    ) -> Result<()> {
        let element = self.alive(target.slot, span)?;
        let Property::Stored { name, .. } = &target.property else {
            unreachable!("the binder refuses to set metadata")
        };
        // A parameter also used as an ID is stored as the string that was sent.
        let value = match value {
            Constant::Value(value) => value.clone(),
            Constant::Node(id) => Value::String(id.to_string()),
            Constant::Edge(id) => Value::String(id.to_string()),
        };
        let too_long = |what: &str| {
            let message = format!("`{name}` {what}");
            error(Code::ValueTooLong, span, message)
        };
        if matches!(&value, Value::String(text) if text.len() > STRING_BYTES) {
            return Err(too_long("is over 64 KiB"));
        }
        let variable = &self.bound.variables[target.slot];
        let indexed = variable.kind == ElementKind::Node
            && self
                .database
                .catalog
                .node_type(&variable.type_name)
                .and_then(|t| t.properties.get(name))
                .is_some_and(|p| p.index.is_some());
        if indexed {
            let mut key = Vec::new();
            encode_ordered(&value, &mut key);
            if key.len() > INDEXED_BYTES {
                return Err(too_long("is too long to index"));
            }
        }
        if let Some(properties) = self.data.properties_mut(element) {
            properties.insert(name.clone(), value);
        }
        self.touch(element, index, span);
        Ok(())
    }

    fn check(&self) -> Result<()> {
        let touched = self.touched.iter();
        let touched = touched.map(|(element, touch)| (*element, touch.first, touch.last));
        check(&self.database.catalog, &self.data, touched)
    }

    fn receipt(&self, plan: &WritePlan, limits: Limits) -> Result<Receipt> {
        let span = plan.steps.last().map(|s| s.span).unwrap_or_default();
        let affected = self.affected.iter().copied();
        let counted = count(self.database, &self.data, affected, limits, span)?;
        let created = self
            .created
            .iter()
            .filter_map(|&slot| {
                let element = self.slots[slot].filter(|e| self.data.contains(*e))?;
                let (kind, id) = match element {
                    Element::Node(id) => (ElementKind::Node, id.get()),
                    Element::Edge(id) => (ElementKind::Edge, id.get()),
                };
                let alias = self.name(slot).to_owned();
                Some(Created { alias, kind, id })
            })
            .collect();

        let mut row = None;
        if !plan.columns.is_empty() {
            let mut cells = Vec::with_capacity(plan.columns.len());
            for column in &plan.columns {
                self.alive(column.property.slot, plan.show)?;
                cells.push(self.query().value(&self.slots, &column.property));
            }
            row = Some(cells);
        }

        Ok(Receipt {
            created,
            columns: plan.columns.iter().map(Column::of).collect(),
            row,
            ..counted
        })
    }
}

/// Required properties and unique values, after the last step. Of several failures, the
/// object touched first wins (RFC-0002 §6). Each comes with the step that first touched
/// it, and the place of the last.
pub(crate) fn check(
    catalog: &Catalog,
    data: &Data,
    touched: impl IntoIterator<Item = (Element, usize, Span)>,
) -> Result<()> {
    let mut failures = Vec::new();
    for (element, first, last) in touched {
        let Some(properties) = data.properties(element) else {
            continue;
        };
        let (type_name, declared) = match element {
            Element::Node(id) => {
                let type_id = data.nodes[&id].type_id;
                let name = catalog.node_type_name(type_id);
                let found = name.and_then(|n| catalog.node_type(n));
                (name, found.map(|t| &t.properties))
            }
            Element::Edge(id) => {
                let type_id = data.edges[&id].type_id;
                let name = catalog.relationship_type_name(type_id);
                let found = name.and_then(|n| catalog.relationship_type(n));
                (name, found.map(|t| &t.properties))
            }
        };
        for (name, property) in declared.into_iter().flatten() {
            let value = properties.get(name);
            let failure = if value.is_none() && !property.optional {
                Some((0, Code::RequiredMissing, "is required and missing"))
            } else if property.unique && repeated(data, element, name, value) {
                let what = "is unique, and this value repeats";
                Some((1, Code::UniqueViolation, what))
            } else {
                None
            };
            if let Some((rank, code, what)) = failure {
                let type_name = type_name.unwrap_or_default();
                let message = format!("`{type_name}.{name}` {what}");
                let order = (first, element, rank, property.id);
                failures.push((order, error(code, last, message)));
            }
        }
    }
    match failures.into_iter().min_by_key(|(order, _)| *order) {
        Some((_, failure)) => Err(failure),
        None => Ok(()),
    }
}

/// Whether another node of the same type holds this value.
fn repeated(data: &Data, element: Element, name: &str, value: Option<&Value>) -> bool {
    let (Element::Node(id), Some(value)) = (element, value) else {
        return false;
    };
    let type_id = data.nodes[&id].type_id;
    data.nodes.iter().any(|(other, node)| {
        *other != id && node.type_id == type_id && node.properties.get(name) == Some(value)
    })
}

/// Compares each affected object with what it was before, for the receipt.
pub(crate) fn count(
    database: &Database,
    data: &Data,
    affected: impl IntoIterator<Item = Element>,
    limits: Limits,
    span: Span,
) -> Result<Receipt> {
    let (catalog, before) = (&database.catalog, &database.data);
    let mut nodes: BTreeMap<String, Counts> = BTreeMap::new();
    let mut edges: BTreeMap<String, Counts> = BTreeMap::new();
    let mut changes = 0;
    for element in affected {
        let (type_id, existed, exists, differs) = match element {
            Element::Node(id) => {
                let (old, new) = (before.nodes.get(&id), data.nodes.get(&id));
                let type_id = old.or(new).map(|n| n.type_id);
                (type_id, old.is_some(), new.is_some(), old != new)
            }
            Element::Edge(id) => {
                let (old, new) = (before.edges.get(&id), data.edges.get(&id));
                let type_id = old.or(new).map(|e| e.type_id);
                (type_id, old.is_some(), new.is_some(), old != new)
            }
        };
        // An object created and removed by this write is counted nowhere.
        let Some(type_id) = type_id.filter(|_| differs) else {
            continue;
        };
        let (counts, name) = match element {
            Element::Node(_) => (&mut nodes, catalog.node_type_name(type_id)),
            Element::Edge(_) => (&mut edges, catalog.relationship_type_name(type_id)),
        };
        let name = name.unwrap_or_default().to_owned();
        let entry = counts.entry(name).or_default();
        match (existed, exists) {
            (false, _) => entry.created += 1,
            (true, false) => entry.removed += 1,
            (true, true) => entry.updated += 1,
        }
        changes += 1;
    }
    if changes > limits.changes {
        let message = format!("more than {} objects changed", limits.changes);
        return Err(error(Code::BudgetExceeded, span, message));
    }
    Ok(Receipt {
        request_id: None,
        dry_run: false,
        commit_seq: None,
        catalog_epoch: database.epoch,
        nodes,
        edges,
        created: Vec::new(),
        columns: Vec::new(),
        row: None,
    })
}

/// The slots a predicate reads.
fn slots_of(expr: &Expr) -> BTreeSet<usize> {
    fn walk(expr: &Expr, found: &mut BTreeSet<usize>) {
        match expr {
            Expr::Compare { left, right, .. } => {
                found.insert(left.slot);
                if let Term::Property(right) = right {
                    found.insert(right.slot);
                }
            }
            Expr::Present { property, .. } => {
                found.insert(property.slot);
            }
            Expr::Not(inner) => walk(inner, found),
            Expr::All(parts) | Expr::Any(parts) => {
                parts.iter().for_each(|part| walk(part, found));
            }
        }
    }
    let mut found = BTreeSet::new();
    walk(expr, &mut found);
    found
}
