//! Write documents (RFC-0002 §6, RFC-0004 §4).

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use manjo_core::Value;
use manjo_graph::layout::{Properties, State};
use manjo_graph::store;
use manjo_graph::{Effect, Element, Transaction, made, unrecorded_id};
use manjo_mql::ir::{Bound, Constant, Expr, Property, PropertyUse, Statement, Term, WriteOp};
use manjo_mql::{Code as Mql, Span, compile, request_fingerprint};
use serde_json::Value as Json;

use crate::bounds::{Going, Watch, Within, cancelled};
use crate::database::{Database, Parameters};
use crate::error::{Code, Error, Result};
use crate::explain::Meter;
use crate::flight::Held;
use crate::receipt::{Created, Receipt, Row};
use crate::value::{Scope, key_of, shown};

/// The most steps in a document. Each can touch an object that ends as it began,
/// and so is not counted as changed.
const STEPS: usize = 1000;
/// How far ahead of this clock that of a client may be, in milliseconds.
const AHEAD: u64 = 5 * 60 * 1000;

/// What became of a write (RFC-0004 §6).
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    /// It committed, and this is its receipt.
    Committed(Box<Receipt>),
    /// It did not, and from now on it never will.
    NotCommitted,
    /// It is still waiting or running.
    Pending,
    /// Nobody can tell, for this reason.
    Unknown(Error),
}

/// What a write does.
pub(crate) enum Work<'w> {
    /// The steps of a document.
    Document {
        mql: &'w str,
        parameters: &'w Parameters,
    },
    /// What a `sync` asks for.
    Lists(&'w Json),
}

impl Database {
    /// Runs a write document. A new request ID is made for it, so if its outcome is
    /// unknown, only the data can tell. [`Database::write_once`] can be asked again.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error, Value};
    /// # let schema = r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
    /// #     "name": {"kind": "string", "unique": true}}}},
    /// #   "relationshipTypes": {"CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]}}}"#;
    /// # let db = Database::open_in_memory()?;
    /// # db.push(schema, false)?;
    /// let mql = "write\n  add s: Service\n  set s.name = $name\n  show s._id\nend";
    /// let name = |name: &str| [("name".into(), Some(Value::String(name.into())))].into();
    /// let receipt = db.write(mql, &name("shop"))?;
    /// assert_eq!(receipt.nodes["Service"].created, 1);
    ///
    /// // A write that breaks a rule changes nothing, and says where the mistake is.
    /// let error = db.write(mql, &name("shop")).unwrap_err();
    /// assert_eq!(error.code.name(), "unique_violation");
    /// assert_eq!(db.query("find s: Service\nshow s.name", &[].into())?.rows.len(), 1);
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Any error of the document or of the database. Nothing is changed, unless the
    /// outcome is unknown.
    pub fn write(&self, mql: &str, parameters: &Parameters) -> Result<Receipt> {
        let id = self.request_id()?;
        self.freely()
            .write_with(id, mql, parameters, &mut Meter::default())
    }

    /// Runs a write document at most once for each request ID, which is a UUIDv7.
    /// The same request again, a layout or comments that differ included, gets the
    /// first receipt. Two at the same moment run once: the second waits for the first.
    ///
    /// An ID can be used for as long as [`Options::receipts_kept`] says, counted from
    /// the time in it.
    ///
    /// # Errors
    ///
    /// `invalid_request_id`, `request_expired` for an ID that is too old,
    /// `idempotency_conflict` for one that was used for something else or that
    /// [`Database::lookup`] has fenced, or as for [`Database::write`].
    ///
    /// [`Options::receipts_kept`]: crate::Options::receipts_kept
    pub fn write_once(
        &self,
        request_id: &str,
        mql: &str,
        parameters: &Parameters,
    ) -> Result<Receipt> {
        self.freely().write_once(request_id, mql, parameters)
    }

    /// Asks what became of a write whose answer was lost, and waits up to `wait` for
    /// one that is still running. If it has not committed, it never will: a copy that
    /// arrives later is refused. Whoever still wants the change sends it with a new ID.
    pub fn lookup(&self, request_id: &str, wait: Duration) -> Lookup {
        self.freely().lookup(request_id, wait)
    }

    /// Reads a request ID, and refuses one that may not be used now (RFC-0004 §3).
    fn admit(&self, request_id: &str) -> Result<[u8; 16]> {
        let invalid = |message: &str| Error::mql(Mql::InvalidRequestId, message);
        let id = parse_id(request_id);
        let id = id.ok_or_else(|| invalid("a request ID is a UUID of version 7"))?;
        let now = self.options.clock.now().max(0).cast_unsigned();
        let window = self.options.receipts_kept.as_millis();
        let window = u64::try_from(window).unwrap_or(u64::MAX);
        match made(&id) {
            made if made > now.saturating_add(AHEAD) => {
                Err(invalid("the request ID is dated in the future"))
            }
            made if made < now.saturating_sub(window) => Err(manjo_graph::Error::Expired.into()),
            _ => Ok(id),
        }
    }

    /// The receipt of a write that committed, or `None`. Nothing follows from `None`:
    /// the write may still be on its way, or so old that its receipt is gone.
    /// [`Database::lookup`] finds out.
    ///
    /// # Errors
    ///
    /// `invalid_request_id`, `storage_failed`, or `corrupt`.
    pub fn receipt(&self, request_id: &str) -> Result<Option<Receipt>> {
        let id = parse_id(request_id).ok_or_else(|| {
            Error::mql(Mql::InvalidRequestId, "a request ID is a UUID of version 7").of_read()
        })?;
        let found = self.graph.read().and_then(|read| read.receipt(&id));
        let found = found.map_err(|error| Error::from(error).of_read())?;
        let committed = found.filter(|found| found.state == State::Committed);
        committed.map(|found| restore(id, &found)).transpose()
    }

    /// Runs a write document and undoes it. Its receipt says what would have
    /// happened. It waits for its turn like any write.
    ///
    /// # Errors
    ///
    /// As for [`Database::write`]. Nothing is changed in any case.
    pub fn dry_run(&self, mql: &str, parameters: &Parameters) -> Result<Receipt> {
        self.freely().dry_run(mql, parameters)
    }
}

impl Within<'_> {
    /// As [`Database::write_once`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`, after which nothing is changed.
    pub fn write_once(
        &self,
        request_id: &str,
        mql: &str,
        parameters: &Parameters,
    ) -> Result<Receipt> {
        let work = Work::Document { mql, parameters };
        self.once(request_id, request_fingerprint(mql, parameters), &work)
    }

    /// Does a write under this ID, unless it has been done before.
    pub(crate) fn once(
        &self,
        request_id: &str,
        fingerprint: [u8; 32],
        work: &Work<'_>,
    ) -> Result<Receipt> {
        let id = self.db.admit(request_id)?;
        let request = self.request(id, fingerprint);
        let options = &self.db.options;
        let watch = self.watch(options.writer_wait.saturating_add(options.write_time));
        let flight = self.db.flights.start(id, request.fingerprint, &watch);
        let _flight = flight.map_err(|held| match held {
            Held::Late if watch.is_stopped() => cancelled(),
            Held::Late => Error::new(Code::WriterBusy, "the same request is still running"),
            Held::Other => manjo_graph::Error::Conflict.into(),
        })?;
        // One that has committed needs no turn to be answered.
        if let Some(found) = self.db.graph.read()?.answer(&request)? {
            return restore(id, &found);
        }
        self.commit(id, fingerprint, work, &mut Meter::default())
    }

    /// As [`Database::lookup`], within the bounds.
    pub fn lookup(&self, request_id: &str, wait: Duration) -> Lookup {
        self.ask(request_id, &self.watch(wait))
            .unwrap_or_else(|error| Lookup::Unknown(error.of_read()))
    }

    fn ask(&self, request_id: &str, watch: &Watch) -> Result<Lookup> {
        let id = self.db.admit(request_id)?;
        let request = self.request(id, [0; 32]);
        if !self.db.flights.wait(&id, watch) {
            return Ok(Lookup::Pending);
        }
        if let Some(found) = self.db.graph.read()?.known(&request)? {
            return match found.state {
                State::Committed => Ok(Lookup::Committed(Box::new(restore(id, &found)?))),
                State::Fence => Ok(Lookup::NotCommitted),
            };
        }
        let Some(_turn) = self.db.queue.wait(watch) else {
            return match self.db.flights.has(&id) {
                true => Ok(Lookup::Pending),
                false => {
                    let message = "other writes are in the way of finding out";
                    Err(Error::new(Code::WriterBusy, message))
                }
            };
        };
        let found = self.db.graph.fence(&request)?;
        self.db.tidy();
        match found {
            Some(found) => Ok(Lookup::Committed(Box::new(restore(id, &found)?))),
            None => Ok(Lookup::NotCommitted),
        }
    }

    /// As [`Database::dry_run`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn dry_run(&self, mql: &str, parameters: &Parameters) -> Result<Receipt> {
        self.dry_run_measured(mql, parameters, &mut Meter::default())
    }

    /// Runs a write document under an ID that is known to be good, and measures its
    /// steps.
    pub(crate) fn write_with(
        &self,
        id: [u8; 16],
        mql: &str,
        parameters: &Parameters,
        meter: &mut Meter,
    ) -> Result<Receipt> {
        let work = Work::Document { mql, parameters };
        self.commit(id, request_fingerprint(mql, parameters), &work, meter)
    }

    fn commit(
        &self,
        id: [u8; 16],
        fingerprint: [u8; 32],
        work: &Work<'_>,
        meter: &mut Meter,
    ) -> Result<Receipt> {
        let request = self.request(id, fingerprint);
        let _turn = self.turn()?;
        let stored = self.db.graph.write_as(&request, |tx| {
            let receipt = self.perform(tx, work, meter)?;
            Ok::<_, Error>(receipt.encode())
        })?;
        self.db.tidy();
        restore(id, &stored)
    }

    pub(crate) fn dry_run_measured(
        &self,
        mql: &str,
        parameters: &Parameters,
        meter: &mut Meter,
    ) -> Result<Receipt> {
        self.undone(&Work::Document { mql, parameters }, meter)
    }

    /// Does a write and undoes it.
    pub(crate) fn try_out(&self, work: &Work<'_>) -> Result<Receipt> {
        self.undone(work, &mut Meter::default())
    }

    fn undone(&self, work: &Work<'_>, meter: &mut Meter) -> Result<Receipt> {
        let _turn = self.turn()?;
        let request = self.request(unrecorded_id([0; 16]), [0; 32]);
        self.db
            .graph
            .dry_run(&request, |tx| self.perform(tx, work, meter))
    }

    fn perform<W: store::Write>(
        &self,
        tx: &mut Transaction<'_, W>,
        work: &Work<'_>,
        meter: &mut Meter,
    ) -> Result<Receipt> {
        match work {
            Work::Document { mql, parameters } => self.document(tx, mql, parameters, meter),
            Work::Lists(request) => self.lists(tx, request),
        }
    }

    /// All of a write but its commit. The operators are the steps, the checks after
    /// them, and `show`.
    fn document<W: store::Write>(
        &self,
        tx: &mut Transaction<'_, W>,
        mql: &str,
        parameters: &Parameters,
        meter: &mut Meter,
    ) -> Result<Receipt> {
        let watch = self.watch(self.db.options.write_time);
        let catalog = tx.catalog().clone();
        let bound = compile(mql, &catalog)?;
        let arguments = bound.arguments(parameters)?;
        let Statement::Write(plan) = &bound.statement else {
            let message = "a read document is not a write";
            return Err(Error::mql(Mql::UnsupportedCapability, message));
        };
        let changes = self.db.options.changed_objects;
        tx.allow_objects(changes + STEPS);
        let mut run = Run {
            tx,
            bound: &bound,
            arguments: &arguments,
            slots: vec![None; bound.variables.len()],
            last: HashMap::new(),
            created: Vec::new(),
            span: Span::default(),
        };
        for (index, step) in plan.steps.iter().enumerate() {
            meter.enter(index, 0);
            run.span = step.span;
            run.in_time(&watch)?;
            run.tx.next_step();
            run.step(&step.op)?;
        }
        meter.enter(plan.steps.len(), 0);
        run.check()?;
        let mut receipt = run.count(changes)?;
        if !plan.columns.is_empty() {
            meter.enter(plan.steps.len() + 1, 0);
            run.span = plan.show;
            receipt.row = Some(run.show(&plan.columns)?);
        }
        meter.stop(0);
        // The last moment at which a write can be stopped.
        run.span = Span::default();
        run.in_time(&watch)?;
        Ok(receipt)
    }
}

/// The receipt as the client first got it.
fn restore(id: [u8; 16], stored: &manjo_graph::layout::Receipt) -> Result<Receipt> {
    let receipt = Receipt::decode(&stored.body);
    let receipt = receipt.map_err(|_| Error::new(Code::Corrupt, "a receipt is damaged"))?;
    Ok(Receipt {
        request_id: Some(show_id(id)),
        commit_seq: Some(stored.commit_seq),
        ..receipt
    })
}

/// A UUIDv7, or `None` for anything else.
pub(crate) fn parse_id(text: &str) -> Option<[u8; 16]> {
    let bytes = text.as_bytes();
    let dashes = [8, 13, 18, 23];
    if bytes.len() != 36 || dashes.iter().any(|&at| bytes[at] != b'-') {
        return None;
    }
    let digits = bytes
        .iter()
        .enumerate()
        .filter(|(at, _)| !dashes.contains(at));
    let digits = digits.map(|(_, &byte)| char::from(byte).to_digit(16));
    let digits: Vec<u32> = digits.collect::<Option<_>>()?;
    let mut id = [0; 16];
    for (byte, [high, low]) in id.iter_mut().zip(digits.as_chunks().0) {
        *byte = (high << 4 | low) as u8;
    }
    (id[6] >> 4 == 7 && id[8] >> 6 == 0b10).then_some(id)
}

fn show_id(id: [u8; 16]) -> String {
    let hex: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

/// A write on its way.
struct Run<'r, 'a, W> {
    tx: &'r mut Transaction<'a, W>,
    bound: &'r Bound,
    arguments: &'r [Constant],
    slots: Vec<Option<Element>>,
    /// The step that last gave each object a property or took one.
    last: HashMap<Element, Span>,
    /// The slots of new objects, in the order of the steps.
    created: Vec<usize>,
    /// What runs now.
    span: Span,
}

impl<W: store::Write> Run<'_, '_, W> {
    fn error(&self, code: Mql, message: impl Into<String>) -> Error {
        Error {
            span: Some(self.span),
            ..Error::mql(code, message)
        }
    }

    /// An error of the graph layer. Those of the store are about no place.
    fn failed(&self, error: manjo_graph::Error) -> Error {
        let error = Error::of_graph(error, Some(self.tx.catalog()));
        match error.code {
            Code::Mql(_) => Error {
                span: Some(self.span),
                ..error
            },
            _ => error,
        }
    }

    fn in_time(&self, watch: &Watch) -> Result {
        match watch.look() {
            Going::On => Ok(()),
            Going::Late => Err(self.error(Mql::DeadlineExceeded, "the write takes too long")),
            Going::Stopped => Err(cancelled()),
        }
    }

    fn name(&self, slot: usize) -> &str {
        self.bound.variables[slot].name.as_deref().unwrap_or("edge")
    }

    /// What a variable holds, if an earlier step has not removed it.
    fn alive(&self, slot: usize) -> Result<Element> {
        let there = match self.slots[slot] {
            Some(Element::Node(id)) => self.tx.node(id).map(|found| found.is_some()),
            Some(Element::Edge(id)) => self.tx.edge(id).map(|found| found.is_some()),
            None => Ok(false),
        };
        match (self.slots[slot], there.map_err(|error| self.failed(error))?) {
            (Some(element), true) => Ok(element),
            _ => {
                let message = format!("`{}` was removed by an earlier step", self.name(slot));
                Err(self.error(Mql::RemovedObject, message))
            }
        }
    }

    fn node(&self, slot: usize) -> Result<manjo_core::NodeId> {
        match self.alive(slot)? {
            Element::Node(id) => Ok(id),
            Element::Edge(_) => unreachable!("the binder checks what each alias is"),
        }
    }

    fn term(&self, term: &Term) -> Constant {
        match term {
            Term::Constant(constant) => constant.clone(),
            Term::Parameter(index) => self.arguments[*index].clone(),
            Term::Property(_) => unreachable!("`by` and `set` take a literal or a parameter"),
        }
    }

    fn made(&mut self, slot: usize, element: Element) {
        self.slots[slot] = Some(element);
        self.created.push(slot);
        self.last.insert(element, self.span);
    }

    fn step(&mut self, op: &WriteOp) -> Result {
        match op {
            WriteOp::Add { slot } => {
                let type_id = self.bound.variables[*slot].type_id;
                let added = self.tx.add_node(type_id, Properties::new());
                let id = added.map_err(|error| self.failed(error))?;
                self.made(*slot, Element::Node(id));
            }
            WriteOp::Connect { from, edge, to } => {
                let (from, to) = (self.node(*from)?, self.node(*to)?);
                let type_id = self.bound.variables[*edge].type_id;
                let added = self.tx.add_edge(type_id, from, to, Properties::new());
                let id = added.map_err(|error| self.failed(error))?;
                self.made(*edge, Element::Edge(id));
            }
            WriteOp::Match { slot, by, value } => {
                self.slots[*slot] = Some(self.find(*slot, by, &self.term(value))?);
            }
            WriteOp::Set(assignments) => {
                for (target, value) in assignments {
                    // A parameter that is also used as an ID is stored as it was sent.
                    let value = shown(self.term(value));
                    self.change(target, Some(value))?;
                }
            }
            WriteOp::Clear(targets) => {
                for target in targets {
                    self.change(target, None)?;
                }
            }
            WriteOp::Require(expr) => {
                let mut used = BTreeSet::new();
                slots_of(expr, &mut used);
                for slot in used {
                    self.alive(slot)?;
                }
                let scope = Scope {
                    records: &*self.tx,
                    variables: &self.bound.variables,
                    arguments: self.arguments,
                    slots: &self.slots,
                };
                let truth = scope.truth(expr).map_err(|error| self.failed(error))?;
                if !truth.is_true() {
                    let message = "this requirement is not true";
                    return Err(self.error(Mql::RequirementFailed, message));
                }
            }
            WriteOp::RemoveEdge { slot } => {
                if let Element::Edge(id) = self.alive(*slot)? {
                    let removed = self.tx.remove_edge(id);
                    removed.map_err(|error| self.failed(error))?;
                }
            }
            WriteOp::RemoveNode { slot, with_edges } => {
                let id = self.node(*slot)?;
                let removed = self.tx.remove_node(id, *with_edges);
                removed.map_err(|error| match error {
                    manjo_graph::Error::HasEdges(_) => {
                        let name = self.name(*slot);
                        let message =
                            format!("`{name}` has edges; remove them, or write `with edges`");
                        self.error(Mql::HasIncidentEdges, message)
                    }
                    error => self.failed(error),
                })?;
            }
        }
        Ok(())
    }

    fn change(&mut self, target: &PropertyUse, value: Option<Value>) -> Result {
        let element = self.alive(target.slot)?;
        let Some(key) = key_of(&target.property) else {
            unreachable!("the binder refuses to change metadata")
        };
        let changed = self.tx.set(element, key, value);
        changed.map_err(|error| self.failed(error))?;
        self.last.insert(element, self.span);
        Ok(())
    }

    /// The object that a `by` step names.
    fn find(&self, slot: usize, by: &Property, value: &Constant) -> Result<Element> {
        let variable = &self.bound.variables[slot];
        let type_name = &variable.type_name;
        let missing = || self.error(Mql::NotFound, format!("there is no such `{type_name}`"));
        let failed = |error| self.failed(error);
        let (element, type_id) = match (by, value) {
            (Property::Id, Constant::Node(id)) => {
                let node = self.tx.node(*id).map_err(failed)?.ok_or_else(missing)?;
                (Element::Node(*id), node.type_id)
            }
            (Property::Id, Constant::Edge(id)) => {
                let edge = self.tx.edge(*id).map_err(failed)?.ok_or_else(missing)?;
                (Element::Edge(*id), edge.type_id)
            }
            (Property::Stored { id: Some(id), name }, Constant::Value(value)) => {
                match self.tx.find(*id, value).map_err(failed)?[..] {
                    [] => return Err(missing()),
                    [found] => (Element::Node(found), variable.type_id),
                    _ => {
                        let message = format!("two nodes hold this `{name}` at this step");
                        return Err(self.error(Mql::AmbiguousMatch, message));
                    }
                }
            }
            _ => unreachable!("the binder checks what `by` takes"),
        };
        if type_id != variable.type_id {
            let message = format!("this ID is not of type `{type_name}`");
            return Err(self.error(Mql::WrongType, message));
        }
        Ok(element)
    }

    /// Required and unique values, after the last step. The place of a failure is
    /// the last step that touched the object.
    fn check(&mut self) -> Result {
        let Err(error) = self.tx.check() else {
            return Ok(());
        };
        let element = match &error {
            manjo_graph::Error::Missing { element, .. } => Some(*element),
            manjo_graph::Error::NotUnique { node, .. } => Some(Element::Node(*node)),
            _ => None,
        };
        let span = element.and_then(|element| self.last.get(&element).copied());
        self.span = span.unwrap_or(self.span);
        Err(self.failed(error))
    }

    /// Counts what differs from before the document.
    fn count(&self, most: usize) -> Result<Receipt> {
        let mut receipt = changes(self.tx, most).map_err(|error| match error.code {
            Code::Mql(_) => Error {
                span: Some(self.span),
                ..error
            },
            _ => error,
        })?;
        for &slot in &self.created {
            let Some(element) = self.slots[slot] else {
                continue;
            };
            let there = match element {
                Element::Node(id) => self.tx.node(id).map(|found| found.is_some()),
                Element::Edge(id) => self.tx.edge(id).map(|found| found.is_some()),
            };
            if !there.map_err(|error| self.failed(error))? {
                continue;
            }
            let (is_edge, id) = match element {
                Element::Node(id) => (false, id.get()),
                Element::Edge(id) => (true, id.get()),
            };
            let alias = self.name(slot).to_owned();
            receipt.created.push(Created { alias, is_edge, id });
        }
        Ok(receipt)
    }

    fn show(&self, columns: &[manjo_mql::ir::Column]) -> Result<Row> {
        let scope = Scope {
            records: &*self.tx,
            variables: &self.bound.variables,
            arguments: self.arguments,
            slots: &self.slots,
        };
        let mut row = Vec::with_capacity(columns.len());
        for column in columns {
            self.alive(column.property.slot)?;
            let value = scope.value(&column.property);
            let value = value.map_err(|error| self.failed(error))?;
            row.push((column.key.clone(), value.map(shown)));
        }
        Ok(row)
    }
}

/// Counts what differs from before the write, for its receipt.
pub(crate) fn changes<W: store::Write>(tx: &Transaction<'_, W>, most: usize) -> Result<Receipt> {
    let catalog = tx.catalog();
    let effects = tx.effects();
    let effects = effects.map_err(|error| Error::of_graph(error, Some(catalog)))?;
    if effects.len() > most {
        let message = format!("more than {most} objects changed");
        return Err(Error::mql(Mql::BudgetExceeded, message));
    }
    let mut receipt = Receipt {
        request_id: None,
        commit_seq: None,
        catalog_epoch: tx.catalog_epoch(),
        nodes: Default::default(),
        edges: Default::default(),
        created: Vec::new(),
        row: None,
    };
    for (element, type_id, effect) in effects {
        let (types, name) = match element {
            Element::Node(_) => (&mut receipt.nodes, catalog.node_type_name(type_id)),
            Element::Edge(_) => (&mut receipt.edges, catalog.relationship_type_name(type_id)),
        };
        let of = types.entry(name.unwrap_or("?").to_owned()).or_default();
        match effect {
            Effect::Created => of.created += 1,
            Effect::Updated => of.updated += 1,
            Effect::Removed => of.removed += 1,
        }
    }
    Ok(receipt)
}

/// The variables that a predicate reads.
fn slots_of(expr: &Expr, found: &mut BTreeSet<usize>) {
    match expr {
        Expr::Compare { left, right, .. } => {
            found.insert(left.slot);
            if let Term::Property(right) = right {
                found.insert(right.slot);
            }
        }
        Expr::Present { property, .. } => drop(found.insert(property.slot)),
        Expr::Not(inner) => slots_of(inner, found),
        Expr::All(parts) | Expr::Any(parts) => {
            parts.iter().for_each(|part| slots_of(part, found));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_id_is_a_uuid_of_version_7() {
        let id = "0198c2f4-7b1a-7cc3-9d1e-2f4a5b6c7d8e";
        assert_eq!(parse_id(id).map(show_id).as_deref(), Some(id));
        assert_eq!(parse_id(&id.to_uppercase()), parse_id(id));
        for bad in [
            "",
            "1",
            "0198c2f4-7b1a-4cc3-9d1e-000000000001",
            "0198c2f4-7b1a-7cc3-1d1e-000000000001",
            "0198c2f47b1a7cc39d1e000000000001x",
            "0198c2f4-7b1a-7cc3-9d1e-00000000000é",
            "0198c2f4-7b1a-7cc3-9d1e-+00000000001",
        ] {
            assert_eq!(parse_id(bad), None, "{bad:?}");
        }
    }
}
