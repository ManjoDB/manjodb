//! Read documents (RFC-0002 §5).
//!
//! A read goes depth first: it takes one starting node, follows it to the end, and
//! only then takes the next. Each list it walks is sorted by ID, so the records come
//! in the default order without sorting, and none but the current one is kept.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use manjo_core::{EdgeId, NodeId, Value, encode_ordered, encode_value};
use manjo_graph::layout::{EdgeRecord, NodeRecord};
use manjo_graph::{Element, INDEXED_BYTES, Snapshot};
use manjo_mql::ir::{Bound, Constant, Statement, Term};
use manjo_mql::{Code as Mql, Span, compile};
use manjo_store_redb::Reader;

use crate::database::{Database, Options, Parameters};
use crate::error::{Error, Result};
use crate::explain::Meter;
use crate::page::{Column, Continuation, Origin, Page, row_json};
use crate::plan::{Access, Expand, Plan, index_value, whole};
use crate::value::{Records, Scope, shown};

impl Database {
    /// Runs a read document on the state of the last commit.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error, Value};
    /// # let schema = r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
    /// #     "name": {"kind": "string", "unique": true}}}},
    /// #   "relationshipTypes": {"CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]}}}"#;
    /// # let db = Database::open_in_memory()?;
    /// # db.push(schema, false)?;
    /// db.write("write\n  add a: Service\n  set a.name = \"shop\"\nend", &[].into())?;
    /// let mql = "find s: Service\nwhere s.name = $name\nshow s._id, s.name";
    /// let name = Some(Value::String("shop".into()));
    /// let page = db.query(mql, &[("name".into(), name)].into())?;
    /// assert_eq!(page.rows.len(), 1);
    /// assert_eq!(page.rows[0][1], Some(Value::String("shop".into())));
    /// assert!(!page.has_more);
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Any error of the document, `budget_exceeded`, `deadline_exceeded`,
    /// `invalid_cursor`, `storage_failed`, or `corrupt`. No rows come with an error.
    pub fn query(&self, mql: &str, parameters: &Parameters) -> Result<Page> {
        self.query_measured(mql, parameters, &mut Meter::default())
    }

    pub(crate) fn query_measured(
        &self,
        mql: &str,
        parameters: &Parameters,
        meter: &mut Meter,
    ) -> Result<Page> {
        let snapshot = self
            .graph
            .read()
            .map_err(|error| Error::from(error).of_read())?;
        let page = query(&snapshot, mql, parameters, &self.options, meter);
        page.map_err(Error::of_read)
    }
}

fn query(
    snapshot: &Snapshot<Reader>,
    mql: &str,
    parameters: &Parameters,
    options: &Options,
    meter: &mut Meter,
) -> Result<Page> {
    let deadline = Instant::now() + options.read_time;
    let catalog = snapshot.catalog();
    let bound = compile(mql, catalog)?;
    let arguments = bound.arguments(parameters)?;
    let Statement::Read(read) = &bound.statement else {
        let message = "a write document is not a read";
        return Err(Error::mql(Mql::UnsupportedCapability, message));
    };
    let plan = Plan::new(&bound, read, catalog);

    // A cursor is checked before any work is done for it.
    let (database, epoch) = (snapshot.database()?, snapshot.epoch());
    // After a restore, the same commit numbers belong to other commits.
    let history = [database, snapshot.timeline()?];
    let origin = Origin::new(history, epoch, mql, &bound, &arguments, read.after);
    let after = match read.after {
        Some(index) => Some(position(&origin, &plan, &bound, &arguments, index)?),
        None => None,
    };

    let columns = read.columns.iter().map(|column| Column {
        name: column.key.clone(),
        kind: column.property.ty.name(),
        may_be_missing: column.property.nullable,
    });
    let mut run = Run {
        snapshot,
        records: &Cached::new(snapshot),
        plan: &plan,
        bound: &bound,
        arguments: &arguments,
        options,
        deadline,
        after: after.unwrap_or_default(),
        slots: vec![None; bound.variables.len()],
        steps: 0,
        examined: 0,
        columns: columns.collect(),
        rows: Vec::new(),
        seen: HashSet::new(),
        bytes: 0,
        last: Vec::new(),
        has_more: false,
        meter,
    };
    let resumes = !run.after.is_empty();
    run.start(resumes)?;
    run.meter.stop(run.records.read.get());

    let continuation = match (run.has_more, read.distinct) {
        (false, _) => Continuation::None,
        (true, false) => Continuation::Cursor,
        (true, true) => Continuation::UnsupportedDistinct,
    };
    Ok(Page {
        cursor: (continuation == Continuation::Cursor).then(|| origin.seal(&run.last)),
        columns: run.columns,
        rows: run.rows,
        has_more: run.has_more,
        continuation,
        examined_edges: run.examined,
        limit: read.limit,
        commit_seq: snapshot.commit_seq()?,
        catalog_epoch: epoch,
    })
}

/// The position in the cursor that was sent.
fn position(
    origin: &Origin,
    plan: &Plan<'_>,
    bound: &Bound,
    arguments: &[Constant],
    index: usize,
) -> Result<Vec<u64>> {
    let found = match &arguments[index] {
        Constant::Value(Value::String(cursor)) => origin.open(cursor, plan.stages.len()),
        _ => None,
    };
    found.ok_or_else(|| Error {
        span: Some(bound.parameters[index].span),
        ..Error::mql(
            Mql::InvalidCursor,
            "this cursor is not for this query, these parameters, or this database",
        )
    })
}

/// Records of a snapshot, of which the latest are kept: a query mostly asks for
/// several properties of the same few objects.
struct Cached<'s> {
    snapshot: &'s Snapshot<Reader>,
    nodes: RefCell<Kept<NodeRecord>>,
    edges: RefCell<Kept<EdgeRecord>>,
    /// How many records were read from the store.
    read: Cell<u64>,
}

type Kept<T> = [Option<(u64, Rc<T>)>; 16];

impl<'s> Cached<'s> {
    fn new(snapshot: &'s Snapshot<Reader>) -> Self {
        Self {
            snapshot,
            nodes: RefCell::default(),
            edges: RefCell::default(),
            read: Cell::new(0),
        }
    }

    fn get<T>(
        &self,
        kept: &RefCell<Kept<T>>,
        id: u64,
        read: impl FnOnce() -> manjo_graph::Result<Option<T>>,
    ) -> manjo_graph::Result<Option<Rc<T>>> {
        let mut kept = kept.borrow_mut();
        let place = &mut kept[(id % 16) as usize];
        if let Some((_, record)) = place.as_ref().filter(|(found, _)| *found == id) {
            return Ok(Some(Rc::clone(record)));
        }
        self.read.set(self.read.get() + 1);
        let record = read()?.map(Rc::new);
        if let Some(record) = &record {
            *place = Some((id, Rc::clone(record)));
        }
        Ok(record)
    }
}

impl Records for Cached<'_> {
    fn node(&self, id: NodeId) -> manjo_graph::Result<Option<Rc<NodeRecord>>> {
        self.get(&self.nodes, id.get(), || self.snapshot.node(id))
    }

    fn edge(&self, id: EdgeId) -> manjo_graph::Result<Option<Rc<EdgeRecord>>> {
        self.get(&self.edges, id.get(), || self.snapshot.edge(id))
    }
}

/// Whether to look for more records.
type GoOn = bool;

/// A read on its way.
struct Run<'r> {
    snapshot: &'r Snapshot<Reader>,
    records: &'r Cached<'r>,
    plan: &'r Plan<'r>,
    bound: &'r Bound,
    arguments: &'r [Constant],
    options: &'r Options,
    deadline: Instant,
    /// The position of the last record of the page before, or nothing.
    after: Vec<u64>,
    /// The current record.
    slots: Vec<Option<Element>>,
    steps: u64,
    examined: u64,
    columns: Vec<Column>,
    rows: Vec<Vec<Option<Value>>>,
    /// The rows of `distinct`, in a form in which equal rows are the same.
    seen: HashSet<Vec<u8>>,
    bytes: usize,
    /// The position of the last row.
    last: Vec<u64>,
    has_more: bool,
    meter: &'r mut Meter,
}

impl Run<'_> {
    fn error(&self, code: Mql, span: Span, message: impl Into<String>) -> Error {
        Error {
            span: Some(span),
            ..Error::mql(code, message)
        }
    }

    /// Asks the clock now and then, because it takes longer than most steps.
    fn in_time(&mut self, span: Span) -> Result {
        self.steps += 1;
        match self.steps % 32 == 1 && Instant::now() >= self.deadline {
            true => Err(self.error(Mql::DeadlineExceeded, span, "the read takes too long")),
            false => Ok(()),
        }
    }

    /// Says which operator works from now on.
    fn enter(&mut self, op: usize) {
        self.meter.enter(op, self.records.read.get());
    }

    fn constant(&self, term: &Term) -> Constant {
        match term {
            Term::Constant(constant) => constant.clone(),
            Term::Parameter(index) => self.arguments[*index].clone(),
            Term::Property(_) => unreachable!("the planner seeks only by constants"),
        }
    }

    /// Goes through the starting nodes. `resumes` says that all before the cursor is
    /// to be skipped.
    fn start(&mut self, resumes: bool) -> Result<GoOn> {
        self.enter(0);
        let (snapshot, plan) = (self.snapshot, self.plan);
        let from = match resumes {
            true => NodeId::new(self.after[0]),
            false => None,
        };
        let type_id = self.bound.variables[0].type_id;
        match &plan.access {
            Access::IdSeek(id) => {
                let Constant::Node(id) = self.constant(id) else {
                    unreachable!("the binder makes it an ID")
                };
                let node = self.records.node(id)?;
                let fits = node.is_some_and(|node| node.type_id == type_id);
                match fits && Some(id) >= from {
                    true => self.root(id, resumes),
                    false => Ok(true),
                }
            }
            Access::ValueSeek {
                property,
                kind,
                value,
                ..
            } => {
                let value = shown(self.constant(value));
                let Some(value) = index_value(*kind, &value) else {
                    return Ok(true);
                };
                let mut ordered = Vec::new();
                encode_ordered(&value, &mut ordered);
                // No node can hold it.
                if ordered.len() > INDEXED_BYTES {
                    return Ok(true);
                }
                self.roots(snapshot.holders_from(*property, &value, from)?, resumes)
            }
            Access::TypeScan => self.roots(snapshot.members_from(type_id, from)?, resumes),
        }
    }

    fn roots(
        &mut self,
        nodes: impl Iterator<Item = manjo_graph::Result<NodeId>>,
        resumes: bool,
    ) -> Result<GoOn> {
        for node in nodes {
            if !self.root(node?, resumes)? {
                return Ok(false);
            }
            self.enter(0);
        }
        Ok(true)
    }

    fn root(&mut self, id: NodeId, resumes: bool) -> Result<GoOn> {
        self.in_time(self.plan.read.span)?;
        self.slots[0] = Some(Element::Node(id));
        self.meter.row(0);
        self.filled(0, resumes && id.get() == self.after[0])
    }

    fn scope(&self) -> Scope<'_, Cached<'_>> {
        Scope {
            records: self.records,
            variables: &self.bound.variables,
            arguments: self.arguments,
            slots: &self.slots,
        }
    }

    /// Goes on after stage `at` has filled its slots. `edge` says that the record is
    /// so far the same as the one in the cursor.
    fn filled(&mut self, at: usize, same: bool) -> Result<GoOn> {
        let plan = self.plan;
        for filter in &plan.stages[at].filters {
            self.enter(filter.op);
            let scope = self.scope();
            for part in &filter.parts {
                if !scope.truth(part)?.is_true() {
                    return Ok(true);
                }
            }
            self.meter.row(filter.op);
        }
        match plan
            .stages
            .get(at + 1)
            .and_then(|stage| stage.expand.as_ref())
        {
            Some(expand) => self.expand(expand, at + 1, same),
            // The last record of the page before.
            None if same => Ok(true),
            None => self.found(),
        }
    }

    fn expand(&mut self, expand: &Expand, at: usize, same: bool) -> Result<GoOn> {
        let op = self.plan.stages[at].op;
        self.enter(op);
        let Some(Element::Node(node)) = self.slots[expand.from] else {
            unreachable!("a `follow` starts from a node bound before")
        };
        let from = match same {
            true => EdgeId::new(self.after[at]),
            false => None,
        };
        let (direction, type_id) = (expand.direction, expand.type_id);
        let snapshot = self.snapshot;
        // A hub is refused before its edges are read.
        let left = self.options.examined_edges - self.examined;
        let most = left.saturating_mul(10);
        let edges = snapshot.degree_from(node, direction, type_id, from, most)?;
        if edges > left {
            let more = if edges > most { "more than " } else { "" };
            let edges = edges.min(most);
            let message = format!(
                "node {node} has {more}{edges} such edges, and this read may look at {left} more of its {}; narrow the query",
                self.options.examined_edges
            );
            return Err(self.error(Mql::BudgetExceeded, expand.span, message));
        }
        for end in snapshot.neighbors_from(node, direction, type_id, from)? {
            self.enter(op);
            let (edge, neighbor) = end?;
            self.in_time(expand.span)?;
            self.examined += 1;
            self.meter.edge(op);
            if !expand.sure {
                let found = self.records.node(neighbor)?;
                let found = found.ok_or_else(|| {
                    let message = format!("edge {edge} ends at node {neighbor}, which is gone");
                    manjo_graph::Error::Corrupt(message)
                })?;
                if found.type_id != expand.to_type {
                    continue;
                }
            }
            self.slots[expand.edge] = Some(Element::Edge(edge));
            self.slots[expand.to] = Some(Element::Node(neighbor));
            self.meter.row(op);
            if !self.filled(at, from == Some(edge))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Takes the current record into the page.
    fn found(&mut self) -> Result<GoOn> {
        let (read, project) = (self.plan.read, self.plan.project);
        self.enter(project);
        let scope = self.scope();
        let cells = read.columns.iter();
        let cells = cells.map(|column| Ok(scope.value(&column.property)?.map(shown)));
        let row = cells.collect::<Result<Vec<Option<Value>>>>()?;
        self.meter.row(project);
        if read.distinct {
            self.enter(project + 1);
            if !self.seen.insert(same_form(&row)) {
                return Ok(true);
            }
            self.meter.row(project + 1);
        }
        let limit = project + 1 + usize::from(read.distinct);
        self.enter(limit);
        if self.rows.len() == read.limit as usize {
            self.has_more = true;
            return Ok(false);
        }
        self.bytes += row_json(&self.columns, &row).to_string().len();
        if self.bytes > self.options.output_bytes {
            let most = self.options.output_bytes;
            let message = format!("the rows take more than {most} bytes; use a smaller `take`");
            let span = read.take.unwrap_or(read.show);
            return Err(self.error(Mql::BudgetExceeded, span, message));
        }
        self.rows.push(row);
        self.meter.row(limit);
        let edges = self
            .plan
            .stages
            .iter()
            .filter_map(|stage| stage.expand.as_ref());
        let filled = std::iter::once(0).chain(edges.map(|expand| expand.edge));
        let ids = filled.map(|slot| match self.slots[slot] {
            Some(Element::Node(id)) => id.get(),
            Some(Element::Edge(id)) => id.get(),
            None => unreachable!("every stage has filled its slots"),
        });
        self.last = ids.collect();
        Ok(true)
    }
}

/// Bytes that are the same for two rows that `distinct` takes for equal: `=` says so
/// for each value, or both are missing.
fn same_form(row: &[Option<Value>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in row {
        match value {
            Some(value) => encode_value(&whole(value), &mut bytes),
            // A tag that no value uses.
            None => bytes.push(0),
        }
    }
    bytes
}
